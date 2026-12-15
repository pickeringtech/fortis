"""The documentation model over its corpus (P16, P15; X-1411; LANG-03-07, LANG-03-08).

`python3 -I conformance/tools/doc_check.py [--json] [--regenerate]`

Each case of conformance/doc is a package directory, or a directory holding one `.ft` file in no package (the case is
then that file). For every case this checks:

1. `fortisc doc --model CASE`, run from the repository root with CASE relative to it, prints `expect.jsonl` exactly and
   exits 0; a case with `strict.jsonl` also with `--lint-level strict`, and one with `private.jsonl` with `--private`. A
   case with `refused.jsonl` does not check: the command prints `fortisc check`'s error records there and exits 1;
2. every model line is valid against reference/schemas/doc.schema.json (`diagnostics.schema_errors`, the vocabulary
   the published record contracts use), and every other line is an `E-DOC` record valid against the diagnostic schema:
   class Documentation, a warning, rule PROG-PRD-24;
3. the model's order and links: one `doc-package` first, naming the modules in the order their `doc-module` records
   come; each module's entries after it; the records last, sorted by file, line and column; every reference whose
   target is an entry names an entry of the same model; a text's references in the order of their spans;
4. `fortisc view --card NAME CASE --json` prints, for every function's and type's entry of the `--private` model, its
   card as the entry holds it, with `kind` `card`; and its text form names the declaration;
5. both checkers give the case the same records (`fortis check`, the reference, and `fortisc check`), and none is an
   `E-DOC` record: no checker reads documentation (LR 3.7, the owner's decision of 9 December).

Then each invalid invocation (`INVALID`) exits 2. `--regenerate` writes the expectation files from `fortisc`'s output.
"""
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import diagnostics  # noqa: E402
import hostcmd  # noqa: E402

FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
CORPUS = os.path.join(ROOT, "conformance", "doc")
SCHEMA = json.load(open(os.path.join(ROOT, "reference", "schemas", "doc.schema.json"), encoding="utf-8"))
RUNS = (("expect.jsonl", []), ("strict.jsonl", ["--lint-level", "strict"]), ("private.jsonl", ["--private"]))
# invocations `fortisc doc` refuses with status 2: the arguments after `doc`, `{case}` naming the drift case
INVALID = [
    ["{case}"],
    ["--model", "{case}/missing"],
    ["--model", "{case}", "{case}"],
    ["--model", "{case}", "--lint-level", "loud"],
    ["--model", "{case}", "--bogus"],
    ["--model", "conformance/doc"],
]


def rel(path):
    return os.path.relpath(path, ROOT).replace(os.sep, "/")


def run(args):
    r = subprocess.run([FORTISC] + args, capture_output=True, text=True, cwd=ROOT, timeout=600, encoding="utf-8")
    return r.stdout, r.returncode


def cases():
    out = []
    for name in sorted(os.listdir(CORPUS)):
        d = os.path.join(CORPUS, name)
        if not os.path.isdir(d):
            continue
        if os.path.exists(os.path.join(d, "project.yaml")):
            out.append((name, rel(d)))
            continue
        files = sorted(f for f in os.listdir(d) if f.endswith(".ft"))
        if len(files) == 1:
            out.append((name, rel(os.path.join(d, files[0]))))
            continue
        # a package beside the dependencies it finds in its directory (`pricing@1.0.0`, LR 4.1)
        for sub in sorted(os.listdir(d)):
            if "@" not in sub and os.path.exists(os.path.join(d, sub, "project.yaml")):
                out.append((f"{name}/{sub}", rel(os.path.join(d, sub))))
    return out


def model_problems(lines):
    """What is wrong with one model's lines (checks 2 and 3)."""
    problems = []
    recs = [json.loads(line) for line in lines if line.strip()]
    kinds = [r.get("kind") for r in recs]
    if not recs or kinds[0] != "doc-package" or kinds.count("doc-package") != 1:
        return ["the model does not begin with its one doc-package record"]
    entries = {r["declaration"] for r in recs if r.get("kind") == "doc-entry"}
    modules, seen_record, current = [], False, None
    for r in recs:
        kind = r.get("kind")
        if kind is None:
            seen_record = True
            errs = diagnostics.validate(r)
            if errs or r.get("class") != "Documentation" or r.get("severity") != "warning" or r.get("rule") != "PROG-PRD-24":
                problems.append(f"record {r.get('code')} at {r.get('line')}: {errs or 'not a Documentation warning citing PROG-PRD-24'}")
            continue
        errs = diagnostics.schema_errors(r, SCHEMA)
        if errs:
            problems.append(f"{kind} {r.get('declaration', r.get('module', ''))}: {errs[:3]}")
        if seen_record:
            problems.append(f"{kind} after a record: the records come last")
        if kind == "doc-module":
            modules.append(r["module"])
            current = r["module"]
        if kind == "doc-entry" and r.get("module") != current:
            problems.append(f"entry {r['declaration']} is not under its module")
        for holder in ([r.get("doc")] if kind in ("doc-module", "doc-entry") else []):
            if not holder:
                continue
            spans = [x["span"] for x in holder["references"]]
            if spans != sorted(spans) or len(set(spans)) != len(spans):
                problems.append(f"{r.get('declaration', r.get('module'))}: references out of span order {spans}")
            for x in holder["references"]:
                t = x.get("target") or {}
                if t.get("kind") == "declaration" and t.get("entry") and t.get("declaration") not in entries:
                    problems.append(f"{r.get('declaration', r.get('module'))}: `{x['text']}` links {t['declaration']}, which is no entry")
    if recs[0].get("modules") != modules:
        problems.append(f"doc-package names {recs[0].get('modules')} but the modules are {modules}")
    records = [r for r in recs if r.get("kind") is None]
    order = [(r["file"], r["line"], r["column"]) for r in records]
    if order != sorted(order):
        problems.append("the records are not sorted by file, line and column")
    return problems


