"""DEL-06 runner: resolve names in every fixture (corpus + programs) and write
conformance/names/results.json (backend `names`). Judgement: an accept fixture must produce no
E-NAM record; a reject fixture whose code is E-NAM-xxx must produce it; any other fixture must
produce no E-NAM record (its rejection is another layer's). Illustrative blocks are reported only.
Fragments are resolved as statement sequences when they are not modules. The fixtures are resolved in worker processes,
`--jobs=N` at once (by default the gate's FORTIS_JOBS, else every core; conformance/tools/parallel.py), in order."""
import hashlib
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lexer      # noqa: E402
import names      # noqa: E402
sys.path.insert(0, names.ROOT)
from checker import heads  # noqa: E402
import parser     # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
MANIFEST = os.path.join(ROOT, "conformance", "corpus", "manifest.json")
SYNTAX_RESULTS = os.path.join(ROOT, "conformance", "results.json")


_LIB = []


def library():
    """The resolver's library, built once in a process: before the workers fork, so that they share it."""
    if not _LIB:
        _LIB.append(names.Library(parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))))
    return _LIB[0]


def skipped(sr):
    """A fixture with nothing to resolve: one that did not parse, a template, a list, or a correct syntax rejection."""
    return sr["status"] not in ("PASS", "INFO") or sr["detail"].startswith("template") or sr["detail"].startswith("parses as a list") \
        or any(c.startswith("E-SYN") for c in sr.get("codes", []))


def resolved(case):
    """One fixture's resolution records (a worker's case): `case` is its path and start rule."""
    path, start = case
    src = open(os.path.join(ROOT, path), encoding="utf-8").read()
    # a module is resolved as the checkers read it: its `application` head elaborated, and a malformed head
    # reported by the kit's records alone, which leave the names nothing to judge (Platform 2.3; D-90)
    el = heads.elaborate(src, path) if start == "module" else None
    try:
        if el is not None and el.problems:
            return []
        return names.resolve_source(library(), el.text if el is not None else "{ " + src + "\n}\n", path, start)
    except Exception as e:  # noqa: BLE001
        return [{"code": "E-INT-000", "message": f"resolver failure: {e}", "line": 1}]



def sql_block_lines(src):
    """The 1-based lines a `sqlite` fenced block covers, its fences included (LR 16.3)."""
    lines, inside = set(), False
    for n, text in enumerate(src.split("\n"), 1):
        opens = "```sqlite" in text
        if inside or opens:
            lines.add(n)
        rest = text.split("```sqlite", 1)[1] if opens else text
        if (inside or opens) and "```" in rest:
            inside = False
        elif opens:
            inside = True
    return lines

def main(argv):
    import parallel
    library()
    commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip()
    syntax = {r["id"]: r for r in json.load(open(SYNTAX_RESULTS, encoding="utf-8"))["results"]}
    only = [a for a in argv if not a.startswith("--")]
    results, failures, counts = [], 0, {"PASS": 0, "FAIL": 0, "INFO": 0, "SKIP": 0}
    start_of = lambda sr: "module" if "statements" not in (sr.get("detail") or "") else "block"  # noqa: E731
    cases = [(sr["path"], start_of(sr)) for fid, sr in syntax.items() if not (only and fid not in only) and not skipped(sr)]
    # every fixture resolved in worker processes (`--jobs=N`, by default the gate's FORTIS_JOBS), in order
    found = parallel.ordered(resolved, cases, parallel.jobs([a for a in argv if a.startswith("--jobs=")]), processes=True)
    for fid, sr in syntax.items():
        if only and fid not in only:
            continue
        path = sr["path"]
        src = open(os.path.join(ROOT, path), encoding="utf-8").read()
        v = sr["verdict"]
        if skipped(sr):     # a correct syntax rejection has nothing to resolve
            counts["SKIP"] += 1
            continue
        start = start_of(sr)
        fragment = start == "block"
        records = next(found)
        nam = [r for r in records if r["code"].startswith("E-NAM")]
        codes = sorted({r["code"] for r in nam})
        # resolution codes (E-NAM-005 and E-NAM-006: the entry main's parameters, X-345; E-NAM-034: a head whose kit is
        # not installed, X-231); E-NAM-002 is typing
        expected_nam = [c for c in sr.get("codes", []) if c in ("E-NAM-001", "E-NAM-003", "E-NAM-005", "E-NAM-006", "E-NAM-010", "E-NAM-034")]
        # a name inside a `sqlite` block (a table or a column, LR 16.3) is the binding's to judge, as the typer reads the
        # block against the models: the name resolver never reads SQL, so a code marked only on such lines is not its
        in_sql = sql_block_lines(src)
        expected_nam = [c for c in expected_nam if not (marked := [m["line"] for m in sr.get("marked_lines", []) if m["code"] == c])
                        or not all(line in in_sql for line in marked)]
        if v == "illustrative" or (fragment and not expected_nam):
            # a statement fragment has free names by construction: reported, never judged (LR 0)
            status = "INFO"
            expected, observed = ("illustrative" if v == "illustrative" else "fragment"), ("resolves" if not nam else "unresolved:" + ",".join(codes))
        elif expected_nam:
            ok = all(c in codes for c in expected_nam)
            status = "PASS" if ok else "FAIL"
            expected, observed = "reject:" + ",".join(expected_nam), "reject:" + ",".join(codes) if codes else "resolves"
        else:
            ok = not nam and not any(r["code"].startswith("E-INT") for r in records)
            status = "PASS" if ok else "FAIL"
            expected, observed = "resolves", ("resolves" if ok else "unresolved:" + ",".join(codes or [r["code"] for r in records]))
        counts[status] += 1
        failures += status == "FAIL"
        if status != "PASS" and "--quiet" not in argv:
            print(f"{status:4} {fid:<28} {observed}")
            for r in records[:6]:
                print(f"       {r.get('line')}:{r.get('column','?')} {r['code']} {r['message']}")
        results.append({"id": fid, "path": path, "verdict": v, "codes": sr.get("codes", []), "stage": sr.get("stage"), "packages": sr.get("packages", []),
                        "status": status, "backend": "names", "commit": commit, "sha256": hashlib.sha256(src.encode("utf-8")).hexdigest(),
                        "command": "python3 -I conformance/tools/names_check.py", "expected": expected, "observed": observed, "diagnostics": records})
    found.close()
    json.dump({"results": results}, open(os.path.join(ROOT, "conformance", "names", "results.json"), "w", encoding="utf-8", newline=""), indent=2)
    print(f"\nnames: {counts}")
    return 1 if failures else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
