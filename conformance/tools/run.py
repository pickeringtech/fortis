"""G0 conformance runner: syntax layer.

For every fixture in conformance/corpus/manifest.json and every hand-written program in
conformance/programs/, lex and parse the source against reference/grammar/fortis.ebnf.

  accept / execute        must parse as a module                       -> PASS / FAIL
  reject: E-SYN-*         must fail to lex or parse                    -> PASS / FAIL
  reject: other code      must parse (the rejection is semantic, and a later layer's job)
  illustrative            parsed for information only: as a module, else as a statement
                          sequence, else reported as not parsing; never fails the run
                          unless it is a complete (non-elided) program that does not parse

Exit status is non-zero if any gating fixture fails. --json writes conformance/results.json, one result per line
in compact JSON (write_report; D-1633, X-1180), so that the report stays under the hygiene check's 2 MB limit and
a change to one fixture is one changed line; every reader loads it with json.load, so its layout is free.
"""
from __future__ import annotations

import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import hashlib    # noqa: E402
import subprocess # noqa: E402

import characters  # noqa: E402
import diagnostics  # noqa: E402
import error_codes  # noqa: E402
import extract    # noqa: E402
import lexer      # noqa: E402
import parser     # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
GRAMMAR = os.path.join(ROOT, "reference", "grammar", "fortis.ebnf")
MANIFEST = os.path.join(ROOT, "conformance", "corpus", "manifest.json")
PROGRAMS = os.path.join(ROOT, "conformance", "programs")
_MARKER = re.compile(r"^//\s*(accept|reject|execute|illustrative)\b\s*[:—-]?\s*(.*)$")
_CODE = re.compile(r"[EW]-[A-Z]{3,4}-\d{3}")   # a kit's four-letter class too (E-HTTP, v0.3 X-900)


def write_report(grammar: str, results: list) -> str:
    """The text of conformance/results.json: `{"grammar": …, "results": [ … ]}` with one result per line, each in
    compact JSON, and a final newline. It reads back with json.load as the indented form did; at 3,063 results it is
    1.85 MB where the indented form was 2.5 MB, over the hygiene check's 2 MB limit (D-1633)."""
    rows = ",\n".join(json.dumps(r, separators=(",", ":")) for r in results)
    return "{" + f'"grammar":{json.dumps(grammar)},"results":[\n' + rows + ("\n" if rows else "") + "]}\n"


def _keyword_as_identifier(rec, toks, fail_idx, start):
    """E-SYN-002 (LR 3.4): the keywords of the failing statement that stand where an identifier is required, as
    (their indices in source order, the tokens with each of them read as an identifier), or None when no keyword
    explains the failure. Keywords in the statement are read as identifiers of their case, one at a time from the
    failure backwards, until the parse completes or passes the end of the statement; a statement may contain several
    offending keywords, so reclassification is cumulative (bounded). `toks` is not changed."""
    stmt_end = next((k for k in range(fail_idx, len(toks)) if toks[k].kind in ("NL", "EOF")), len(toks) - 1)
    stmt_start = fail_idx
    while stmt_start > 0 and toks[stmt_start - 1].kind != "NL":
        stmt_start -= 1
    alt = [parser.Token(t.kind, t.text, t.line, t.col, t.interps, t.closes_type_args) for t in toks]
    reclassified = []
    idx = fail_idx
    while True:                       # each round strictly advances the failure index, so this terminates
        progressed = False
        for cand in range(idx, stmt_start - 1, -1):
            if alt[cand].kind != "KW":
                continue
            saved = alt[cand].kind
            alt[cand].kind = "UPPER" if alt[cand].text[0].isupper() else "LOWER"
            probe = parser.Recogniser(rec.rules)
            try:
                probe.recognise(alt, start)
                new_idx = len(alt)
            except parser.ParseFailure as e2:
                new_idx = alt.index(e2.token)
            if new_idx > idx:
                reclassified.append(cand)
                idx = new_idx
                progressed = True
                break
            alt[cand].kind = saved
        if not progressed:
            return None
        if idx > stmt_end:
            return sorted(reclassified), alt
    return None


