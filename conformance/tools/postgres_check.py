#!/usr/bin/env python3
"""The gate's `postgres` step (Platform 5.2; X-1407): `fortis.data` on a real PostgreSQL server.

    python3 -I conformance/tools/postgres_check.py [--json] [--backends interpreter,vm,native] [--only NAME,...]

It finds its server with postgres_server.py (`FORTIS_POSTGRES_URL`, else a container of its own made from the image
`postgres:17-alpine` already present, else none: then it says so and exits 3, and the gate, which asks
postgres_server.availability() before it starts the step, records the step as skipped with that reason). Then:

1. **The fixtures**: every `conformance/programs/*.ft` tagged `// requires: postgres` with an `// execute:` marker
   runs on the interpreter (`bin/fortis run`), the VM (`fortisc vm --program`) and native code (`fortisc build`, then
   the executable), each run in a database of its own (`fortis_gate_<run>_<8 hex>`, dropped afterwards) and a fresh
   working directory, with `APP__DATABASE_URL` naming that database, `APP__WRONG_PASSWORD_URL` the same with a wrong
   password and `APP__BAD_URL` a URL that is not PostgreSQL's. Its console lines, joined by `|`, then `fail:CODE` when
   it exits non-zero, must equal the marker on every backend.
2. **The statements table** (tests/cases/data/statements.json): every case's PostgreSQL statements run against the
   engine through the interpreter's client, as test_model_sql.py runs the SQLite ones: the table made twice, rows
   created, found, listed in key order, counted, saved and deleted.
3. **The engine tests** of both clients: the interpreter's (tests/python/data_runtime/test_postgres.py, its `Engine`
   class) and fortis-runtime's (`cargo test --release -p fortis-runtime --features postgres --test postgres`), each
   given `FORTIS_POSTGRES_URL`, so neither skips.
4. **`fortis test --env`**: the test fixtures tagged `// requires: postgres` and `// tests: run` run under
   `bin/fortis test --env APP__DATABASE_URL`, `fortisc test --env APP__DATABASE_URL` and `fortisc native --tests --env
   APP__DATABASE_URL`.

Each part runs its cases at once, at most `--jobs` (the gate's FORTIS_JOBS) at a time; native builds run one at a
time (fortisc builds a program's crate under its file name). The report, with `--json`, is build/postgres.json.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import hostcmd  # noqa: E402
import parallel  # noqa: E402
import postgres_server  # noqa: E402

ROOT = HERE.parents[1]
PROGRAMS = ROOT / "conformance" / "programs"
FORTIS = ROOT / "bin" / "fortis"
FORTISC = ROOT / "compiler" / "target" / "release" / "fortisc"
REPORT = ROOT / "build" / "postgres.json"
MARK = re.compile(r"^//\s*execute:\s*(.*)$", re.M)
REQ = re.compile(r"^//\s*requires:\s*(.*)$", re.M)
TESTS = re.compile(r"^//\s*tests:\s*run", re.M)
BACKENDS = ("interpreter", "vm", "native")
RUN_SECONDS = 300
BUILD_SECONDS = 1800
NOT_RUN_EXIT = 3


def fixtures(only=None):
    """(name, path, expected, tests) of every program tagged `requires: postgres` with an `execute:` marker."""
    out = []
    for path in sorted(PROGRAMS.glob("*.ft")):
        src = path.read_text(encoding="utf-8")
        req = REQ.search(src)
        if not req or "postgres" not in [t.strip() for t in req.group(1).split(",")]:
            continue
        m = MARK.search(src)
        if not m or (only and path.stem not in only):
            continue
        out.append((path.stem, path, m.group(1).strip(), TESTS.search(src) is not None))
    return out


def wrong_password(url: str) -> str:
    _, postgres = postgres_server.interpreter_modules()
    t = postgres.parse_url(url)
    host = f"[{t.host}]" if ":" in t.host else t.host
    return (f"postgres://{quote(t.user, safe='')}:not-the-password@{host}:{t.port}/{quote(t.database, safe='')}"
            f"?sslmode={'verify-full' if t.tls else 'disable'}")


def program_env(url: str) -> dict:
    env = dict(os.environ)
    env.update(APP__DATABASE_URL=url, APP__WRONG_PASSWORD_URL=wrong_password(url), APP__BAD_URL="mysql://ann@127.0.0.1/shop",
               FORTIS_TELEMETRY="permit-all")
    return env


def observed(proc: subprocess.CompletedProcess) -> str:
    """Console lines joined by `|`, then `fail:CODE` (the last failure record's code) on a non-zero exit."""
    lines = [line for line in proc.stdout.splitlines()]
    if proc.returncode != 0:
        code = None
        for line in reversed(proc.stderr.splitlines()):
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if isinstance(record, dict) and record.get("code"):
                code = record["code"]
                break
        lines.append(f"fail:{code}" if code else f"exit:{proc.returncode}")
    return "|".join(lines)


def run(argv, cwd, env, seconds):
    try:
        return subprocess.run(argv, cwd=cwd, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace",
                              timeout=seconds)
    except subprocess.TimeoutExpired as e:
        out = e.stdout.decode("utf-8", "replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        return subprocess.CompletedProcess(argv, 124, out, f"timed out after {seconds} s")


class Native:
    """Builds a fixture's executable once, one build at a time."""
    lock = threading.Lock()

    def __init__(self, out_dir: Path):
        self.out_dir = out_dir
        self.built = {}

    def executable(self, path: Path):
        with self.lock:
            if path not in self.built:
                exe = self.out_dir / hostcmd.executable(path.stem)
                proc = run(hostcmd.command(FORTISC) + ["build", str(path), "--out", str(exe)], ROOT, dict(os.environ), BUILD_SECONDS)
                self.built[path] = (exe, None) if proc.returncode == 0 and exe.exists() else (None, (proc.stdout + proc.stderr).strip()[-600:])
            return self.built[path]


def run_fixture(server, backend, name, path, expected, tests, run_id, native, scratch):
    """One fixture on one backend, in a database and a working directory of its own."""
    label = f"{run_id}_{backend[:3]}"
    fresh = server.fresh_database(label)
    work = Path(tempfile.mkdtemp(prefix=f"{name}-{backend}-", dir=scratch))
    try:
        env = program_env(fresh.url)
        if tests:
            if backend == "interpreter":
                argv = hostcmd.command(FORTIS) + ["test", "--env", "APP__DATABASE_URL", str(path)]
            elif backend == "vm":
                argv = hostcmd.command(FORTISC) + ["test", "--env", "APP__DATABASE_URL", str(path)]
            else:
                argv = hostcmd.command(FORTISC) + ["native", "--tests", "--env", "APP__DATABASE_URL", str(path)]
            proc = run(argv, work, env, RUN_SECONDS)
            got = "passed" if proc.returncode == 0 else "failed: " + (proc.stdout + proc.stderr).strip()[-400:]
            want = "passed"
        else:
            if backend == "interpreter":
                proc = run(hostcmd.command(FORTIS) + ["run", str(path)], work, env, RUN_SECONDS)
            elif backend == "vm":
                proc = run(hostcmd.command(FORTISC) + ["vm", "--program", str(path)], work, env, RUN_SECONDS)
            else:
                exe, problem = native.executable(path)
                if exe is None:
                    return {"fixture": name, "backend": backend, "status": "FAIL", "expected": expected, "observed": "build failed: " + problem}
                proc = run([str(exe)], work, env, RUN_SECONDS)
            got, want = observed(proc), expected
        ok = got == want
        row = {"fixture": name, "backend": backend, "status": "PASS" if ok else "FAIL", "expected": want, "observed": got}
        if not ok:
            row["stderr"] = proc.stderr.strip()[-800:]
        return row
    finally:
        try:
            fresh.drop()
        except Exception as e:  # noqa: BLE001
            print(f"postgres_check: could not drop {fresh.name}: {e}", file=sys.stderr)
        shutil.rmtree(work, ignore_errors=True)


# ---- the statements table against the engine ------------------------------------------------------------------------

def sample(column, number, optional_null=False):
    if column.optional and optional_null:
        return None
    if column.enum_variants:
        return column.enum_variants[(number - 1) % len(column.enum_variants)]
    if column.key:
        return "key-" + str(number) if column.base == "String" else number
    hostile = "O'Brien\"; DROP TABLE \"items\"; -- ${value}\n茶"
    return {"Int": number + 2, "Float": number + 0.25, "Bool": number % 2 == 1, "String": hostile if number == 1 else "other",
            "PasswordHash": "hash"}[column.base]


def statements_case(server, case, run_id):
    """One statements.json case's PostgreSQL statements against the engine, as test_model_sql.py runs SQLite's."""
    data, _ = postgres_server.interpreter_modules()
    from checker.models import analyse
    models, problems = analyse(case["input"]["source"])
    pg = case["expect"]["postgres"]
    if problems or not models:
        return {"case": case["name"], "status": "FAIL", "observed": f"the model does not analyse: {problems}"}
    if not pg["find"]:
        return {"case": case["name"], "status": "PASS", "observed": "empty PostgreSQL statements (a name longer than 63 bytes)"}
    model = models[0]
    columns = model.columns
    inserted = [c for c in columns if not c.generated]
    selected = [c for c in columns if c.name in case["input"].get("where", [])]
    key = model.key
    fresh = server.fresh_database(f"{run_id}_sql")
    database = data.open_postgres(fresh.url, 1, None, None, False)
    try:
        db = database.connect()
        try:
            texts = lambda values: [json.dumps(v, ensure_ascii=False) for v in values]
            if any(isinstance(c.default_value, str) and "\0" in c.default_value for c in columns):
                # PostgreSQL text holds no U+0000: the table with such a default is refused when it is made (P-D7)
                try:
                    db.execute(pg["createTable"], [])
                except data.DataError as e:
                    if (e.kind, e.detail) == ("BadRow", "value does not fit its column"):
                        return {"case": case["name"], "status": "PASS", "observed": "the U+0000 default refused"}
                    raise
                return {"case": case["name"], "status": "FAIL", "observed": "a default holding U+0000 was accepted"}
            db.execute(pg["createTable"], [])
            db.execute(pg["createTable"], [])
            stored = []
            for number in (2, 1):
                values = {c.name: sample(c, number, optional_null=number == 2) for c in columns}
                rows = db.query(pg["create"], texts([values[c.name] for c in inserted]))
                if len(rows) != 1:
                    return {"case": case["name"], "status": "FAIL", "observed": f"create returned {rows}"}
                got = json.loads(rows[0])
                if key.generated:
                    values[key.name] = got[key.name]
                for c in columns:
                    if c.base == "Float" and values[c.name] is not None:
                        values[c.name] = float(values[c.name])
                if got != values:
                    return {"case": case["name"], "status": "FAIL", "observed": f"create returned {got}, not {values}"}
                stored.append(values)
            keyed = sorted(stored, key=lambda v: v[key.name] if not isinstance(v[key.name], str) else v[key.name].encode("utf-8"))
            params = texts([keyed[0][c.name] for c in selected])
            matching = [v for v in keyed if all(v[c.name] == keyed[0][c.name] for c in selected)]
            listed = [json.loads(r) for r in db.query(pg["all"], params + ["-1"])]
            first = [json.loads(r) for r in db.query(pg["first"], params + ["-1", "-1"])]
            counted = json.loads(db.query(pg["count"], params + ["-1"])[0])["count"]
            limited = [json.loads(r) for r in db.query(pg["all"], params + ["1"])]
            found = [json.loads(r) for r in db.query(pg["find"], texts([keyed[0][key.name]]))]
            if listed != matching or first != matching[:1] or counted != len(matching) or limited != matching[:1] or found != keyed[:1]:
                return {"case": case["name"], "status": "FAIL", "observed": f"reads differ: {listed} {first} {counted} {limited} {found}"}
            saved = [c for c in columns if not c.key]
            changed = db.execute(pg["save"], texts([keyed[0][c.name] for c in saved] + [keyed[0][key.name]]))
            removed = db.execute(pg["delete"], texts([keyed[0][key.name]]))
            left = json.loads(db.query(pg["count"], ["-1"] if not selected else texts([keyed[1][c.name] for c in selected]) + ["-1"])[0])["count"]
            if (changed, removed) != (1, 1) or left != (1 if not selected else sum(all(v[c.name] == keyed[1][c.name] for c in selected) for v in keyed[1:])):
                return {"case": case["name"], "status": "FAIL", "observed": f"save {changed}, delete {removed}, left {left}"}
            return {"case": case["name"], "status": "PASS"}
        finally:
            db.close()
    except data.DataError as e:
        return {"case": case["name"], "status": "FAIL", "observed": f"{e.kind}: {e.column} {e.detail}"}
    finally:
        database.pool.close_idle()
        fresh.drop()


def failure_lines(lines):
    """The lines of a cargo test run that say what failed: each failing test, its `----` header, and each panic's
    place with the message on the line after it, which says what the assertion saw (D-3171: without it, a rare
    failure's cause was lost)."""
    out = []
    for n, line in enumerate(lines):
        if "panicked at" in line:
            out.extend(lines[n:n + 2])
        elif (line.startswith("test ") and line.endswith("FAILED")) or line.startswith("---- "):
            out.append(line)
    return out


def engine_tests(url, cargo):
    """Both clients' own engine tests, given the server."""
    env = dict(os.environ, FORTIS_POSTGRES_URL=url)
    out = []
    driver = ("import sys, unittest; sys.path.insert(0, sys.argv[1]); "
              "r = unittest.main(module=None, argv=['postgres', 'data_runtime.test_postgres.Engine'], exit=False).result; "
              "sys.exit(0 if r.wasSuccessful() and not r.skipped and r.testsRun else 1)")
    proc = run([sys.executable, "-I", "-c", driver, str(ROOT / "tests" / "python")], ROOT / "tests" / "python", env, 600)
    out.append({"tests": "interpreter (test_postgres.Engine)", "status": "PASS" if proc.returncode == 0 else "FAIL",
                "tail": proc.stderr.strip().splitlines()[-6:]})
    if cargo:
        proc = run(["cargo", "test", "--release", "-p", "fortis-runtime", "--features", "postgres", "--test", "postgres"],
                   ROOT / "compiler", env, BUILD_SECONDS)
        # an engine test that did not see the server says so; the TLS test needs a server with the repository's test
        # certificate (FORTIS_POSTGRES_TLS=1), which this step's server is not, and is the one skip allowed
        skipped = any(line.startswith("SKIPPED") and "no PostgreSQL server" in line for line in (proc.stdout + proc.stderr).splitlines())
        lines = (proc.stdout + proc.stderr).strip().splitlines()
        out.append({"tests": "fortis-runtime (tests/postgres.rs)", "status": "PASS" if proc.returncode == 0 and not skipped else "FAIL",
                    "tail": failure_lines(lines)[:12] + lines[-4:]})
    return out


def main(argv) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true", help=f"write the report to {REPORT.relative_to(ROOT)}")
    ap.add_argument("--backends", default=",".join(BACKENDS))
    ap.add_argument("--only", help="the fixtures to run, by name")
    ap.add_argument("--no-cargo", action="store_true", help="leave out fortis-runtime's engine tests")
    ap.add_argument("--jobs")
    a = ap.parse_args(argv)
    why = postgres_server.availability()
    if why:
        print(f"postgres: NOT RUN: {why}")
        return NOT_RUN_EXIT
    backends = [b for b in a.backends.split(",") if b]
    only = set(a.only.split(",")) if a.only else None
    jobs = parallel.jobs(["--jobs", a.jobs] if a.jobs else [])
    run_id = f"{os.getpid()}"
    run_dir = ROOT / "build" / "postgres" / f"run-{run_id}"
    scratch = run_dir / "work"
    scratch.mkdir(parents=True, exist_ok=True)
    started = time.time()
    report = {"fixtures": [], "statements": [], "engine": [], "container": None}
    with postgres_server.Server(run_dir) as server:
        report["container"] = server.container
        print(f"postgres: server {'from FORTIS_POSTGRES_URL' if not server.own else 'in container ' + str(server.container)[:12]}", flush=True)
        native = Native(run_dir)
        items = [(b, f) for f in fixtures(only) for b in backends]
        # native builds first, one at a time, before the runs start at once
        if "native" in backends:
            for name, path, _, tests in fixtures(only):
                if not tests:
                    native.executable(path)
        rows = parallel.ordered(lambda item: run_fixture(server, item[0], *item[1], run_id, native, scratch), items, jobs)
        for row in rows:
            report["fixtures"].append(row)
            print(f"{row['status']} {row['backend']:<11} {row['fixture']}" + (f"\n    expected {row.get('expected')}\n    observed {row.get('observed')}" if row["status"] == "FAIL" else ""), flush=True)
        if not only:
            cases = json.loads((ROOT / "tests" / "cases" / "data" / "statements.json").read_text(encoding="utf-8"))
            sys.path.insert(0, str(ROOT))
            for row in parallel.ordered(lambda case: statements_case(server, case, run_id), cases, jobs):
                report["statements"].append(row)
                print(f"{row['status']} statements  {row['case']}" + (f": {row.get('observed')}" if row["status"] == "FAIL" else ""), flush=True)
            for row in engine_tests(server.url, not a.no_cargo):
                report["engine"].append(row)
                print(f"{row['status']} engine      {row['tests']}" + ("".join(f"\n    {line}" for line in row["tail"]) if row["status"] == "FAIL" else ""), flush=True)
    shutil.rmtree(run_dir, ignore_errors=True)
    failures = [r for part in ("fixtures", "statements", "engine") for r in report[part] if r["status"] == "FAIL"]
    report.update(seconds=round(time.time() - started), failures=len(failures))
    if a.json:
        REPORT.parent.mkdir(parents=True, exist_ok=True)
        REPORT.write_text(json.dumps(report, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="")
    ran = sum(len(report[p]) for p in ("fixtures", "statements", "engine"))
    print(f"postgres: {'PASS' if not failures else 'FAIL'}: {ran - len(failures)}/{ran} passed "
          f"({len(report['fixtures'])} fixture runs, {len(report['statements'])} statement cases, {len(report['engine'])} engine suites) "
          f"in {report['seconds']} s")
    return 0 if not failures else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
