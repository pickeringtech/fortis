#!/usr/bin/env python3
"""A release's download, checked as a newcomer meets it (install/README.md).

    python3 -I install/check.py ARCHIVE [--native] [--distributions]

Unpacks the archive into a folder of its own, whose name has a space, takes away the right to write there, and runs every
command through a symbolic link on the PATH, from another folder, with an environment that has Python and no Rust. Then the same
folder, writable, runs a program, and nothing but its `build` folder and Python's caches may be new in it.

`--native` also builds and runs native executables, with the Rust and the C compiler that are on the PATH.
`--distributions`, for a Linux archive, runs the whole of this in containers of Debian, Alpine and Fedora with nothing added but
Python, as an ordinary user and without a network. On a Mac with Docker that is all it does with a Linux archive.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

# a distribution, pinned (an index, for both architectures), and how it gets Python
DISTRIBUTIONS = {
    "debian": ("debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0",
               "apt-get update -qq && apt-get install -qq -y --no-install-recommends python3"),
    "alpine": ("alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2", "apk add --no-cache python3"),
    "fedora": ("fedora:43@sha256:f01112b9a1f1d0504ad962d9adfa401425033f8ab067e0a821904ebdde5b8ca5", "python3 --version || dnf install -q -y python3"),
}
# the programs of the host that the commands run; Rust and the C compiler are left out on purpose
HOST_PROGRAMS = ("sh", "readlink", "dirname", "basename", "cat", "cksum", "cut", "id", "ls", "mkdir", "ln", "git")
HELLO = '''import fortis.host { Console }

func twice(n: Int<0..100>) Int {
  return n * 2
}

func main(console: Console) {
  console.print("twice 21 is ${twice(21)}")
}

test "twice" {
  expect twice(4) == 8
}
'''
SAYS = "twice 21 is 42\n"
failures = []


def expect(what, ok, seen=""):
    print(f"{'ok  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen}'}", flush=True)
    if not ok:
        failures.append(what)


class Newcomer:
    """Someone with a home folder, a working folder and a PATH that has the two commands and a few programs of the host."""

    def __init__(self, base, unpacked):
        self.home, self.work, self.bin = (os.path.join(base, n) for n in ("home", "work", "bin"))
        for folder in (self.home, self.work, self.bin):
            os.makedirs(folder)
        for program in HOST_PROGRAMS:
            if shutil.which(program):
                # a script, not a link: a program such as busybox or Apple's git goes by the name and place it is started from
                self.script(program, f'exec "{shutil.which(program)}" "$@"')
        # a Python that is not the system's may find its own library through this variable (GitHub's setup-python)
        library = os.environ.get("LD_LIBRARY_PATH")
        self.script("python3", (f'export LD_LIBRARY_PATH="{library}"\n' if library else "") + f'exec "{sys.executable}" "$@"')
        for command in ("fortis", "fortisc"):
            os.symlink(os.path.relpath(os.path.join(unpacked, "bin", command), self.bin), os.path.join(self.bin, command))
        self.env = {"HOME": self.home, "PATH": self.bin, "LANG": "C.UTF-8", "TMPDIR": base}

    def script(self, name, text):
        path = os.path.join(self.bin, name)
        with open(path, "w", encoding="utf-8") as f:
            f.write(f"#!/bin/sh\n{text}\n")
        os.chmod(path, 0o755)

    def write(self, name, text):
        path = os.path.join(self.work, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text)

    def run(self, *command, given=None, env=None, timeout=300):
        r = subprocess.run(command, cwd=self.work, env=env or self.env, input=given, capture_output=True, encoding="utf-8", errors="replace", timeout=timeout,
                           executable=shutil.which(command[0], path=(env or self.env)["PATH"]))
        return r.returncode, r.stdout, r.stderr

    def sees(self, what, command, status=0, out=None, err=None, **options):
        """Run `command`: its exit status must be `status`, and its output and its errors must hold (or, as a function, satisfy)
        what is given."""
        got = self.run(*command, **options)
        held = all(want is None or (want(text) if callable(want) else want in text) for want, text in ((out, got[1]), (err, got[2])))
        expect(what, got[0] == status and held, f"exit {got[0]}\n{got[1][-1500:]}\n{got[2][-1500:]}")


def tree(top):
    """Every file below `top` with its size, to see what a command wrote."""
    return {os.path.relpath(os.path.join(d, f), top): os.lstat(os.path.join(d, f)).st_size for d, _, files in os.walk(top) for f in files}


def writable(top, yes):
    """Give or take away the right to write to a whole folder, as it is for a user who did not install it."""
    for d, _, files in os.walk(top):
        for path in [d] + [os.path.join(d, f) for f in files]:
            if not os.path.islink(path):
                mode = os.stat(path).st_mode
                os.chmod(path, mode | stat.S_IWUSR if yes else mode & ~0o222)


def message(body):
    return f"Content-Length: {len(body.encode())}\r\n\r\n{body}"


def every_command(you, root, version):
    """The commands of `fortis --help`, each once, and what a newcomer would look for."""
    you.write("hello.ft", HELLO)
    you.write("wrong.ft", HELLO.replace("return n * 2", "return m * 2"))
    you.sees("fortis --version", ["fortis", "--version"], out=lambda t: t == f"fortis {version}\n")
    you.sees("fortisc --version", ["fortisc", "--version"], out=version)
    you.sees("fortis --help", ["fortis", "--help"], out="fortis check")
    you.sees("fortis check", ["fortis", "check", "--format", "text", "hello.ft"], out="no findings")
    you.sees("fortis check finds a fault", ["fortis", "check", "wrong.ft"], status=1, out='"E-NAM-001"')
    you.sees("fortisc check", ["fortisc", "check", "hello.ft"])
    you.sees("fortis run", ["fortis", "run", "hello.ft"], out=lambda t: t == SAYS)
    you.sees("fortis run --vm", ["fortis", "run", "--vm", "hello.ft"], out=lambda t: t == SAYS)
    you.sees("fortis test", ["fortis", "test", "--format", "text", "hello.ft"], out="1 passed, 0 failed")
    you.sees("fortisc test", ["fortisc", "test", "--format", "text", "hello.ft"], out="1 passed, 0 failed")
    you.sees("fortis test --mutants", ["fortis", "test", "--mutants", "--mutants-limit", "2", "hello.ft"], out="mutation-summary")
    you.sees("fortis effects", ["fortis", "effects", "hello.ft"], out='"twice"')
    you.sees("fortis view", ["fortis", "view", "--decls", "hello.ft"], out="twice")
    you.sees("fortis fmt --check", ["fortis", "fmt", "--check", "hello.ft"])
    you.sees("fortis fmt --claims", ["fortis", "fmt", "--claims", "--check", "hello.ft"], status=1, out="twice: add pure")
    you.write("later.ft", HELLO.replace("Int<0..100>", "Int<0..50>"))
    you.sees("fortis diff", ["fortis", "diff", "hello.ft", "later.ft"], out="diff-summary")
    you.sees("fortis review", ["fortis", "review", "hello.ft", "later.ft"], out="diff-summary")

    shutil.copytree(os.path.join(root, "examples", "showcase", "v0.9.0-checkout", "checkout"), os.path.join(you.work, "checkout"), symlinks=True)
    writable(os.path.join(you.work, "checkout"), True)
    you.sees("a package: fortis check", ["fortis", "check", "--format", "text", "checkout"], out="no findings")
    you.sees("a package: fortis test", ["fortis", "test", "--format", "text", "checkout"], out=" 0 failed")
    you.sees("a package: fortis run --vm", ["fortis", "run", "--vm", "checkout"])
    you.sees("fortis view --architecture", ["fortis", "view", "--architecture", os.path.join(root, "examples", "showcase", "v0.6.0-orders", "orders")], out="domain")
    you.sees("fortis trace", ["fortis", "trace", "checkout/"], out="trace-feature")
    you.sees("fortis lock", ["fortis", "lock", "checkout"], err="packages pinned")
    you.sees("fortis lock --check", ["fortis", "lock", "--check", "checkout"], err="the lockfile holds")
    you.sees("fortisc lock --check agrees", ["fortisc", "lock", "--check", "checkout"])
    you.sees("fortis migrate --check", ["fortis", "migrate", "--check", "checkout"], status=1, out="1 edit; nothing written")
    service = os.path.join(root, "examples", "showcase", "v0.3.1-persistent-orders")
    you.sees("a service with a database: fortisc test", ["fortisc", "test", "--format", "text", service], out=" 0 failed")

    # `fortis new`'s templates are the folders there: `program`, and one for each option of that name
    templates = os.path.join(root, "reference", "templates")
    for template in sorted(os.listdir(templates)) if os.path.isdir(templates) else ():
        if os.path.isdir(os.path.join(templates, template)):
            option = [] if template == "program" else [f"--{template}"]
            you.sees(" ".join(["fortis new", *option]), ["fortis", "new", f"my_{template}", *option])
            you.sees("the new package checks", ["fortis", "check", "--format", "text", f"my_{template}"], out="no findings")
            you.sees("the new package passes its tests", ["fortis", "test", "--format", "text", f"my_{template}"], out=" 0 failed")

    ask = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "check", "version": "1"}}},
           {"jsonrpc": "2.0", "method": "notifications/initialized"},
           {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "explain", "arguments": {"code": "E-OWN-020"}}}]
    you.sees("fortis mcp explains a code", ["fortis", "mcp", "checkout"], given="".join(json.dumps(a) + "\n" for a in ask),
             out=lambda t: any(json.loads(line).get("id") == 2 and not json.loads(line)["result"].get("isError") for line in t.splitlines()))
    ask = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"processId": None, "rootUri": None, "capabilities": {}}},
           {"jsonrpc": "2.0", "id": 2, "method": "shutdown"}, {"jsonrpc": "2.0", "method": "exit"}]
    you.sees("fortis lsp", ["fortis", "lsp"], given="".join(message(json.dumps(a)) for a in ask), out="capabilities")
    you.sees("fortis skill install", ["fortis", "skill", "install", "--agent", "claude"], out="installed at")
    expect("the skill is in the folder the command ran in", os.path.isfile(os.path.join(you.work, ".claude", "skills", "fortis-code", "SKILL.md")))

    you.sees("fortis build --emit-only needs no Rust", ["fortis", "build", "--emit-only", "hello.ft"], out='"emit"')
    you.sees("fortis build without Rust says what it needs", ["fortis", "build", "--format", "text", "hello.ft"], status=1, out="https://rustup.rs")
    bare = dict(you.env, PATH=os.path.join(you.home, "no-python"))
    shutil.copytree(you.bin, bare["PATH"], symlinks=True)
    os.remove(os.path.join(bare["PATH"], "python3"))
    # the copy is one folder deeper, so its links are made again
    for command in ("fortis", "fortisc"):
        os.remove(os.path.join(bare["PATH"], command))
        os.symlink(os.path.realpath(os.path.join(you.bin, command)), os.path.join(bare["PATH"], command))
    you.sees("fortis without Python says what it needs", ["fortis", "check", "hello.ft"], status=3, err="needs Python 3.12 or later", env=bare)
    you.sees("fortisc needs no Python", ["fortisc", "vm", "--program", "hello.ft"], out=lambda t: t == SAYS, env=bare)


def native(you, root):
    """What `fortis build` makes with this machine's Rust."""
    env = dict(you.env, PATH=you.bin + os.pathsep + os.environ["PATH"])
    # rustup finds its toolchain through the user's own home folder
    for name, folder in (("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")):
        env[name] = os.environ.get(name) or os.path.join(os.path.expanduser("~"), folder)
    you.sees("fortis build", ["fortis", "build", "hello.ft"], out='"build"', env=env, timeout=1800)
    you.sees("the program is in build/bin and runs", [os.path.join(you.work, "build", "bin", "hello")], out=lambda t: t == SAYS)
    service = os.path.join(root, "examples", "showcase", "v0.3.1-persistent-orders")
    you.sees("fortis build of a service with a database", ["fortis", "build", service, "--out", "orders"], out='"build"', env=env, timeout=1800)
    expect("the service is there", os.access(os.path.join(you.work, "orders"), os.X_OK))