# the most E-SYN-002 records one source gets (D-2975): each costs the source's parse again, so a file that uses a
# keyword as a name everywhere is judged in bounded time; fortis-syntax's `MAX_KEYWORD_RECORDS` is the same bound
MAX_KEYWORD_RECORDS = 100


def keyword_collisions(rec, toks, failure, start):
    """E-SYN-002 (LR 3.4; D-2975): every keyword that stands where an identifier is required, not only the first. The
    failing statement's keywords are read as identifiers (`_keyword_as_identifier`), and the parse starts again with
    them read so, statement by statement, until it completes, stops on a statement that no keyword explains, or has
    found MAX_KEYWORD_RECORDS. Returns (the keywords' tokens in source order, the ParseFailure that stopped it or None,
    the tokens as finally read). fortis-syntax's `keyword_collisions` is the same judgement."""
    found, alt = [], toks
    while failure is not None and len(found) < MAX_KEYWORD_RECORDS:
        got = _keyword_as_identifier(rec, alt, alt.index(failure.token), start)
        if got is None:
            break
        indices, alt = got
        found.extend(indices)
        try:
            rec.parse(alt, start)
            failure = None
        except parser.ParseFailure as e:
            failure = e
    found.sort()
    if len(found) >= MAX_KEYWORD_RECORDS:          # the bound ends the list: what follows is not judged
        del found[MAX_KEYWORD_RECORDS:]
        failure = None
    return [toks[i] for i in found], failure, alt


RECORDS = []   # diagnostic records produced during a run (written to conformance/diagnostics.jsonl)
CURRENT_FILE = [""]
CURRENT_PACKAGE = [None]   # a package module's (path, the codes its package's errors declare), for a suggested code

# LR 10.2 has no `try` at a call site: `try name` gets this message, not the generic one (D-57.10, FRICTION 25)
CALL_SITE_TRY = "a call is not marked `try`; handle its outcome with `or fail`, `or recover`, `catch` or `match`"


def _call_site_try(toks, idx):
    """The parse failed on a name or `await` right after the keyword `try`: a call marked as fallible at its call site."""
    after = toks[idx]
    return idx > 0 and toks[idx - 1].kind == "KW" and toks[idx - 1].text == "try" and \
        (after.kind in ("LOWER", "UPPER") or (after.kind == "KW" and after.text == "await"))


def record_syntax(code, message, rule, line, col, fields, correction=None):
    r = diagnostics.make(code, message, rule, CURRENT_FILE[0], line, col, fields, correction=correction)
    RECORDS.append(r)
    return r


def semicolon_correction(rec, file, src, line, col, line_offset=0, start="module"):
    """E-SYN-001's correction (LR 3.2; D-1747, D-1769; fortis-syntax's `semicolon_correction`): a `;` with nothing after
    it on its line but blanks or a comment, or nothing before it, is deleted; a `;` between two statements is replaced,
    with the blanks after it, by a line break and the line's indentation, so that each statement stands on a line of
    its own. The edit is given only when it holds: the corrected text, read by the same rule (`start`), gets past the
    first token after the edit. A `;` inside an expression (an argument list, an interpolation hole) separates no
    statements, no single edit there keeps the program's meaning, and the record carries none (None)."""
    lines = src.split("\n")
    text = lines[line - 1] if 0 < line <= len(lines) else ""
    before, after = text[:col - 1], text[col:]
    rest = after.lstrip(" \t")
    at = line + line_offset
    if not before.strip() or not rest.rstrip("\r") or rest.startswith("//"):
        kind, end, replacement = "delete the semicolon", col + 1, ""
    else:
        indent = text[:len(text) - len(text.lstrip(" \t"))]
        kind, end, replacement = "break the line at the semicolon", col + 1 + len(after) - len(rest), "\n" + indent
    if not _correction_holds(rec, src, start, line, col, end, replacement):
        return None
    return {"kind": kind, "edits": [{"file": file, "line": at, "column": col, "end_line": at, "end_column": end, "replacement": replacement}]}


