"""LR 6.9 (X-1404): which representations may derive `Arithmetic`, and which operands the unit table reads as a
literal. fortis-types' `arithmetic_rep`, `int_literal` and `number_literal` are the same functions."""
import unittest

import support  # noqa: F401  (puts the reference frontend on the path)

from lexer import lex  # noqa: E402
from checker.decls import arithmetic_rep
from checker.typer import int_literal, number_literal
from checker.types import Named, Refined


def operand(text):
    """An operand node made of `text`'s tokens, as the typer meets it."""
    return ("expr", [t for t in lex(text) if t.kind not in ("NL", "EOF", "NEWLINE")])


class Representations(unittest.TestCase):
    def test_numbers_derive(self):
        for t in (Named("Int"), Named("Int32"), Named("UInt8"), Named("Byte"), Refined(Named("Int"), 0, None),
                  Refined(Named("Int16"), -5, 5), Named("Decimal"), Named("Float"), Named("Float32")):
            self.assertIsNotNone(arithmetic_rep(t), t)

    def test_other_representations_do_not(self):
        for t in (Named("String"), Named("Bool"), Named("BigInt"), Named("Duration"), Named("List", (Named("Int"),)),
                  Named("Pence", (), "pkg/money"), Named("Int", (), "pkg/mine"), None):
            self.assertIsNone(arithmetic_rep(t), t)

    def test_the_base_of_a_refinement_is_its_base(self):
        self.assertEqual(arithmetic_rep(Refined(Named("Int32"), 1, None)), Named("Int32"))


class Literals(unittest.TestCase):
    def test_integer_literals(self):
        for text, value in (("5", 5), ("-5", -5), ("(5)", 5), ("((-7))", -7), ("0x10", 16), ("1_000", 1000)):
            self.assertEqual(int_literal(operand(text)), value, text)

    def test_other_operands_are_no_integer_literal(self):
        for text in ("a", "5 + 1", "(1) + (2)", "2d", "2.0", "-a", "f(5)", "Pence(5)"):
            self.assertIsNone(int_literal(operand(text)), text)
        self.assertIsNone(int_literal(None))

    def test_a_literal_of_the_representation_kind(self):
        self.assertTrue(number_literal(operand("2d"), "Decimal"))
        self.assertTrue(number_literal(operand("(-1.5d)"), "Decimal"))
        self.assertTrue(number_literal(operand("2.0"), "Float"))
        self.assertTrue(number_literal(operand("2.0f32"), "Float32"))
        self.assertFalse(number_literal(operand("2.0"), "Float32"))
        self.assertFalse(number_literal(operand("2.0f32"), "Float"))
        self.assertFalse(number_literal(operand("2"), "Decimal"))
        self.assertFalse(number_literal(operand("2d"), "Float"))
        self.assertFalse(number_literal(operand("x"), "Decimal"))


if __name__ == "__main__":
    unittest.main()
