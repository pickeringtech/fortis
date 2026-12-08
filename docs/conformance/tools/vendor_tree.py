"""The vendored crates of the HTTP and SQLite stacks (v0.3 R14, v0.3.1 R1): what compiler/vendor holds, and the check against published sources and reviewed patches.

    python3 -I conformance/tools/vendor_tree.py [--json]     check the tree (offline, a few seconds)
    python3 -I conformance/tools/vendor_tree.py --write      vendor afresh from compiler/Cargo.lock, then stub

Tokio, hyper and rustls on ring, and rusqlite over bundled SQLite, are the external runtime crates. `fortis-runtime` names them
under its `http` and `data` features. The native feature-selection helpers keep these graphs separate
(PROG-CMP-06 as X-930 and X-968 read it). compiler/vendor holds every external package of compiler/Cargo.lock,
with only the reviewed patches in vendor_patches.py, and the repository's .cargo/config.toml replaces crates.io with that directory, so no
build reaches the network.

The packages that no supported host builds (the unused Windows and WASI crates that Tokio, mio, ring and getrandom name
for other platforms) are **stubs** (X-898): their published Cargo.toml and licence files, and a src/lib.rs that
stops any build of them with `compile_error!`. Their package checksum stays the lockfile's, so Cargo.lock is the
one Cargo resolves everywhere. The Windows x86-64 graph keeps windows-link and windows-sys whole (X-1241).

The check:

1. every external package of Cargo.lock has a directory in compiler/vendor, and every directory is one of them;
2. each kept crate is as published, with only the hash-pinned patches in vendor_patches.py (X-975): every file its .cargo-checksum.json lists has that SHA-256, no
   other file is present, and its package checksum is the lockfile's;
3. each stub holds exactly the stub's files, and its src/lib.rs is the stub's text;
4. the kept crates are the union of the supported Unix and Windows `http,data` graphs;
   the Unix graphs agree;
5. the only build scripts are HTTP_BUILD_SCRIPTS (X-930) and DATA_BUILD_SCRIPTS (X-968).

`--write` needs crates.io (or Cargo's download cache): it verifies and unpacks the locked archives, applies the
reviewed patches, then stubs the packages outside the supported graphs. `--offline` refuses any missing archive. Every crate it adds or changes needs a
licence and advisory review (RustSec) before the change is committed.
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import glob
import io
import tarfile
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vendor_patches

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
COMPILER = os.path.join(ROOT, "compiler")
VENDOR = os.path.join(COMPILER, "vendor")

# The supported Unix hosts (Platform 1.5; compiler/crates/fortis-names/src/features.rs): the vendored graph is the
# same on each, and every vendored package outside it is a stub.
UNIX_HOSTS = ("x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl", "aarch64-unknown-linux-gnu",
              "aarch64-unknown-linux-musl", "aarch64-apple-darwin")

# The only build scripts a native build may run, and only for a program that imports `fortis.http` (X-930): ring
# compiles its C and assembly with `cc`; libc, httparse and rustls probe the compiler's configuration. The same list
# is HTTP_BUILD_SCRIPTS in compiler/crates/fortisc/src/build.rs.
HTTP_BUILD_SCRIPTS = ("httparse", "libc", "ring", "rustls")
DATA_BUILD_SCRIPTS = ("libsqlite3-sys",)

# What a stub keeps of its published crate, besides its own src/lib.rs and checksum file.
STUB_KEEP = ("Cargo.toml",)
STUB_LICENCE_PREFIXES = ("license", "licence", "copying", "notice")


def stub_text(name, version):
    return (f"// A stub (conformance/tools/vendor_tree.py, X-898): {name} {version} is not built on the supported Unix hosts,\n"
            f"// so Fortis vendors only its manifest and licences.\n"
            f"compile_error!(\"{name} {version} is a stub in compiler/vendor: Fortis vendors the HTTP stack for Linux and macOS "
            f"hosts only; this host needs the crate reviewed and vendored first (X-898)\");\n")


def text(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 16), b""):
            h.update(block)
    return h.hexdigest()


def lock_packages(lock_text):
    """The external packages of a Cargo.lock: {(name, version): checksum}."""
    out, cur = {}, None
    for line in lock_text.splitlines() + ["[[package]]"]:
        line = line.strip()
        if line == "[[package]]":
            if cur and cur.get("source", "").startswith("registry+"):
                out[(cur["name"], cur["version"])] = cur.get("checksum")
            cur = {}
        elif cur is not None and " = " in line and not line.startswith("dependencies"):
            k, v = line.split(" = ", 1)
            if v.startswith('"'):
                cur[k] = v.strip('"')
    return out


def tree_files(d):
    """Every file under `d`, relative and `/`-separated, the checksum file left out."""
    out = []
    for base, dirs, files in os.walk(d):
        dirs.sort()
        rel = os.path.relpath(base, d).replace(os.sep, "/")
        for f in sorted(files):
            p = f if rel == "." else f"{rel}/{f}"
            if p != ".cargo-checksum.json":
                out.append(p)
    return out


def is_stub(d):
    lib = os.path.join(d, "src", "lib.rs")
    return os.path.exists(lib) and text(lib).startswith("// A stub (conformance/tools/vendor_tree.py")


def stub_files(d):
    """The files a stub of the crate at `d` keeps: its manifest, its licence files and its src/lib.rs."""
    keep = [p for p in tree_files(d) if p in STUB_KEEP or ("/" not in p and p.lower().startswith(STUB_LICENCE_PREFIXES))]
    return sorted(set(keep) | {"src/lib.rs"})


def verify_crate(d, name, version, lock_checksum, stub):
    """The problems of one vendored crate (empty when it is as published, or a well-formed stub)."""
    problems = []
    try:
        sums = json.loads(text(os.path.join(d, ".cargo-checksum.json")))
    except (OSError, ValueError) as e:
        return [f"{name} {version}: no readable .cargo-checksum.json ({e})"]
    if sums.get("package") != lock_checksum:
        problems.append(f"{name} {version}: package checksum {sums.get('package')} is not the lockfile's {lock_checksum}")
    present = tree_files(d)
    listed = sums.get("files", {})
    if sorted(listed) != sorted(present):
        extra = sorted(set(present) - set(listed))
        missing = sorted(set(listed) - set(present))
        problems.append(f"{name} {version}: files differ from .cargo-checksum.json (unlisted {extra[:5]}, missing {missing[:5]})")
    for p, want in sorted(listed.items()):
        full = os.path.join(d, p)
        if os.path.exists(full) and sha256_file(full) != want:
            problems.append(f"{name} {version}: {p} does not match its checksum")
    for (pn, pv, pp) in vendor_patches.PATCHES:
        if (name, version) == (pn, pv) and not vendor_patches.verify(name, version, pp, text(os.path.join(d, pp))):
            problems.append(f"{name} {version}: {pp} is not the reviewed patch of the published input")
    if stub:
        if sorted(present) != stub_files(d):
            problems.append(f"{name} {version}: a stub holds {present}, not only its manifest, licences and src/lib.rs")
        lib = os.path.join(d, "src", "lib.rs")
        if not os.path.exists(lib) or text(lib) != stub_text(name, version):
            problems.append(f"{name} {version}: a stub's src/lib.rs is not the stub's text")
    return problems


def cargo_metadata(target, features=("fortis-native/http", "fortis-native/data")):
    args = ["cargo", "metadata", "--offline", "--locked", "--no-default-features", "--format-version", "1", "--filter-platform", target]
    for f in features:
        args += ["--features", f]
    r = subprocess.run(args, cwd=COMPILER, capture_output=True, text=True, timeout=600, encoding="utf-8")
    if r.returncode != 0:
        raise RuntimeError(f"cargo metadata --filter-platform {target}: " + (r.stderr.strip().splitlines() or ["failed"])[-1])
    return json.loads(r.stdout)


def external_graph(meta, start="fortis-native"):
    """{(name, version): has_build_script} for the external crates `start` reaches by normal and build dependencies,
    and the toolchain's path crates it reaches, from `cargo metadata` output."""
    pk = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    first = [i for i, p in pk.items() if p["name"] == start]
    seen, todo = set(), list(first)
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for dep in nodes.get(i, {}).get("deps", []):
            if any(k.get("kind") in (None, "build") for k in dep.get("dep_kinds", [])):
                todo.append(dep["pkg"])
    external, path = {}, set()
    for i in seen:
        p = pk[i]
        build = any("custom-build" in t["kind"] for t in p["targets"])
        if p.get("source") is None:
            path.add((p["name"], build))
        else:
            external[(p["name"], p["version"])] = build
    return external, path


