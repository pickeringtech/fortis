#!/usr/bin/env python3
"""The container images, checked as a user meets them (docker/README.md).

    python3 -I docker/check.py [--keep] [--tag TAG] [--save FILE]

On x86-64 or ARM64, builds both images from this checkout and the example application on them, then runs the application as
a careful operator would: a read-only file system, no Linux capabilities, no new privileges and a volume for its data. It must
answer from outside the container, run as a user who is not root, stop on SIGTERM with exit status 0, and have its data after a
restart. The program itself must be one static executable, and the same one when it is built again. Docker is the only tool
needed; nothing is pushed. `--save FILE` writes the two images, once they have passed, to FILE, each under its tag and this
machine's architecture (fortis:TAG-amd64), for docker/publish.py.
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
EXPLAIN = b"".join(json.dumps(m).encode() + b"\n" for m in (
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "check", "version": "1"}}},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "explain", "arguments": {"code": "E-OWN-020"}}}))
failures = []


def docker(*args, timeout=120, check=True, given=None):
    r = subprocess.run(["docker", *args], capture_output=True, timeout=timeout, input=given)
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


def revision():
    """The commit this checkout is at, or None outside git or with changes that are not committed: the images' label, by which
    docker/publish.py knows what it has."""
    def git(*args):
        r = subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True, timeout=60)
        return r.stdout.strip() if r.returncode == 0 else None
    try:
        return git("rev-parse", "HEAD") if git("status", "--porcelain") == "" else None
    except OSError:
        return None


def build(tag, dockerfile, context, *args):
    start = time.monotonic()
    if os.environ.get("CARGO_BUILD_JOBS") and context == ROOT:
        args += ("--build-arg", f"CARGO_BUILD_JOBS={os.environ['CARGO_BUILD_JOBS']}")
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
    ap.add_argument("--save", metavar="FILE", help="write the images to FILE once they have passed")
    ap.add_argument("--prefix", default="", help="put this before the name of every image and container")
    a = ap.parse_args()
    toolchain, runtime, example = (f"{a.prefix}{image}:{a.tag}" for image in ("fortis", "fortis-runtime", "fortis-example"))
    commit = revision()
    if a.save and not commit:
        sys.exit("docker check: --save is for a checkout without changes, so that the images can say which commit they are")
    label = ["--label", f"org.opencontainers.image.revision={commit}"] if commit else []
    build(toolchain, os.path.join(HERE, "fortis.Dockerfile"), ROOT, *label)
    build(runtime, os.path.join(HERE, "fortis-runtime.Dockerfile"), HERE, *label)
    on = ["--build-arg", f"FORTIS={toolchain}", "--build-arg", f"RUNTIME={runtime}"]
    build(example, os.path.join(EXAMPLE, "Dockerfile"), EXAMPLE, *on)

    with open(os.path.join(ROOT, "compiler", "Cargo.toml"), encoding="utf-8") as f:
        version = next(line.split('"')[1] for line in f if line.startswith("version"))
    for command in ("fortis", "fortisc"):
        out = docker("run", "--rm", toolchain, command, "--version")
        expect(f"{command} in the image is {version}", version in out, out)

    out = docker("run", "--rm", "-i", toolchain, "fortis", "mcp", given=EXPLAIN)
    expect("fortis mcp in the image explains a code", '"rows"' in out, out[-600:])
    out = docker("run", "--rm", toolchain, "sh", "-c", "fortis skill install --agent claude --scope user && grep ^name: ~/.claude/skills/fortis-code/SKILL.md", check=False)
    expect("fortis skill install in the image finds the skill", "name: fortis-code" in out, out[-600:])

    name = f"{a.prefix}fortis-check-{os.getpid()}"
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
    if a.save and not failures:
        saved = []
        for image in (toolchain, runtime):
            saved.append(f"{image}-{docker('image', 'inspect', '-f', '{{.Architecture}}', image)}")
            docker("tag", image, saved[-1])
        with open(a.save, "wb") as f, subprocess.Popen(["docker", "save", *saved], stdout=subprocess.PIPE) as images:
            packed = subprocess.run(["gzip", "-1"], stdin=images.stdout, stdout=f, timeout=1800).returncode
        docker("image", "rm", *saved)
        expect(f"the images are saved to {a.save}", packed == 0 and images.returncode == 0)
    print(f"docker check: {'FAIL, ' + str(len(failures)) if failures else 'OK'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
