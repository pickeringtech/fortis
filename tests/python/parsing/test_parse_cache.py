"""The parse cache (conformance/tools/parser.py `cached_parse`; D-2230): a hit is exactly the tree a fresh parse
gives, around the caller's own tokens, and shares nothing with any other parse; a failure, a tree with a leaf that is
not one of the caller's tokens and a tree with a shared node are never kept; an entry is keyed by the parsing code, the
grammar, the start rule and every field of every token; a damaged entry is a miss; the on-disk cache is written
atomically, by many processes at once, and keeps one version of the parsing code. Every .ft file of the repository is
compared in the parse_cache_shard_* modules."""
import os
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from support import ROOT
import lexer
import parser
from tree import tokens as tree_tokens

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")
SOURCE = 'import fortis.host { Console }\n\nfunc main(console: Console, args: List[String]) {\n  console.print("n ${args.count()}")\n}\n'


class CacheDir:
    """A private on-disk cache and an empty memo for one test."""
    def __enter__(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="fortis-parse-cache-")
        self.saved = {k: os.environ.get(k) for k in (parser.CACHE_ENV, parser.VERIFY_ENV)}
        os.environ[parser.CACHE_ENV] = self.tmp.name
        os.environ.pop(parser.VERIFY_ENV, None)
        parser._memo.clear()
        parser._memo_bytes[0] = 0
        return self.tmp.name

    def __exit__(self, *exc):
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        parser._memo.clear()
        parser._memo_bytes[0] = 0
        self.tmp.cleanup()


def entries(root):
    return sorted(os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs)


def nodes(tree):
    out, stack = [], [tree]
    while stack:
        n = stack.pop()
        if isinstance(n, tuple):
            out.append(n)
            stack.extend(n[1])
    return out


# a process of its own parses SOURCE through the cache directory it is given, and says whether its tree is the fresh one
CHILD = """
import sys
sys.path.insert(0, sys.argv[1])
import lexer, parser
rec = parser.load_grammar(sys.argv[2])
toks = lexer.lex(sys.argv[3])
tree = rec.parse(toks, "module")
print(parser.same_tree(tree, rec.derive_parse(toks, "module")))
"""


class Hits(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)

    def test_a_disk_hit_and_a_memo_hit_are_the_fresh_tree_around_the_callers_tokens(self):
        with CacheDir() as d:
            toks = lexer.lex(SOURCE)
            fresh = self.rec.derive_parse(toks, "module")
            stored = self.rec.parse(toks, "module")
            self.assertEqual(len(entries(d)), 1)
            parser._memo.clear()
            from_disk = self.rec.parse(toks, "module")
            from_memo = self.rec.parse(toks, "module")
            for tree in (stored, from_disk, from_memo):
                self.assertTrue(parser.same_tree(fresh, tree))
            other = lexer.lex(SOURCE)              # another caller, its own tokens
            again = self.rec.parse(other, "module")
            self.assertTrue(parser.same_tree(self.rec.derive_parse(other, "module"), again))
            leaves = {id(t) for t in tree_tokens(again)}
            self.assertTrue(leaves <= {id(t) for t in other})
            self.assertFalse(leaves & {id(t) for t in toks})

    def test_a_hit_shares_no_node_or_list_with_another_hit(self):
        with CacheDir():
            toks = lexer.lex(SOURCE)
            self.rec.parse(toks, "module")
            a, b = self.rec.parse(toks, "module"), self.rec.parse(toks, "module")
            ids_a = {id(n) for n in nodes(a)} | {id(n[1]) for n in nodes(a)}
            self.assertFalse(ids_a & ({id(n) for n in nodes(b)} | {id(n[1]) for n in nodes(b)}))
            a[1].append(("changed", []))
            self.assertTrue(parser.same_tree(self.rec.derive_parse(toks, "module"), self.rec.parse(toks, "module")))

    def test_the_generated_parser_is_cached_under_its_own_key(self):
        from conformance.generated.fortis_parser import FortisParser
        with CacheDir() as d:
            toks = lexer.lex(SOURCE)
            fresh = FortisParser(toks).parse("module")
            self.assertTrue(parser.same_tree(fresh, parser.generated_parse(FortisParser, toks, "module")))
            self.assertTrue(parser.same_tree(fresh, parser.generated_parse(FortisParser, toks, "module")))
            self.rec.parse(toks, "module")
            self.assertEqual(len(entries(d)), 2)          # the recogniser's entry is another one

    def test_verification_parses_again_and_refuses_a_wrong_entry(self):
        with CacheDir():
            toks = lexer.lex("func f() {}\n")
            tree = self.rec.parse(toks, "module")
            key = parser._key(toks, "module", "recogniser:" + self.rec.grammar_key())
            wrong = ("module", [toks[0]])
            parser._memo_put(key, parser.encode_tree(wrong, toks))
            self.assertEqual(self.rec.parse(toks, "module"), wrong)           # an entry is trusted ...
            os.environ[parser.VERIFY_ENV] = "1"
            with self.assertRaises(AssertionError):                            # ... unless verification is on
                self.rec.parse(toks, "module")
            parser._memo_put(key, parser.encode_tree(tree, toks))
            self.assertTrue(parser.same_tree(tree, self.rec.parse(toks, "module")))


