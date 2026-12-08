#!/usr/bin/env python3
"""Leave only third-party crates in Cargo's target directories, before the release workflow caches them (X-1350).

A release run compiles Fortis's own crates every time; what it may take from an earlier run is the compiled crates of
compiler/vendor, whose sources are pinned by checksum. Cargo reuses a crate only when it finds its fingerprint, so this
removes everything in each target directory that does not belong to a crate compiler/Cargo.lock takes from a registry:
every other fingerprint, build-script output and compiled file, the linked binaries, the examples and the incremental
state. What stays is named by the lockfile, never by a list of what to remove, so a new Fortis crate is removed too.

    python3 -I .github/scripts/third_party_cache.py [TARGET_DIR ...]      (default: compiler/target)

Run it at the end of a job, then `cache_mtimes.py save`. A vendored crate's changed source, another rustc or other
build settings are rebuilt as ever: Cargo's fingerprints hold them, and the cache's key names them.
"""
import os
import re
import shutil
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def third_party(lock_text):
    """The packages a Cargo.lock takes from a registry, by name, less any name the workspace also uses."""
    theirs, ours = set(), set()
    for block in lock_text.split("[[package]]")[1:]:
        name = re.search(r'^name = "([^"]+)"$', block, re.M).group(1)
        (theirs if re.search(r"^source = ", block, re.M) else ours).add(name)
    return theirs - ours


def remove(path):
    if os.path.isdir(path) and not os.path.islink(path):
        shutil.rmtree(path)
    else:
        os.remove(path)


def prune(mode, theirs):
    """Prune one build directory (target/release, target/debug): (entries kept, entries removed)."""
    kept = removed = 0
    crates = set()                  # the kept packages' crate names, as their compiled files are called
    for part in (".fingerprint", "build"):
        folder = os.path.join(mode, part)
        for entry in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
            path = os.path.join(folder, entry)
            if entry.rpartition("-")[0] in theirs:
                kept += 1
                if part == ".fingerprint":
                    # `lib-NAME`, `build-script-build-script-build`, ...: the targets this package compiled
                    crates |= {f.split("-", 1)[1].replace("-", "_") for f in os.listdir(path) if f.startswith("lib-") and "." not in f}
            else:
                remove(path)
                removed += 1
    deps = os.path.join(mode, "deps")
    for entry in sorted(os.listdir(deps)) if os.path.isdir(deps) else []:
        stem = entry.rpartition("-")[0]
        if stem in crates or (stem.startswith("lib") and stem[3:] in crates):
            kept += 1
        else:
            remove(os.path.join(deps, entry))
            removed += 1
    for entry in sorted(os.listdir(mode)):
        if entry not in (".fingerprint", "build", "deps", ".cargo-lock"):
            remove(os.path.join(mode, entry))
            removed += 1
    return kept, removed


def modes(target):
    """The build directories below a target directory: each holds `.fingerprint`."""
    for base, dirs, _ in os.walk(target):
        if ".fingerprint" in dirs:
            yield base
            dirs[:] = []


def main(argv):
    with open(os.path.join(ROOT, "compiler", "Cargo.lock"), encoding="utf-8") as f:
        theirs = third_party(f.read())
    for target in argv or [os.path.join(ROOT, "compiler", "target")]:
        for mode in list(modes(target)):
            kept, removed = prune(mode, theirs)
            print(f"third-party-cache: {os.path.relpath(mode, ROOT)}: {kept} entries of third-party crates kept, {removed} others removed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
