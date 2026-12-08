#!/usr/bin/env python3
"""The container images, checked as a user meets them (docker/README.md).

    python3 -I docker/check.py [--keep] [--tag TAG]

Builds both images from this checkout and the example application on them, then runs the application as a careful operator
would: a read-only file system, no Linux capabilities, no new privileges and a volume for its data. It must answer from
outside the container, run as a user who is not root, stop on SIGTERM with exit status 0, and have its data after a
restart. The program itself must be one static executable, and the same one when it is built again. Docker is the only tool needed; nothing is pushed.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
EXAMPLE = os.path.join(HERE, "example")
USER = "10001:10001"
failures = []


def docker(*args, timeout=120, check=True):
    r = subprocess.run(["docker", *args], capture_output=True, timeout=timeout)
    out, err = r.stdout.decode("utf-8", "replace").strip(), r.stderr.decode("utf-8", "replace").strip()
    if check and r.returncode:
        sys.exit(f"docker {' '.join(args)}: exit {r.returncode}\n{err[-3000:]}")
    return out


def expect(what, ok, seen=""):
    print(f"{'ok  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen}'}", flush=True)
    if not ok:
        failures.append(what)


def interpreter(elf):
    """The dynamic loader an ELF64 executable names (PT_INTERP), or None when it is static."""
    offset, = struct.unpack_from("<Q", elf, 32)
    size, count = struct.unpack_from("<HH", elf, 54)
    for i in range(count):
        kind, _, at, _, _, length = struct.unpack_from("<IIQQQQ", elf, offset + i * size)
        if kind == 3:
            return elf[at:at + length].rstrip(b"\0").decode()
    return None


def build(tag, dockerfile, context, *args):
    start = time.monotonic()
    docker("build", "--quiet", "-t", tag, "-f", dockerfile, *args, context, timeout=3000)
    size = int(docker("image", "inspect", "-f", "{{.Size}}", tag))
    print(f"     {tag}: {size / 1e6:.0f} MB, built in {time.monotonic() - start:.0f} s", flush=True)


def request(port, path, body=None):
    r = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=body and json.dumps(body).encode(), headers={"Content-Type": "application/json"} if body else {})
    try:
        with urllib.request.urlopen(r, timeout=5) as answer:
            return answer.status, answer.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def serve(name, volume, image):
    """Start the application and wait until it is ready; returns the port it answers on."""
    docker("run", "-d", "--name", name, "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
           "-v", f"{volume}:/data", "-p", "127.0.0.1::8080", image)
    port = int(docker("port", name, "8080/tcp").splitlines()[0].rsplit(":", 1)[1])
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        try:
            if request(port, "/ready")[0] == 200:
                return port
        except OSError:
            pass
        time.sleep(0.1)
    sys.exit(f"{name} was not ready in 30 s:\n" + docker("logs", name, check=False)[-2000:])


def stop(name):
    start = time.monotonic()
    docker("stop", "-t", "20", name)
    return int(docker("inspect", "-f", "{{.State.ExitCode}}", name)), time.monotonic() - start


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--tag", default="check", help="the images' tag (default: check)")
    ap.add_argument("--keep", action="store_true", help="keep the example's image")
    a = ap.parse_args()
    toolchain, runtime, example = f"fortis:{a.tag}", f"fortis-runtime:{a.tag}", f"fortis-example:{a.tag}"
    build(toolchain, os.path.join(HERE, "fortis.Dockerfile"), ROOT)
    build(runtime, os.path.join(HERE, "fortis-runtime.Dockerfile"), HERE)
    on = ["--build-arg", f"FORTIS={toolchain}", "--build-arg", f"RUNTIME={runtime}"]
    build(example, os.path.join(EXAMPLE, "Dockerfile"), EXAMPLE, *on)

    with open(os.path.join(ROOT, "compiler", "Cargo.toml"), encoding="utf-8") as f:
        version = next(line.split('"')[1] for line in f if line.startswith("version"))
    for command in ("fortis", "fortisc"):
        out = docker("run", "--rm", toolchain, command, "--version")
        expect(f"{command} in the image is {version}", version in out, out)

    name = f"fortis-check-{os.getpid()}"
    volume = f"{name}-data"
    docker("volume", "create", volume)
    try:
        program = os.path.join(ROOT, "build", name)
        os.makedirs(os.path.dirname(program), exist_ok=True)
        digests = []
        for options in ([], ["--no-cache"]):
            if options:
                docker("build", "--quiet", "-t", example, "-f", os.path.join(EXAMPLE, "Dockerfile"), *options, *on, EXAMPLE, timeout=3000)
            docker("create", "--name", f"{name}-copy", example)
            docker("cp", f"{name}-copy:/server", program)
            docker("rm", f"{name}-copy")
            with open(program, "rb") as f:
                elf = f.read()
            os.remove(program)
            digests.append(hashlib.sha256(elf).hexdigest())
        expect("the program is one static executable", interpreter(elf) is None, interpreter(elf))
        expect("the program is the same when it is built again", digests[0] == digests[1], digests)

        port = serve(name, volume, example)
        expect("the program runs as a user who is not root", docker("exec", name, "id", "-u") + ":" + docker("exec", name, "id", "-g") == USER, docker("exec", name, "id"))
        for what, got, want in (("it answers from outside the container", request(port, "/entries"), (200, '{"entries":0}')),
                                ("it writes to its database", request(port, "/entries", {"name": "Ada", "message": "Hello"}), (200, '{"entries":1}')),
                                ("it refuses a bad body", request(port, "/entries", {"name": "", "message": "Hello"})[0], 422)):
            expect(what, got == want, got)
        code, seconds = stop(name)
        expect("it stops on SIGTERM with exit status 0", code == 0 and seconds < 10, f"exit {code} after {seconds:.1f} s")
        docker("rm", name)
        port = serve(name, volume, example)
        expect("its data is there after a restart", request(port, "/entries") == (200, '{"entries":1}'), request(port, "/entries"))
        stop(name)
    finally:
        for container in (name, f"{name}-copy"):
            docker("rm", "-f", container, check=False)
        docker("volume", "rm", volume, check=False)
        if not a.keep:
            docker("image", "rm", example, check=False)
    print(f"docker check: {'FAIL, ' + str(len(failures)) if failures else 'OK'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
