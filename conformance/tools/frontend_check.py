"""The production frontend (compiler/, Rust) against the reference checker (checker/, Python): DEL-31 onwards.

Every module fixture of the corpus and every package fixture is checked by both; an observation is the set of
`code@line` records, each with its correction's edits (D-1895), restricted to the codes the reference judges
(checker/check.py CODES and PARTIAL; a syntax fixture is judged by the syntax runner's record). A package fixture whose expect.json pins its complete records
(`records`: file, line, column, code, message, candidates) must give exactly those in both checkers. A fixture's completing chunk is the latest completing chunk of the
rules its header `covers` and the codes it expects (the delivery plan's ownership table); `--slice DEL-13` selects
the fixtures complete by that chunk, which must agree exactly (DEL-31 criterion 1). Every other fixture is compared too
and reported, so later slices see what remains. The ownership table is a maintainers' planning file: in a checkout
without it, every fixture is in the slice, so every fixture must agree.

Also compared on every fixture: the declaration IR (checker/decl_ir.py against `fortisc decls`), the control-flow
graph of every block-bodied function (checker/cfg.py against `fortisc cfg`), the effect report's rows
(checker/effect_report.py against `fortisc effects --format json`, also on the pilot: R30), and the parse tree (the generated
Python parser and the recogniser against `fortisc parse`, the ambiguity corpus included); every frontend record is
validated against the DEL-03 schema (diagnostics.validate); `--binary` names another build of fortisc (the debug
build), whose observations must equal the release build's (PROG-VM-04).

`--shard J/K` (the gate's CI shards) checks the J-th of K parts: every K-th module fixture from the J-th, with its
declaration IR, CFGs, effect rows and parse tree, and every K-th correction, package and ambiguity fixture; part 1 also
compares the effect report on the pilot. The K parts together compare what one run compares, the other build's records
included. A part writes build/rust-frontend/results-JofK.json, and leaves the comparison of the two builds that a whole
run keeps for features_check.py (gate_results) to that check, which then makes it itself.

  python3 -I conformance/tools/frontend_check.py [--slice DEL-13] [--binary compiler/target/debug/fortisc] [--all] [--records-only] [--shard J/K]
  ... --binary BINARY --builds-only        only whether the two builds give the same records
Writes build/rust-frontend/results.json (fixture -> {reference, frontend, slice, agree}) and the summary."""
from __future__ import annotations

import ast
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
sys.path.insert(0, ROOT)
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
OUT = os.path.join(ROOT, "build", "rust-frontend", "results.json")


def canonical_tree_dump(text):
    """Compare token values, not equivalent Python repr spellings (D-727).

    Keep every node, token kind, indentation and source position. Only a valid
    quoted string is normalised; malformed dumps still fail the comparison.
    """
    lines = []
    for line in text.splitlines():
        match = re.fullmatch(r"(\s*[A-Z_]+ )(.+)( \d+:\d+)", line)
        if match:
            try:
                value = ast.literal_eval(match[2])
            except (SyntaxError, ValueError):
                pass
            else:
                if isinstance(value, str):
                    line = match[1] + repr(value) + match[3]
        lines.append(line)
    return "\n".join(lines)


def corrected(record):
    """The record's correction as both checkers must give it (D-1895): every edit's span and replacement, in order;
    the file a correction names and its kind's wording are not compared."""
    edits = (record.get("correction") or {}).get("edits") or []
    if not edits:
        return ""
    return " correction " + "; ".join(f"{e.get('line')}:{e.get('column')}-{e.get('end_line')}:{e.get('end_column')} {e.get('replacement')!r}" for e in edits)


def architecture_records(records):
    """Compare complete architecture fixture records, including the emitted file path."""
    return sorted(json.dumps(r, sort_keys=True) for r in records)


def chunk_num(c):
    """A core chunk's number; a kit chunk (`DEL-40s`) or none is in no numeric slice."""
    n = c.split("-")[1] if c and c.startswith("DEL-") else ""
    return int(n) if n.isdigit() else 999


