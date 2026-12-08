"""Snapshot assertions on every runner (Language Reference 14, X-858 to X-861), run by `tests_check.py`.

The package fixture `conformance/testing/acme.snapshots` has two modules that each name a snapshot "summary"; a
package keeps them apart as `tests/snapshots/report.summary.txt` and `tests/snapshots/audit.summary.txt`. `fortis
test` (the interpreter), `fortisc test` (the VM) and `fortisc native FILE --tests` must:

1. pass on the committed snapshots, with the same records;
2. in a copy without them, fail with the same "no snapshot" evidence and create no file;
3. with `--update-snapshots`, pass and write exactly the committed bytes (UTF-8, `\\n` line ends, a final newline);
4. on a changed snapshot, fail with the same line diff.
"""
import os
import shutil
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
PKG = os.path.join(ROOT, "conformance", "testing", "acme.snapshots")
MODULES = ("audit", "report")
UPDATE = "--update-snapshots"
RUNNERS = ("interpreter", "vm", "native")


def results(recs):
    return [r for r in recs if r.get("kind") == "test-result"]


def files(root):
    folder = os.path.join(root, "tests", "snapshots")
    if not os.path.isdir(folder):
        return {}
    return {n: open(os.path.join(folder, n), "rb").read() for n in sorted(os.listdir(folder))}


def check(expect, vm_test, fortis_test, native_tests):
    """`vm_test`, `fortis_test` and `native_tests` are tests_check's runners of the three backends."""
    committed = files(PKG)

    def run(runner, root, *flags):
        """(exit, test results) of one run of the package's tests on one backend."""
        if runner == "interpreter":
            code, _, err = fortis_test(root, *flags)
            return code, results(err)
        if runner == "vm":
            code, recs = vm_test(root, *flags)
            return code, results(recs)
        native, codes = [], []
        for m in MODULES:
            code, _, recs = native_tests(os.path.join(root, "src", m + ".ft"), *flags)
            codes.append(code)
            native += results(recs)
        return max(codes), native

    def runs(root, *flags):
        return {r: run(r, root, *flags) for r in RUNNERS}

    def agree(out):
        key = lambda r: r["test"]  # noqa: E731
        first = sorted(out["interpreter"][1], key=key)
        return all(sorted(v[1], key=key) == first for v in out.values()), first

    base = runs(PKG)
    same, recs = agree(base)
    expect("snapshots: the committed package snapshots pass on the interpreter, the VM and native, with the same records",
           same and len(recs) == 2 and all(r["status"] == "pass" for r in recs) and set(committed) == {"audit.summary.txt", "report.summary.txt"}, base)
    with tempfile.TemporaryDirectory() as tmp:
        for runner in RUNNERS:
            shutil.copytree(PKG, os.path.join(tmp, runner, "acme.snapshots"))
            shutil.rmtree(os.path.join(tmp, runner, "acme.snapshots", "tests"))
        copy = lambda r: os.path.join(tmp, r, "acme.snapshots")  # noqa: E731
        missing = {r: run(r, copy(r)) for r in RUNNERS}
        same, recs = agree(missing)
        expect("snapshots: a missing snapshot fails on every runner with the same evidence, naming --update-snapshots, and creates no file",
               same and len(recs) == 2 and all(r["status"] == "fail" and r["evidence"]["actual"].startswith("no snapshot summary; run `fortis test --update-snapshots`") for r in recs)
               and all(files(os.path.join(tmp, r, "acme.snapshots")) == {} for r in missing), missing)
        updated = {r: run(r, copy(r), UPDATE) for r in RUNNERS}
        written = {r: files(os.path.join(tmp, r, "acme.snapshots")) for r in updated}
        expect("snapshots: --update-snapshots passes and writes exactly the committed files on every runner, kept apart by module",
               all(code == 0 and all(x["status"] == "pass" for x in recs) for code, recs in updated.values())
               and all(w == committed for w in written.values()), (updated, written))
        for r in RUNNERS:
            with open(os.path.join(tmp, r, "acme.snapshots", "tests", "snapshots", "report.summary.txt"), "w", encoding="utf-8", newline="") as f:
                f.write("order total 12\norder total 31\n")
        changed = {r: run(r, copy(r)) for r in RUNNERS}
        same, recs = agree(changed)
        failed = [x for x in recs if x["status"] == "fail"]
        expect("snapshots: a changed snapshot fails with the same line diff on every runner",
               same and len(failed) == 1 and failed[0]["evidence"].get("diff") == ["-2: order total 31", "+2: order total 30"]
               and failed[0]["evidence"].get("snapshot") == "tests/snapshots/report.summary.txt", changed)
