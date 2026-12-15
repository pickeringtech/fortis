"""LR 6.4 (X-1377, X-1378): the checked, wrapping and saturating families of `Int` and of each sized integer type, and
the integer functions.

The interpreter's operations are compared with Python's unbounded integers (conformance/tools/integer_families.py's
reference) over the shared case table, which the VM's and native code's unit tests run too, and over seeded random
operands; the generated declarations, effect rows, table and execute fixture are current."""
import io
import random
import unittest
from contextlib import redirect_stdout
from support import ROOT, table_tests, forall
from interpreter.intrinsics import ASSOC, INTEGER_FAMILIES
from interpreter.values import Failure

import importlib.util
_spec = importlib.util.spec_from_file_location("integer_families", ROOT / "conformance/tools/integer_families.py")
families = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(families)


def shown(value) -> str:
    """A result as the table writes it: decimal text, or `code key=value` for a failure."""
    if isinstance(value, Failure):
        return " ".join([value.code] + [f"{k}={v}" for k, v in sorted(value.payload.items())])
    return str(value)


def operation(test, data, expect):
    test.assertEqual(shown(ASSOC[data["type"], data["op"]](None, [int(x) for x in data["args"]])), expect)


def operands(rng):
    """A type, an operation and two operands: anywhere in the type's range, near its bounds, or small, and a shift
    amount around the type's width."""
    name, width, signed = rng.choice(families.TYPES)
    lo, hi = families.bounds(width, signed)
    op = rng.choice(families.all_ops())

    def value():
        return rng.choice([rng.randint(lo, hi), rng.randint(lo, lo + 3), rng.randint(hi - 3, hi), rng.randint(max(lo, -9), 9)])
    second = rng.randint(-2 if signed else 0, width + 1) if op.startswith("shift") else value()
    if not signed:
        second = max(second, 0)
    return name, op, value(), second


class IntegerFamilies(unittest.TestCase):
    def test_x1377_every_type_has_every_operation(self):
        self.assertEqual(set(INTEGER_FAMILIES), {name for name, _, _ in families.TYPES})
        for name, width, signed in families.TYPES:
            self.assertEqual(INTEGER_FAMILIES[name], (width, signed))
            for op in families.all_ops():
                self.assertIn((name, op), ASSOC)
        self.assertNotIn(("Byte", "add"), ASSOC)          # Byte declares no family (X-1377)

    @forall(operands, cases=3000)
    def test_x1377_operations_equal_unbounded_integers(self, case):
        name, op, a, b = case
        self.assertEqual(shown(ASSOC[name, op](None, [a, b])), families.outcome(name, op, [a, b]))

    @forall(lambda rng: rng.choice(families.TYPES) + (rng.random(),), cases=200)
    def test_x1377_wrapping_add_sub_inverse(self, case):
        name, width, signed, fraction = case
        lo, hi = families.bounds(width, signed)
        rng = random.Random(fraction)
        a, b = rng.randint(lo, hi), rng.randint(lo, hi)
        total = ASSOC[name, "wrappingAdd"](None, [a, b])
        self.assertTrue(lo <= total <= hi)
        self.assertEqual(ASSOC[name, "wrappingSub"](None, [total, b]), a)

    @forall(lambda rng: (rng.choice(families.TYPES), rng.choice(families.FUNCTION_NAMES), rng.random()), cases=2000)
    def test_x1378_functions_equal_unbounded_integers(self, case):
        (name, width, signed), op, fraction = case
        if op == "abs" and not signed:
            self.assertNotIn((name, "abs"), ASSOC)        # an unsigned type declares no abs (X-1378)
            return
        rng = random.Random(fraction)
        for args in families.function_arguments(name, width, signed, op, rng)[-3:]:
            self.assertEqual(shown(ASSOC[name, op](None, args)), families.outcome(name, op, args))

    def test_x1377_generated_files_are_current(self):
        out = io.StringIO()
        with redirect_stdout(out):
            status = families.main([])
        self.assertEqual(status, 0, out.getvalue())


class FamilyCases(unittest.TestCase): pass


table_tests(FamilyCases, "runtime/integer_families.json", operation)


if __name__ == "__main__":
    unittest.main()
