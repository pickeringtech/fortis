"""DEL-03 checks: schema validity of every record of a run, class inventory by identity against
Programme 7.1 (when the Delivery Programme, a maintainers' planning file, is in the checkout), one positive
golden and one negative record per class present, two renderings carrying the same set, corrections that
apply and make the pinned fixture pass, and the short form (`check --format json --short`, X-1374): for every record
`fortisc check` gives on every fixture of the corpus (as the frontend step checks them: the module fixtures, the
packages and the corrections), its short line is the reference's `diagnostics.to_short_line` of the full record, byte
for byte, and the defaults the schema publishes fill it back to the full record.
`--regenerate` rewrites the golden records from the pinned fixtures."""
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import diagnostics  # noqa: E402
import parser       # noqa: E402
import run          # noqa: E402
import diagnose     # noqa: E402
import planning     # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
GOLDEN = os.path.join(ROOT, "conformance", "diagnostics", "golden")
NEGATIVE = os.path.join(ROOT, "conformance", "diagnostics", "negative")
PINNED = {   # code -> fixture that produces exactly one record of that code
    "E-SYN-010": "conformance/programs/html_b2_reject_fence.ft",
    "E-SYN-011": "conformance/programs/html_b2_reject_margin.ft",
    "E-SYN-012": "conformance/programs/html_b2_reject_info.ft",
    "E-SYN-013": "conformance/programs/html_b2_reject_hole.ft",
    "E-SYN-000": "conformance/programs/syntax_missing_return_type.ft",
    "E-SYN-001": "conformance/programs/syntax_semicolon.ft",
    "E-SYN-002": "conformance/programs/syntax_keyword_field.ft",  # one keyword, one record (D-2975)
    "E-SYN-004": "conformance/programs/syntax_logical_then_coalesce.ft",
    "E-SYN-014": "conformance/programs/head_bad_order.ft",
}


def programme_classes():
    """The class inventory of Programme 7.1, or None in a checkout without the Delivery Programme."""
    dp = planning.optional(planning.PROGRAMME, "diagnostics", "the class inventory against Programme 7.1")
    if not dp:
        return None
    t = open(dp, encoding="utf-8").read()
    sec = t[t.index("### 7.1"):t.index("### 7.2")]
    return [r.split("|")[1].strip() for r in sec.splitlines() if r.startswith("| ") and not r.startswith("| Class") and not r.startswith("|---")]


def apply_edits(src, edits):
    lines = src.split("\n")
    for e in sorted(edits, key=lambda e: (e["line"], e["column"]), reverse=True):
        end = e.get("end_line", e["line"])          # an edit may end on a later line: one that removes a line does
        lines[e["line"] - 1:end] = (lines[e["line"] - 1][:e["column"] - 1] + e["replacement"] + lines[end - 1][e["end_column"] - 1:]).split("\n")
    return "\n".join(lines)


def corpus_paths():
    """Every fixture of the corpus as the frontend step gives them to `fortisc check` (frontend_check.py `main`): the
    module fixtures the syntax runner passed, the packages with an expectation, and the corrections."""
    syntax = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    paths = [r["path"] for r in syntax
             if r["verdict"] != "illustrative" and "statements" not in (r.get("detail") or "") and r["status"] in ("PASS", "INFO")]
    pkg_dir = os.path.join(ROOT, "conformance", "packages")
    paths += [f"conformance/packages/{d}" for d in sorted(os.listdir(pkg_dir)) if os.path.exists(os.path.join(pkg_dir, d, "expect.json"))]
    cor_dir = os.path.join(ROOT, "conformance", "corrections")
    paths += sorted(f"conformance/corrections/{f}" for f in os.listdir(cor_dir) if f.endswith(".ft")) if os.path.isdir(cor_dir) else []
    return paths


