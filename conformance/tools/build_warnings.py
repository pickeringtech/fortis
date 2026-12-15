#!/usr/bin/env python3
"""The release build prints no warning of Fortis's own crates (D-2385): `make` is a newcomer's first sight of Fortis.

    python3 -I conformance/tools/build_warnings.py

The gate runs this after its release build, when cargo has nothing left to compile and gives each crate's warnings
again from its cache, so it takes under a second. A warning fails the check only where the build is known to have none:
on Linux, with a Rust no newer than RUST. A newer Rust may warn of more, and another host compiles other code, so there
the warnings are printed and the check passes: a new compiler never fails a release. Once a newer Rust builds Fortis
with no warning, raise RUST to it. Cargo itself silences the warnings of the crates in compiler/vendor."""
import json
import os
import re
import subprocess
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
COMMAND = ["cargo", "build", "--release", "--message-format", "json"]
RUST = (1, 99)          # the newest Rust that is known to build Fortis without a warning


def version(text):
    """(major, minor) of `rustc --version`'s output, or None when it does not say."""
    m = re.match(r"rustc (\d+)\.(\d+)\.", text)
    return (int(m[1]), int(m[2])) if m else None


def warnings(output):
    """Each warning in cargo's JSON messages as the compiler prints it, once and in order. The compiler's closing count
    ("3 warnings emitted") has no place in the source and is not one."""
    found = []
    for line in output.splitlines():
        if not line.startswith("{"):
            continue
        row = json.loads(line)
        message = row.get("message") if row.get("reason") == "compiler-message" else None
        if message and message.get("level") == "warning" and message.get("spans"):
            text = (message.get("rendered") or message["message"]).rstrip()
            if text not in found:
                found.append(text)
    return found


def verdict(found, rust, host):
    """(the exit status, the check's last line) for these warnings with this Rust on this host."""
    if not found:
        return 0, "build warnings: none"
    count = f"build warnings: {len(found)} in Fortis's own crates"
    if host == "linux" and rust is not None and rust <= RUST:
        return 1, f"{count}; remove what causes each (code that only tests use goes under #[cfg(test)])"
    named = ".".join(map(str, rust)) if rust else "an unknown version"
    return 0, f"{count}, reported only: the build is known to have none on Linux with Rust {'.'.join(map(str, RUST))} or older; this is {host} with Rust {named}"


def main():
    built = subprocess.run(COMMAND, cwd=os.path.join(ROOT, "compiler"), capture_output=True, encoding="utf-8", errors="replace")
    if built.returncode:
        print(built.stderr[-4000:])
        print("build warnings: the release build failed")
        return 1
    rustc = subprocess.run([os.environ.get("RUSTC", "rustc"), "--version"], capture_output=True, encoding="utf-8", errors="replace")
    found = warnings(built.stdout)
    status, line = verdict(found, version(rustc.stdout), sys.platform)
    print("\n\n".join(found + [line]))
    return status


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
