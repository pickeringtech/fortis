"""List literals (LR 6.2, X-1379): `[a, b]` where an expression begins is a `listLit` node (a `constListLit` in a
constant) in the tree as written, and every parse the checkers and the interpreter read gives the tree of the standard
`List.of(a, b)`, named under an alias no source can write, its new tokens at the brackets' places
(conformance/tools/parser.py `list_literals`). A `[` after an operand is an index or type arguments, as before, and a
line that begins with `[` begins a new statement."""
import unittest

from support import ROOT
import lexer
import parser

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")


def shape(t):
    """A tree's rule names and token texts, without places."""
    if isinstance(t, lexer.Token):
        return t.text
    return (t[0], tuple(shape(c) for c in t[1]))


def names(t):
    if isinstance(t, lexer.Token):
        return set()
    out = {t[0]}
    for c in t[1]:
        out |= names(c)
    return out


class ListLiterals(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)

    def read(self, src, start="module"):
        return self.rec.parse(lexer.lex(src), start)

    def written(self, src, start="module"):
        return self.rec.parse_written(lexer.lex(src), start)

    def standard(self, src, start="module"):
        """The written tree of `src`, whose module alias `p` stands for the standard alias no source can write."""
        def swap(t):
            if isinstance(t, str):
                return parser.STANDARD_ALIAS if t == "p" else t
            return (t[0], tuple(swap(c) for c in t[1]))
        return swap(shape(self.written(src, start)))

    def test_a_literal_is_the_call_it_means(self):
        cases = (("[1, move a, [2],]", "p.List.of(1, move a, p.List.of(2),)", "expr"),
                 ("[]", "p.List.of()", "expr"),
                 ("const xs: List[Int] = [1, 2]\n", "import fortis.prelude as p\nconst xs: List[Int] = p.List.of(1, 2)\n", "module"),
                 ("class Bag {\n  items: List[Int] = []\n}\n", "import fortis.prelude as p\nclass Bag {\n  items: List[Int] = p.List.of()\n}\n", "module"))
        for literal, call, start in cases:
            with self.subTest(literal):
                self.assertEqual(shape(self.read(literal, start)), self.standard(call, start))
        written = "const xs: List[Int] = List.of(1, 2)\n"
        self.assertEqual(shape(self.read(written)), shape(self.written(written)))

    def test_a_map_literal_is_the_call_it_means(self):
        """X-1415: `[k: v, …]` is `Map.of((k, v), …)` and `[:]` is `Map.of()`, of the standard `Map`."""
        cases = (('["a": 1, "b": move x,]', 'p.Map.of(("a", 1), ("b", move x),)', "expr"),
                 ('["a": 1, "b": 2]', 'p.Map.of(("a", 1), ("b", 2))', "expr"),
                 ("[:]", "p.Map.of()", "expr"),
                 ('[1: ["a": 1], 2: [:]]', 'p.Map.of((1, p.Map.of(("a", 1))), (2, p.Map.of()))', "expr"),
                 ('[[1]: 2]', 'p.Map.of((p.List.of(1), 2))', "expr"),
                 ('const m: Map[String, Int] = ["a": 1]\n', 'import fortis.prelude as p\nconst m: Map[String, Int] = p.Map.of(("a", 1))\n', "module"))
        for literal, call, start in cases:
            with self.subTest(literal):
                self.assertEqual(shape(self.read(literal, start)), self.standard(call, start))
        self.assertIn("listLit", names(self.written('["a": 1]', "expr")))

    def test_a_literal_mixes_no_kinds(self):
        for src in ("[1, 2: 3]", "[1: 2, 3]", "[: 1]", "[1:]"):
            with self.subTest(src):
                with self.assertRaises(Exception):
                    self.written(src, "expr")

    def test_a_map_literal_entry_is_at_its_tokens(self):
        tree = self.read('{\n  let m = [\n    1: 2,\n  ]\n}\n', "block")
        found = []

        def walk(t):
            if isinstance(t, lexer.Token):
                if t.text in ("of", "(", ")", ","):
                    found.append((t.text, t.line, t.col))
                return
            for c in t[1]:
                walk(c)
        walk(tree)
        self.assertEqual(found, [("of", 2, 11), ("(", 2, 11), ("(", 2, 11), (",", 3, 6), (")", 3, 9), (",", 3, 9), (")", 4, 3)])

    def test_the_call_is_the_standard_lists_whatever_the_module_names_list(self):
        """The owner's decision of 9 December 2026: a module's own `List` does not change what a literal builds."""
        own = "class List {\n  n: Int\n}\nfunc f() Int => [1].count()\n"
        call = "import fortis.prelude as p\nclass List {\n  n: Int\n}\nfunc f() Int => p.List.of(1).count()\n"
        self.assertEqual(shape(self.read(own)), self.standard(call))
        # a module whose only literal is in a string's hole imports the alias its call names; a module without none
        self.assertIn(parser.STANDARD_ALIAS, repr(shape(self.read('func f() String => "${[1].count()}"\n'))))
        self.assertNotIn(parser.STANDARD_ALIAS, repr(shape(self.read("func f(xs: List[Int]) Int => xs[0]\n"))))
        # a `[` in a string's text, outside its holes, is no literal: the module is read as written (D-2531)
        self.assertNotIn(parser.STANDARD_ALIAS, repr(shape(self.read('func f() String => "[1] ${2}"\n'))))

    def test_the_written_tree_keeps_the_literal(self):
        self.assertIn("listLit", names(self.written("[1, 2,]", "expr")))
        self.assertNotIn("listLit", names(self.read("[1, 2,]", "expr")))
        self.assertIn("constListLit", names(self.written("const xs: List[Int] = [1, 2]\n")))
        self.assertNotIn("constListLit", names(self.read("const xs: List[Int] = [1, 2]\n")))

    def test_a_record_never_shows_the_alias(self):
        """A record about a literal's call reads `List.of(…)`, and a span of the alias alone `List` (X-1379)."""
        import diagnostics
        self.assertEqual(diagnostics.STANDARD_ALIAS, parser.STANDARD_ALIAS)
        alias = parser.STANDARD_ALIAS
        r = diagnostics.make("E-TYP-010", f"the range `{alias}.List.of(1)..9`", "LANG-05-03", "a.ft", 1, 1,
                             {"primary_span": f"{alias} . List . of (", "expected_type": alias, "actual_type": ["x", f"{alias}.List"]})
        self.assertEqual(r["message"], "the range `List.of(1)..9`")
        self.assertEqual(r["fields"], {"primary_span": "List . of (", "expected_type": "List", "actual_type": ["x", "List"]})
        fields = {"primary_span": "xs"}
        self.assertIs(diagnostics.make("E-TYP-010", "m", "LANG-05-03", "a.ft", 1, 1, fields)["fields"], fields)

    def test_the_generated_parser_reads_it_alike(self):
        src = "func f(a: String) List[String] {\n  return [move a, \"b\"]\n}\n"
        toks = lexer.lex(src)
        self.assertEqual(shape(parser.generated_module_parse(toks)), shape(self.read(src)))
        self.assertEqual(shape(parser.generated_module_parse(toks, written=True)), shape(self.written(src)))

    def test_the_call_is_at_the_brackets(self):
        tree = self.read("{\n  let xs: List[Int] = [\n    1,\n  ]\n}\n", "block")
        found = []

        def walk(t):
            if isinstance(t, lexer.Token):
                if t.text in (parser.STANDARD_ALIAS, "List", ".", "of", "(", ")"):
                    found.append((t.text, t.line, t.col))
                return
            for c in t[1]:
                walk(c)
        walk(tree)
        self.assertEqual(found, [("List", 2, 11), (parser.STANDARD_ALIAS, 2, 23), (".", 2, 23), ("List", 2, 23), (".", 2, 23),
                                 ("of", 2, 23), ("(", 2, 23), (")", 4, 3)])

    def test_a_bracket_after_an_operand_is_an_index_or_type_arguments(self):
        self.assertNotIn("listLit", names(self.written("xs[0]", "expr")))
        self.assertNotIn("listLit", names(self.written("List[Int].default()", "expr")))
        self.assertEqual(shape(self.written("[xs[0]][0]", "expr")).__repr__().count("listLit"), 1)
        # inside parentheses a newline ends nothing: the `[` on the next line indexes the name before it
        self.assertNotIn("listLit", names(self.written("{\n  let y = (xs\n    [0])\n}\n", "block")))

    def test_a_line_that_begins_with_a_bracket_is_a_new_statement(self):
        toks = lexer.lex("{\n  let ys = xs\n  [2].count()\n}\n")
        at = [i for i, t in enumerate(toks) if t.text == "["][0]
        self.assertEqual(toks[at - 1].kind, "NL")
        block = self.written("{\n  let ys = xs\n  [2].each(f)\n}\n", "block")
        self.assertEqual(shape(block).__repr__().count("'statement'"), 2)

    def test_a_head_list_stays_the_heads_own(self):
        src = "application Orders {\n  state: OrderBook\n  routes: [OrderBook.get, operations]\n}\n"
        tree = self.read(src)
        self.assertIn("headList", names(tree))
        self.assertNotIn("constListLit", names(tree))

    def test_there_are_no_list_patterns(self):
        src = "func f(n: Int) Int {\n  return match n {\n    [1] => 1\n    _ => 0\n  }\n}\n"
        with self.assertRaises(parser.ParseFailure) as e:
            self.read(src)
        self.assertEqual((e.exception.token.text, e.exception.token.line), ("=>", 3))


if __name__ == "__main__":
    unittest.main()
