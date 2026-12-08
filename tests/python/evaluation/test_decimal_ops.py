"""Checked Decimal operators call the existing numeric family and stop at its first failure."""
import unittest
from support import forall
from evaluation.context import evaluator
from interpreter.eval import Env, RegionFailure
from interpreter.numeric import Dec
from interpreter.values import Failure
from lexer import Token, lex

class DecimalOps(unittest.TestCase):
    @forall(lambda rng: (rng.randint(-10000, 10000), rng.randint(-10000, 10000)))
    def test_checked_decimal_ring(self, pair):
        it = evaluator()
        it.regions.append({(1, 1)})
        a, b = (Dec(n < 0, abs(n), 2) for n in pair)
        add = it.checked(Token("PUNCT", "+", 1, 1), a, b)
        self.assertEqual(it.checked(Token("PUNCT", "-", 1, 1), add, b), a)

    def test_checked_failure_and_boundary(self):
        it = evaluator()
        tok = Token("PUNCT", "/", 1, 1)
        a, b = Dec(False, 1, 0), Dec(False, 0, 0)
        self.assertIsNone(it.checked(tok, a, b))
        it.regions.append({(1, 1)})
        with self.assertRaises(RegionFailure) as raised:
            it.checked(tok, a, b)
        self.assertEqual(raised.exception.failure.code, "numeric.divide_by_zero")

    def test_region_stops_before_later_division(self):
        it = evaluator()
        node = it.rec.parse(lex("79228162514264337593543950335d * 2d + 1d / 0d"), "expr")
        value = it.eval_left(node, Env(it.globals))
        self.assertIsInstance(value, Failure)
        self.assertEqual(value.code, "numeric.overflow")
        self.assertEqual(it.regions, [])