def card_problems(case, lines):
    """Check 4 over the `--private` model's lines."""
    problems = []
    for line in lines:
        e = json.loads(line)
        if e.get("kind") != "doc-entry" or not e.get("card"):
            continue
        name = e["name"] if e["member_of"] is None else f"{e['member_of']}.{e['name']}"
        out, status = run(["view", "--card", name, case, "--json"])
        cards = [json.loads(x) for x in out.splitlines() if x.startswith("{")]
        want = dict(e["card"], kind="card")
        if status != 0 or want not in cards:
            problems.append(f"view --card {name}: status {status}, {len(cards)} cards, none is its entry's")
        text, status = run(["view", "--card", name, case, "--format", "text"])
        if status != 0 or e["declaration"] not in text:
            problems.append(f"view --card {name} (text): status {status}")
    return problems


def checker_problems(case):
    """Check 5: the reference and the production checker agree on the case, and neither reports documentation."""
    rust, _ = run(["check", "--json", case])
    r = subprocess.run([sys.executable, "-I", os.path.join(ROOT, "bin", "fortis"), "check", case, "--format", "json"],
                       capture_output=True, text=True, cwd=ROOT, timeout=600, encoding="utf-8")
    keep = lambda text: sorted(line for line in text.splitlines() if line.startswith("{"))  # noqa: E731
    problems = []
    if keep(rust) != keep(r.stdout):
        problems.append(f"the checkers differ: fortisc {len(keep(rust))} records, fortis {len(keep(r.stdout))}")
    if any('"E-DOC-' in line for line in keep(rust) + keep(r.stdout)):
        problems.append("a checker reports documentation")
    return problems


def main(argv):
    regenerate = "--regenerate" in argv
    report = {"cases": 0, "runs": 0, "records": 0, "cards": 0, "invalid": 0, "problems": []}
    problems = report["problems"]
    for name, case in cases():
        report["cases"] += 1
        d = os.path.join(CORPUS, name)
        refused = os.path.join(d, "refused.jsonl")
        if os.path.exists(refused):
            out, status = run(["doc", "--model", case])
            if regenerate:
                open(refused, "w", encoding="utf-8", newline="").write(out)
            elif out != open(refused, encoding="utf-8").read():
                problems.append(f"{name}: the refusal's records differ from refused.jsonl")
            if status != 1 or any(json.loads(x).get("severity") != "error" for x in out.splitlines() if x.strip()):
                problems.append(f"{name}: a case that does not check exits {status}, not 1 with check's error records")
            report["runs"] += 1
            continue
        private_lines = None
        for expect, extra in RUNS:
            path = os.path.join(d, expect)
            if expect != "expect.jsonl" and not os.path.exists(path):
                continue
            out, status = run(["doc", "--model", case] + extra)
            report["runs"] += 1
            if regenerate:
                open(path, "w", encoding="utf-8", newline="").write(out)
            elif not os.path.exists(path) or out != open(path, encoding="utf-8").read():
                problems.append(f"{name}: `fortisc doc --model {case} {' '.join(extra)}` differs from {expect}")
            if status != 0:
                problems.append(f"{name} {expect}: exit status {status}")
            lines = out.splitlines()
            problems.extend(f"{name} {expect}: {p}" for p in model_problems(lines))
            report["records"] += sum(1 for x in lines if x.strip() and "kind" not in json.loads(x))
            if extra == ["--private"]:
                private_lines = lines
        if private_lines is None:
            private_lines, _ = run(["doc", "--model", case, "--private"])
            private_lines = private_lines.splitlines()
        found = card_problems(case, private_lines)
        report["cards"] += sum(1 for x in private_lines if '"card":{' in x)
        problems.extend(f"{name}: {p}" for p in found)
        problems.extend(f"{name}: {p}" for p in checker_problems(case))
    drift = "conformance/doc/drift"
    for args in INVALID:
        _, status = run(["doc"] + [a.replace("{case}", drift) for a in args])
        report["invalid"] += 1
        if status != 2:
            problems.append(f"`fortisc doc {' '.join(args)}` exits {status}, not 2")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump(report, open(os.path.join(ROOT, "build", "doc.json"), "w", encoding="utf-8", newline=""), indent=1)
    for p in problems:
        print(f"FAIL {p}")
    print(f"doc: {report['cases']} cases, {report['runs']} model runs, {report['records']} E-DOC records, {report['cards']} cards checked against view --card, {report['invalid']} invalid invocations; {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
