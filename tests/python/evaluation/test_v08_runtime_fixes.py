"""v0.8 review round 1, runtime (stream R8): the rules the interpreter keeps for every shape, checked as rules.

- 7.9 (D-1671): every intrinsic that hands back a value it removed or replaced makes it a statement temporary, and the
  table that says so covers every such declaration in the library.
- 7.9 (D-1681, D-1682): every `try` intrinsic that rejects an owned argument destroys it in the call, value first.
- 6.10 (D-1672): a `Decimal` key is its value, not its representation.
- 6.10 (D-1670): `<` and `compare` agree for every built-in Comparable, `Bool` and `Scalar` included.
- 6.7 (D-1679): an `OrderedMap` lookup takes O(log n) comparisons over a slot index that survives direct changes.
- 14 (D-1673): a failing checked operator carries its own position.
- 6.5, 15 (D-1680, D-1684): `Decimal.round` fails as an outcome; a `Duration` unit past its range saturates.
"""
import re
import unittest

from support import ROOT, forall
from evaluation.context import evaluator
from interpreter import numeric
from interpreter import intrinsics as I
from interpreter.eval import FRESH_RESULTS, REJECTED_ON_FAILURE, RegionFailure, Scalar
from interpreter.executor import DefectSignal
from interpreter.intrinsics import ASSOC, METHODS, OrderedMapVal, freeze
from interpreter.values import ClassInfo, Failure, FortisError, Instance, ListVal

LIBRARY = sorted((ROOT / "library" / "fortis").glob("*.ft"))
CLASS = re.compile(r"^export (?:trusted )?class (\w+)(?:\[([^\]]*)\])?")
FUNC = re.compile(r"^  export trusted ((?:\w+ )*)func (\w+)\(([^)]*)\)\s*(.*)$")


def declarations():
    """(class, name, modifiers, parameters, result, type parameters) of every intrinsic method the library declares."""
    out = []
    for path in LIBRARY:
        owner, params = None, ()
        for line in path.read_text(encoding="utf-8").splitlines():
            c = CLASS.match(line)
            if c:
                owner, params = c.group(1), tuple(p.strip() for p in (c.group(2) or "").split(",") if p.strip())
                continue
            f = FUNC.match(line)
            if f and owner:
                out.append((owner, f.group(2), f.group(1).split(), f.group(3), f.group(4).strip(), params))
    return out


def token(n):
    return Instance(ClassInfo("Token", {}, {}, {}, cleanup="Token"), {"n": n})


class Recorder:
    """An evaluator whose `destroy` records what it destroys, in order."""

    def __init__(self):
        self.it = evaluator()
        self.dropped = []
        self.it.destroy = lambda v, abandoned=None: self.dropped.append(v)


class FreshResults(unittest.TestCase):
    def test_lr7_9_every_handed_back_element_is_listed(self):
        # a non-pure intrinsic method whose result is its class's own element type, optional or not, hands back a
        # value it held: List.pop, Map.remove, OrderedMap.remove, FixedList.pop, FixedMap.remove, MutexGuard.replace
        found = set()
        for owner, name, mods, params, result, tparams in declarations():
            if "pure" in mods or not tparams:
                continue
            ret = result.rstrip("?").strip()
            if ret in tparams and ("editable self" in params or name == "replace"):
                found.add((owner, name))
        self.assertTrue({("OrderedMap", "remove"), ("FixedMap", "remove"), ("List", "pop")} <= found)
        self.assertEqual(found - FRESH_RESULTS, set())

    def test_lr7_9_every_rejecting_try_intrinsic_is_listed(self):
        # a `try` intrinsic with an owned parameter may reject it; `Outcome.collect` consumes its list whole
        for owner, name, mods, params, result, tparams in declarations():
            if "try" not in mods or "owned" not in params or (owner, name) == ("Outcome", "collect"):
                continue
            names = [p.strip() for p in params.split(",") if p.strip() and not p.strip().endswith("self")]
            owned = [i for i, p in enumerate(names) if ": owned " in p]
            self.assertEqual(REJECTED_ON_FAILURE.get((owner, name)), tuple(reversed(owned)), (owner, name))

    def test_lr7_9_a_removed_value_becomes_a_statement_temporary(self):
        for owner, name in sorted(FRESH_RESULTS & {("OrderedMap", "remove"), ("Map", "remove"), ("List", "pop"),
                                                   ("FixedList", "pop"), ("FixedMap", "remove")}):
            it = evaluator()
            it.temps.append({})
            v = token(1)
            self.assertIs(it.intrinsic_ownership(owner, name, [0], v), v)
            self.assertIn(id(v), it.temps[-1], (owner, name))

    @forall(lambda r: r.choice(sorted(REJECTED_ON_FAILURE)))
    def test_lr7_9_a_rejected_value_is_destroyed_in_the_call_value_first(self, key):
        rec = Recorder()
        rec.it.temps.append({})
        args = [token(i) for i in range(3)]
        for a in args:
            rec.it.fresh_add(a)
        out = Failure("collection.full", {})
        self.assertIs(rec.it.intrinsic_ownership(key[0], key[1], args, out), out)
        want = [args[i] for i in REJECTED_ON_FAILURE[key]]
        self.assertEqual(rec.dropped, want)
        for a in want:
            self.assertNotIn(id(a), rec.it.temps[-1])     # the statement end does not destroy it again

    def test_lr10_7_a_failed_collect_destroys_the_rest_in_index_order(self):
        rec = Recorder()
        rec.it.temps.append({})
        bad = Failure("test.bad", {})
        items = [token(1), bad, token(3), Failure("test.other", {}), token(5)]
        lst = ListVal(list(items))
        rec.it.fresh_add(lst)
        self.assertIs(rec.it.intrinsic_ownership("Outcome", "collect", [lst], bad), bad)
        self.assertEqual(rec.dropped, [items[0], items[2], items[4]])
        self.assertEqual(lst.items, [])
        self.assertNotIn(id(lst), rec.it.temps[-1])

    def test_lr7_9_a_success_destroys_nothing(self):
        rec = Recorder()
        rec.it.temps.append({})
        rec.it.intrinsic_ownership("FixedMap", "set", [token(1), token(2)], None)
        self.assertEqual(rec.dropped, [])


