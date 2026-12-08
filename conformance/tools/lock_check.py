"""DEL-42: the lockfile pins every digest PROG-ARC-04 names, resolution uses only it, and divergence is refused.

`python3 -I conformance/tools/lock_check.py [--json]`

Its two companions, package_pins_check.py (`--corpus --backends`, its corpus's checks at once) and the lock review's
regressions (conformance/lock/review_check.py), start with it and run beside its own checks; their output follows
this check's, as when they ran after it.

Every command runs with the network blocked (a user namespace without interfaces, `unshare -rn`), so nothing can
be fetched; the packages come from the search directory `conformance/packages`.

1. **Pinning**: `fortisc lock` on a copy of `conformance/lock/lock.ok` writes a lockfile that pins the compiler, the
   standard library and the Rust toolchain by digest, and every package the manifests reach by identity and digest.
   `fortisc lock --check` finds it holding, and `fortisc check` accepts the locked package.
2. **Only the lockfile**: with a pinned package missing from the search directory, or a toolchain digest changed in
   the lockfile (compiler, standard library, Rust), the lock is refused and so is `fortisc check`; a lockfile that
   cannot be read is refused too.
3. **Refusal fixtures**: `conformance/lock/lock.manifest` pins `acme.util@1.0.0` where the manifest names
   `acme.util@2.0.0` (E-NAM-020 naming the dependency), and `conformance/lock/lock.digest` pins a digest the package
   `acme.billing@1.4.0` does not have (E-NAM-021 naming the package).
4. **Two identities**: the lockfile of `lock.ok`, which reuses DEL-05's `acme.app` dependencies, pins two versions of
   `acme.util` as two identities, and the locked package checks.
5. **Within the compatibility set** (X-1326): a compiler or standard-library digest that differs, in a lockfile whose
   standard-library pin names set 1.x, warns on `check` (exit 0) and stays an error for `lock --check` and `build`; a
   pin of another set is refused by `check` too. The v0.6.0 showcase's own lockfile, written by fortisc 0.3.1, checks
   and tests under this toolchain on both toolchains, and `lock --check` and `build` refuse it.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
SEARCH = os.path.join(ROOT, "conformance", "packages")
LOCKS = os.path.join(ROOT, "conformance", "lock")


def offline():
    try:
        ok = subprocess.run(["unshare", "-rn", "true"], capture_output=True).returncode == 0
    except FileNotFoundError:
        ok = False
    return ["unshare", "-rn"] if ok else []


NET = offline()


def run(*args):
    if args[0] in ("check", "lock"):
        args = (args[0], "--format", "text") + args[1:]
    import chains
    with chains.holding([FORTISC] + list(args)):     # a native build holds the step's native builds
        r = subprocess.run(NET + [FORTISC] + list(args), capture_output=True, text=True, cwd=ROOT, timeout=600, encoding="utf-8")
    return r.returncode, r.stdout + r.stderr


def codes(text):
    return re.findall(r"error (E-[A-Z]+-\d+) \[[^\]]+\](?: \([^)]*\))?: (.*)", text)


def warnings(text):
    return re.findall(r"warning (E-[A-Z]+-\d+) \[[^\]]+\](?: \([^)]*\))?: (.*)", text)


SHOWCASE = os.path.join(ROOT, "examples", "showcase", "v0.6.0-orders", "orders")


def reference(*args):
    """The reference toolchain, as `run` runs fortisc."""
    import chains
    reference_argv = [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis")] + list(args)
    with chains.holding(reference_argv):
        r = subprocess.run(NET + reference_argv, capture_output=True, text=True, cwd=ROOT, timeout=900, encoding="utf-8")
    return r.returncode, r.stdout + r.stderr


def companions():
    """The two checks `finish` runs after this one's own (package_pins_check.py over the corpus and the backends, and
    the lock review's regressions), as (label, argv)."""
    return [("parity", [sys.executable, "-I", os.path.join(HERE, "package_pins_check.py"), "--corpus", "--backends"]),
            ("review", [sys.executable, "-I", os.path.join(LOCKS, "review_check.py")])]


def started(argv_list):
    """Start each companion at once, beside this check's own commands (each works in temporary directories of its
    own); its output is captured, and `finish` writes it where the companion would have written it."""
    import concurrent.futures
    pool = concurrent.futures.ThreadPoolExecutor(max_workers=max(1, len(argv_list)))
    return pool, [pool.submit(subprocess.run, cmd, capture_output=True, timeout=1200) for cmd in argv_list]


