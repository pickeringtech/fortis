#!/usr/bin/env python3
"""A release's download for this host (install/README.md): one archive with everything the `fortis` command needs, so that
nobody has to compile Fortis to use it.

    python3 -I install/archive.py [--out DIR] [--linux] [--binaries DIR]

Writes DIR/fortis-VERSION-HOST.tar.gz (DIR is build/downloads unless it is given), where HOST is linux-x86_64, linux-arm64 or
macos-arm64, and prints its path. The archive holds one folder of the same name:

    bin/fortis, bin/fortisc     the commands (install/fortis)
    lib/fortis/                 the toolchain, laid out as in a checkout, with release.json, which says that it is a download
    LICENSE, README.md

On Linux the executables are linked with musl and need no library of the host, so they run on every distribution: Docker builds
them with the pinned image of docker/fortis.Dockerfile, and nothing else is needed. On macOS the host's Cargo builds them.
`--linux`, on a Mac with Docker, builds the Linux download for the Mac's architecture instead.
`--binaries DIR` takes fortisc and fortisd from DIR instead, for a test.

The same commit and the same tools give the same bytes: only files that git tracks go in, sorted, owned by nobody in
particular and dated by the commit. The script refuses a checkout with changes that are not committed, unless
`--uncommitted` is given, which is for a trial.
"""
from __future__ import annotations

import argparse
import gzip
import io
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
# what the commands read, as folders of the repository: each goes in whole. docker/fortis.Dockerfile.dockerignore has the same list
# (tests/python/release_check/test_downloads.py holds them together)
CONTENT = (".cargo", "LICENSE", "bin", "checker", "compiler", "conformance/generated", "conformance/tools", "docs/agent",
           "docs/site", "examples", "interpreter", "library", "reference", "skills", "telemetry")
HOSTS = {("Linux", "x86_64"): "linux-x86_64", ("Linux", "aarch64"): "linux-arm64", ("Linux", "arm64"): "linux-arm64",
         ("Darwin", "arm64"): "macos-arm64"}
BINARIES = ("fortisc", "fortisd")
# the oldest macOS for Apple silicon, which rustc targets as well unless it is told otherwise
MACOS = "11.0"


def stop(why):
    sys.exit(f"archive: {why}")


def run(*command, **options):
    r = subprocess.run(command, cwd=ROOT, capture_output=True, timeout=120, **options)
    if r.returncode:
        stop(f"{' '.join(command)}: {r.stderr.decode('utf-8', 'replace').strip()[-2000:]}")
    return r.stdout.decode("utf-8")


def this_host(linux=False):
    system = "Linux" if linux else platform.system()
    host = HOSTS.get((system, platform.machine()))
    return host or stop(f"there is no download for {system} {platform.machine()}: it is one of {', '.join(sorted(set(HOSTS.values())))}")


def version():
    with open(os.path.join(ROOT, "compiler", "Cargo.toml"), encoding="utf-8") as f:
        return re.search(r'^version = "([^"]+)"', f.read(), re.M).group(1)


def content():
    """The tracked files of CONTENT, in order."""
    files = [p for p in run("git", "ls-files", "-z", "--", *CONTENT).split("\0") if p]
    for folder in CONTENT:
        if not any(p == folder or p.startswith(folder + "/") for p in files):
            stop(f"git tracks nothing in {folder}")
    return sorted(files)


def build_linux(dest):
    """fortisc and fortisd from docker/fortis.Dockerfile's `binaries` stage: no image is kept and no container is made."""
    command = ["docker", "build", "--quiet", "-f", "docker/fortis.Dockerfile", "--target", "binaries", "--output", f"type=local,dest={dest}"]
    if os.environ.get("CARGO_BUILD_JOBS"):
        command += ["--build-arg", f"CARGO_BUILD_JOBS={os.environ['CARGO_BUILD_JOBS']}"]
    return subprocess.run([*command, "."], cwd=ROOT, env=dict(os.environ, DOCKER_BUILDKIT="1"), timeout=5400).returncode


