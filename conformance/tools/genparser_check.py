"""DEL-02 runner: the generated parser against the recogniser on every fixture (agreement on
accept/reject, and on the tree itself where both accept: the generated parser derives exactly the recogniser's
tree, so a checker can run on either), the ambiguity corpus (exactly one parse: no undocumented fallback, recogniser agrees),
and the pinned timing run (warm process, median of 20 parses per fixture, 50 ms budget;
fixtures listed by hash). Timing is recorded but only judged when FORTIS_PARSER_TIMING=1,
for the quiet-machine v1.0 release check (X-149, X-678). Writes conformance/generated/check.json.
The fixtures are judged, and timed, in worker processes, `--jobs N` at once (by default the gate's FORTIS_JOBS, else
every core; conformance/tools/parallel.py), rows in fixture order; a judged timing run times them in this process alone."""
import hashlib
import json
import os
import platform
import statistics
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "conformance", "generated"))
import lexer      # noqa: E402
import parser     # noqa: E402
import fortis_parser  # noqa: E402

AMB = os.path.join(ROOT, "conformance", "ambiguity")


def gen_parse(toks, start):
    p = fortis_parser.FortisParser(toks)
    try:
        p.tree = p.parse(start)
        return True, p, ""
    except fortis_parser.ParseError as e:
        return False, p, str(e)


def shape(t):
    """A tree as nested tuples of rule names and (kind, text, line, col) tokens."""
    if isinstance(t, lexer.Token):
        return (t.kind, t.text, t.line, t.col)
    return (t[0], tuple(shape(c) for c in t[1]))


_REC = []


def grammar():
    """The recogniser, loaded once in a process: before the workers fork, so that they share it."""
    if not _REC:
        _REC.append(parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf")))
    return _REC[0]


def agreement(r):
    """One fixture's agreement row, or None when it does not lex (a worker's case)."""
    rec = grammar()
    src = open(os.path.join(ROOT, r["path"]), encoding="utf-8").read()
    start = "block" if "statements" in (r.get("detail") or "") else "module"
    text = src if start == "module" else "{ " + src + "\n}\n"
    try:
        toks = lexer.lex(text)
    except lexer.LexError:
        return None
    try:
        rec.recognise(toks, start)
        ref_ok = True
    except parser.ParseFailure:
        ref_ok = False
    gen_ok, p, why = gen_parse(toks, start)
    agree = ref_ok == gen_ok
    same_tree = None
    if ref_ok and gen_ok and start == "module":
        same_tree = shape(rec.parse_written(lexer.lex(text), start)) == shape(p.tree)
    return {"id": r["id"], "sha256": hashlib.sha256(src.encode()).hexdigest(), "recogniser": ref_ok, "generated": gen_ok, "fallbacks": p.fallbacks, "ordered": p.ordered, "agree": agree, "same_tree": same_tree, "why": why[:100]}


def timing(case):
    """One fixture's timing row (the median and 95th percentile of 20 parses by the generated parser, warm) and the
    median unrounded, which the budget judges."""
    row, sr = case
    src = open(os.path.join(ROOT, sr["path"]), encoding="utf-8").read()
    start = "block" if "statements" in (sr.get("detail") or "") else "module"
    text = src if start == "module" else "{ " + src + "\n}\n"
    toks = lexer.lex(text)
    gen_parse(toks, start)
    samples = []
    for _ in range(20):
        t0 = time.perf_counter()
        gen_parse(toks, start)
        samples.append((time.perf_counter() - t0) * 1000)
    med = statistics.median(samples)
    return {"id": row["id"], "sha256": row["sha256"], "tokens": len(toks), "median_ms": round(med, 2), "p95_ms": round(sorted(samples)[18], 2)}, med


def main(argv):
    import parallel
    enforce_timing = os.environ.get("FORTIS_PARSER_TIMING") == "1"
    rec = grammar()
    syntax = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    out = {"agreement": [], "ambiguity": [], "timing": [], "timing_enforced": enforce_timing,
           "timing_budget_ms": 50, "platform": platform.platform(), "python": platform.python_version()}
    disagreements = tree_diffs = trees = 0
    # the fixtures' agreement in worker processes (`--jobs N`, by default the gate's FORTIS_JOBS), rows in order
    jobs = parallel.jobs(argv)
    for row in parallel.run_all(agreement, syntax, jobs, processes=True):
        if row is None:
            continue
        if row["same_tree"] is not None:
            trees += 1
            tree_diffs += not row["same_tree"]
            if not row["same_tree"]:
                print(f"TREE DIFFERS {row['id']}")
        disagreements += not row["agree"]
        out["agreement"].append(row)
        if not row["agree"]:
            print(f"DISAGREE {row['id']}: recogniser {row['recogniser']}, generated {row['generated']} {row['why'][:90]}")
    print(f"agreement: {len(out['agreement'])} fixtures, {disagreements} disagreements; trees: {trees} compared, {tree_diffs} different")
    # ambiguity corpus
    amb_fail = 0
    for f in sorted(os.listdir(AMB)) if os.path.isdir(AMB) else []:
        if not f.endswith(".ft"):
            continue
        src = open(os.path.join(AMB, f), encoding="utf-8").read()
        toks = lexer.lex(src)
        try:
            rec.recognise(toks, "module")
            ref_ok = True
        except parser.ParseFailure as e:
            ref_ok = False
        gen_ok, p, why = gen_parse(toks, "module")
        ok = ref_ok and gen_ok and p.fallbacks == 0
        amb_fail += not ok
        out["ambiguity"].append({"file": f, "sha256": hashlib.sha256(src.encode()).hexdigest(), "recogniser": ref_ok, "generated": gen_ok, "fallbacks": p.fallbacks, "ordered": p.ordered, "ok": ok})
        print(f"{'PASS' if ok else 'FAIL'} ambiguity/{f}: one parse (undocumented fallbacks {p.fallbacks}, documented ordered choices {p.ordered}){'' if gen_ok else ' ' + why[:80]}")
    print(f"ambiguity: {len(out['ambiguity'])} programs, {amb_fail} FAIL")
    # timing: warm process, median of 20; in worker processes too, unless the budget is judged (FORTIS_PARSER_TIMING=1,
    # the quiet-machine release check), when this process times every fixture alone, one after another
    first = {}
    for x in syntax:
        first.setdefault(x["id"], x)        # the first fixture of an id, as the search for it found it
    cases = [(r, first[r["id"]]) for r in out["agreement"] if r["generated"]]
    timed = parallel.run_all(timing, cases, 1 if enforce_timing else jobs, processes=True)
    out["timing"] = [row for row, _ in timed]
    worst = max([med for _, med in timed] + [0.0])
    slow = sum(med >= 50 for _, med in timed)
    print(f"timing: {len(out['timing'])} fixtures, slowest median {worst:.1f} ms, {slow} at or over 50 ms (conditions: warm process, median of 20, {out['platform']}, Python {out['python']})")
    print("timing budget: enforced" if enforce_timing else "timing budget: recorded only; FORTIS_PARSER_TIMING=1 judges it for v1.0 (X-149)")
    json.dump(out, open(os.path.join(ROOT, "conformance", "generated", "check.json"), "w", encoding="utf-8", newline=""), indent=1)
    return 1 if (disagreements or tree_diffs or amb_fail or (enforce_timing and slow)) else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
