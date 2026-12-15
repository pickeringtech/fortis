"""Pool work that runs in parallel natively, or says why not (LR 12.5, 12.7; D-1809, D-1810).

The fixtures in tests/fixtures/parallel are written by hand, never generated, and silence fails them. Each names its
observation in its header:

- `// parallel: together`: tasks that must run at the same time natively. With `// at-once: N`, tasks that share no
  value that changes, each working long enough that it is still running when its siblings start: the run, with a pool
  of N workers at least, must end with the runtime's count of pooled work running at once (`FORTIS_POOL_REPORT`) at N
  or more, and a build that names one of its launches with the warning `E-INT-004` fails it. Without it, tasks that
  each wait, without yielding, for the others' progress, so they end only if they run at the same time; its build may
  instead name the launch with the warning `E-INT-004` (the work stays on the scheduler's thread, and says so). A run
  that does not end, or whose tasks never ran at once, with no such record, fails: every backend would then be running
  the tasks one at a time without a word. The interpreter and the VM run one task at a time (LR 12.7), so they never
  run these.
- `// parallel: in-turn`: the same tasks waiting at `checkpoint()`, where a backend that runs one task at a time lets
  the others run. The interpreter, the VM and native code run it.

Every run's standard output is held to the fixture's observation split as LR 12.7 allows: each `// order:` line lists
one task's own lines, which must come in that order; every line comes exactly once, so none is lost and a cleanup runs
once; `// result:` is the last line; and each `// records: KIND CODE` record (`runtime-failure` with its code, `log`
with its message) is written once. How the tasks' lines
interleave is not compared: no byte-identical trace or interleaving is required of any backend.

Called by the native gate step (`native_check.py`, its `parallel` lane) once the compiler has been built.

  python3 -I conformance/tools/parallel_check.py [FIXTURE...]"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "tests" / "fixtures" / "parallel"
# generous for a loaded machine: a deadline here detects tasks that never run at once, it measures no speed
RUN_SECONDS = 240
BUILD_SECONDS = 600


def observation(source: str) -> dict:
    """The fixture's header: its mode, each task's order, its result line and the records it writes."""
    mode = re.search(r"^// parallel: (together|in-turn)\s*$", source, re.M)
    result = re.search(r"^// result: (.+)$", source, re.M)
    if not mode or not result:
        raise ValueError("a parallel fixture names `// parallel: together|in-turn` and `// result:`")
    at_once = re.search(r"^// at-once: (\d+)\s*$", source, re.M)
    return {
        "mode": mode.group(1),
        "orders": [line.split("|") for line in re.findall(r"^// order: (.+)$", source, re.M)],
        "result": result.group(1),
        "records": [tuple(r.split(None, 1)) for r in re.findall(r"^// records: (.+)$", source, re.M)],
        "at_once": int(at_once.group(1)) if at_once else None,
    }


def problems(want: dict, stdout: str, stderr: str) -> list[str]:
    """What the run's output breaks of the observation (an empty list when it holds)."""
    lines = stdout.splitlines()
    out = []
    expected = [line for order in want["orders"] for line in order] + [want["result"]]
    if sorted(lines) != sorted(expected):
        lost = [l for l in expected if lines.count(l) < expected.count(l)]
        extra = [l for l in lines if lines.count(l) > expected.count(l)]
        out.append(f"lines lost {sorted(set(lost))}, lines extra or repeated {sorted(set(extra))}")
    for order in want["orders"]:
        seen = [lines.index(line) for line in order if line in lines]
        if seen != sorted(seen):
            out.append(f"a task's own lines out of order: {order} came as {[lines[i] for i in sorted(seen)]}")
    if not lines or lines[-1] != want["result"]:
        out.append(f"the last line is {lines[-1] if lines else None!r}, not {want['result']!r}")
    written = []
    for line in stderr.splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict) and record.get("kind") == "runtime-failure":
            written.append(("runtime-failure", record.get("code")))
        elif isinstance(record, dict) and record.get("kind") == "log":
            written.append(("log", record.get("message")))
    for kind, code in want["records"]:
        if written.count((kind, code)) != 1:
            out.append(f"{written.count((kind, code))} {kind} records with the code {code}, not one")
    return out


def run(command: list[str], seconds: int, env: dict | None = None) -> tuple[int | None, str, str]:
    """(exit status, standard output, standard error); None for a run that did not end by its deadline, which is then
    stopped (only the process this check started)."""
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        process = subprocess.Popen(command, cwd=ROOT, stdout=out, stderr=err, env={**os.environ, "FORTIS_TELEMETRY": "permit-all", **(env or {})})
        deadline = time.monotonic() + seconds
        while process.poll() is None and time.monotonic() < deadline:
            time.sleep(0.05)
        status = process.poll()
        if status is None:
            process.kill()
            process.wait(timeout=30)
        out.seek(0)
        err.seek(0)
        return status, out.read().decode("utf-8", "replace"), err.read().decode("utf-8", "replace")


