import unittest

from support import forall, table_tests
from checker import intervals as iv
from checker.literals import assignable
from checker.types import Named, Refined


def check(test, data, expect):
    op = data["op"]
    if op == "subtype":
        def typ(bounds):
            return Named("Int") if bounds is None else Refined(Named("Int"), *bounds)
        actual = assignable(None, typ(data["a"]), typ(data["b"]))[0]
    elif op == "meet":
        actual = iv.meet(tuple(data["a"]), tuple(data["b"]))
    else:
        actual = iv.arith(op, tuple(data["a"]), tuple(data["b"]))
    if isinstance(actual, tuple):
        actual = list(actual)
    test.assertEqual(actual, expect)


class Intervals(unittest.TestCase):
    pass


table_tests(Intervals, "intervals/arithmetic.json", check)


def operands(rng):
    a = sorted((rng.randint(-20, 20), rng.randint(-20, 20)))
    b = sorted((rng.randint(-20, 20), rng.randint(-20, 20)))
    return a, b


class Properties(unittest.TestCase):
    # Exhaust every concrete operand pair in each generated small interval.
    def contains_results(self, op, value):
        a, b = value
        lo, hi = iv.arith(op, a, b)
        for x in range(a[0], a[1] + 1):
            for y in range(b[0], b[1] + 1):
                result = {"+": lambda: x + y, "-": lambda: x - y, "*": lambda: x * y}[op]()
                self.assertTrue(lo <= result <= hi, (x, y, result, lo, hi))

    @forall(operands)
    def test_add_contains_concrete_results(self, value):
        self.contains_results("+", value)

    @forall(operands)
    def test_subtract_contains_concrete_results(self, value):
        self.contains_results("-", value)

    @forall(operands)
    def test_multiply_contains_concrete_results(self, value):
        self.contains_results("*", value)


def check_invalidation(test, data, expect):
    """LR 6.3 (D-1892, X-1282): a write or loan of a place discards its facts and those of a place holding it, but not
    a collection's length fact when only an element is written; an Array's `i < N` sits under the index. An index may
    be below several collections at once, one pair each (D-2014)."""
    facts = iv.Facts({k: tuple(v) for k, v in data["ints"]}, {}, {})
    for k, v in data["below"]:
        facts.add_below(k, v)
    facts.invalidate(data["invalidate"])
    test.assertEqual(sorted([k, c] for k, v in facts.below.items() for c in v), sorted(expect["below"]))
    test.assertEqual(sorted(facts.ints), sorted(expect["ints"]))


class Invalidation(unittest.TestCase):
    def test_below_key_sits_under_the_place(self):
        self.assertEqual(iv.below_key("i"), "i.#below")
        self.assertTrue(iv.overlaps(iv.below_key("i"), "i"))

    def test_shown_place_writes_index_steps(self):
        self.assertEqual(iv.shown_place("xss.[0].[1]"), "xss[0][1]")
        self.assertEqual(iv.shown_place("h.items"), "h.items")


table_tests(Invalidation, "intervals/invalidation.json", check_invalidation)