class NotKept(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)

    def test_a_failure_is_never_kept(self):
        with CacheDir() as d:
            toks = lexer.lex("func f( {\n")
            for _ in range(2):
                with self.assertRaises(parser.ParseFailure):
                    self.rec.parse(toks, "module")
            self.assertEqual(entries(d), [])
            self.assertEqual(len(parser._memo), 0)

    def test_a_tree_with_a_leaf_that_is_not_a_callers_token_is_not_kept(self):
        with CacheDir() as d:
            toks = lexer.lex("x\n")
            foreign = lexer.Token("LOWER", "x", 1, 1)
            got = parser.cached_parse(toks, "expr", "test", lambda: ("expr", [foreign]))
            self.assertIs(got[1][0], foreign)
            self.assertEqual(entries(d), [])
            self.assertIsNone(parser.encode_tree(("expr", [foreign]), toks))

    def test_a_tree_that_shares_a_node_or_a_list_is_not_kept(self):
        toks = lexer.lex("x\n")
        shared = ("name", [toks[0]])
        self.assertIsNone(parser.encode_tree(("expr", [shared, shared]), toks))
        kids = [toks[0]]
        self.assertIsNone(parser.encode_tree(("expr", [("a", kids), ("b", kids)]), toks))
        self.assertIsNone(parser.encode_tree(("expr", [("a",)]), toks))
        self.assertIsNone(parser.encode_tree(("expr", (toks[0],)), toks))

    def test_a_token_with_attributes_beyond_its_fields_is_parsed_without_the_cache(self):
        with CacheDir() as d:
            toks = lexer.lex("x\n")
            toks[0]._block_origin = "fortis.web.ssr"
            self.assertIsNone(parser._key(toks, "expr", "k"))
            self.rec.parse(toks, "expr")
            self.assertEqual(entries(d), [])

    def test_off_keeps_only_the_memo(self):
        with CacheDir() as d:
            os.environ[parser.CACHE_ENV] = "off"
            toks = lexer.lex(SOURCE)
            self.rec.parse(toks, "module")
            self.assertEqual(entries(d), [])
            self.assertEqual(len(parser._memo), 1)


class Keys(unittest.TestCase):
    def test_every_token_field_the_start_rule_the_grammar_and_the_parser_are_in_the_key(self):
        base = lexer.lex(SOURCE)
        key = parser._key(base, "module", "p")
        self.assertEqual(key, parser._key(lexer.lex(SOURCE), "module", "p"))
        for field, value in (("kind", "UPPER"), ("text", "y"), ("line", 9), ("col", 9), ("interps", [("a", 1, 1)]), ("closes_type_args", True)):
            toks = lexer.lex(SOURCE)
            setattr(toks[3], field, value)
            self.assertNotEqual(key, parser._key(toks, "module", "p"), field)
        self.assertNotEqual(key, parser._key(base, "block", "p"))
        self.assertNotEqual(key, parser._key(base, "module", "q"))

    def test_a_grammar_with_other_rules_has_another_key(self):
        a = parser.load_grammar(GRAMMAR)
        b = parser.Recogniser(dict(a.rules))
        self.assertEqual(a.grammar_key(), b.grammar_key())
        b2 = parser.Recogniser({**a.rules, "expr": a.rules["primaryExpr"]})
        self.assertNotEqual(a.grammar_key(), b2.grammar_key())

    def test_load_grammar_gives_a_fresh_recogniser_each_time(self):
        a, b = parser.load_grammar(GRAMMAR), parser.load_grammar(GRAMMAR)
        self.assertIsNot(a, b)
        self.assertIsNot(a.rules, b.rules)
        self.assertEqual(a.rules, b.rules)
        self.assertEqual(a.grammar_key(), parser.Recogniser(a.rules).grammar_key())