def decimals(r):
    coeff = r.randrange(0, 10 ** 6)
    scale = r.randrange(0, 6)
    extra = r.randrange(0, 6)
    return numeric.Dec(r.random() < 0.5 and coeff != 0, coeff, scale), numeric.Dec(r.random() < 0.5 and coeff != 0, coeff * 10 ** extra, scale + extra)


class DecimalKeys(unittest.TestCase):
    @forall(decimals)
    def test_lr6_10_equal_values_have_one_key(self, pair):
        a, b = pair
        b = numeric.Dec(a.neg, b.coeff, b.scale) if a.coeff else b
        self.assertEqual(freeze(a), freeze(b))
        self.assertEqual(hash(freeze(a)), hash(freeze(b)))

    def test_lr6_10_signed_zero_and_trailing_zeros(self):
        self.assertEqual(freeze(numeric.Dec(True, 0, 3)), freeze(numeric.Dec(False, 0, 0)))
        self.assertEqual(numeric.dec_key(numeric.Dec(False, 1500, 3)), (False, 15, 1))
        self.assertNotEqual(freeze(numeric.Dec(False, 15, 1)), freeze(numeric.Dec(True, 15, 1)))
        self.assertNotEqual(freeze(numeric.Dec(False, 15, 1)), freeze(numeric.Dec(False, 15, 2)))

    @forall(decimals)
    def test_lr6_10_key_equality_is_value_equality(self, pair):
        a, b = pair
        self.assertEqual(freeze(a) == freeze(b), numeric.dec_cmp(a, b) == 0)

    def test_lr6_10_nested_keys_and_map_lookup(self):
        it = evaluator()
        m = ASSOC["Map", "default"](it, [])
        METHODS["Map", "set"](it, m, [(numeric.Dec(False, 10, 1), "x"), 1])
        self.assertTrue(METHODS["Map", "containsKey"](it, m, [(numeric.Dec(False, 100, 2), "x")]))
        s = ASSOC["Set", "default"](it, [])
        self.assertTrue(METHODS["Set", "add"](it, s, [numeric.Dec(True, 0, 1)]))
        self.assertFalse(METHODS["Set", "add"](it, s, [numeric.Dec(False, 0, 0)]))