def main(argv):
    rows, problems = [], 0
    running = started([cmd for _, cmd in companions()])

    def expect(name, ok, detail):
        nonlocal problems
        rows.append({"check": name, "ok": ok, "detail": detail[:400]})
        problems += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {detail[:300]}"))

    expect("network blocked", bool(NET) and subprocess.run(NET + ["sh", "-c", "exec 3<>/dev/tcp/1.1.1.1/80"], capture_output=True).returncode != 0, "unshare -rn is unavailable" if not NET else "a connection succeeded")
    work = tempfile.mkdtemp(prefix="fortis-lock-")
    try:
        search = os.path.join(work, "packages")
        shutil.copytree(SEARCH, search)
        pkg = os.path.join(search, "lock.ok")      # `fortisc check` searches the package's parent directory
        shutil.copytree(os.path.join(LOCKS, "lock.ok"), pkg)
        os.remove(os.path.join(pkg, "fortis.lock"))
        code, out = run("lock", "--search", search, pkg)
        text = open(os.path.join(pkg, "fortis.lock"), encoding="utf-8").read() if code == 0 else ""
        pins = {k: re.search(rf"^{k}: (.+)$", text, re.M) for k in ("compiler", "stdlib", "rust", "root")}
        packages = re.findall(r"^  (\S+@\S+): sha256:([0-9a-f]{64})$", text, re.M)
        expect("the lockfile pins the compiler, the standard library and the Rust toolchain by digest",
               all(pins[k] and "sha256:" in pins[k].group(1) for k in ("compiler", "stdlib", "rust")), text)
        expect("the lockfile pins every package the manifests reach, by identity and digest",
               sorted(p for p, _ in packages) == ["acme.billing@1.4.0", "acme.util@1.0.0", "acme.util@2.0.0"], text)
        expect("two pinned versions are two identities", sum(1 for p, _ in packages if p.startswith("acme.util@")) == 2, text)
        code, out = run("lock", "--check", "--search", search, pkg)
        expect("a fresh lockfile holds, toolchain included", code == 0 and "the lockfile holds" in out, out)
        code, out = run("check", pkg)
        expect("the locked package checks offline with two acme.util identities", code == 0 and not codes(out), out)
        for key, what in (("compiler", "the compiler"), ("stdlib", "the standard library"), ("rust", "the Rust toolchain")):
            changed = re.sub(rf"^({key}: .*sha256:)[0-9a-f]+", r"\g<1>" + "f" * 64, text, flags=re.M)
            open(os.path.join(pkg, "fortis.lock"), "w", encoding="utf-8", newline="").write(changed)
            code, out = run("lock", "--check", "--search", search, pkg)
            c = codes(out)
            expect(f"a changed {key} digest is refused (E-NAM-021 naming {what})", code == 1 and any(k == "E-NAM-021" and what in m for k, m in c), out)
        # the Rust toolchain pin is verified by `lock --check` and `build`, not by `check`, which runs nothing (X-133)
        code, out = run("check", pkg)
        expect("`fortisc check` runs no subprocess, so it leaves the Rust toolchain pin to build", code == 0, out)
        changed = re.sub(r"^(compiler: .*sha256:)[0-9a-f]+", r"\g<1>" + "f" * 64, text, flags=re.M)
        open(os.path.join(pkg, "fortis.lock"), "w", encoding="utf-8", newline="").write(changed)
        code, out = run("check", pkg)
        expect("`fortisc check` warns at a compiler digest of the same compatibility set (X-1326)",
               code == 0 and not codes(out) and any(k == "E-NAM-021" and "the compiler" in m and "compatibility set 1.x" in m for k, m in warnings(out)), out)
        other = re.sub(r"^stdlib: fortis 1\.0 ", "stdlib: fortis 2.0 ", changed, flags=re.M)
        open(os.path.join(pkg, "fortis.lock"), "w", encoding="utf-8", newline="").write(other)
        code, out = run("check", pkg)
        expect("`fortisc check` refuses a lockfile of another compatibility set (fortis 2.0)",
               code != 0 and any(k == "E-NAM-021" and "the compiler" in m for k, m in codes(out)) and any(k == "E-NAM-021" and "the standard library" in m for k, m in codes(out)), out)
        open(os.path.join(pkg, "fortis.lock"), "w", encoding="utf-8", newline="").write(text)
        shutil.rmtree(os.path.join(search, "acme.util@1.0.0"))
        code, out = run("lock", "--check", "--search", search, pkg)
        expect("a pinned package missing from the search directory is refused", code == 1 and any(k == "E-NAM-001" and "acme.util@1.0.0" in m for k, m in codes(out)), out)
        open(os.path.join(pkg, "fortis.lock"), "w", encoding="utf-8", newline="").write("schema: something else\n")
        code, out = run("check", pkg)
        expect("a lockfile that cannot be read is refused", code != 0 and any(k == "E-NAM-020" for k, _ in codes(out)), out)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    for name, code_want, what in (("lock.manifest", "E-NAM-020", "dependency acme.util"), ("lock.digest", "E-NAM-021", "package acme.billing@1.4.0")):
        code, out = run("lock", "--check", "--no-toolchain", "--search", SEARCH, os.path.join(LOCKS, name))
        c = codes(out)
        expect(f"fixture {name}: refused with {code_want} naming {what}", code == 1 and len(c) == 1 and c[0][0] == code_want and what in c[0][1], out)
    code, out = run("lock", "--check", "--no-toolchain", "--search", SEARCH, os.path.join(LOCKS, "lock.ok"))
    expect("fixture lock.ok holds", code == 0, out)
    # the v0.6.0 showcase's own lockfile, written by fortisc 0.3.1: a v0.x locked package checks under this toolchain
    # (the stability promise, LR 4.8; X-1326), and reproducible builds stay enforced
    committed = open(os.path.join(SHOWCASE, "fortis.lock"), encoding="utf-8").read()
    expect("the v0.6.0 showcase keeps its v0.x lockfile", "\ncompiler: fortisc 0.3.1 sha256:" in committed, committed)
    showcase = tempfile.mkdtemp(prefix="fortis-lock-v06-")
    try:
        shutil.copytree(os.path.dirname(SHOWCASE), os.path.join(showcase, "v0.6.0-orders"))
        showcase_checks(os.path.join(showcase, "v0.6.0-orders", "orders"), expect)
    finally:
        shutil.rmtree(showcase, ignore_errors=True)
    print(f"\n{len(rows)} checks, {sum(r['ok'] for r in rows)} pass" + (" (network blocked)" if NET else ""))
    return finish(argv, rows, problems, running)