def unix_graph():
    """The external crates of the `http,data` graph on each supported Unix host: {target: {(name, version): build}}."""
    return {t: external_graph(cargo_metadata(t))[0] for t in UNIX_HOSTS}


WINDOWS_HOSTS = ("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu")


def supported_graph():
    """Union of the Unix and Windows graphs; Windows does not use libc (X-1241)."""
    graphs = unix_graph()
    graphs.update({t: external_graph(cargo_metadata(t))[0] for t in WINDOWS_HOSTS})
    return {crate: script for graph in graphs.values() for crate, script in graph.items()}


def kept_crates():
    """The vendored crates kept whole, [(name, version)] sorted: the lockfile's external packages less the stubs."""
    lock = lock_packages(text(os.path.join(COMPILER, "Cargo.lock")))
    return sorted(k for k in lock if os.path.isdir(os.path.join(VENDOR, f"{k[0]}-{k[1]}")) and not is_stub(os.path.join(VENDOR, f"{k[0]}-{k[1]}")))


def check():
    """[(name, ok, detail)] for the vendored tree."""
    rows = []
    lock = lock_packages(text(os.path.join(COMPILER, "Cargo.lock")))
    dirs = sorted(d for d in os.listdir(VENDOR) if os.path.isdir(os.path.join(VENDOR, d))) if os.path.isdir(VENDOR) else []
    want = sorted(f"{n}-{v}" for n, v in lock)
    rows.append(("every external package of Cargo.lock is vendored, and nothing else is", dirs == want,
                 {"missing": sorted(set(want) - set(dirs)), "extra": sorted(set(dirs) - set(want))}))
    try:
        graphs = unix_graph()
    except (RuntimeError, OSError, subprocess.SubprocessError, ValueError) as e:
        rows.append(("the `http,data` graph resolves offline on every supported Unix host", False, str(e)))
        return rows
    first = graphs[UNIX_HOSTS[0]]
    rows.append(("the `http,data` graph is the same on every supported Unix host", all(g == first for g in graphs.values()),
                 {t: sorted(f"{n} {v}" for n, v in set(g) ^ set(first)) for t, g in graphs.items() if g != first}))
    kept = supported_graph()
    problems, stubs = [], []
    for (name, version), checksum in sorted(lock.items()):
        d = os.path.join(VENDOR, f"{name}-{version}")
        if not os.path.isdir(d):
            continue
        stub = (name, version) not in kept
        if stub:
            stubs.append(f"{name} {version}")
        if stub != is_stub(d):
            problems.append(f"{name} {version}: {'a stub' if is_stub(d) else 'kept whole'}, but the supported graph {'holds' if not stub else 'does not hold'} it")
        problems += verify_crate(d, name, version, checksum, stub)
    rows.append((f"the {len(kept)} kept crates match published sources and reviewed patches, and the {len(stubs)} stubs hold only their manifest, licences and stub",
                 not problems, problems[:20]))
    scripts = sorted(n for (n, _), b in first.items() if b)
    rows.append((f"exactly these crates have build scripts: {', '.join(sorted(HTTP_BUILD_SCRIPTS + DATA_BUILD_SCRIPTS))} (X-930)", tuple(scripts) == tuple(sorted(HTTP_BUILD_SCRIPTS + DATA_BUILD_SCRIPTS)), scripts))
    return rows


