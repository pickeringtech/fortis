"""The lexer finds the punctuation at a position with one alternation of PUNCT in its order (D-2234): the match is the
first entry that starts there, as trying the entries one by one with str.startswith found it, and the tokens of
punctuation-heavy text are the ones that search gives."""
import unittest

from support import forall
import lexer

ALPHABET = "<>=[](){}.,:!?&|^+-*/%@ aZ_0\n\"$`;~#"


def text(rng):
    return "".join(rng.choice(ALPHABET) for _ in range(rng.randint(0, 24)))


def first_by_startswith(src, i):
    return next((p for p in lexer.PUNCT if src.startswith(p, i)), None)


class PunctuationMatch(unittest.TestCase):
    @forall(text, cases=2000, seed=2234)
    def test_the_alternation_finds_the_first_entry_that_starts_at_each_position(self, src):
        for i in range(len(src) + 1):
            m = lexer._PUNCT.match(src, i)
            self.assertEqual(m.group(0) if m else None, first_by_startswith(src, i), (src, i))

    def test_every_entry_and_every_longer_entry_first(self):
        for p in lexer.PUNCT:
            self.assertEqual(lexer._PUNCT.match(p).group(0), first_by_startswith(p, 0))
        self.assertEqual(lexer._PUNCT.match("..<x").group(0), "..<")
        self.assertEqual(lexer._PUNCT.match("...").group(0), "...")
        self.assertEqual(lexer._PUNCT.match(">>=").group(0), ">>")

    def test_refinement_closers_and_unknown_characters(self):
        kinds = [(t.kind, t.text) for t in lexer.lex("let x: Int<0..Int<1..2>> = 1\n")]
        self.assertIn(("REF_CLOSE", ">"), kinds)
        self.assertEqual(sum(1 for k in kinds if k[0] == "REF_CLOSE"), 2)
        kinds = [(t.kind, t.text) for t in lexer.lex("let y: Int<0..9>= 1\n")]
        self.assertIn(("REF_CLOSE", ">"), kinds)
        self.assertIn(("PUNCT", "="), kinds)
        with self.assertRaises(lexer.LexError) as raised:
            lexer.lex("let z = 1 # 2\n")
        self.assertEqual((raised.exception.code, raised.exception.found), ("E-SYN-000", "#"))


if __name__ == "__main__":
    unittest.main()