def at_once(stderr: str) -> int | None:
    """The most pieces of pooled work the run had running at once, from the runtime's `FORTIS_POOL_REPORT` line."""
    found = re.search(r"^pool: at most (\d+) pieces of pooled work ran at once$", stderr, re.M)
    return int(found.group(1)) if found else None


def scheduled(build_output: str) -> list[str]:
    """The E-INT-004 warnings a native build wrote, its check's and its own: the launches it keeps on the scheduler's
    thread."""
    return [line for line in build_output.splitlines() if "E-INT-004" in line]


def check_fixture(path: Path, fortisc: str, tmp: Path) -> dict:
    source = path.read_text(encoding="utf-8")
    want = observation(source)
    rel = path.relative_to(ROOT).as_posix()
    found: list[str] = []
    notes: list[str] = []
    binary = tmp / (path.stem + (".exe" if os.name == "nt" else ""))
    status, said, built = run([fortisc, "build", rel, "--out", str(binary)], BUILD_SECONDS)
    if status != 0:
        return {"path": rel, "kind": "parallel", "agree": False, "problems": [f"native build failed ({status}): {built[-1500:]}"], "audit": ""}
    # the check's records come on standard output with the build's, the build's own on standard error
    refused = scheduled(said + built)
    if want["mode"] == "together":
        if refused and want["at_once"]:
            # work the fixture says runs at once: a warning keeping it on the scheduler's thread is the regression
            found.append("native: the build names the launch with E-INT-004, but the fixture's tasks must run at once: " + refused[0][:300])
        elif refused:
            # the build keeps the work on the scheduler's thread and says so: the tasks could never meet there
            notes.append("native: the build names the launch with E-INT-004: " + refused[0][:300])
        else:
            need = want["at_once"]
            env = {"FORTIS_POOL_REPORT": "1", "FORTIS_PARALLEL_WORKERS": str(max(need, 2))} if need else None
            status, out, err = run([str(binary)], RUN_SECONDS, env)
            if status is None:
                found.append(f"native: the tasks did not end within {RUN_SECONDS} s, and no record said they run one at a time: they did not run at once")
            elif status != 0:
                found.append(f"native: exit {status}: {err[-800:]}")
            else:
                found.extend(f"native: {p}" for p in problems(want, out, err))
                ran = at_once(err) if need else None
                if need and (ran is None or ran < need):
                    found.append(f"native: at most {ran} pieces of pooled work ran at once, not {need}, and no record said they run one at a time: they did not run at once")
    else:
        commands = {
            "interpreter": [sys.executable, "-I", str(ROOT / "interpreter" / "run.py"), rel],
            "vm": [fortisc, "vm", "--program", rel],
            "native": [str(binary)],
        }
        for backend, command in commands.items():
            status, out, err = run(command, RUN_SECONDS)
            if status is None:
                found.append(f"{backend}: did not end within {RUN_SECONDS} s")
            elif status != 0:
                found.append(f"{backend}: exit {status}: {err[-800:]}")
            else:
                found.extend(f"{backend}: {p}" for p in problems(want, out, err))
    # a row of the native step: no copy audit of its own (native_check.py reads `audit` from every row)
    return {"path": rel, "kind": "parallel", "agree": not found, "problems": found, "notes": notes, "audit": ""}


def check(root=ROOT, fortisc=None, only=None) -> list[dict]:
    fortisc = str(fortisc or Path(root) / "compiler" / "target" / "release" / ("fortisc.exe" if os.name == "nt" else "fortisc"))
    paths = sorted(FIXTURES.glob("*.ft"))
    if only:
        paths = [p for p in paths if any(o in p.name for o in only)]
    rows = []
    with tempfile.TemporaryDirectory(prefix="fortis-parallel-") as temporary:
        for path in paths:
            row = check_fixture(path, fortisc, Path(temporary))
            rows.append(row)
            for note in row.get("notes", []):
                print(f"parallel {row['path']}: {note}", flush=True)
    together = [r for r in rows if "together" in Path(r["path"]).read_text(encoding="utf-8").split("\n", 1)[0]]
    print(f"parallel fixtures: {len(rows)}, {sum(r['agree'] for r in rows)} hold their observation; {len(together)} need tasks "
          f"that run at once natively, {sum(bool(r.get('notes')) for r in together)} of them named by E-INT-004 instead", flush=True)
    return rows


def main(argv):
    rows = check(only=argv or None)
    for r in rows:
        if not r["agree"]:
            print(f"DISAGREE parallel {r['path']}")
            for p in r["problems"]:
                print(f"      {p[:400]}")
    return 0 if all(r["agree"] for r in rows) else 1


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))  # `-I` leaves the tools' folder off the path
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
