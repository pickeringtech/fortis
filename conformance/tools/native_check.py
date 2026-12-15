"""The production native lowering against the definitional interpreter (DEL-36).

1. Every G1-subset execute fixture is lowered (fortisc native: typed IR, validated, lowered by fortis-lower to a
   `#![forbid(unsafe_code)]` crate over fortis-native), built offline and run; its console lines and final
   `fail:`/`defect:` marker, and the kinds and codes of its records, are compared with the interpreter's
   (conformance/execution/results.json).
2. Every G1-subset accepted program (execute fixtures and `// accept` programs) lowers and builds; the copy and
   reference-count audit attributes every clone to a source `copy` or `retain`; no closure is boxed.

The step's checks run in six lanes at once (LANES; `--jobs N`, by default the gate's FORTIS_JOBS), every row and line
reported in the checks' order.

`--shard J/K` runs the J-th of K parts, for CI: every K-th program of each list, and every K-th of the checks that
take no list (CHECKS); the parts together run exactly what the whole step runs.

  python3 -I conformance/tools/native_check.py [--json] [-v] [--only SUBSTRING] [--jobs N] [--shard J/K]"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
# the corpus reads captured values, so it runs under the permit-all telemetry plan (Language Reference 15; D-25)
os.environ.setdefault("FORTIS_TELEMETRY", "permit-all")
sys.path.insert(0, HERE)
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")

from vm_check import features, g1_subset, run_split, failures, data_execute, audits, audit_execute, timing_problems, observation_outcomes, ordered_record_problems  # noqa: E402


def parse(out):
    res, cur = {}, None
    for line in out.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            res[cur] = {"observed": None, "records": [], "audit": ""}
        elif line.startswith("observed: "):
            res[cur]["observed"] = line[len("observed: "):]
        elif line.startswith("audit: "):
            res[cur]["audit"] = line[len("audit: "):]
        elif line.startswith("evidence: "):
            res[cur]["evidence"] = line[len("evidence: "):]
        elif line.startswith("record: "):
            try:
                res[cur]["records"].append(json.loads(line[len("record: "):]))
            except json.JSONDecodeError:
                pass
    return res


def native_defect_consequence(r, n, path) -> bool:
    """A defect aborts the process natively and terminates only the task on the VM and the interpreter (Language
    Reference 10.8). A native run agrees when its lines before the defect marker are the interpreter's lines up to
    that point and the class is the one the program raises (the interpreter's marker or an injected class)."""
    no = n["observed"] or ""
    if "defect:" not in no:
        return False
    head, _, cls = no.rpartition("defect:")
    lines = [l for l in head.split("|") if l]
    ref = [l for l in (r["observed"] or "").split("|") if l and not l.startswith("defect:")]
    if lines != ref[:len(lines)]:
        return False
    src = open(path, encoding="utf-8").read()
    # the interpreter terminated a task with a defect (a supervisor's TaskCompletion.Defect, 10.8)
    task_defect = any(x.get("kind") == "task-completion" and x.get("outcome") == "Defect" for x in r.get("reports", []))
    return f"defect:{cls}" in (r["observed"] or "") or f'injectDefect("{cls}")' in src or task_defect


def src_of(p):
    return open(os.path.join(ROOT, p), encoding="utf-8").read()


def optional_layer_cases(root, table, runner=run_split):
    """Compile and execute the shared LR layer oracle, independently of interpreter output."""
    from pathlib import Path
    folder = Path(root) / "build/shared-runtime/optional_layers"
    folder.mkdir(parents=True, exist_ok=True)
    cases = json.loads(Path(table).read_text(encoding="utf-8"))
    expected = {}
    for case in cases:
        path = folder / (case["name"] + ".ft")
        path.write_text(case["input"]["source"], encoding="utf-8", newline="")
        expected[str(path)] = "|".join(case["expect"])
    observed = parse(runner("native", list(expected), timeout=300))
    rows = []
    for path, want in expected.items():
        result = observed.get(path, {})
        actual = result.get("observed")
        evidence = result.get("evidence", "")
        problems = [] if actual == want else [f"expected {want!r}, observed {actual!r}"]
        if "rustc=generated_checked" not in evidence:
            problems.append("missing compiled native execution evidence")
        # the report names the case's file with `/` on every host, as it names every other row's (D-2200)
        rows.append({"path": Path(path).as_posix(), "kind": "shared", "agree": not problems,
                     "problems": problems, "audit": result.get("audit", ""), "evidence": evidence})
    return rows


# The step's runs in six lanes, each a worker process (conformance/tools/parallel.py), the lanes at once. A program's
# native crate is named after its file (build/native-prod/fx_<stem>, build/native-build/fb_<stem>), so two programs
# with the same name never build at once: the corpus's runs (the execute fixtures, the library differential, the
# accepted programs), the HTML rendering cases (corpus programs) and the web security fixtures (two are corpus
# programs) share the first lane, one after another; the optional layers' cases, the output fixtures, the
# configuration cases, the data review fixtures and the parallel fixtures (parallel_check.py: pool work that runs at
# once natively, or a build record that says why not) each have a lane, and no name of theirs is another lane's
# (tests/python/native_build/test_native_lanes.py checks that over the repository's inputs). Each lane returns what
# its checks printed, and main prints it in the checks' order.
LANES = ("corpus", "optional", "output", "config", "data", "parallel")
# the checks beside the programs' lists, as `--shard` deals them out: html, web_security, and config with data_review, the
# costly ones in a cold checkout (each builds runtimes of its own), go to different parts of three
CHECKS = ("html", "web_security", "config", "optional", "output", "data_review", "parallel")


def shard(argv):
    """`--shard J/K` as (J, K); (1, 1) without it."""
    if "--shard" not in argv:
        return 1, 1
    spec = argv[argv.index("--shard") + 1]
    if not re.fullmatch(r"[1-9]\d*/[1-9]\d*", spec) or int(spec.split("/")[0]) > int(spec.split("/")[1]):
        raise SystemExit("native check: --shard takes J/K with 1 <= J <= K")
    return tuple(int(x) for x in spec.split("/"))


def dealt(items, j, k):
    """The J-th of K parts of a list: every K-th item, so that neighbours, often alike in cost, are spread."""
    return list(items)[j - 1::k]


def captured(run):
    """run() with what it prints on standard output kept: (its result, the text)."""
    import io
    saved, sys.stdout = sys.stdout, io.StringIO()
    try:
        result = run()
        return result, sys.stdout.getvalue()
    finally:
        sys.stdout = saved


def run_lane(case):
    """One lane's runs (a worker's case): {check: (rows or output, printed text)}."""
    lane, only, g1_exec, diff, g1_accept, checks = case
    got = {}
    if lane == "corpus":
        got["out"] = (parse(run_split("native", g1_exec, timeout=7200)), "")
        got["lowered"] = (parse(run_split("native", diff, env={**os.environ, "FORTIS_NATIVE_LIBRARY_BODIES": "0"}, timeout=7200)), "")
        got["accept"] = (parse(run_split("native", g1_accept, timeout=7200)), "")
        if "html" in checks and (only is None or "html" in only):
            from html_render_check import check as check_html
            got["html"] = captured(check_html)
        if "web_security" in checks and (only is None or "data" in only):
            from web_security_check import check as check_web_security
            got["web_security"] = captured(check_web_security)
    elif lane == "optional" and "optional" in checks and (only is None or "optional" in only or "d815" in only):
        got["optional"] = captured(lambda: optional_layer_cases(ROOT, os.path.join(ROOT, "tests/cases/runtime/optional_layers.json")))
    elif lane == "output" and "output" in checks and (only is None or "output" in only):
        from output_check import check as check_output
        got["output"] = captured(check_output)
    elif lane == "config" and "config" in checks and (only is None or "config" in only):
        # Config.load's real layers and the secret canaries on the interpreter, the VM and native code (R8, R9; X-905)
        from config_check import check as check_config
        got["config"] = captured(check_config)
    elif lane == "data" and "data_review" in checks and (only is None or "data" in only):
        from data_review_check import check as check_data_review
        got["data_review"] = captured(check_data_review)
    elif lane == "parallel" and "parallel" in checks and (only is None or "parallel" in only or "meet_" in only):
        from parallel_check import check as check_parallel
        got["parallel"] = captured(check_parallel)
    return got


def main(argv):
    import parallel
    j, k = shard(argv)
    checks = dealt(CHECKS, j, k)
    only = argv[argv.index("--only") + 1] if "--only" in argv else None
    interp = {r["path"]: r for r in json.load(open(os.path.join(ROOT, "conformance", "execution", "results.json"), encoding="utf-8"))["results"]}
    # `--core`: every core-stage whole program (DEL-39), not only the G1 subset
    core = "--core" in argv
    excluded = {"kit", "package"} if core else g1_subset("native")
    results = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    accept = sorted({r["path"] for r in results if r["path"].endswith(".ft") and r["verdict"] == "accept" and r.get("status") in ("PASS", "INFO") and "statements" not in (r.get("detail") or "")})
    execs = sorted(interp)
    if only:
        execs = [p for p in execs if only in p]
        accept = [p for p in accept if only in p]

    def g1(p):
        src = open(os.path.join(ROOT, p), encoding="utf-8").read()
        return not (set(features(src)) & excluded), src

    def standalone(p):
        """A program whose imports are all core-library modules (a fragment importing an absent package cannot be built)."""
        src = open(os.path.join(ROOT, p), encoding="utf-8").read()
        return all(m.startswith("fortis.") and m.split(".")[1] in ("prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex") for m in re.findall(r"^import\s+([\w.]+)", src, re.M))
    rows = []
    g1_exec = []
    for p in execs:
        ok, src = g1(p)
        # R3: checked data programs are required alongside the historical G1 subset.
        if ok or data_execute(src) or audit_execute(src):
            g1_exec.append(p)
    g1_exec = dealt(g1_exec, j, k)
    # library differential (X-119): programs using a library function with a hand-written native body are built
    # again with the bodies lowered from library/fortis, and both builds must print the same
    uses = re.compile(r"\.(map|filter|countWhere|reversed|concat)\(|\bsorted\(")
    diff = [p for p in g1_exec if uses.search(open(os.path.join(ROOT, p), encoding="utf-8").read())]
    # accepted programs of the G1 subset lower and build
    g1_accept = dealt([p for p in accept if p not in interp and g1(p)[0] and standalone(p)], j, k)
    lanes = {}
    for got in parallel.run_all(run_lane, [(lane, only, g1_exec, diff, g1_accept, checks) for lane in LANES], parallel.jobs(argv), processes=True):
        lanes.update(got)
    out = lanes["out"][0]
    kinds = ("runtime-failure", "defect", "observation-frame", "observation-event", "test-result", "buffer-overflow")
    for p in g1_exec:
        r = interp[p]
        n = out.get(p, {"observed": "missing", "records": []})
        problems = ordered_record_problems(src_of(p), n["records"])
        if n["observed"] != r["observed"] and not native_defect_consequence(r, n, os.path.join(ROOT, p)):
            problems.append(f"output: interpreter {r['observed']!r}, native {n['observed']!r}")
        key = lambda x: (x.get("kind"), str(x.get("code", x.get("class", x.get("status", "")))))
        problems.extend("interpreter " + p for p in timing_problems(r.get("reports", [])))
        problems.extend("native " + p for p in timing_problems(n["records"]))
        if observation_outcomes(r.get("reports", [])) != observation_outcomes(n["records"]):
            problems.append("observation activation/outcome differs")
        ir = [key(x) for x in r.get("reports", []) if x.get("kind") in kinds and x.get("kind") != "buffer-overflow"]
        nr = [key(x) for x in n["records"] if x.get("kind") in kinds and x.get("kind") != "buffer-overflow"]
        if audits(r.get("reports", [])) != audits(n["records"]):
            problems.append(f"audit records: interpreter {audits(r.get('reports', []))}, native {audits(n['records'])}")
        if ir != nr and n["observed"] == r["observed"]:
            problems.append(f"records: interpreter {ir[:6]}, native {nr[:6]}")
        if "// failure-records: exact" in src_of(p) and failures(r.get("reports", [])) != failures(n["records"]):
            problems.append(f"whole failures: interpreter {failures(r.get('reports', []))}, native {failures(n['records'])}")
        # the executor's schedule: a fixture that fixes one (`execute-trace`) gets the same trace natively (12.3)
        want = re.search(r"^//\s*execute-trace:\s*(.*)$", src_of(p), re.M)
        if want and not problems:
            got = "|".join(next((x.get("events", []) for x in n["records"] if x.get("kind") == "executor-trace"), []))
            expected = want.group(1).strip()
            # a native defect aborts the process (10.8): the trace stops where the defect is raised
            aborted = (n["observed"] or "").rpartition("|")[2].startswith("defect:") and expected.startswith(got)
            if got != expected and not aborted:
                problems.append(f"trace: expected {expected!r}, native {got!r}")
        if n["observed"] == r["observed"] and "rustc=generated_checked" not in n.get("evidence", ""):
            problems.append(f"evidence: rustc acceptance not recorded as generated_checked ({n.get('evidence', '')!r})")
        rows.append({"path": p, "kind": "execute", "agree": not problems, "problems": problems, "audit": n.get("audit", ""), "evidence": n.get("evidence", "")})
    lowered = lanes["lowered"][0]
    for p in diff:
        a, b = out.get(p, {}).get("observed"), lowered.get(p, {}).get("observed")
        rows.append({"path": p, "kind": "library", "agree": a == b and a is not None, "problems": [] if a == b else [f"hand-written bodies {a!r}, lowered bodies {b!r}"], "audit": lowered.get(p, {}).get("audit", "")})
    acc = lanes["accept"][0]
    for p in g1_accept:
        o = acc.get(p, {}).get("observed") or ""
        bad = o.startswith(("unlowered", "build-error", "unbuilt", "refused", "missing", "run-error"))
        ev = acc.get(p, {}).get("evidence", "")
        problems = [o] if bad else ([] if "rustc=generated_checked" in ev and "proved" not in ev else [f"evidence: {ev!r}"])
        rows.append({"path": p, "kind": "accept", "agree": not problems, "problems": problems, "audit": acc.get(p, {}).get("audit", ""), "evidence": ev})
    if "html" in lanes:
        rendered, text = lanes["html"]
        sys.stdout.write(text)
        rows.extend(rendered)
        print(f"HTML rendering: {len(rendered)} cases, {sum(x['agree'] for x in rendered)} agree on interpreter, VM and native bytes")
    if "optional" in lanes:
        shared, text = lanes["optional"]
        sys.stdout.write(text)
        rows.extend(shared)
        print(f"shared optional layers: {len(shared)} cases, {sum(x['agree'] for x in shared)} match the LR oracle")
    for check in ("output", "config", "data_review", "web_security", "parallel"):
        if check in lanes:
            found, text = lanes[check]
            sys.stdout.write(text)
            rows.extend(found)
    for x in rows:
        if not x["agree"] and ("-v" in argv or True):
            print(f"DISAGREE {x['kind']} {x['path']}")
            for pr in x["problems"]:
                print(f"      {pr[:400]}")
    ex = [x for x in rows if x["kind"] == "execute"]
    ac = [x for x in rows if x["kind"] == "accept"]
    label = "core-stage" if core else "G1"
    print(f"\n{label} execute fixtures: {len(ex)}, {sum(x['agree'] for x in ex)} agree with the interpreter")
    print(f"{label} accepted programs: {len(ac)}, {sum(x['agree'] for x in ac)} lower and build")
    built = [x for x in rows if x["kind"] in ("execute", "accept")]
    print(f"evidence: {sum('rustc=generated_checked' in x.get('evidence', '') for x in built)} of {len(built)} builds record rustc acceptance as generated_checked, {sum('proved' in x.get('evidence', '') for x in built)} claim proved")
    lb = [x for x in rows if x["kind"] == "library"]
    print(f"library differential: {len(lb)} programs, {sum(x['agree'] for x in lb)} print the same with hand-written and lowered library bodies")
    unattributed = sum(1 for x in rows if "unattributed 0" not in x["audit"] and x["audit"])
    boxed = sum(1 for x in rows if x["audit"] and "boxed closures 0" not in x["audit"])
    print(f"audit: {unattributed} programs with unattributed clones, {boxed} with boxed closures")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build", "native-prod"), exist_ok=True)
        json.dump({"rows": rows}, open(os.path.join(ROOT, "build", "native-prod", ("results-core" if core else "results") + (f"-{j}of{k}" if k > 1 else "") + ".json"), "w", encoding="utf-8", newline=""), indent=1)
    return 0 if all(x["agree"] for x in rows) else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