def showcase_checks(package, expect):
    """The checks of a copy of the v0.6.0 showcase's locked package (X-1326)."""
    for name, tool in (("fortisc", run), ("fortis", reference)):
        code, out = tool("check", "--format", "text", package) if tool is reference else tool("check", package)
        found = warnings(out)
        expect(f"{name} check of the v0.6.0 showcase's locked package: exit 0, warnings at its compiler and standard-library pins",
               code == 0 and not codes(out) and sorted(m.split(" differs")[0] for k, m in found if k == "E-NAM-021")
               == ["the digest of the compiler", "the digest of the standard library"], out)
    code, out = run("test", package)
    expect("fortisc test of the v0.6.0 showcase's locked package passes", code == 0, out)
    code, out = reference("test", package)
    expect("fortis test of the v0.6.0 showcase's locked package passes", code == 0, out)
    code, out = run("lock", "--check", package)
    expect("`fortisc lock --check` refuses the v0.6.0 showcase's lockfile", code == 1 and any(k == "E-NAM-021" for k, _ in codes(out)), out)
    built = tempfile.mkdtemp(prefix="fortis-lock-build-")
    try:
        import chains
        with chains.native_lock("build"):
            r = subprocess.run(NET + [FORTISC, "build", "--format", "text", "--out", os.path.join(built, "orders"), package], capture_output=True, text=True, cwd=ROOT, timeout=900, encoding="utf-8")
        expect("`fortisc build` (a release build) refuses the v0.6.0 showcase's lockfile",
               r.returncode != 0 and any(k == "E-NAM-021" and "the compiler" in m for k, m in codes(r.stdout + r.stderr)), r.stdout + r.stderr)
    finally:
        shutil.rmtree(built, ignore_errors=True)


def finish(argv, rows, problems, running=None):
    """The report, then the companions' results, in order: each one's output is written as the companion would have
    written it had it run here, after this check's own (chains.replay)."""
    import chains
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rule": "PROG-ARC-04", "network_blocked": bool(NET), "checks": rows}, open(os.path.join(ROOT, "build", "lock.json"), "w", encoding="utf-8", newline=""), indent=1)
    pool, futures = running or started([cmd for _, cmd in companions()])
    try:
        for future in futures:
            done = future.result()
            chains.replay((done.stdout, done.stderr))
            problems += done.returncode != 0
    finally:
        pool.shutdown(wait=True)
    print("lock check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
