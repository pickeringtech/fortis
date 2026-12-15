#!/usr/bin/env python3
"""Fetch a pinned outside tool into build/tools/, checksum first (Platform 6.8; PLAT-06-15; X-1412).

    python3 -I conformance/tools/fetch_tool.py promtool          # by hand: it uses the network
    python3 -I conformance/tools/fetch_tool.py promtool --check  # whether a verified copy is here (no network)

The pins are conformance/tools/tool-pins.json: for each tool, its release, the address of each platform's archive and
the archive's SHA-256 as its publisher lists it (Prometheus's sha256sums.txt). The archive is read whole, its digest
compared with the pin before anything is unpacked, and only the tool's one file is taken out, by `tarfile`'s "data"
filter, from under the archive's one root folder. A stamp beside it records the archive's digest and the unpacked
file's, so `verified` (which the gate's monitoring step calls, never fetching) can tell a copy this tool made from
anything else. The gate never uses the network: with no verified copy, it reports promtool as not run, never as
passed."""
from __future__ import annotations

import hashlib
import io
import json
import os
import platform
import shutil
import sys
import tarfile
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
PINS = os.path.join(HERE, "tool-pins.json")
TOOLS = os.path.join(ROOT, "build", "tools")
DEADLINE = 300          # seconds for the download


def pins() -> dict:
    with open(PINS, encoding="utf-8") as f:
        return json.load(f)["tools"]


def host() -> str:
    """This host as the pins name a platform: `linux-amd64`, `darwin-arm64`, ..."""
    system = {"Linux": "linux", "Darwin": "darwin", "Windows": "windows"}.get(platform.system(), platform.system().lower())
    machine = {"x86_64": "amd64", "AMD64": "amd64", "aarch64": "arm64", "arm64": "arm64"}.get(platform.machine(), platform.machine())
    return f"{system}-{machine}"


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def place(name: str) -> str:
    pin = pins()[name]
    return os.path.join(TOOLS, f"{name}-{pin['version']}")


def executable(name: str) -> str:
    return os.path.join(place(name), name + (".exe" if os.name == "nt" else ""))


def verified(name: str):
    """The path of a verified copy of the tool for this host, or (None, why not)."""
    pin = pins()[name].get("platforms", {}).get(host())
    if pin is None:
        return None, f"no pin for {host()}"
    path, stamp = executable(name), os.path.join(place(name), "stamp.json")
    if not (os.path.isfile(path) and os.path.isfile(stamp)):
        return None, f"no copy in {os.path.relpath(place(name), ROOT)} (fetch it: python3 -I conformance/tools/fetch_tool.py {name})"
    with open(stamp, encoding="utf-8") as f:
        s = json.load(f)
    with open(path, "rb") as f:
        digest = sha256(f.read())
    if s.get("archive") != pin["sha256"] or s.get("file") != digest:
        return None, f"the copy in {os.path.relpath(place(name), ROOT)} is not the pinned one"
    return path, None


def fetch(name: str) -> str:
    tool = pins()[name]
    pin = tool["platforms"].get(host())
    if pin is None:
        raise SystemExit(f"fetch_tool: {name} has no pin for {host()}")
    with urllib.request.urlopen(pin["url"], timeout=DEADLINE) as response:
        data = response.read()
    if sha256(data) != pin["sha256"]:
        raise SystemExit(f"fetch_tool: {pin['url']} has SHA-256 {sha256(data)}, not the pinned {pin['sha256']}; nothing unpacked")
    member = f"{pin['root']}/{name}" + (".exe" if host().startswith("windows") else "")
    dest = place(name)
    if os.path.isdir(dest):
        shutil.rmtree(dest)
    os.makedirs(dest)
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        roots = {m.name.split("/", 1)[0] for m in tar.getmembers()}
        if roots != {pin["root"]}:
            raise SystemExit(f"fetch_tool: the archive's root is {sorted(roots)}, not {pin['root']}")
        tar.extractall(dest, members=[tar.getmember(member)], filter="data")
    os.replace(os.path.join(dest, member), executable(name))
    os.rmdir(os.path.join(dest, pin["root"]))
    os.chmod(executable(name), 0o755)
    with open(executable(name), "rb") as f:
        stamp = {"archive": pin["sha256"], "file": sha256(f.read()), "url": pin["url"], "version": tool["version"]}
    with open(os.path.join(dest, "stamp.json"), "w", encoding="utf-8", newline="") as f:
        json.dump(stamp, f, indent=1, sort_keys=True)
        f.write("\n")
    return executable(name)


def main(argv) -> int:
    if not argv or argv[0] not in pins() or len(argv) > 2 or (len(argv) == 2 and argv[1] != "--check"):
        sys.stderr.write(f"usage: fetch_tool.py {'|'.join(sorted(pins()))} [--check]\n")
        return 2
    name = argv[0]
    if len(argv) == 2:
        path, why = verified(name)
        print(f"{name}: {os.path.relpath(path, ROOT)}, verified" if path else f"{name}: not available ({why})")
        return 0 if path else 1
    path = fetch(name)
    print(f"{name}: {os.path.relpath(path, ROOT)}, its archive's SHA-256 the pinned one")
    return 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