def batch_lines(paths, short):
    """`fortisc check --json [--short] PATHS`'s record lines, by operand (fortisc echoes each as `=== PATH`)."""
    import hostcmd
    fortisc = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
    r = subprocess.run([fortisc, "check", "--json"] + (["--short"] if short else []) + paths, capture_output=True, text=True,
                       cwd=ROOT, timeout=3600, encoding="utf-8")
    out, cur = {}, None
    for line in r.stdout.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            out[cur] = []
        elif line.startswith("{") and cur is not None:
            out[cur].append(line)
    return out


def short_problems(argv):
    """The short form over every record the corpus gives (X-1374): (problems, records, records shortened, fields left
    out)."""
    import parallel
    paths = corpus_paths()
    parts = max(1, parallel.jobs(argv))
    n = -(-len(paths) // parts)
    shares = [paths[i:i + n] for i in range(0, len(paths), n)]
    full, short = {}, {}
    for got in parallel.run_all(lambda share: (batch_lines(share, False), batch_lines(share, True)), shares, parts):
        full.update(got[0])
        short.update(got[1])
    problems, records, shortened, dropped = [], 0, 0, 0
    if sorted(full) != sorted(paths) or sorted(short) != sorted(paths):
        problems.append(f"fortisc check --json answered {len(full)} and with --short {len(short)} of {len(paths)} fixtures")
    for path in paths:
        lines, short_lines = full.get(path, []), short.get(path, [])
        if len(lines) != len(short_lines):
            problems.append(f"{path}: {len(lines)} records, {len(short_lines)} short ones")
            continue
        for line, short_line in zip(lines, short_lines):
            record, brief = json.loads(line), json.loads(short_line)
            records += 1
            if short_line != diagnostics.to_short_line(record):
                problems.append(f"{path}: fortisc's short line is not the reference's: {short_line}")
            if diagnostics.filled(brief) != record:
                problems.append(f"{path}: the short record filled from the schema is not the record: {short_line}")
            if line != diagnostics.to_json_line(record):
                problems.append(f"{path}: fortisc's line is not the reference's compact line: {line}")
            gone = len(line) - len(short_line)
            shortened += gone > 0
            dropped += sum(1 for _ in leaves(record)) - sum(1 for _ in leaves(brief))
    return problems, records, shortened, dropped


def leaves(value, path=""):
    """Each field of a record at every depth (`fields` counted by its own fields)."""
    if isinstance(value, dict):
        for k, v in value.items():
            if isinstance(v, dict) and v:
                yield from leaves(v, f"{path}.{k}")
            else:
                yield f"{path}.{k}"


def main(argv):
    errors = []
    rec = parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
    # 1. class inventory by identity
    classes = programme_classes()
    ours = [c["name"] for c in diagnostics.CLASSES]
    if classes is not None and classes != ours:
        errors.append(f"class inventory differs from Programme 7.1: {set(classes) ^ set(ours)}")
    # 2. produce records for the pinned fixtures; compare or regenerate goldens
    os.makedirs(GOLDEN, exist_ok=True)
    produced = {}
    for code, path in PINNED.items():
        recs = [r for r in diagnose.diagnose(rec, os.path.join(ROOT, path)) if r["code"] == code]
        if len(recs) != 1:
            errors.append(f"{path} produced {len(recs)} records of {code}, expected 1")
            continue
        produced[code] = recs[0]
        for e in diagnostics.validate(recs[0]):
            errors.append(f"{code} record invalid: {e}")
        gpath = os.path.join(GOLDEN, code + ".json")
        if "--regenerate" in argv or not os.path.exists(gpath):
            json.dump(recs[0], open(gpath, "w", encoding="utf-8", newline=""), indent=2, sort_keys=True)
            open(os.path.join(GOLDEN, code + ".txt"), "w", encoding="utf-8", newline="").write(diagnostics.render_text(recs[0]) + "\n")
        golden = json.load(open(gpath, encoding="utf-8"))
        if golden != recs[0]:
            errors.append(f"{code}: produced record differs from golden (regenerate deliberately with --regenerate)")
        if open(os.path.join(GOLDEN, code + ".txt"), encoding="utf-8").read().rstrip("\n") != diagnostics.render_text(recs[0]):
            errors.append(f"{code}: text rendering differs from golden")
    # 3. every record of the whole run validates
    jl = os.path.join(ROOT, "conformance", "diagnostics.jsonl")
    n = 0
    if os.path.exists(jl):
        for line in open(jl, encoding="utf-8"):
            r = json.loads(line)
            n += 1
            for e in diagnostics.validate(r):
                errors.append(f"run record {r.get('code')} at {r.get('file')}:{r.get('line')}: {e}")
    # 4. negatives: one per class, missing one mandatory field, must be rejected
    os.makedirs(NEGATIVE, exist_ok=True)
    for c in diagnostics.CLASSES:
        code = c["prefixes"][0] if c["prefixes"][0].count("-") == 2 else c["prefixes"][0] + "-001"
        fields = {f: f"<{f}>" for f in c["fields"][1:]}      # the first mandatory field is omitted
        neg = diagnostics.make(code, "negative record", "LANG-00-00", "x.ft", 1, 1, fields)
        neg["rule"] = "-"
        npath = os.path.join(NEGATIVE, c["name"].replace(" ", "_") + ".json")
        if "--regenerate" in argv or not os.path.exists(npath):
            json.dump(neg, open(npath, "w", encoding="utf-8", newline=""), indent=2, sort_keys=True)
        if not diagnostics.validate(json.load(open(npath, encoding="utf-8"))):
            errors.append(f"negative record for class {c['name']} was accepted")
        pos = diagnostics.make(code, "positive record", "LANG-00-00", "x.ft", 1, 1, {f: f"<{f}>" for f in c["fields"]})
        pos["rule"] = "-"
        if diagnostics.validate(pos):
            errors.append(f"positive record for class {c['name']} rejected: {diagnostics.validate(pos)}")
    # 5. two renderings carry the same set (code, file, line, column)
    recs = list(produced.values())
    text_set = set(re.findall(r"^(\S+):(\d+):(\d+): \S+ (\S+) ", "\n".join(diagnostics.render_text(r) for r in recs), re.M))
    json_set = {(r["file"], str(r["line"]), str(r["column"]), r["code"]) for r in recs}
    if text_set != json_set:
        errors.append("text and JSON renderings carry different (file, line, column, code) sets")
    tty = subprocess.run([sys.executable, "-I", os.path.join(ROOT, "conformance", "tools", "diagnose.py"), PINNED["E-SYN-001"]], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout
    if not tty.startswith("{"):
        errors.append("diagnose.py on a pipe did not emit JSON lines")
    # 6. corrections apply and the pinned fixture then passes
    applied = 0
    for code, r in produced.items():
        if "correction" not in r:
            continue
        src = open(os.path.join(ROOT, PINNED[code]), encoding="utf-8").read()
        fixed = apply_edits(src, r["correction"]["edits"])
        ok, why, *_ = run.try_parse(rec, fixed)
        if not ok:
            errors.append(f"{code}: applying the correction does not make {PINNED[code]} parse: {why}")
        else:
            applied += 1
    # 7. the short form over every record the corpus gives (X-1374), and over the whole run's records
    if os.path.exists(jl):
        for line in open(jl, encoding="utf-8"):
            r = json.loads(line)
            if diagnostics.filled(diagnostics.short(r)) != r:
                errors.append(f"run record {r.get('code')} at {r.get('file')}:{r.get('line')}: its short form does not fill back to it")
    problems, short_records, shortened, dropped = short_problems(argv)
    errors.extend(problems[:50])
    match = "not checked" if classes is None else classes == ours
    print(f"classes: {len(ours) if classes is None else len(classes)} (identity match: {match}); golden records: {len(produced)}; run records validated: {n}; negatives rejected: {len(diagnostics.CLASSES)}; corrections applied and re-checked: {applied}")
    print(f"short form: {short_records} records of the corpus from fortisc check, {shortened} shortened, {dropped} fields left out; "
          f"each short line the reference's and filled back to its record: {not problems}")
    if errors:
        print("ERRORS:")
        for e in errors:
            print(" -", e)
        return 1
    print("diagnostics check: OK")
    return 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
