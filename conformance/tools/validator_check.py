"""The shared IR validator (DEL-45) and the VM's refusal of IR it rejects (DEL-35 criterion 2).

1. Coverage: `fortisc validate --coverage` — for every C.1 row and C.3 pattern (the G1 rows and, since DEL-39, the
   asynchronous ones), the row's fixture (compiler/crates/fortis-validate/fixtures/<id>.ft) validates and the row's
   own check rejects its targeted corruption. The report is written to build/validator/coverage.json.
2. Soundness against the frontend: every corpus program the checker accepts and the builder lowers validates with
   no violation, and so does the core library.
3. The JSON form round-trips for every such program.
4. Determinism: the validator's report is identical over 20 runs in one process and across two processes.
5. The VM refuses each corrupted fixture rather than running it.

  python3 -I conformance/tools/validator_check.py [--json] [--jobs N]

The validator commands, which are independent, run at once, as do the VM refusals, up to N at a time (the gate's
FORTIS_JOBS, else every core: conformance/tools/parallel.py); every result is read in the order above."""
from __future__ import annotations

import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402  (a corpus in batches Windows' command line takes; D-2218)
import parallel  # noqa: E402
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
FIX = os.path.join("compiler", "crates", "fortis-validate", "fixtures")


def run(args, files=()):
    """`fortisc ARGS FILES...`, the files in as many commands as the host's command line needs (one on POSIX)."""
    return hostcmd.run_batches([FORTISC] + args, list(files), capture_output=True, text=True, encoding="utf-8", cwd=ROOT,
                               timeout=3600)


def summaries(args, files):
    """The summary line of each command `run` makes for `files` (one on POSIX), joined: every command's own."""
    return " | ".join(run(args, part).stdout.strip().splitlines()[-1]
                      for part in hostcmd.batches([FORTISC] + args, list(files)))


def vm_refusal(check):
    """The `observed:` line of the VM given the fixture of a C.1 row with that row's corruption."""
    o = run(["vm", "--corrupt", check, os.path.join(FIX, check + ".ft")]).stdout
    return next((l for l in o.splitlines() if l.startswith("observed: ")), "")


def main(argv):
    problems = []
    jobs = parallel.jobs(argv)
    results = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    paths = sorted({r["path"] for r in results if r["path"].endswith(".ft") and (r["verdict"] in ("accept", "execute") or r.get("observed", "").startswith("accept"))})
    fixtures = sorted(os.path.join(FIX, f) for f in os.listdir(os.path.join(ROOT, FIX)) if f.endswith(".ft"))
    # the six validator commands are independent: they run at once, and their outputs are read in this order (the two
    # determinism runs stay two processes, each with its 20 runs per program)
    commands = [
        lambda: run(["validate", "--coverage"]).stdout,
        lambda: run(["validate"], paths).stdout,
        lambda: run(["validate", "--library", os.path.join(FIX, "C1.effects.ft")]).stdout,
        lambda: run(["validate", "--roundtrip"], paths).stdout,
        lambda: summaries(["validate", "--runs", "20"], paths + fixtures),
        lambda: summaries(["validate", "--runs", "20"], paths + fixtures),
    ]
    cov_out, out, lib, rt_out, d1, d2 = parallel.run_all(lambda command: command(), commands, jobs)
    cov = json.loads(cov_out)
    checks = cov["checks"]
    rows = [c for c in checks if not c["id"].startswith("wf.")]
    for c in rows:
        if not c.get("covered"):
            problems.append(f"coverage: {c['id']} not covered: {c.get('note') or c.get('valid_violations') or c.get('rejection')}")
    by = {s: sum(1 for c in rows if c["subset"] == s) for s in sorted({c["subset"] for c in rows})}
    print(f"coverage: {sum(c.get('covered', False) for c in rows)} of {len(rows)} C.1 rows and C.3 patterns covered ({', '.join(f'{n} {s}' for s, n in by.items())}), each corruption rejected by the row's own check (a whitelist pattern's by a C.3 check)")
    built = sum(1 for l in out.splitlines() if l.startswith("=== ")) - sum(1 for l in out.splitlines() if l.startswith("skipped"))
    viol = [l for l in out.splitlines() if l.startswith("violation")]
    problems += [f"corpus: {v}" for v in viol[:20]]
    libv = [l for l in lib.splitlines() if l.startswith("violation")]
    problems += [f"library: {v}" for v in libv[:20]]
    print(f"soundness: {built} corpus programs built, {len(viol)} violations; core library {len(libv)} violations")
    rt = rt_out.strip().splitlines()
    rt_bad = [l for l in rt if l.startswith("roundtrip")]
    problems += rt_bad[:10]
    print(f"round trip: {rt[-1] if rt else ''}")
    if d1 != d2 or any("problems: 0" not in d for d in d1.split(" | ")):
        problems.append(f"determinism: {d1} / {d2}")
    print(f"determinism: 20 runs per program in each of two processes: {d1}; second process {'identical' if d1 == d2 else 'DIFFERENT'}")
    refused = []
    for c, line in zip([c for c in rows if c["id"].startswith("C1.")],
                       parallel.ordered(vm_refusal, [c["id"] for c in rows if c["id"].startswith("C1.")], jobs)):
        ok = line.startswith("observed: refused-ir:")
        refused.append({"check": c["id"], "refused": ok, "observed": line[len("observed: "):]})
        if not ok:
            problems.append(f"vm ran corrupted {c['id']}: {line}")
    print(f"VM refusals: {sum(r['refused'] for r in refused)} of {len(refused)} corrupted fixtures refused")
    for p in problems[:30]:
        print("PROBLEM", p)
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build", "validator"), exist_ok=True)
        json.dump(cov, open(os.path.join(ROOT, "build", "validator", "coverage.json"), "w", encoding="utf-8", newline=""), indent=1)
        json.dump({"corpus_programs": built, "violations": viol, "library_violations": libv, "roundtrip": rt[-1:] , "determinism": [d1, d2], "vm_refusals": refused, "problems": problems},
                  open(os.path.join(ROOT, "build", "validator", "report.json"), "w", encoding="utf-8", newline=""), indent=1)
    print("validator check:", "OK" if not problems else f"{len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