def completing(src: str, codes, own) -> int:
    if own is None:
        return 0            # no ownership table: every fixture is in every slice
    m = re.search(r"^// covers: (.*)$", src, re.M)
    covers = re.findall(r"LANG-\d\d-\d\d", m.group(1)) if m else []
    owners = [own["rules"].get(r, {}).get("completes") for r in covers] + [own["diagnostics"].get(c) for c in codes]
    owners = [o for o in owners if o]
    return max((chunk_num(o) for o in owners), default=None) if owners else None


def rust_sections(cmd, paths, binary=None):
    """`fortisc <cmd>` output split at its `=== key` lines."""
    r = subprocess.run([binary or FORTISC, cmd] + paths, capture_output=True, text=True, cwd=ROOT, timeout=3600, encoding="utf-8")
    out, cur = {}, None
    for line in r.stdout.split("\n"):
        if line.startswith("=== "):
            cur = line[4:]
            out[cur] = []
        elif cur is not None:
            out[cur].append(line)
    return {k: "\n".join(v).rstrip("\n") for k, v in out.items()}


def rust_records(paths, binary=None, parts=1):
    """`fortisc check --json` over `paths`: each operand's records, by its `=== PATH` line. With `parts`, the operands
    are checked by that many runs at once, each over a consecutive share of them, and their records joined in the
    operands' order: fortisc checks each operand on its own, so the records are a single run's."""
    if parts > 1 and len(paths) > 1:
        import parallel
        n = -(-len(paths) // parts)
        out = {}
        for got in parallel.run_all(lambda share: rust_records(share, binary), [paths[i:i + n] for i in range(0, len(paths), n)], parts):
            out.update(got)
        return out
    out = {}
    r = subprocess.run([binary or FORTISC, "check", "--json"] + paths, capture_output=True, text=True, cwd=ROOT, timeout=3600, encoding="utf-8")
    cur = None
    for line in r.stdout.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            out[cur] = []
        elif line.startswith("{") and cur is not None:
            out[cur].append(json.loads(line))
    return out


def compare_builds(rust, other):
    """The release and another build's records over the same operands: the line that says how many differ, and which."""
    norm = lambda m: {k: sorted(json.dumps(x, sort_keys=True) for x in v) for k, v in m.items()}  # noqa: E731
    release, rebuilt = norm(rust), norm(other)
    differing = sorted(k for k in set(release) | set(rebuilt) if release.get(k) != rebuilt.get(k))
    return f"builds: {len(rust)} fixtures, {len(differing)} differ between the release and the other build", differing


def effect_rows(command, paths):
    """The effect report's rows (`effects --format json`, R30) of one run over `paths`, by file."""
    r = subprocess.run(command + paths, capture_output=True, text=True, cwd=ROOT, timeout=3600, encoding="utf-8")
    out = {}
    for line in r.stdout.splitlines():
        if line.startswith("{"):
            row = json.loads(line)
            if row.get("kind") == "effects":
                out.setdefault(row["file"], []).append(row)
    return out


# the codes of the syntax layer's records, which a syntax rejection is compared by (the source quotas' E-LIM-002 among them)
SYNTAX_CODES = ("E-SYN", "E-LIM")


def module_syntax(rec, src, path):
    """The reference checker's syntax records for a source, each `CODE@LINE` and its correction, in their order, as
    `fortis check` gives them: the module reading alone (run.py's `try_parse` from `module`), or None when the module
    parses. Every record, not only the first: a file reports each keyword used as a name (D-2975)."""
    import run
    saved, file = run.RECORDS[:], run.CURRENT_FILE[0]
    try:
        del run.RECORDS[:]
        run.CURRENT_FILE[0] = path
        ok = run.try_parse(rec, src, "module")[0]
        return None if ok or not run.RECORDS else [f"{r['code']}@{r['line']}{corrected(r)}" for r in run.RECORDS if r["code"].startswith(SYNTAX_CODES)]
    finally:
        run.RECORDS[:] = saved
        run.CURRENT_FILE[0] = file


# The reference side's work, one fixture at a time, in worker processes (conformance/tools/parallel.py): forked on
# Linux after `_setup`, so each worker inherits the grammar and the library; spawned elsewhere, where each worker sets
# them up on its first case. A case returns plain values, and main compares them with fortisc's, in fixture order.
_S = {}


def _setup():
    if not _S:
        import names
        import parser as fparser
        sys.path.insert(0, os.path.join(ROOT, "conformance", "generated"))
        from checker import check
        rec = fparser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
        _S.update(rec=rec, lib=names.Library(rec), judged=check.CODES | set(check.PARTIAL))
    return _S


def obs(records, syn=False):
    """A checker's observation: its `code@line` records, with their corrections, of the codes the reference judges."""
    judged = _setup()["judged"]
    keep = [x for x in records if x.get("code") and (x["code"] in judged or x["code"].startswith("E-INT") or x["code"].startswith("E-SYN") or syn)]
    return sorted({f"{x['code']}@{x.get('line')}{corrected(x)}" for x in keep})


def reference_case(case):
    """One case of the reference side: ("fixture", path, rejected by syntax, its first syntax record or None),
    ("correction", path), ("package", name) or ("deep", path, ambiguity)."""
    import names
    from checker import check
    s = _setup()
    rec, lib = s["rec"], s["lib"]
    kind = case[0]
    if kind == "fixture":
        _, path, syntax_reject, syn0 = case
        src = open(os.path.join(ROOT, path), encoding="utf-8").read()
        if syntax_reject:
            # the reference checker's own first syntax record: `fortis check` reads a file as a module (bin/fortis
            # `records_of`; X-1226), where the syntax runner reads a statement example as a function body (D-1731)
            return module_syntax(rec, src, path) or [f"{syn0['code']}@{syn0['line']}{corrected(syn0)}"]
        try:
            return obs(names.with_import_lints(False, lambda: check.check_source(lib, src, path)))
        except Exception as e:  # noqa: BLE001
            return [f"E-INT-000@1 {e!r}"[:80]]
    if kind == "correction":
        path = case[1]
        src = open(os.path.join(ROOT, path), encoding="utf-8").read()
        # a pinned correction may mend a module that does not parse (an error without its code; D-2360); its records
        # are compared as `obs` gives fortisc's, as a set in text order
        syntax = module_syntax(rec, src, path)
        return sorted(set(syntax)) if syntax else obs(names.with_import_lints(False, lambda: check.check_source(lib, src, path)))
    if kind == "package":
        import resolve
        pkg_dir = os.path.join(ROOT, "conformance", "packages")
        full = os.path.join(pkg_dir, case[1])
        try:
            ps = resolve.PackageSet(full, pkg_dir, rec)
            return names.with_import_lints(False, lambda: check.check_package(ps))
        except Exception as e:  # noqa: BLE001
            return [resolve.manifest_record(e, os.path.join(full, "project.yaml"))]
    return deep_case(case[1], case[2])


def deep_case(path, ambiguity):
    """The reference's parse tree (the recogniser's dump, and whether the generated parser's equals it), and for a
    module of the corpus its effect summaries, effect report rows, declaration IR and CFGs; None when the recogniser
    does not parse it."""
    import elaboration
    import lexer
    import fortis_parser
    import tree as treemod
    from checker import cfg as cfgmod
    from checker import check
    from checker import decl_ir
    from checker import effect_report
    from checker import effects as fxmod
    from checker import heads
    from checker.decls import DeclChecker
    s = _setup()
    rec, lib = s["rec"], s["lib"]

    def pydump(t, d, out):
        if isinstance(t, lexer.Token):
            out.append("  " * d + f"{t.kind} {t.text!r} {t.line}:{t.col}")
            return
        out.append("  " * d + t[0])
        for c in t[1]:
            pydump(c, d + 1, out)

    # the parse tree is the text as written (`fortisc parse`); the declarations, CFGs and effects are of the text
    # as fortisc checks it, its `application` head elaborated (Platform 2.3; fortis-di `source`)
    raw = open(os.path.join(ROOT, path), encoding="utf-8").read()
    src = heads.elaborate(raw, path).text
    try:
        written = rec.parse_written(lexer.lex(raw), "module")
        mt = rec.parse(lexer.lex(raw), "module")
    except Exception:  # noqa: BLE001
        return None
    lines = []
    pydump(written, 0, lines)
    gen = fortis_parser.FortisParser(lexer.lex(raw)).parse("module")
    glines = []
    pydump(gen, 0, glines)
    out = {"tree": "\n".join(lines), "generated_same": "\n".join(glines) == "\n".join(lines)}
    if ambiguity:
        return out
    if src != raw:
        mt = rec.parse(lexer.lex(src), "module")
    checked = check.check_tree(lib, mt, path)
    out["summaries"] = len(check.LAST_TYPER.summaries)
    out["summaries_text"] = fxmod.summaries_text(check.LAST_TYPER.summaries)
    # a module the kits' elaboration refuses has no rows, as `check` refuses it (X-1297; elaboration.read)
    kit = [r for r in elaboration.read(path, raw)[1] if r.get("severity", "error") == "error"]
    out["rows"] = [] if effect_report.error_records(checked) or kit else effect_report.rows(check.LAST_TYPER, path)
    dc = DeclChecker(lib, path, "main", "")
    dc.load(mt)
    dc.check()
    out["decl_ir"] = decl_ir.dump(dc)
    cfgs = []
    for d in treemod.declarations(mt):
        if d["kind"] != "func":
            continue
        g = cfgmod.build(d["node"], d["name"])
        if g is None:
            continue
        cfgs.append((d["name"], cfgmod.dump(g)))
    out["cfgs"] = cfgs
    return out


def shard(argv):
    """`--shard J/K` as (J, K); (1, 1) without it."""
    if "--shard" not in argv:
        return 1, 1
    spec = argv[argv.index("--shard") + 1] if argv.index("--shard") + 1 < len(argv) else ""
    if not re.fullmatch(r"[1-9]\d*/[1-9]\d*", spec) or int(spec.split("/")[0]) > int(spec.split("/")[1]):
        raise SystemExit("frontend check: --shard takes J/K with 1 <= J <= K")
    return tuple(int(x) for x in spec.split("/"))


def dealt(items, j, k):
    """The J-th of K parts of a list: every K-th item from the J-th, so that neighbours, often alike in cost, are spread."""
    return list(items)[j - 1::k]


def main(argv):
    import concurrent.futures
    import packages_check
    import parallel
    part, parts = shard(argv)
    slice_to = chunk_num(argv[argv.index("--slice") + 1]) if "--slice" in argv else 13
    import planning
    own_path = planning.optional(planning.OWNERSHIP, "frontend", "the slice by completing chunk (every fixture must agree instead)")
    own = json.load(open(own_path, encoding="utf-8")) if own_path else None
    syntax = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    fixtures = []
    for r in syntax:
        if r["verdict"] == "illustrative" or "statements" in (r.get("detail") or "") or r["status"] not in ("PASS", "INFO"):
            continue
        fixtures.append(r)
    pkg_dir = os.path.join(ROOT, "conformance", "packages")
    pkgs = sorted(d for d in os.listdir(pkg_dir) if os.path.exists(os.path.join(pkg_dir, d, "expect.json")))
    cor_dir = os.path.join(ROOT, "conformance", "corrections")
    # every fixture is named relative to the checkout with `/`, as results.json names the syntax fixtures, so the report
    # names each one alike on every host; fortisc's `=== PATH` lines echo each operand as given (D-2200)
    corrections = sorted(f"conformance/corrections/{f}" for f in os.listdir(cor_dir) if f.endswith(".ft")) if os.path.isdir(cor_dir) else []
    amb = sorted(f"conformance/ambiguity/{f}" for f in os.listdir(os.path.join(ROOT, "conformance", "ambiguity")) if f.endswith(".ft"))
    if parts > 1:
        # this part's share of each list; a module fixture's deeper comparisons go with it
        fixtures, pkgs, corrections, amb = (dealt(x, part, parts) for x in (fixtures, pkgs, corrections, amb))
        print(f"frontend: part {part} of {parts}: {len(fixtures)} module fixtures, {len(corrections)} corrections, {len(pkgs)} packages, "
              f"{len(amb)} ambiguity fixtures" + ("; the pilot's effect report" if part == 1 else ""), flush=True)
    paths = [r["path"] for r in fixtures]
    pkg_paths = {d: f"conformance/packages/{d}" for d in pkgs}
    module_paths = [r["path"] for r in fixtures if not r["observed"].startswith("reject:E-SYN")]
    if "--records-only" in argv:
        # the gate's quick tier: the two checkers' records on every fixture, without the deeper comparisons
        print("frontend: --records-only: the declaration IR, CFGs, effect summaries and parse trees are not compared")
        module_paths, amb = [], []
    jobs = parallel.jobs(argv)
    # fortisc's runs (and the reference's effect report on the pilot, a child of its own) go on while the reference
    # checks every fixture in this process's workers; each is read when its comparison needs it. They start once the
    # workers have (parallel.ordered `on_start`), so that no forked worker holds a pipe of theirs.
    every = paths + [pkg_paths[d] for d in pkgs] + corrections
    other_binary = argv[argv.index("--binary") + 1] if "--binary" in argv else None
    if "--builds-only" in argv:
        # features_check.py's question alone, when no frontend step has answered it (D-2268): the two builds' records
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            rust, other = (f.result() for f in [pool.submit(rust_records, every, binary, max(1, jobs // 2)) for binary in (None, other_binary)])
        line, differing = compare_builds(rust, other)
        print("\n".join([f"BUILD DIFFERS {k}" for k in differing[:20]] + [line]))
        return 1 if differing else 0
    pilot = "examples/apps/ledger"
    later = {}
    children = concurrent.futures.ThreadPoolExecutor(max_workers=9)

    def start_children():
        later["rust"] = children.submit(rust_records, every, None, 2)
        if other_binary:
            later["other"] = children.submit(rust_records, every, other_binary, 4)      # the debug build is the slowest child
        if module_paths:
            later["ir"] = children.submit(rust_sections, "decls", module_paths)
            later["sum"] = children.submit(rust_sections, "summaries", module_paths)
            # the effect report (R30): fortisc's rows against the reference's, module by module, and on the pilot
            later["rows"] = children.submit(effect_rows, [FORTISC, "effects", "--format", "json"], module_paths)
            later["cfg"] = children.submit(rust_sections, "cfg", module_paths)
            if part == 1:
                later["pilot_reference"] = children.submit(effect_rows, [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis"), "effects", "--format", "json"], [pilot])
                later["pilot_production"] = children.submit(effect_rows, [FORTISC, "effects", "--format", "json"], [pilot])
        if module_paths + amb:
            later["parse"] = children.submit(rust_sections, "parse", module_paths + amb)
    _setup()
    cases = []
    for r in fixtures:
        syn = [d for d in r.get("diagnostics", []) if d["code"].startswith("E-SYN")]
        syntax_reject = r["observed"].startswith("reject:E-SYN") and bool(syn)
        cases.append(("fixture", r["path"], syntax_reject, syn[0] if syntax_reject else None))
    cases += [("correction", path) for path in corrections]
    cases += [("package", d) for d in pkgs]
    cases += [("deep", path, path in amb) for path in module_paths + amb]
    # the two long children (the debug build's records, the reference's effect report on the pilot) keep a core each
    reference = parallel.run_all(reference_case, cases, max(1, jobs - 2) if jobs > 4 else jobs, processes=True, on_start=start_children)
    by_case = dict(zip([c[:2] for c in cases], reference))
    rust = later["rust"].result()
    results = {}
    pinned_bad = []      # package fixtures whose pinned records either checker misses: a failure in any slice
    for r in fixtures:
        src = open(os.path.join(ROOT, r["path"]), encoding="utf-8").read()
        ref = by_case[("fixture", r["path"])]
        mine = obs(rust.get(r["path"], [{"code": "E-INT-001", "line": 0}]))
        if r["observed"].startswith("reject:E-SYN"):
            # fortisc's syntax records in their own order, as the reference side's are: a file may have several, every
            # keyword used as a name among them (D-2975), and each must agree, in order, not only the first
            mine = [f"{x['code']}@{x.get('line')}{corrected(x)}" for x in rust.get(r["path"], []) if x.get("code", "").startswith(SYNTAX_CODES)]
        cc = completing(src, r.get("codes", []), own)
        results[r["id"]] = {"path": r["path"], "reference": ref, "frontend": mine, "completing": cc, "slice": cc is not None and cc <= slice_to, "agree": ref == mine}
    for path in corrections:   # the pinned fixtures of corrections_check.py
        ref = by_case[("correction", path)]
        mine = obs(rust.get(path, [{"code": "E-INT-001", "line": 0}]))
        results["COR-" + os.path.basename(path)] = {"path": path, "reference": ref, "frontend": mine, "completing": None, "slice": False, "agree": ref == mine}
    for d in pkgs:
        full = os.path.join(pkg_dir, d)
        expect = json.load(open(os.path.join(full, "expect.json"), encoding="utf-8"))
        recs = by_case[("package", d)]
        ref = sorted({f"{x['code']}@{x.get('line')}{corrected(x)}" for x in recs if x.get("code")})
        mine = sorted({f"{x['code']}@{x.get('line')}{corrected(x)}" for x in rust.get(pkg_paths[d], []) if x.get("code")})
        if d.startswith("architecture."):
            ref = architecture_records(recs)
            mine = architecture_records(rust.get(pkg_paths[d], []))
        if "records" in expect:
            # a fixture that pins its complete records holds both checkers to them (packages_check.py `pinned`)
            want = packages_check.pinned(expect["records"])
            for who, got in (("reference", packages_check.pinned([r for r in recs if r.get("severity") != "warning"])), ("frontend", packages_check.pinned([r for r in rust.get(pkg_paths[d], []) if r.get("severity") != "warning"]))):
                if got != want:
                    print(f"PINNED RECORDS DIFFER PKG-{d} ({who}): {got}")
                    (ref if who == "reference" else mine).append(f"{who}: pinned records differ")      # never agrees
                    pinned_bad.append(f"PKG-{d} ({who})")
        covers = expect.get("covers", [])
        if own is None:
            owners, cc = [], 0          # no ownership table: every fixture is in every slice
        else:
            owners = [own["rules"].get(c, {}).get("completes") for c in covers] + ([own["diagnostics"].get(expect["code"])] if expect.get("code") else [])
            owners = [o for o in owners if o]
            cc = max((chunk_num(o) for o in owners), default=None) if owners else None
        results["PKG-" + d] = {"path": pkg_paths[d], "reference": ref, "frontend": mine, "completing": cc, "slice": cc is not None and cc <= slice_to, "agree": ref == mine}
    # ---- the declaration IR, the CFGs and the parse trees -------------------------------------
    import diagnostics
    rust_ir = later["ir"].result() if module_paths else {}
    rust_sum = later["sum"].result() if module_paths else {}
    sum_bad, sum_n = [], 0
    rust_rows = later["rows"].result() if module_paths else {}
    report_bad, report_n = [], 0
    rust_cfg = later["cfg"].result() if module_paths else {}
    rust_parse = later["parse"].result() if module_paths + amb else {}
    ir_bad, cfg_bad, cfg_n, parse_bad, parse_n = [], [], 0, [], 0
    for path in module_paths + amb:
        got = by_case[("deep", path)]
        if got is None:
            continue
        parse_n += 1
        if canonical_tree_dump(rust_parse.get(path, "")) != canonical_tree_dump(got["tree"]) or not got["generated_same"]:
            parse_bad.append(path)
        if path in amb:
            continue
        sum_n += got["summaries"]
        if rust_sum.get(path, "").rstrip("\n") != got["summaries_text"].rstrip("\n"):
            sum_bad.append(path)
        report_n += len(got["rows"])
        if rust_rows.get(path, []) != got["rows"]:
            report_bad.append(path)
        if rust_ir.get(path, "").rstrip("\n") != got["decl_ir"].rstrip("\n"):
            ir_bad.append(path)
        for name, dump in got["cfgs"]:
            cfg_n += 1
            if rust_cfg.get(f"{path} {name}", "").rstrip("\n") != dump.rstrip("\n"):
                cfg_bad.append(f"{path}:{name}")
    for k in ir_bad[:20]:
        print(f"IR DIFFERS {k}")
    for k in cfg_bad[:20]:
        print(f"CFG DIFFERS {k}")
    for k in sum_bad[:20]:
        print(f"SUMMARIES DIFFER {k}")
    for k in parse_bad[:20]:
        print(f"TREE DIFFERS {k}")
    if "pilot_reference" in later:
        reference = later["pilot_reference"].result()
        production = later["pilot_production"].result()
        report_n += sum(len(v) for v in reference.values())
        if not reference or reference != production:
            report_bad.append(pilot)
    for k in report_bad[:20]:
        print(f"EFFECT REPORTS DIFFER {k}")
    # ---- records against the DEL-03 schema ------------------------------------------------------
    invalid = []
    for path, recs in rust.items():
        for x in recs:
            errs = diagnostics.validate(x)
            if errs:
                invalid.append(f"{path}: {x.get('code')} {errs}")
    for k in invalid[:20]:
        print(f"INVALID RECORD {k}")
    # ---- another build (debug) --------------------------------------------------------------------
    build_diff = None
    if other_binary:
        builds_text, build_diff = compare_builds(rust, later["other"].result())
        for k in build_diff[:20]:
            print(f"BUILD DIFFERS {k}")
    children.shutdown(wait=True)
    sl = {k: v for k, v in results.items() if v["slice"]}
    bad_slice = sorted(k for k, v in sl.items() if not v["agree"])
    bad_all = sorted(k for k, v in results.items() if not v["agree"])
    for k in bad_slice:
        print(f"SLICE DISAGREE {k}: reference {results[k]['reference']} frontend {results[k]['frontend']}")
    if "--all" in argv:
        for k in bad_all:
            if k not in bad_slice:
                print(f"disagree {k}: reference {results[k]['reference']} frontend {results[k]['frontend']}")
    out_path = OUT if parts == 1 else OUT[:-len(".json")] + f"-{part}of{parts}.json"
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    summary = {"slice": [len(sl), len(bad_slice)], "corpus": [len(results), len(bad_all)], "decl_ir": [len(module_paths), len(ir_bad)], "cfg": [cfg_n, len(cfg_bad)],
               "parse": [parse_n, len(parse_bad)], "ambiguity": len(amb), "records": sum(len(v) for v in rust.values()), "invalid_records": len(invalid),
               "builds": None if build_diff is None else [len(rust), len(build_diff)], "pinned": pinned_bad}
    json.dump({"slice_to": f"DEL-{slice_to:02d}", "summary": summary, "results": results}, open(out_path, "w", encoding="utf-8", newline=""), indent=1)
    print(f"slice DEL-01..DEL-{slice_to:02d}: {len(sl)} fixtures, {len(sl) - len(bad_slice)} agree, {len(bad_slice)} disagree")
    print(f"whole corpus: {len(results)} fixtures, {len(results) - len(bad_all)} agree, {len(bad_all)} disagree")
    print(f"declaration IR: {len(module_paths)} modules, {len(ir_bad)} differ; CFGs: {cfg_n} functions, {len(cfg_bad)} differ")
    print(f"effect summaries: {sum_n} function summaries in {len(module_paths)} modules, {len(sum_bad)} modules differ")
    print(f"effect reports: {report_n} rows in {len(module_paths)} modules and the pilot, {len(report_bad)} differ")
    print(f"parse trees: {parse_n} modules ({len(amb)} of the ambiguity corpus), {len(parse_bad)} differ from the generated parser or the recogniser")
    print(f"records: {summary['records']} from the frontend, {len(invalid)} schema-invalid")
    if build_diff is not None:
        print(builds_text)
        if parts == 1:
            # features_check.py's PROG-VM-04 check reads it in the same gate run, instead of running this check again
            # (D-2268); a part's comparison covers its share only, so a split run leaves the whole one to that check
            import gate_results
            gate_results.write("frontend-builds", {"binary": other_binary, "line": builds_text})
    summary["summaries"] = [sum_n, len(sum_bad)]
    summary["effect_reports"] = [report_n, len(report_bad)]
    if pinned_bad:
        print(f"pinned records: {len(pinned_bad)} differ ({', '.join(pinned_bad)})")
    failed = bad_slice or ir_bad or cfg_bad or parse_bad or invalid or build_diff or sum_bad or pinned_bad or report_bad
    return 1 if failed else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
