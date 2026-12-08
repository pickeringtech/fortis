"""R24 package command records and production-crate exclusion (X-815, X-816)."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.append(str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)

ROOT = Path(__file__).resolve().parents[2]
FORTIS = ROOT / "bin/fortis"
FORTISC = ROOT / "compiler/target/release/fortisc"
PACKAGE = ROOT / "conformance/packages/t3.test.modules"


def command(binary, verb, path, *args):
    result = subprocess.run([*hostcmd.command(binary), verb, str(path), "--format", "json", *args],
                            cwd=ROOT, capture_output=True, text=True, timeout=90, encoding="utf-8")
    records = [json.loads(line) for line in result.stdout.splitlines() + result.stderr.splitlines()
               if line.startswith("{")]
    return result, records


def check(expect):
    for package in ("t3.test.modules", "bad.t3.private", "bad.t3.program", "bad.t3.collision", "t3.ignored"):
        path = ROOT / "conformance/packages" / package
        results = [command(binary, "check", path) for binary in (FORTIS, FORTISC)]
        expect(f"T3 {package}: both checker commands give identical records and status",
               results[0][0].returncode == results[1][0].returncode and results[0][1] == results[1][1],
               [(r.returncode, records, r.stderr) for r, records in results])
    ignored = ROOT / "conformance/packages/t3.ignored"
    for verb in ("check", "test"):
        results = [command(binary, verb, ignored) for binary in (FORTIS, FORTISC)]
        warnings = [[r for r in records if r.get("code") == "E-NAM-008"] for _, records in results]
        expect(f"T3 ignored file: {verb} warns once, agrees and continues",
               all(result.returncode == 0 for result, _ in results)
               and len(warnings[0]) == 1 and warnings[0] == warnings[1], results)
    # A helper file with no tests is a valid selected module, rather than a standalone input.
    helpers = [command(binary, "test", PACKAGE / "tests/fixtures.ft") for binary in (FORTIS, FORTISC)]
    expect("T3 fixture-only file retains package context and reports the same zero count",
           helpers[0][0].returncode == helpers[1][0].returncode == 0 and helpers[0][1] == helpers[1][1], helpers)
    view, _ = command(FORTIS, "view", PACKAGE, "--decls", "--json")
    expect("T3 view includes test-only declarations", view.returncode == 0 and "tests/fixtures.ft" in view.stdout and "Sample" in view.stdout, view.stdout + view.stderr)
    with tempfile.TemporaryDirectory(prefix="fortis-t3-") as folder:
        root = Path(folder)
        package = root / f"t3_emit_{os.getpid()}"
        shutil.copytree(PACKAGE, package)
        snapshots = []
        emitted = None
        try:
            for present in (True, False):
                if not present:
                    (package / "tests").rename(root / "held-tests")
                result, records = command(FORTIS, "build", package, "--emit-only")
                emit = next((r for r in records if r.get("kind") == "emit"), None)
                expect(f"T3 emit-only with tests directory {present} succeeds", result.returncode == 0 and emit is not None, result.stdout + result.stderr)
                if emit is None:
                    return
                emitted = Path(emit["crate"])
                # each file named with `/`, as the expected set below names them, on every host (D-2200)
                snapshots.append({p.relative_to(emitted).as_posix(): p.read_bytes() for p in emitted.rglob("*") if p.is_file()})
            expect("T3 production crate is byte-identical with and without tests/",
                   snapshots[0] == snapshots[1] and set(snapshots[0]) == {"Cargo.toml", "src/main.rs"},
                   {name: len(data) for name, data in snapshots[0].items()})
            (root / "held-tests").rename(package / "tests")
            (package / "tests/broken.ft").write_text("invalid test source\n", encoding="utf-8", newline="")
            for binary, verb in ((FORTIS, "run"), (FORTISC, "vm"), (FORTIS, "build")):
                result, _ = command(binary, verb, package, *(["--emit-only"] if verb == "build" else []))
                expect(f"T3 {binary.name} {verb} never parses test-only source", result.returncode == 0, result.stdout + result.stderr)
        finally:
            if emitted is not None:
                shutil.rmtree(emitted)


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    failures = []
    def expect(name, ok, detail=""):
        print(("PASS " if ok else "FAIL ") + name, flush=True)
        if not ok:
            failures.append((name, str(detail)))
    check(expect)
    if failures:
        print(json.dumps(failures, indent=2))
        raise SystemExit(1)