def _correction_holds(rec, src, start, line, col, end, replacement):
    """Whether the text with `line`'s columns `col..end` replaced reads, by `start`, past the first token after the
    edit: whole, or failing only further on (at another `;`, or a later mistake of its own), as fortis-syntax's
    `correction_holds` judges it."""
    lines = src.split("\n")
    if not 0 < line <= len(lines):
        return False
    text = lines[line - 1]
    lines[line - 1] = text[:col - 1] + replacement + text[end - 1:]
    fixed = "\n".join(lines)
    # where the edit ends in the corrected text, then the first character past blanks, line breaks and comments
    breaks = replacement.count("\n")
    l, c = (line, col + len(replacement)) if not breaks else (line + breaks, len(replacement.rsplit("\n", 1)[-1]) + 1)
    rows = fixed.split("\n")
    nxt = None
    while l <= len(rows):
        rest = rows[l - 1][c - 1:]
        word = rest.lstrip(" \t\r")
        if not word or word.startswith("//"):
            l, c = l + 1, 1
            continue
        nxt = (l, c + len(rest) - len(word))
        break
    try:
        rec.parse(lexer.lex(fixed), start)
        return True
    except lexer.LexError as e:
        failed = (e.line, e.col)
    except parser.ParseFailure as e:
        failed = (e.token.line, e.token.col)
    return nxt is None or failed > nxt


def try_parse(rec, src, start="module", line_offset=0, block_hole=False):
    """Returns (ok, detail, code, line, col). Order: lex, parse (a non-sentence is E-SYN-000), E-SYN-004
    on the parse tree, then every string interpolation parsed as an expression (LR 3.6:
    it may not await or handle outcomes)."""
    try:
        toks = lexer.lex(src)
        lexer.limits(toks)          # the parser recurses on nesting: past the quota nothing is parsed (D-2329)
    except lexer.LexError as e:
        if isinstance(e, lexer.LimitError):
            record_syntax(e.code, f"{e.message}: the input is not parsed", "PROG-SEC-01", e.line + line_offset, e.col, {"budget": e.budget, "operation": e.operation})
            return False, str(e), e.code, e.line + line_offset, e.col
        corr = None
        if e.code == "E-SYN-001":
            corr = semicolon_correction(rec, CURRENT_FILE[0], src, e.line, e.col, line_offset, start)
        record_syntax(e.code, e.message, "LANG-03-01" if e.code == "E-SYN-001" else ("LANG-03-04" if e.code == "E-SYN-002" else ("LANG-03-06" if e.code == "E-SYN-013" else "LANG-03-02")),
                      e.line + line_offset, e.col, {"expected_tokens": [], "found_token": e.found}, corr)
        return False, f"lex: {e}", e.code, e.line + line_offset, e.col
    try:
        tree = rec.parse(toks, start)
    except parser.ParseFailure as e:
        # every keyword used as a name (D-2975), then the failure no keyword explains, if the tokens still stop there
        keywords, failure, read = keyword_collisions(rec, toks, e, start)
        for kw in keywords:
            record_syntax("E-SYN-002", f"keyword {kw.text!r} used as an identifier", "LANG-03-04", kw.line + line_offset, kw.col,
                          {"expected_tokens": ["lowerIdent"], "found_token": kw.text})
        if failure is not None:
            unexpected_record(rec, src, read, failure, start, line_offset)
        if keywords:
            kw = keywords[0]
            return False, f"E-SYN-002: keyword {kw.text!r} used as an identifier at {kw.line}:{kw.col}", "E-SYN-002", kw.line + line_offset, kw.col
        return False, f"parse: {e}", "E-SYN-000", e.token.line + line_offset, e.token.col
    return judge_tree(rec, tree, toks, line_offset, block_hole)


