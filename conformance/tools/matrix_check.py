"""DEL-44 (DW-06, PROG-DEL-04): the supported matrix is published and every entry has its evidence.

`python3 -I conformance/tools/matrix_check.py [--json]`

For the supported matrix (reference/matrix.json, published with the language):
- every entry is in exactly one class (Full, Representative, Unsupported) and Programme 16's six Language 1.0
  interaction cases are present and Full;
- Full: each scenario passes on each backend the entry lists, at this commit: a program fixture by its release
  results (conformance/release/results.json for the VM and native, conformance/execution/results.json for the
  interpreter's run, or the release results' interpreter judgement for a non-executing fixture), an acceptance
  application by its run log, `release-results:<backend>` by every linked fixture passing there, and
  `features-check:…` by features_check.py; each listed diagnostic fixture is rejected with its code by both checkers
  (its release results on the interpreter row, the reference checker, and the VM row, `fortisc check`);
- Representative: names a Full entry and carries a mapping record;
- Unsupported: its negative command, run now, produces the diagnostic.
"""
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
# the corpus reads captured values, so it runs under the permit-all telemetry plan (Language Reference 15; D-25)
os.environ.setdefault("FORTIS_TELEMETRY", "permit-all")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
MATRIX = "reference/matrix.json"
INTERACTIONS = ["noalloc+failure+capture", "pure+closure kinds", "async+defer+scope", "views+from+closures",
                "linear outcome in a linear container+early return", "ranged loop+refinement+checked arithmetic"]


def load(path):
    p = os.path.join(ROOT, path)
    return json.load(open(p, encoding="utf-8")) if os.path.exists(p) else {}


TARGETS_RESULT = os.path.join(ROOT, "build", "features-targets.json")


def target_checks(environ=None):
    """(ok, detail) of features_check.py's `check --target` checks. In a gate run whose steps include features
    (FORTIS_GATE_RUN, FORTIS_GATE_STEPS) the features step has run them, on this tree, before this step (gate.py
    PHASE_OF), and its result is read: missing, from another gate run or from another commit, it is a failure, never a
    reason to pass. Otherwise (by hand, or a CI shard without the features step) the checks run here
    (`features_check.py --targets`)."""
    environ = os.environ if environ is None else environ
    run = environ.get("FORTIS_GATE_RUN")
    if not run or "features" not in environ.get("FORTIS_GATE_STEPS", "").split(","):
        r = subprocess.run([sys.executable, "-I", os.path.join(HERE, "features_check.py"), "--targets"], capture_output=True, text=True, cwd=ROOT, timeout=3600, encoding="utf-8")
        return r.returncode == 0, r.stdout.strip().splitlines()[-1] if r.stdout.strip() else r.stderr[-200:]
    try:
        with open(TARGETS_RESULT, encoding="utf-8") as source:
            data = json.load(source)
    except (OSError, ValueError):
        return False, f"features' target checks are missing from this gate run ({run}): the features step writes {os.path.relpath(TARGETS_RESULT, ROOT)}"
    if data.get("gate_run") != run:
        return False, f"features' target checks are from gate run {data.get('gate_run')}, not this one ({run})"
    commit = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() or None
    if data.get("commit") != commit:
        return False, f"features' target checks are of commit {data.get('commit')}, not this tree's ({commit})"
    return bool(data.get("ok")), data.get("summary", "")


def main(argv):
    matrix = load(MATRIX)
    if not matrix.get("entries"):
        print(f"matrix check: FAILED: {MATRIX} is missing or has no entries")
        return 1
    release = {(r["path"], r["backend"]): r for r in load("conformance/release/results.json").get("results", [])}
    execution = {r["path"]: r for r in load("conformance/execution/results.json").get("results", [])}
    entries = {e["id"]: e for e in matrix.get("entries", [])}
    rows, problems = [], 0

    def expect(name, ok, detail=""):
        nonlocal problems
        rows.append({"check": name, "ok": bool(ok), "detail": str(detail)[:500]})
        problems += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {str(detail)[:300]}"))

    expect("every entry is in exactly one class", all(e.get("class") in ("Full", "Representative", "Unsupported") for e in entries.values()) and len(entries) == len(matrix.get("entries", [])))
    for i in INTERACTIONS:
        e = entries.get(f"interaction:{i}")
        expect(f"Programme 16 interaction `{i}` is Full", e is not None and e["class"] == "Full")

    # features_check.py's `check --target` part, which the scenarios name, over the whole tree: one result serves every
    # `features-check:` scenario; the rest of features_check is the gate's own `features` step (D-2190)
    features = []

    def scenario_ok(s, backend):
        if s.startswith("release-results:"):
            be = s.split(":", 1)[1]
            rs = [r for (p, b), r in release.items() if b == be]
            return bool(rs) and all(r["status"] in ("PASS", "KNOWN") for r in rs), f"{sum(r['status'] == 'PASS' for r in rs)}/{len(rs)} pass"
        if s.startswith("features-check:"):
            if not features:
                features.append(target_checks())
            return features[0]
        if s.startswith("acceptance/"):
            log = load(os.path.join(s, "run-log.json"))
            spec = load(os.path.join(s, "spec.json"))
            ok = log.get("semantic_correctness", {}).get("passed") and backend in spec.get("backends", ["interpreter"])
            return ok, f"run log passed: {log.get('semantic_correctness', {}).get('passed')}; backends {spec.get('backends', ['interpreter'])}"
        if backend == "interpreter":
            r = execution.get(s) or release.get((s, "interpreter"))
        else:
            r = release.get((s, backend))
        return bool(r) and r["status"] == "PASS", (r or {}).get("observed", "no result")

    for e in entries.values():
        if e["class"] == "Full":
            for s in e.get("scenarios", []):
                for be in e.get("backends", []):
                    ok, why = scenario_ok(s, be)
                    expect(f"{e['id']}: {s} on {be}", ok, why)
            for d in e.get("diagnostics", []):
                ok = all(release.get((d, be), {}).get("status") == "PASS" for be in ("interpreter", "vm"))
                expect(f"{e['id']}: diagnostic {d} rejected with its code by both checkers", ok)
        elif e["class"] == "Representative":
            rep = entries.get(e.get("representative", ""))
            expect(f"{e['id']}: represented by a Full entry, with a mapping record", rep is not None and rep["class"] == "Full" and e.get("mapping"), e.get("representative"))
        else:
            cmd = e["negative"]["command"]
            r = subprocess.run([FORTISC] + cmd, capture_output=True, text=True, cwd=ROOT, timeout=1800, encoding="utf-8")
            codes = sorted({json.loads(l)["code"] for l in r.stdout.splitlines() if l.startswith("{") and '"code"' in l})
            expect(f"{e['id']}: the negative fixture produces {e['diagnostic']}", r.returncode != 0 and e["diagnostic"] in codes, codes)
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rule": "PROG-DEL-04", "entries": len(entries), "checks": rows}, open(os.path.join(ROOT, "build", "matrix.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"\n{len(entries)} entries ({', '.join(f'{c}: {sum(e['class'] == c for e in entries.values())}' for c in ('Full', 'Representative', 'Unsupported'))}); {len(rows)} checks, {sum(r['ok'] for r in rows)} pass")
    print("matrix check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
