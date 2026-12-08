"""v1.0 stream FL (X-1333, D-2136): no code changes a constant. The interpreter builds a module constant once and
hands it to every read; `copy h` and `move h` of it take a copy, so a later read gives the value it was built with,
as native code's per-read build does, and the checkers refuse every other way to change it.
conformance/programs/exec_fl_constant_reads.ft runs the rule on all three backends."""
import unittest

from support import ROOT  # noqa: F401  (puts the repository on the path)
from evaluation.context import evaluator
from interpreter.eval import Env
from interpreter.values import ListVal
from lexer import Token


def tok(text: str, kind: str = "LOWER") -> Token:
    return Token(kind, text, 1, 1)


class ConstantPlaces(unittest.TestCase):
    def interpreter_with(self, value):
        it = evaluator()
        it.consts["ys"] = value                     # a constant already built at its first read
        it.const_nodes["ys"] = None
        return it

    def test_move_of_a_module_constant_takes_a_copy(self):
        built = ListVal([1, 2])
        it = self.interpreter_with(built)
        moved = it.eval_place_tokens([tok("ys")], Env(), move=True)
        self.assertIsNot(moved, built)
        moved.items.append(3)
        self.assertEqual(it.const("ys").items, [1, 2], "a later read gives the value the constant was built with")

    def test_a_read_of_a_module_constant_is_its_value(self):
        built = ListVal([1, 2])
        it = self.interpreter_with(built)
        self.assertIs(it.eval_place_tokens([tok("ys")], Env(), move=False), built)
        self.assertEqual(it.eval_place_tokens([tok("ys")], Env(), move=False).items, [1, 2])


if __name__ == "__main__":
    unittest.main()