def unexpected_record(rec, src, toks, e, start, line_offset):
    """The E-SYN-000 record of a parse that stops at `e.token` of `toks` (LR 3.2): a call-site `try` (D-57.10) and an
    `error` without its `code` (10.3; X-1364) have messages of their own; fortis-syntax's `unexpected_record`."""
    idx = toks.index(e.token)
    # the token's text quoted as every message quotes source text (characters.quote; X-1298)
    message, corr = CALL_SITE_TRY if _call_site_try(toks, idx) else f"unexpected {e.token.kind} {characters.quote(e.token.text)}", None
    # an `error` without its `code` (10.3; X-1364): the message says what is missing, and the correction writes it
    module, taken = CURRENT_PACKAGE[0] or (error_codes.file_module(CURRENT_FILE[0]), error_codes.declared(toks))
    unnamed = error_codes.missing(rec, src, toks, idx, start, module, taken)
    if unnamed is not None:
        message, kind, edits = unnamed
        corr = edits and {"kind": kind, "edits": [{"file": CURRENT_FILE[0], "line": a + line_offset, "column": b, "end_line": c + line_offset, "end_column": d, "replacement": new}
                                                  for a, b, c, d, new in edits]}
    record_syntax("E-SYN-000", message, "LANG-03-02", e.token.line + line_offset, e.token.col,
                  {"expected_tokens": sorted(e.expected)[:12], "found_token": e.token.text}, corr)


def modifier_order_record(tree, line_offset=0):
    """LR 8.1 (D-59.4): the first modifier list out of canonical order, or with a word written twice, is E-SYN-014,
    a canonicalisation error whose correction (and `fortis fmt`) writes the words in canonical order. Records it and
    returns its (line, column), or None. A package module is judged by this too (resolve.py; D-1757, X-1226), as by
    fortis-syntax's `module_records`."""
    disordered = parser.check_modifier_order(tree)
    if disordered is None:
        return None
    bad, first, last, canonical, twice = disordered
    corr = {"kind": "write the modifiers in canonical order", "edits": [
        {"file": CURRENT_FILE[0], "line": first.line + line_offset, "column": first.col, "end_line": last.line + line_offset,
         "end_column": last.col + len(last.text), "replacement": canonical}]}
    message = f"modifier {bad.text!r} is written twice; write {canonical!r}" if twice else f"modifier {bad.text!r} is out of the canonical order {canonical!r}"
    record_syntax("E-SYN-014", message, "LANG-08-01",
                  bad.line + line_offset, bad.col, {"expected_tokens": [canonical], "found_token": bad.text}, corr)
    return bad.line + line_offset, bad.col


def judge_tree(rec, tree, toks, line_offset=0, block_hole=False):
    """A file's judgements after a successful parse: operator families (E-SYN-004), the modifiers' order (E-SYN-014),
    then each interpolation hole parsed as an expression. Each gives its first finding, and the one first in source
    order is the file's (X-1298, for review), with its records; returns try_parse's (ok, detail, code, line, col), as
    fortis-syntax's `judge_tree`."""
    start = len(RECORDS)
    found = []                       # ((line, column), the finding's records, try_parse's result), judgement order
    mixed = parser.check_operator_mixing(tree)
    if mixed is not None:
        bad, first = mixed
        corr = {"kind": "parenthesise the left operand", "edits": [
            {"file": CURRENT_FILE[0], "line": first.line + line_offset, "column": first.col, "end_line": first.line + line_offset, "end_column": first.col, "replacement": "("},
            {"file": CURRENT_FILE[0], "line": bad.line + line_offset, "column": bad.col, "end_line": bad.line + line_offset, "end_column": bad.col, "replacement": ") "}]}
        record_syntax("E-SYN-004", f"operator {bad.text!r} mixes operator families in one unparenthesised expression", "LANG-05-06",
                      bad.line + line_offset, bad.col, {"expected_tokens": ["parentheses around one operand"], "found_token": bad.text}, corr)
        found.append(((bad.line + line_offset, bad.col), RECORDS[start:],
                      (False, f"E-SYN-004: mixed outcome, ?? and logical operators at {bad.line}:{bad.col}", "E-SYN-004", bad.line + line_offset, bad.col)))
        del RECORDS[start:]
    at = modifier_order_record(tree, line_offset)
    if at is not None:
        found.append((at, RECORDS[start:], (False, f"E-SYN-014: modifiers out of canonical order at {at[0] - line_offset}:{at[1]}", "E-SYN-014", at[0], at[1])))
        del RECORDS[start:]
    hole = _judge_holes(rec, toks, line_offset, block_hole)
    if not hole[0]:
        found.append(((hole[3], hole[4]), RECORDS[start:], hole))
        del RECORDS[start:]
    if not found:
        return True, "", None, None, None
    # the first in source order; of two at one place, the earlier judgement
    _, records, result = min(found, key=lambda f: f[0])
    RECORDS.extend(records)
    return result