class Disk(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)

    def test_a_damaged_entry_is_a_miss_and_is_written_again(self):
        with CacheDir() as d:
            toks = lexer.lex(SOURCE)
            self.rec.parse(toks, "module")
            path, = entries(d)
            key = os.path.basename(os.path.dirname(path)) + os.path.basename(path)
            with open(path, "rb") as f:
                good = f.read()
            for damage in (b"", b"x" * 40, good[:-3], good[:32] + b"\x80\x05N.", good[:40] + bytes([good[40] ^ 1]) + good[41:]):
                with open(path, "wb") as f:
                    f.write(damage)
                self.assertIsNone(parser._disk_get(key))
                parser._memo.clear()
                self.assertTrue(parser.same_tree(self.rec.derive_parse(toks, "module"), self.rec.parse(toks, "module")))
                self.assertIsNotNone(parser._disk_get(key))          # the miss wrote it again

    def test_an_entry_never_loads_a_class_or_an_index_outside_the_tokens(self):
        import collections
        import pickle
        toks = lexer.lex("x\n")
        with self.assertRaises(ValueError):
            parser.decode_tree(pickle.dumps(("expr", [collections.OrderedDict()])), toks)
        with self.assertRaises(ValueError):
            parser.decode_tree(pickle.dumps(["expr", []]), toks)              # a root that is not a node
        tree = ("expr", [toks[0]])
        blob = parser.encode_tree(tree, toks)
        self.assertTrue(parser.same_tree(tree, parser.decode_tree(blob, toks)))
        with self.assertRaises(ValueError):
            parser.decode_tree(blob, toks[:0])                                # an index outside the caller's tokens

    def test_many_processes_share_one_directory(self):
        with CacheDir() as d:
            env = dict(os.environ, **{parser.CACHE_ENV: d})
            command = [sys.executable, "-I", "-c", CHILD, str(ROOT / "conformance" / "tools"), GRAMMAR, SOURCE]
            children = [subprocess.Popen(command, env=env, stdout=subprocess.PIPE, text=True, encoding="utf-8") for _ in range(6)]
            outputs = [c.communicate(timeout=120)[0].strip() for c in children]
            self.assertEqual(outputs, ["True"] * 6)
            self.assertEqual(len(entries(d)), 1)
            self.assertFalse([e for e in entries(d) if os.path.basename(e).startswith(".tmp-")])
            toks = lexer.lex(SOURCE)
            parser._memo.clear()
            self.assertTrue(parser.same_tree(self.rec.derive_parse(toks, "module"), self.rec.parse(toks, "module")))

    def test_a_new_version_of_the_parsing_code_removes_the_older_ones(self):
        with CacheDir() as d:
            old = os.path.join(d, "0" * 24)
            os.makedirs(os.path.join(old, "ab"))
            open(os.path.join(old, "ab", "cd"), "wb").close()
            self.rec.parse(lexer.lex(SOURCE), "module")
            self.assertEqual(sorted(os.listdir(d)), [parser.code_key()[:24]])

    def test_an_unwritable_directory_is_only_slower(self):
        with CacheDir() as d:
            blocked = os.path.join(d, "file")
            open(blocked, "w", encoding="utf-8", newline="").close()
            os.environ[parser.CACHE_ENV] = blocked             # a file where the directory would be
            toks = lexer.lex(SOURCE)
            self.assertTrue(parser.same_tree(self.rec.derive_parse(toks, "module"), self.rec.parse(toks, "module")))

    def test_the_memo_is_bounded(self):
        with CacheDir():
            saved = parser._MEMO_LIMIT
            parser._MEMO_LIMIT = 1
            try:
                self.rec.parse(lexer.lex(SOURCE), "module")
                self.rec.parse(lexer.lex("func f() {}\n"), "module")
                self.assertLessEqual(len(parser._memo), 1)
            finally:
                parser._MEMO_LIMIT = saved