def unpack(archive, folder):
    os.makedirs(folder)
    with tarfile.open(archive) as t:
        t.extractall(folder, filter="data")
    top, = os.listdir(folder)
    expect("the archive holds one folder, of its own name", os.path.basename(archive) == f"{top}.tar.gz", top)
    return os.path.join(folder, top)


def check(archive, with_native):
    base = os.path.realpath(tempfile.mkdtemp(prefix="fortis-download-"))
    unpacked = None
    try:
        unpacked = unpack(archive, os.path.join(base, "a place"))
        root = os.path.join(unpacked, "lib", "fortis")
        with open(os.path.join(root, "release.json"), encoding="utf-8") as f:
            version = json.load(f)["version"]
        before = tree(unpacked)
        writable(unpacked, False)
        you = Newcomer(os.path.join(base, "reader"), unpacked)
        every_command(you, root, version)
        if with_native:
            native(you, root)
        if os.geteuid():
            expect("a user who cannot write there changed nothing", tree(unpacked) == before, sorted(set(tree(unpacked)) ^ set(before))[:10])
        writable(unpacked, True)
        you = Newcomer(os.path.join(base, "owner"), unpacked)
        you.write("hello.ft", HELLO)
        you.sees("where it can be written to: fortis run", ["fortis", "run", "hello.ft"], out=lambda t: t == SAYS)
        you.sees("where it can be written to: fortis run --vm", ["fortis", "run", "--vm", "hello.ft"], out=lambda t: t == SAYS)
        new = [p for p in set(tree(unpacked)) - set(before) if not p.startswith("lib/fortis/build/") and "__pycache__" not in p]
        expect("it keeps its caches to itself", not new and not os.listdir(you.home), new or os.listdir(you.home))
    finally:
        if unpacked:
            writable(unpacked, True)
        shutil.rmtree(base, ignore_errors=True)