def _breaks_a_line(record):
    """Whether a record's correction writes a line break."""
    return any("\n" in e.get("replacement", "") for e in (record.get("correction") or {}).get("edits", []))


def _judge_holes(rec, toks, line_offset, block_hole):
    """The first interpolation hole, in source order, that breaks a judgement: try_parse's result, its records left in
    RECORDS; (True, ...) when none does."""
    for t in toks:
        if t.kind not in ("STR", "BLOCK", "TEMPLATE"):
            continue
        for isrc, iline, icol in t.interps:
            before = len(RECORDS)
            ok, why, code, line, col = try_parse(rec, isrc, "expr", line_offset=line_offset + iline - 1, block_hole=block_hole or t.kind in ("BLOCK", "TEMPLATE"))
            if not ok:
                if t.kind in ("BLOCK", "TEMPLATE") or block_hole:
                    col += icol - 1
                    if code != "E-LIM-002":
                        code = "E-SYN-013"
                    for record in RECORDS[before:]:
                        record["column"] += icol - 1
                        record["code"] = code
                        record["rule"] = "PROG-SEC-01" if code == "E-LIM-002" else "LANG-03-06"
                        record.pop("correction", None)
                else:
                    # a string's hole is on one line: its records, and their corrections, move from the hole's columns
                    # to the source's, so an edit lands where the hole's text is (D-1758), as fortis-syntax's
                    # `shift_columns` moves them
                    col += icol - 1
                    for record in RECORDS[before:]:
                        record["column"] += icol - 1
                        for e in (record.get("correction") or {}).get("edits", []):
                            e["column"] += icol - 1
                            e["end_column"] += icol - 1
                        # and a correction holds only as the whole file reads it, where a line break inside a string's
                        # hole is refused (LR 3.6): a correction that breaks the line there is none (X-1298; D-1769)
                        if _breaks_a_line(record):
                            record.pop("correction", None)
                return False, f"interpolation `${{{isrc}}}`: {why}", code, line, col
            bad = parser.find_suspend_or_outcome(rec.parse(lexer.lex(isrc), "expr"))
            if bad is not None:
                code = "E-SYN-013" if t.kind in ("BLOCK", "TEMPLATE") or block_hole else "E-SYN-000"
                column = icol + bad.col - 1 if t.kind in ("BLOCK", "TEMPLATE") or block_hole else icol
                record_syntax(code, "an interpolated expression may not await or handle an outcome", "LANG-03-06", iline + line_offset, column,
                              {"expected_tokens": [], "found_token": bad.text})
                return False, f"interpolation `${{{isrc}}}` may not await or handle an outcome (LANG-03-06)", code, iline + line_offset, column
    return True, "", None, None, None


def _unwrap_column(line, col):
    """A column of the wrapped first line, in the source's own columns (the wrapper `{ ` is two wide)."""
    return col - 2 if line == 1 and isinstance(col, int) and col > 2 else col