HEAD = "context Shop {\n  pay: Payments\n  ship: Shipping\n}\n"
# a process of its own parses HEAD twice through the generated parser and the cache, and says whether it imported the
# generated module and how many times it read the grammar
LAZY_CHILD = """
import sys
sys.path.insert(0, sys.argv[1])
sys.path.insert(0, sys.argv[1] + "/conformance/tools")
import ebnf, lexer, parser
reads = []
load = ebnf.load
ebnf.load = lambda path: reads.append(path) or load(path)
first = parser.generated_module_parse(lexer.lex(sys.argv[2]), "module")
imported = "conformance.generated.fortis_parser" in sys.modules
again = parser.generated_module_parse(lexer.lex("context Other {\\n  x: Y\\n}\\n"), "module")
print(imported, len(reads))
"""


class GeneratedParser(unittest.TestCase):
    def test_the_lazy_parse_is_the_generated_parsers_tree_under_the_same_key(self):
        from conformance.generated.fortis_parser import FortisParser
        with CacheDir() as d:
            toks = lexer.lex(HEAD)
            fresh = FortisParser(toks).parse("module")
            self.assertTrue(parser.same_tree(fresh, parser.generated_module_parse(toks, "module")))
            self.assertTrue(parser.same_tree(fresh, parser.generated_parse(FortisParser, toks, "module")))
            self.assertEqual(len(entries(d)), 1)          # one key: generated_parse found the lazy parse's entry
            self.assertEqual(fresh, parser.load_grammar(GRAMMAR).parse(toks, "module"))

    def test_a_hit_imports_no_parser_and_head_bodies_read_the_grammar_once(self):
        with CacheDir() as d:
            env = dict(os.environ, **{parser.CACHE_ENV: d})
            command = [sys.executable, "-I", "-c", LAZY_CHILD, str(ROOT), HEAD]
            cold = subprocess.run(command, env=env, capture_output=True, text=True, encoding="utf-8", timeout=120)
            self.assertEqual(cold.stdout.split(), ["True", "1"], cold.stderr[-2000:])    # two parses with a head body, one read
            warm = subprocess.run(command, env=env, capture_output=True, text=True, encoding="utf-8", timeout=120)
            self.assertEqual(warm.stdout.split(), ["False", "0"], warm.stderr[-2000:])   # a hit needs no parser

    def test_the_generated_head_body_uses_the_grammar_read_once(self):
        import inspect
        from conformance.generated import fortis_parser
        self.assertIn("_ref.load_grammar(", inspect.getsource(fortis_parser.Parser.head_body))
        self.assertIn("_ref.load_grammar(", (ROOT / "conformance" / "tools" / "gen_parser.py").read_text(encoding="utf-8"))


class Bound(unittest.TestCase):
    def test_the_entries_used_longest_ago_go_first(self):
        with CacheDir() as d:
            rec = parser.load_grammar(GRAMMAR)
            for i in range(12):
                rec.parse(lexer.lex(f"func f{i}() {{}}\n"), "module")
            paths = sorted(entries(d))
            self.assertEqual(len(paths), 12)
            for i, path in enumerate(paths):
                os.utime(path, ns=(1_000_000_000 * (i + 1), 1_000_000_000 * (i + 1)))
            oldest = paths[0]
            parser._memo.clear()
            key = os.path.basename(os.path.dirname(oldest)) + os.path.basename(oldest)
            self.assertIsNotNone(parser._disk_get(key))          # a hit marks it used now
            size = sum(os.path.getsize(p) for p in paths)
            kept = parser.bound_cache(parser.cache_dir(), limit=size // 2)
            left = entries(d)
            self.assertLessEqual(kept, size // 2 * 3 // 4)
            self.assertEqual(kept, sum(os.path.getsize(p) for p in left))
            self.assertIn(oldest, left)                          # used last, so kept
            self.assertNotIn(paths[1], left)                     # used longest ago, so removed
            self.assertEqual(parser.bound_cache(parser.cache_dir(), limit=size), kept)   # under the limit: nothing goes

    def test_the_limit_comes_from_the_environment(self):
        with mock.patch.dict(os.environ, {parser.CACHE_LIMIT_ENV: "3"}):
            self.assertEqual(parser.cache_limit(), 3 * 1024 * 1024)
        with mock.patch.dict(os.environ, {parser.CACHE_LIMIT_ENV: "many"}):
            self.assertEqual(parser.cache_limit(), 512 * 1024 * 1024)


if __name__ == "__main__":
    unittest.main()