def distribution(name, archive, prefix):
    """This check inside a container of a distribution, with Python and nothing else added."""
    base, python = DISTRIBUTIONS[name]
    image = f"{prefix}{name}"
    subprocess.run(["docker", "build", "--quiet", "-t", image, "-"], input=f"FROM {base}\nRUN {python}\n".encode(), check=True, timeout=900, stdout=subprocess.DEVNULL)
    try:
        code = subprocess.run(["docker", "run", "--rm", "--network", "none", "--user", "12345:12345", "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
                               "-v", f"{os.path.abspath(__file__)}:/check.py:ro", "-v", f"{os.path.abspath(archive)}:/{os.path.basename(archive)}:ro",
                               image, "python3", "-I", "/check.py", f"/{os.path.basename(archive)}"], timeout=1800).returncode
    finally:
        subprocess.run(["docker", "image", "rm", image], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120)
    expect(f"{name}: every command", code == 0, f"exit {code}")


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("archive")
    ap.add_argument("--native", action="store_true", help="also build native executables, with the Rust on the PATH")
    ap.add_argument("--distributions", action="store_true", help="also run in containers of " + ", ".join(DISTRIBUTIONS))
    ap.add_argument("--prefix", default="fortis-download-", help="how the containers' images are named while the check runs (default: fortis-download-)")
    a = ap.parse_args(argv)
    linux = "-linux-" in os.path.basename(a.archive)
    if a.distributions and not linux or linux and sys.platform != "linux" and not a.distributions:
        ap.error("a Linux archive is checked on Linux or with --distributions, and only a Linux archive with --distributions")
    if linux == (sys.platform == "linux"):
        check(a.archive, a.native)
    for name in DISTRIBUTIONS if a.distributions else ():
        print(f"--   {name}", flush=True)
        distribution(name, a.archive, a.prefix)
    print(f"download check: {'FAIL, ' + str(len(failures)) if failures else 'OK'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