def _module_declaration(rec, src, records):
    """D-57.8: the function-body reading stopped on a token that the module reading expects where it failed (`func`,
    `class`, `import` and the other declaration heads). The source is then a module with a statement outside any
    function, so its module reading is reported, as the reference checker reports a file."""
    if len(records) != 1 or records[0]["code"] != "E-SYN-000" or not records[0]["message"].startswith("unexpected "):
        return False
    try:
        rec.parse(lexer.lex(src), "module")
    except parser.ParseFailure as e:
        return repr(records[0]["fields"]["found_token"]) in e.expected
    except lexer.LexError:
        return False
    return False


def judge(rec, src):
    """Module first, then as a function body; returns (ok, why, code, line, col, form) and leaves
    RECORDS holding only the records of the interpretation that is reported."""
    before = list(RECORDS)
    ok, why, code, line, col = try_parse(rec, src)
    module_records = RECORDS[len(before):]
    form = "module"
    if code == "E-SYN-014":
        return ok, why, code, line, col, form           # the module parsed; only its modifiers' order is wrong (D-59.4)
    if not ok:
        del RECORDS[len(before):]
        ok2, why2, code2, line2, col2 = try_parse(rec, "{ " + src + "\n}\n", "block")
        block_records = RECORDS[len(before):]
        # the `{ ` wrapper moves the first line two columns right: judge and report in the source's own columns (D-1096)
        col2 = _unwrap_column(line2, col2)
        for r in block_records:
            r["column"] = _unwrap_column(r.get("line"), r.get("column"))
            for e in (r.get("correction") or {}).get("edits", []):
                e["column"] = _unwrap_column(e.get("line"), e.get("column"))
                e["end_column"] = _unwrap_column(e.get("end_line"), e.get("end_column"))
        if ok2:
            ok, form = True, "statements"
            del RECORDS[len(before):]
        elif (line2 or 0, col2 or 0) > (line or 0, col or 0) and not _module_declaration(rec, src, block_records):
            why, code, line, col = why2, code2, line2, col2       # block interpretation got further: keep its records
        else:
            del RECORDS[len(before):]
            RECORDS.extend(module_records)
    return ok, why, code, line, col, form


def programs():
    out = []
    if not os.path.isdir(PROGRAMS):
        return out
    for name in sorted(os.listdir(PROGRAMS)):
        if not name.endswith(".ft"):
            continue
        path = os.path.join(PROGRAMS, name)
        body = open(path, encoding="utf-8", newline="").read().split("\n")
        m = _MARKER.match(body[0].strip())
        verdict, note = (m.group(1), m.group(2)) if m else ("unmarked", "")
        marked = extract.inline_markers(body)
        codes = _CODE.findall(note)
        for ml in marked:
            if ml["code"] not in codes:
                codes.append(ml["code"])
        packages = extract.kit_packages(body)
        out.append({
            "id": "PRG-" + name[:-3], "doc": "conformance/programs", "section": "-", "doc_line": 1,
            "verdict": verdict, "codes": codes, "marked_lines": marked, "note": note,
            # `/` on every host: the manifest's fixtures, the records' files and results.json spell it so (D-2200)
            "path": os.path.relpath(path, ROOT).replace(os.sep, "/"), "elided": False,
            "stage": "kit" if packages else "core", "packages": packages,
        })
    return out


