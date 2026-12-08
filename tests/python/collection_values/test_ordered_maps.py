"""LR 6.7, 6.9 (X-1173, X-1174): the interpreter's `OrderedMap` against the shared table, a seeded sequence of
operations against a sorted model, its codec and equality, and `VariantMap.get`."""
import unittest
from support import table_tests, forall
from evaluation.context import evaluator
from interpreter import codec
from interpreter import intrinsics as I
from interpreter.intrinsics import ASSOC, METHODS, OrderedMapVal
from interpreter.values import VOID, EnumValue, FortisError, VariantMapVal, variant_keyed


def normal(value):
    return None if value is VOID else value


def check(test, data, expect):
    it = evaluator()
    value = ASSOC['OrderedMap', 'default'](it, [])
    for k, v in data['initial']:
        METHODS['OrderedMap', 'set'](it, value, [k, v])
    results = [normal(METHODS['OrderedMap', op](it, value, args)) for op, *args in data['ops']]
    test.assertEqual(dict(results=results, items=[list(x) for x in value.entries.values()]), expect)


class OrderedMaps(unittest.TestCase):
    @forall(lambda r: [(r.choice(('set', 'remove')), r.randint(-6, 6), r.randint(0, 99)) for _ in range(r.randint(0, 40))])
    def test_lr6_7_operations_keep_a_sorted_model(self, steps):
        it = evaluator()
        value, model = OrderedMapVal(), {}
        for op, k, v in steps:
            if op == 'set':
                METHODS['OrderedMap', 'set'](it, value, [k, v])
                model[k] = v
            else:
                self.assertEqual(METHODS['OrderedMap', 'remove'](it, value, [k]), model.pop(k, None))
            self.assertEqual(list(value.entries.values()), sorted(model.items()))
            self.assertEqual(METHODS['OrderedMap', 'count'](it, value, []), len(model))

    def test_lr6_7_replacing_keeps_the_stored_key(self):
        it = evaluator()
        value = OrderedMapVal()
        first, second = "apple", "".join(["app", "le"])
        I.ordered_set(it, value, first, 1)
        I.ordered_set(it, value, second, 2)
        (key, stored), = value.entries.values()
        self.assertIs(key, first)
        self.assertEqual(stored, 2)

    def test_lr6_7_text_keys_order_by_scalar(self):
        it = evaluator()
        value = OrderedMapVal()
        for k in ("pear", "Apple", "apple", "fig"):
            I.ordered_set(it, value, k, len(k))
        self.assertEqual([k for k, _ in value.entries.values()], ["Apple", "apple", "fig", "pear"])
        self.assertEqual(value.display(), "{Apple: 5, apple: 5, fig: 3, pear: 4}")

    def test_lr6_7_equality_ignores_how_the_maps_were_built(self):
        it = evaluator()
        a, b = OrderedMapVal(), OrderedMapVal()
        for k in (3, 1, 2):
            I.ordered_set(it, a, k, k * 10)
        for k in (1, 2, 3):
            I.ordered_set(it, b, k, k * 10)
        self.assertTrue(it.equal(a, b))
        I.ordered_set(it, b, 2, 0)
        self.assertFalse(it.equal(a, b))

    def test_lr6_7_codec_puts_decoded_pairs_in_key_order(self):
        it = evaluator()
        d = ("ordered_map", ("int", None, None, None, None), ("int", None, None, None, None))
        value = codec.from_text(d, "[[3,30],[1,10],[2,20]]", it)
        self.assertEqual(list(value.entries.values()), [(1, 10), (2, 20), (3, 30)])
        self.assertEqual(codec.to_text(value), "[[1,10],[2,20],[3,30]]")
        again = codec.from_bytes(d, codec.to_bytes(value, it), it)
        self.assertTrue(it.equal(again, value))
        with self.assertRaises(codec.Invalid) as refused:
            codec.from_text(d, "[[1,10],[1,11]]", it)
        self.assertEqual(refused.exception.code, "codec.invalid")

    def test_lr6_9_variant_map_get_reads_by_variant_name(self):
        it = evaluator()
        statuses = VariantMapVal({"Found": 200, "NotFound": 404}, ())
        self.assertEqual(I.type_name(statuses), "VariantMap")
        self.assertEqual(METHODS['VariantMap', 'get'](it, statuses, [EnumValue("Lookup", "NotFound")]), 404)
        self.assertEqual(METHODS['VariantMap', 'get'](it, statuses, [EnumValue("Lookup", "Found", {"value": 1})]), 200)
        with self.assertRaises(FortisError):
            METHODS['VariantMap', 'get'](it, statuses, [EnumValue("Lookup", "Gone")])

    def test_lr6_9_a_variant_keyed_record_is_a_variant_map(self):
        self.assertTrue(variant_keyed({"Found": 1, "NotFound": 2}))
        self.assertFalse(variant_keyed({"found": 1, "other": 2}))
        self.assertFalse(variant_keyed({}))


table_tests(OrderedMaps, 'collections/ordered_maps.json', check)