def write(offline=False):
    """Vendor afresh from the lockfile and stub every package outside the Unix graph."""
    tmp = os.path.join(ROOT, "build", "vendor-new")
    shutil.rmtree(tmp, ignore_errors=True)
    # Read the locked graph directly: cargo vendor would re-resolve rusqlite's *published* defaults and
    # pull pkg-config/vcpkg back in before our reviewed manifest patch can be applied (X-975).
    os.makedirs(tmp)
    lock = lock_packages(text(os.path.join(COMPILER, "Cargo.lock")))
    home = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
    for (name, version), checksum in sorted(lock.items()):
        archive = f"{name}-{version}.crate"
        cached = glob.glob(os.path.join(home, "registry", "cache", "*", archive))
        if cached:
            with open(cached[0], "rb") as f:
                data = f.read()
        elif offline:
            # Reuse a complete verified source already in the checkout. Never promote a stub this way.
            existing = os.path.join(VENDOR, f"{name}-{version}")
            if not is_stub(existing) and not verify_crate(existing, name, version, checksum, False):
                shutil.copytree(existing, os.path.join(tmp, f"{name}-{version}"))
                continue
            raise ValueError(f"{archive}: not cached; --offline forbids a download")
        else:
            with urllib.request.urlopen(f"https://static.crates.io/crates/{name}/{archive}", timeout=60) as r:
                data = r.read()
        if hashlib.sha256(data).hexdigest() != checksum:
            raise ValueError(f"{archive}: not the locked published checksum")
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            prefix = f"{name}-{version}/"
            if any(not m.name.startswith(prefix) for m in tar.getmembers()):
                raise ValueError(f"{archive}: unexpected archive root")
            tar.extractall(tmp, filter="data")
        d = os.path.join(tmp, f"{name}-{version}")
        # Match cargo vendor: repository-control ignore/attribute files are not part of its source tree.
        for base, _, files in os.walk(d):
            for file in files:
                if file in (".gitignore", ".gitattributes"):
                    os.remove(os.path.join(base, file))
        with open(os.path.join(d, ".cargo-checksum.json"), "w", encoding="utf-8", newline="") as f:
            json.dump({"$comment": "This file only protects against accidental modifications. It is not a security mechanism and does not protect against malicious changes.", "files": {p: sha256_file(os.path.join(d,p)) for p in tree_files(d)}, "package":checksum}, f, sort_keys=True, separators=(",", ":"))
    vendor_patches.apply(tmp)
    shutil.rmtree(VENDOR, ignore_errors=True)
    os.rename(tmp, VENDOR)
    keep = supported_graph()
    lock = lock_packages(text(os.path.join(COMPILER, "Cargo.lock")))
    for (name, version), checksum in sorted(lock.items()):
        if (name, version) not in keep:
            stub_crate(os.path.join(VENDOR, f"{name}-{version}"), name, version, checksum)
            print(f"vendor_tree: stubbed {name} {version}")
    return 0