def main(argv):
    rec = parser.load_grammar(GRAMMAR)
    fixtures = json.load(open(MANIFEST, encoding="utf-8"))["fixtures"] + programs()
    try:
        commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() or None
    except OSError:
        commit = None
    results = []
    all_records = []
    failures = 0
    for fx in fixtures:
        src = open(os.path.join(ROOT, fx["path"]), encoding="utf-8", newline="").read()
        v = fx["verdict"]
        CURRENT_FILE[0] = fx["path"]
        del RECORDS[:]
        ok, why, code, line, col, form = judge(rec, src)
        status, detail = "", ""
        if v in ("accept", "execute"):
            status = "PASS" if ok else "FAIL"
            detail = form if ok else why
        elif v == "reject":
            syntactic = any(c.startswith("E-SYN") for c in fx["codes"])
            if syntactic:
                got = code or ("E-SYN-000" if not ok else None)
                want = [c for c in fx["codes"] if c.startswith("E-SYN")]
                matched = (not ok) and got in want
                where = [m["line"] for m in fx["marked_lines"] if m["code"] == got]
                if matched and where and line not in where:
                    matched = False
                    why = f"{got} reported at line {line}, but the marked line is {where}: {why}"
                # every marked line of a syntax code has its record, not only the first: a file reports each keyword
                # used as a name (D-2975), so a fixture that marks several holds every one of them
                found = {(r["line"], r["code"]) for r in RECORDS if r["file"] == fx["path"]}
                missing = [(m["line"], m["code"]) for m in fx["marked_lines"] if m["code"].startswith("E-SYN") and (m["line"], m["code"]) not in found]
                if matched and missing:
                    matched = False
                    why = f"no record at the marked {', '.join(f'{c} at line {ln}' for ln, c in missing)}: {why}"
                status = "PASS" if matched else "FAIL"
                detail = why if matched else (f"parsed, but {','.join(want)} was expected" if ok else f"rejected with {got}, but {','.join(want)} was expected: {why}")
            else:
                status = "PASS" if ok else "FAIL"
                detail = (form + "; semantic rejection " + ",".join(fx["codes"]) + " is not checked at this layer") if ok else why
        elif v == "illustrative":
            if not ok:
                # a list of types or of function heads, one per line
                for alt_start in ("type", "funcHead"):
                    body = [l for l in src.split("\n")[1:] if l.strip() and not l.strip().startswith("//")]
                    if body and all(try_parse(rec, l.split("//")[0].strip() + "\n", alt_start)[0] for l in body):
                        ok, form = True, "a list of " + ("types" if alt_start == "type" else "function heads")
                        break
            if ok:
                status, detail = "INFO", "parses as " + form
            elif fx["elided"] or src.split("\n")[1:2] and src.split("\n")[1].startswith("["):
                status, detail = "INFO", "template or elided fragment; not parsed"
            else:
                status, detail = "WARN", why
        else:
            status, detail = "FAIL", "unmarked example"
        if status == "FAIL":
            failures += 1
        fixture_records = [r for r in RECORDS if r["file"] == fx["path"]]
        all_records.extend(fixture_records)
        results.append({**fx, "status": status, "detail": detail, "backend": "syntax", "commit": commit, "diagnostics": fixture_records,
                        "sha256": hashlib.sha256(src.encode("utf-8")).hexdigest(),
                        "command": "python3 -I conformance/tools/run.py --json",
                        "expected": v if v != "reject" else "reject:" + ",".join(c for c in fx["codes"] if c.startswith("E-SYN")),
                        "observed": (v if v != "reject" else "reject:" + ",".join(c for c in fx["codes"] if c.startswith("E-SYN"))) if status in ("PASS", "INFO") else (("accept" if ok else "reject:" + (code or "E-SYN-000")))})
        print(f"{status:4} {fx['id']:<12} {v:<12} {detail}")
    counts = {}
    for r in results:
        counts[r["status"]] = counts.get(r["status"], 0) + 1
    print("\n" + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())))
    if "--json" in argv:
        with open(os.path.join(ROOT, "conformance", "results.json"), "w", encoding="utf-8", newline="") as f:
            f.write(write_report(os.path.relpath(GRAMMAR, ROOT).replace(os.sep, "/"), results))
        with open(os.path.join(ROOT, "conformance", "diagnostics.jsonl"), "w", encoding="utf-8", newline="") as f:
            for r in all_records:
                f.write(diagnostics.to_json_line(r) + "\n")
    return 1 if failures else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
