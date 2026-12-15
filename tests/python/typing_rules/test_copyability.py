"""LR 6.11 and 12.7: a generic class, enum or newtype is copyable and shareable at its type arguments (X-1381, D-2556).
The shared table runs on both checkers; the budget test judges a type that holds itself at an ever larger argument."""
import unittest
from support import table_tests, ROOT
from mopup.test_checker import check
import lexer
import names
import parser
from tree import find
from checker.decls import DeclChecker


class Copyability(unittest.TestCase):
    pass


table_tests(Copyability, "types/copyability.json", check)

CHAIN = "enum Chain[T] {\n  End\n  Link(value: T, next: Chain[List[T]])\n}\n"


class InstantiationBudget(unittest.TestCase):
    def judge(self, source, text):
        rec = parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf"))
        dc = DeclChecker(names.Library(rec), "budget.ft")
        dc.load(rec.parse(lexer.lex(source), "module"))
        t = dc.type_of(find(rec.parse(lexer.lex("func probe(x: " + text + ") {}\n" + source), "module"), "type"))
        return dc.is_copyable(t), dc.is_shareable(t)

    def test_a_type_that_holds_itself_at_a_larger_argument_ends_not_copyable(self):
        self.assertEqual(self.judge(CHAIN, "Chain[Int]"), (False, False))

    def test_a_deep_instantiation_within_the_budget_is_judged(self):
        source = "class Box[T] {\n  export value: T\n}\n"
        self.assertEqual(self.judge(source, "Box[Box[Box[Box[Int]]]]"), (True, True))
        self.assertEqual(self.judge(source, "Box[Box[Box[Box[AtomicInt]]]]"), (False, True))


if __name__ == "__main__":
    unittest.main()
