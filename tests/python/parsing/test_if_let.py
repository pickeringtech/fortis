"""`if let` and `while let` (LR 5.2, 5.3, X-1414): the tree as written keeps `let pattern = expr` as the test of an
`if` or `while`, and every parse the checkers and the interpreter read gives the tree of the `match` it means
(conformance/tools/parser.py `if_let_tokens`), its new tokens at written places and its `match` token marked with the
form written. The shared table tests/cases/parser/if_lets.json is read by fortis-syntax's tests too, so both parsers
give the same tree."""
import unittest

from support import ROOT, table_tests
import lexer
import parser

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")
REC = parser.load_grammar(GRAMMAR)


def shape(t):
    """A tree's rule names and token texts, without places."""
    if isinstance(t, lexer.Token):
        return t.text
    return (t[0], tuple(shape(c) for c in t[1]))


def leaves(t):
    if isinstance(t, lexer.Token):
        return [t]
    return [x for c in t[1] for x in leaves(c)]


def reading(test, inp, expect):
    """The reading of the source is the tree of the match written out, from the recogniser and the generated parser."""
    start = inp["start"]
    want = shape(REC.parse_written(lexer.lex(expect), start))
    test.assertEqual(shape(REC.parse(lexer.lex(inp["source"]), start)), want)
    test.assertEqual(shape(parser.generated_module_parse(lexer.lex(inp["source"]), start)), want)


class IfLets(unittest.TestCase):
    def read(self, src, start="block"):
        return REC.parse(lexer.lex(src), start)

    def test_the_written_tree_keeps_the_test(self):
        written = REC.parse_written(lexer.lex("{\n  if let present(x) = o { f(x) }\n}"), "block")
        self.assertIn("ifStmt", str(shape(written)))
        self.assertNotIn("matchExpr", str(shape(written)))
        self.assertNotIn("ifStmt", str(shape(self.read("{\n  if let present(x) = o { f(x) }\n}"))))

    def test_the_match_is_marked_with_the_form_written(self):
        toks = leaves(self.read("{\n  if let present(x) = o { f(x) }\n  while let present(y) = q.pop() { g(y) }\n}"))
        marked = [(t.text, t.rewritten) for t in toks if t.rewritten is not None]
        self.assertEqual(marked, [("match", "if let"), ("match", "while let")])
        plain = leaves(self.read("{\n  match o {\n    present(x) => f(x)\n    null => {}\n  }\n}"))
        self.assertFalse(any(t.rewritten for t in plain))

    def test_new_tokens_stand_at_written_places(self):
        src = "{\n  if let present(x) = o {\n    f(x)\n  } else {\n    g()\n  }\n}"
        toks = leaves(self.read(src))
        at = lambda text: [(t.line, t.col) for t in toks if t.text == text]
        self.assertEqual(at("match"), [(2, 3)])            # the `if`
        self.assertEqual(at("null"), [(4, 5)])             # the `else`
        self.assertEqual(at("=>"), [(2, 21), (4, 5)])       # the `=`, then the `else`
        alone = leaves(self.read("{\n  if let present(x) = o { f(x) }\n}"))
        self.assertEqual([(t.line, t.col) for t in alone if t.text == "null"], [(2, 3)])   # no `else`: the `if`
        loop = leaves(self.read("{\n  l: while let present(x) = q.pop() { f(x) }\n}"))
        self.assertEqual([(t.line, t.col) for t in loop if t.text in ("loop", "break")], [(2, 6), (2, 6)])

    def test_a_list_literal_in_the_test_is_read_too(self):
        tree = REC.parse(lexer.lex("func f() {\n  if let present(x) = [1].first() {\n    g(x)\n  }\n}\n"), "module")
        texts = [t.text for t in leaves(tree)]
        self.assertIn("match", texts)
        self.assertEqual(texts.count(parser.STANDARD_ALIAS), 2)          # the import and the call
        self.assertNotIn("[", texts)

    def test_the_cache_keeps_the_mark(self):
        src = "{\n  if let present(x) = o { f(x) }\n}"
        for _ in range(2):
            toks = leaves(parser.generated_module_parse(lexer.lex(src), "block"))
            self.assertEqual([t.rewritten for t in toks if t.text == "match"], ["if let"])

    def test_old_forms_are_unchanged(self):
        for src in ("{\n  if c { f() } else if d { g() } else { h() }\n}", "{\n  while c { f() }\n}",
                    "{\n  let v = if c { give 1 } else { give 2 }\n}"):
            with self.subTest(src):
                toks = lexer.lex(src)
                self.assertEqual(shape(REC.parse(toks, "block")), shape(REC.parse_written(toks, "block")))

    def test_a_test_that_is_not_one_does_not_parse(self):
        for src in ("if let present(x) o { }", "if let present(x) = o when x > 1 { }", "if let present(x) | null = o { }", "while let = o { }"):
            with self.subTest(src):
                with self.assertRaises(parser.ParseFailure):
                    REC.parse(lexer.lex("{\n  " + src + "\n}"), "block")


table_tests(IfLets, "parser/if_lets.json", reading)


if __name__ == "__main__":
    unittest.main()