def stub_crate(d, name, version, checksum):
    """Turn the vendored crate at `d` into a stub: its manifest and licences, a src/lib.rs that stops any build of it,
    and a .cargo-checksum.json listing those files, with the package checksum kept (the lockfile's)."""
    files = stub_files(d)
    for p in tree_files(d):
        if p not in files:
            os.remove(os.path.join(d, p))
    for base, _, _ in os.walk(d, topdown=False):   # deepest first, so a directory left empty goes too
        if base != d and not os.listdir(base):
            os.rmdir(base)
    os.makedirs(os.path.join(d, "src"), exist_ok=True)
    with open(os.path.join(d, "src", "lib.rs"), "w", encoding="utf-8", newline="") as f:
        f.write(stub_text(name, version))
    with open(os.path.join(d, ".cargo-checksum.json"), "w", encoding="utf-8", newline="") as f:
        json.dump({"files": {p: sha256_file(os.path.join(d, p)) for p in tree_files(d)}, "package": checksum}, f, sort_keys=True)


def main(argv):
    if "--write" in argv:
        return write(offline="--offline" in argv)
    rows = check()
    for name, ok, detail in rows:
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {str(detail)[:600]}"))
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rules": ["PROG-CMP-06"], "checks": [{"check": n, "ok": ok, "detail": d} for n, ok, d in rows]},
                  open(os.path.join(ROOT, "build", "vendor.json"), "w", encoding="utf-8", newline=""), indent=1)
    bad = sum(1 for _, ok, _ in rows if not ok)
    print("vendor tree: " + ("OK" if not bad else "FAILED"))
    return 1 if bad else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
