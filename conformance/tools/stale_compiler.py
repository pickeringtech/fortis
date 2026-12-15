"""Whether a checkout's fortisc is older than the sources it is built from (F-14, D-2971).

A fortisc built before its sources last changed answers for other sources than the checkout's: a false parse error, a
record the checker no longer gives. Every tool that runs fortisc for `bin/fortis` (its production commands, `fortis
doc`, the kits' elaboration of `fortis check`) warns once per run through `warn_once`, and `fortis doctor` reports it.

The sources are the files cargo's dep-info lists for fortisc (`fortisc.d` beside it), which are exactly those whose
change rebuilds it, and compiler/Cargo.lock. A toolchain with no compiler/crates beside it (an install, a release
archive), or a fortisc that cargo did not build in this tree (no dep-info: a toolchain a CI job fetched, whose files keep
their build times), is not judged.
"""
import os
import re
import sys

BUILD = "cargo build --release --manifest-path compiler/Cargo.toml"
# whether this process has already warned: one line per run, whichever tool runs fortisc first
SAID = [False]


def stale_source(fortisc, root):
    """The newest source changed after fortisc was built, or None."""
    if not os.path.isdir(os.path.join(root, "compiler", "crates")):
        return None
    try:
        built = os.path.getmtime(fortisc)
        with open(os.path.splitext(fortisc)[0] + ".d", encoding="utf-8") as f:
            text = f.read()
    except OSError:
        return None
    # `TARGET: DEP DEP ...`, a space in a path written `\ `
    deps = text.split(": ", 1)[1] if ": " in text else ""
    sources = [os.path.join(root, "compiler", "Cargo.lock")] + [d.replace("\\ ", " ") for d in re.split(r"(?<!\\)\s+", deps) if d]
    newest, when = None, built
    for path in sources:
        try:
            m = os.path.getmtime(path)
        except OSError:
            continue
        if m > when:
            newest, when = path, m
    return newest


def shown(path, root):
    """A path as the warning names it: from the root, `/` on every host, when it is under it."""
    path = os.path.normpath(os.path.abspath(path))
    return os.path.relpath(path, root).replace(os.sep, "/") if path.startswith(root + os.sep) else path


def warning(fortisc, newer, root):
    return (f"fortis: warning: {shown(fortisc, root)} is older than {shown(newer, root)}, so its answers may not match this "
            f"checkout: rebuild it with `make`, or {BUILD}\n")


def warn_once(fortisc, root, said=None):
    """Once per run, one line on standard error when fortisc is older than a source it is built from, naming the
    command that rebuilds it. It changes no exit status, and whatever stops the check never stops the command."""
    said = SAID if said is None else said
    if said[0]:
        return
    said[0] = True
    try:
        newer = stale_source(fortisc, root)
    except Exception:
        return
    if newer:
        sys.stderr.write(warning(fortisc, newer, root))
