"""The parse cache over the whole repository (D-2230): every .ft file the repository tracks, read with every start rule
the tools read it with, parses to the same tree through the cache (a miss that stores, a hit from disk and a hit from
the memo) as without it, or fails alike. The files are split into SHARDS modules (test_parse_cache_shard_N.py) so the
unit runner checks them side by side.

A miss returns the fresh parse itself (`cached_parse` calls `fresh()` and returns its tree), so each reading is parsed
afresh once: that tree is the reference, and the disk hit and the memo hit are compared with it; a reading whose key an
earlier reading already stored (two files with one text) is parsed afresh again for the comparison.

The start rules are the tools' own: `module` for every file and, where that fails, `block` for its text wrapped as the
syntax runner wraps a statement example (run.py `judge`); `expr` for every interpolation hole (run.py `_judge_holes`, the typer's holes);
`type` and `funcHead` for each line of an illustrative fixture (run.py); `place` and `lambda` for the fragments the
typer builds (typer.py `check_interpolation` and `inferred_head`); and the generated parser's `module` (eval.py
`library`, checker/heads.py, checker/models.py). Each is the tree as written (`parse_written`): the parse that reads a
list literal as its call (`list_literals`) is a parse of other tokens, cached as its own reading."""
import os
import tempfile
import unittest

from support import ROOT
import hygiene_check
import lexer
import parser

SHARDS = 8
GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")
TYPER_FRAGMENTS = (("place", "self.items"), ("place", "a.b.c"), ("place", "x"),
                   ("lambda", "fn[a, alias b.c]() => 0"), ("lambda", "fn mut[editable a, b]() => 0"), ("lambda", "fn[alias a]() => 0"))


def tracked_sources():
    """Every .ft file the repository tracks; in a tree that is not a git checkout (the exported public tree, a plain
    download), every one outside build output."""
    files = hygiene_check.git_files()
    return sorted(p for p in (hygiene_check.walked_files() if files is None else files) if p.endswith(".ft"))


def holes(toks):
    for t in toks:
        for src, _, _ in (t.interps or ()):
            yield src


def fragments(path, text, module_parsed):
    """(start rule, source) of every reading the tools make of one file after its module reading."""
    if not module_parsed:
        yield "block", "{ " + text + "\n}\n"
    try:
        toks = lexer.lex(text)
    except lexer.LexError:
        return
    for src in holes(toks):
        yield "expr", src
    if text.startswith("// illustrative") or "/corpus/" in "/" + path:
        for line in text.split("\n")[1:]:
            line = line.split("//")[0].strip()
            if line:
                yield "type", line + "\n"
                yield "funcHead", line + "\n"


def outcome(fn):
    try:
        return "tree", fn()
    except Exception as e:  # noqa: BLE001
        return "error", (type(e).__name__, str(e))


def compare(case, shard):
    """Check every reading of the shard's files; returns the number of readings compared."""
    from conformance.generated.fortis_parser import FortisParser
    rec = parser.load_grammar(GRAMMAR)
    saved = os.environ.get(parser.CACHE_ENV)
    readings = 0
    with tempfile.TemporaryDirectory(prefix="fortis-parse-cache-") as where:
        os.environ[parser.CACHE_ENV] = where
        try:
            def check(path, start, src):
                """Compare one reading; returns whether it parsed."""
                try:
                    toks = lexer.lex(src)
                except lexer.LexError:
                    return False
                before = dict(parser.STATS)
                first = outcome(lambda: rec.parse_written(toks, start))
                if parser.STATS["misses"] == before["misses"] + 1 or first[0] == "error":
                    fresh = first                     # the miss's own fresh parse, or a failure (never kept)
                else:
                    fresh = outcome(lambda: rec.derive_parse(toks, start))
                    case.assertTrue(fresh[0] == "tree" and parser.same_tree(fresh[1], first[1]),
                                    f"{path} read as {start}: the first parse differs from a fresh one")
                for label in ("disk", "memo"):
                    if label == "disk":
                        parser._memo.clear()
                    got = outcome(lambda: rec.parse_written(toks, start))
                    same = got[0] == fresh[0] and (parser.same_tree(fresh[1], got[1]) if got[0] == "tree" else got[1] == fresh[1])
                    case.assertTrue(same, f"{path} read as {start}: the {label} parse differs from a fresh one")
                if start == "module" and fresh[0] == "tree":
                    generated = outcome(lambda: FortisParser(toks).parse("module"))
                    for label in ("stored", "hit"):
                        got = outcome(lambda: parser.generated_parse(FortisParser, toks, "module", written=True))
                        same = got[0] == generated[0] and (parser.same_tree(generated[1], got[1]) if got[0] == "tree" else got[1] == generated[1])
                        case.assertTrue(same, f"{path}: the generated parser's {label} parse differs from a fresh one")
                return fresh[0] == "tree"

            for path in tracked_sources()[shard::SHARDS]:
                text = open(os.path.join(ROOT, path), encoding="utf-8", newline="").read()
                parsed = check(path, "module", text)
                readings += 1
                for start, src in fragments(path, text, parsed):
                    check(path, start, src)
                    readings += 1
            if shard == 0:
                for start, src in TYPER_FRAGMENTS:
                    case.assertTrue(check("typer", start, src), src)
                    readings += 1
        finally:
            parser._memo.clear()
            if saved is None:
                os.environ.pop(parser.CACHE_ENV, None)
            else:
                os.environ[parser.CACHE_ENV] = saved
    return readings


def shard_case(shard):
    class Shard(unittest.TestCase):
        def test_every_reading_of_the_shard_parses_alike_with_and_without_the_cache(self):
            self.assertGreater(compare(self, shard), 0)
    Shard.__name__ = Shard.__qualname__ = f"ParseCacheShard{shard}"
    # the module that holds it, by which a spawned worker loads it (unit_check.py; D-2272)
    Shard.__module__ = f"parsing.test_parse_cache_shard_{shard}"
    return Shard
