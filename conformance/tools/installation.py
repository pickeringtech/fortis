"""What this Fortis is and where it came from (X-1373): a checkout, a download unpacked by hand, or an install that
website/src/install.sh made. `fortis doctor` says which, and `fortis upgrade` works only on the last.

install.sh unpacks a release into HOME/VERSION, whose lib/fortis is the toolchain's root and holds release.json, and links
HOME/bin/fortis and HOME/bin/fortisc to ../VERSION/bin/fortis and ../VERSION/bin/fortisc. A root that sits so, in a folder
whose bin holds such a link, is an install of that script's; a root with release.json in any other place is a download that
someone unpacked; a root without one is a checkout, or a copy of one such as the container image's."""
from __future__ import annotations

from dataclasses import dataclass
import json
import os
import re
from typing import Optional

COMMANDS = ("fortis", "fortisc")


def is_version(text) -> bool:
    """Whether `text` is a release's number, such as 1.1.0, as install.sh's is_version reads one."""
    return isinstance(text, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", text) is not None


def version_key(version: str):
    return tuple(int(part) for part in version.split("."))


def release_of(root: str) -> Optional[dict]:
    """A download's release.json ({"host", "version"}), or None for a checkout."""
    try:
        with open(os.path.join(root, "release.json"), encoding="utf-8") as stream:
            release = json.load(stream)
    except (OSError, ValueError):
        return None
    return release if isinstance(release, dict) else None


def checkout_version(root: str) -> str:
    """The version that compiler/Cargo.toml gives, as `fortis --version` prints it."""
    import tomllib
    try:
        with open(os.path.join(root, "compiler", "Cargo.toml"), "rb") as stream:
            return str(tomllib.load(stream)["workspace"]["package"]["version"])
    except (OSError, ValueError, KeyError, TypeError):
        return "?"


def linked_version(home: str, command: str) -> Optional[str]:
    """The version that HOME/bin/COMMAND links to, when it is a link that install.sh makes (`../VERSION/bin/COMMAND`)."""
    try:
        link = os.readlink(os.path.join(home, "bin", command))
    except OSError:
        return None
    m = re.fullmatch(r"\.\./([^/]+)/bin/" + re.escape(command), link)
    return m.group(1) if m and is_version(m.group(1)) else None


@dataclass
class Install:
    kind: str                      # "install.sh", "download", "checkout" or "copy"
    root: str                      # the toolchain's root: a checkout, or a download's lib/fortis
    version: str
    host: Optional[str] = None     # a download's host, such as linux-x86_64
    home: Optional[str] = None     # install.sh's folder, which holds bin and the versions
    linked: Optional[str] = None   # the version that HOME/bin links to

    @property
    def top(self) -> str:
        """The folder that holds bin: a download's own folder, or the checkout."""
        return os.path.dirname(os.path.dirname(self.root)) if self.kind in ("install.sh", "download") else self.root

    def describe(self) -> str:
        if self.kind == "install.sh":
            return f"Fortis {self.version}, installed by install.sh in {self.home}"
        if self.kind == "download":
            return f"Fortis {self.version}, a download at {self.top}"
        if self.kind == "checkout":
            return f"Fortis {self.version}, a checkout at {self.root}"
        return f"Fortis {self.version} at {self.root}, a copy of a checkout such as a container image's"

    def bin_folders(self):
        """The folders that hold `fortis` and `fortisc`, to put on PATH."""
        if self.kind == "install.sh":
            return [os.path.join(self.home, "bin")]
        if self.kind == "download":
            return [os.path.join(self.top, "bin")]
        return [os.path.join(self.root, "bin"), os.path.join(self.root, "compiler", "target", "release")]


def of(root: str) -> Install:
    """The install whose toolchain's root is `root` (a real path, as bin/fortis finds its own)."""
    release = release_of(root)
    if release is None:
        kind = "checkout" if os.path.exists(os.path.join(root, ".git")) else "copy"
        return Install(kind, root, checkout_version(root))
    version, host = str(release.get("version", "?")), release.get("host")
    top = os.path.dirname(os.path.dirname(root))
    home = os.path.dirname(top)
    linked = linked_version(home, "fortis")
    if os.path.basename(root) == "fortis" and os.path.basename(os.path.dirname(root)) == "lib" and is_version(version) \
            and os.path.basename(top) == version and linked is not None:
        return Install("install.sh", root, version, host, home, linked)
    return Install("download", root, version, host)


def toolchain_of(command: str) -> Optional[str]:
    """The toolchain root that a `fortis` or `fortisc` found on PATH belongs to, through its links: a download's launcher
    (bin/ beside lib/fortis), a checkout's bin/fortis, or its compiler/target/release/fortisc. None for another program."""
    real = os.path.realpath(command)
    folder = os.path.dirname(real)
    lib = os.path.join(os.path.dirname(folder), "lib", "fortis")
    if os.path.basename(folder) == "bin" and os.path.isfile(os.path.join(lib, "release.json")):
        return os.path.realpath(lib)
    up = {"bin": 1, "release": 3}.get(os.path.basename(folder))
    if up is None:
        return None
    root = folder
    for _ in range(up):
        root = os.path.dirname(root)
    known = os.path.isfile(os.path.join(root, "bin", "fortis")) and os.path.isfile(os.path.join(root, "compiler", "Cargo.toml"))
    return root if known else None


def path_line(folders, shell=None) -> str:
    """The line that puts `folders` on PATH, as install.sh prints it: in $HOME's terms for ~/.fortis, and fish's own form."""
    home = os.environ.get("HOME", "")
    shown = []
    for folder in folders:
        if home and os.path.realpath(folder) == os.path.realpath(os.path.join(home, ".fortis", "bin")):
            folder = "$HOME/.fortis/bin"
        shown.append(folder)
    if (shell if shell is not None else os.environ.get("SHELL", "")).endswith("/fish"):
        return "fish_add_path " + " ".join(f'"{f}"' for f in shown)
    return f'export PATH="{":".join(shown)}:$PATH"'