def build_macos(dest):
    """fortisc and fortisd from the host's Cargo, with this checkout's path and Cargo's home written out of them."""
    target = os.path.join(ROOT, "build", "downloads-target")
    home = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
    # the encoded form, whose flags may hold a space: a checkout's path can
    flags = [f"--remap-path-prefix={ROOT}=/fortis", f"--remap-path-prefix={home}=/cargo"]
    env = dict(os.environ, CARGO_TARGET_DIR=target, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), MACOSX_DEPLOYMENT_TARGET=MACOS)
    env.pop("RUSTFLAGS", None)
    code = subprocess.run(["cargo", "build", "--release", "--locked", "--manifest-path", "compiler/Cargo.toml", "-p", "fortisc"], cwd=ROOT, env=env, timeout=5400).returncode
    if code == 0:
        for name in BINARIES:
            shutil.copy2(os.path.join(target, "release", name), os.path.join(dest, name))
    return code


def entry(tar, name, mtime, data=None, mode=0o644, link=None):
    info = tarfile.TarInfo(name)
    info.mtime, info.mode = mtime, mode
    if link is not None:
        info.type, info.linkname, info.mode = tarfile.SYMTYPE, link, 0o777
        tar.addfile(info)
    elif data is None:
        info.type, info.mode = tarfile.DIRTYPE, 0o755
        tar.addfile(info)
    else:
        info.size = len(data)
        tar.addfile(info, io.BytesIO(data))


def members(binaries, release):
    """Every file of the archive below its folder: {name: (bytes, mode)}, or {name: the target of a link}."""
    def read(path):
        with open(path, "rb") as f:
            return f.read()
    launcher = read(os.path.join(HERE, "fortis"))
    out = {"bin/fortis": (launcher, 0o755), "bin/fortisc": (launcher, 0o755), "README.md": (read(os.path.join(HERE, "DOWNLOAD.md")), 0o644),
           "LICENSE": (read(os.path.join(ROOT, "LICENSE")), 0o644),
           "lib/fortis/release.json": ((json.dumps(release, sort_keys=True) + "\n").encode(), 0o644)}
    for path in content():
        full = os.path.join(ROOT, path)
        if os.path.islink(full):
            out[f"lib/fortis/{path}"] = os.readlink(full)
        else:
            out[f"lib/fortis/{path}"] = (read(full), 0o755 if os.stat(full).st_mode & stat.S_IXUSR else 0o644)
    for name in BINARIES:
        out[f"lib/fortis/compiler/target/release/{name}"] = (read(os.path.join(binaries, name)), 0o755)
    return out


def pack(path, top, files, mtime):
    """Write the archive beside `path` and rename it there, so that an archive which exists is whole. ustar, which every tar
    reads, has room for each name of ours; one without room stops the build."""
    folders = {"/".join(name.split("/")[:i]) for name in files for i in range(1, name.count("/") + 1)}
    part = path + ".part"
    with open(part, "wb") as raw, gzip.GzipFile(filename="", mode="wb", compresslevel=9, fileobj=raw, mtime=0) as packed, \
            tarfile.open(fileobj=packed, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        entry(tar, top, mtime)
        for name in sorted(folders | set(files)):
            if name in folders:
                entry(tar, f"{top}/{name}", mtime)
            elif isinstance(files[name], str):
                entry(tar, f"{top}/{name}", mtime, link=files[name])
            else:
                entry(tar, f"{top}/{name}", mtime, *files[name])
    os.replace(part, path)


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", default=os.path.join(ROOT, "build", "downloads"), help="the folder to write to (default: build/downloads)")
    ap.add_argument("--linux", action="store_true", help="on a Mac with Docker, build the Linux download")
    ap.add_argument("--binaries", metavar="DIR", help="take fortisc and fortisd from DIR instead of building them")
    ap.add_argument("--uncommitted", action="store_true", help="allow changes that are not committed, for a trial")
    a = ap.parse_args(argv)
    host, number = this_host(a.linux), version()
    changed = run("git", "status", "--porcelain", "--", *CONTENT, "install", "docker").strip()
    if changed and not a.uncommitted:
        stop(f"the checkout has changes that are not committed:\n{changed}")
    top = f"fortis-{number}-{host}"
    os.makedirs(a.out, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=a.out, prefix=".binaries-") as built:
        if not a.binaries and (build_linux if host.startswith("linux") else build_macos)(built):
            stop("the executables did not build")
        files = members(a.binaries or built, {"version": number, "host": host})
    path = os.path.join(a.out, f"{top}.tar.gz")
    pack(path, top, files, int(run("git", "log", "-1", "--format=%ct")))
    print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