class ComparableOrder(unittest.TestCase):
    OPS = ("<", "<=", ">", ">=")

    @forall(lambda r: (chr(r.choice((r.randrange(0x20, 0xD800), r.randrange(0xE000, 0x110000)))),
                       chr(r.choice((r.randrange(0x20, 0xD800), r.randrange(0xE000, 0x110000))))))
    def test_lr6_10_scalar_orders_by_code_point(self, pair):
        it = evaluator()
        a, b = Scalar(pair[0]), Scalar(pair[1])
        want = (ord(pair[0]) > ord(pair[1])) - (ord(pair[0]) < ord(pair[1]))
        self.assertEqual(it.compare3(a, b), want)
        for op in self.OPS:
            self.assertEqual(it.binary(op, a, b), it.binary(op, pair[0], pair[1]))

    def test_lr6_10_bool_orders_false_first(self):
        it = evaluator()
        self.assertEqual([it.binary(op, False, True) for op in self.OPS], [True, True, False, False])
        self.assertEqual([it.binary(op, True, True) for op in self.OPS], [False, True, False, True])
        self.assertEqual(it.compare3(True, False), 1)

    @forall(lambda r: (r.choice((1, "a", True, numeric.Dec(False, 1, 0), Scalar("a"))), r.choice((1, "a", True, numeric.Dec(False, 1, 0), Scalar("a")))))
    def test_lr6_10_operators_agree_with_compare(self, pair):
        it = evaluator()
        a, b = pair
        try:
            c = it.compare3(a, b)
        except FortisError:
            for op in self.OPS:
                self.assertRaises(FortisError, it.binary, op, a, b)
            return
        self.assertEqual([it.binary(op, a, b) for op in self.OPS], [c < 0, c <= 0, c > 0, c >= 0])

    def test_lr6_5_float_comparisons_stay_ieee(self):
        it = evaluator()
        nan = float("nan")
        self.assertEqual([it.binary(op, nan, 1.0) for op in self.OPS], [False] * 4)
        self.assertEqual([it.binary(op, numeric.F32.of(1.0), numeric.F32.of(2.0)) for op in self.OPS], [True, True, False, False])


class CountingIt:
    def __init__(self):
        self.calls = 0

    def compare3(self, a, b):
        self.calls += 1
        return (a > b) - (a < b)

    def destroy(self, v, abandoned=None):
        pass


class OrderedLookup(unittest.TestCase):
    @forall(lambda r: r.randrange(1, 3000), cases=20)
    def test_lr6_7_lookup_is_logarithmic(self, n):
        it = CountingIt()
        m = OrderedMapVal()
        for k in range(n):
            I.ordered_set(it, m, k, k)
        for probe in (-1, 0, n // 2, n - 1, n):
            it.calls = 0
            I.ordered_find(it, m, probe)
            self.assertLessEqual(it.calls, n.bit_length() + 1)

    def test_lr6_7_a_direct_change_rebuilds_the_index(self):
        it = CountingIt()
        m = OrderedMapVal()
        for k in (3, 1, 2):
            I.ordered_set(it, m, k, k)
        m.entries.clear()                                   # a consuming `for` empties the map in place
        self.assertEqual(I.ordered_find(it, m, 2), (0, None))
        I.ordered_set(it, m, 5, 5)
        I.ordered_set(it, m, 4, 4)
        self.assertEqual([k for k, _ in m.entries.values()], [4, 5])
        self.assertEqual(METHODS["OrderedMap", "remove"](it, m, [4]), 4)
        self.assertEqual(m.order, list(m.entries))


class OperatorSites(unittest.TestCase):
    def test_lr14_a_region_failure_carries_its_operator(self):
        it = evaluator()
        tok = type("Tok", (), {"line": 7, "col": 21, "text": "+"})()
        it.regions.append({(7, 21)})
        with self.assertRaises(RegionFailure) as caught:
            it.checked(tok, numeric.INT64_MAX if hasattr(numeric, "INT64_MAX") else 2 ** 63 - 1, 1)
        self.assertIs(caught.exception.tok, tok)
        self.assertEqual(caught.exception.failure.code, "numeric.overflow")


class TotalAndFallibleNumerics(unittest.TestCase):
    def test_lr6_5_round_overflow_is_an_outcome(self):
        it = evaluator()
        mode = type("Mode", (), {})()
        it.variant_name = lambda v: "HalfEven"
        out = ASSOC["Decimal", "round"](it, [numeric.Dec(False, numeric.MAX_COEFF, 0), 1, mode])
        self.assertIsInstance(out, Failure)
        self.assertEqual((out.code, out.payload), ("numeric.overflow", {"operation": "round"}))
        self.assertEqual(ASSOC["Decimal", "round"](it, [numeric.Dec(False, 2345, 3), 2, mode]), numeric.Dec(False, 234, 2))

    def test_lr15_duration_units_saturate(self):
        """The owner's decision of 10 December 2026, review Q8 (D-1684): past what a `Duration` holds, the unit
        constructors give the largest one, never the `numeric.overflow` defect."""
        it = evaluator()
        limits = {"days": 106751, "hours": 2562047, "minutes": 153722867, "seconds": 9223372036, "milliseconds": 9223372036854}
        for unit, n in limits.items():
            self.assertLess(ASSOC["Duration", unit](it, [n]).ns, 2 ** 63 - 1)
            for past in (n + 1, n * 1000, 2 ** 80):
                self.assertEqual(ASSOC["Duration", unit](it, [past]).ns, 2 ** 63 - 1)


if __name__ == "__main__":
    unittest.main()
