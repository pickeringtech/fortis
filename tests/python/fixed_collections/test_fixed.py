import support
import unittest
from interpreter.fixed import FixedListVal, FixedMapVal, push, set_item, map_set, map_get, map_remove
from interpreter.values import Failure, VOID, deep_copy

class Runtime:
    def __init__(self): self.dropped = []
    def equal(self, a, b): return a == b
    def destroy(self, v): self.dropped.append(v)

class FixedCollections(unittest.TestCase):
    def test_list_boundaries_and_copy(self):
        it = Runtime(); xs = FixedListVal([], 1)
        self.assertIs(push(it, xs, [4]), VOID)
        self.assertEqual(push(it, xs, [8]).code, 'collection.full')
        self.assertEqual(set_item(it, xs, [-1, 9]).payload, {'index': -1})
        self.assertIs(set_item(it, xs, [0, 5]), VOID)
        self.assertEqual(it.dropped, [4])
        clone = deep_copy(xs); clone.items.pop()
        self.assertEqual(xs.items, [5]); self.assertEqual(clone.capacity, 1)
        self.assertIsInstance(push(it, FixedListVal([], 0), [1]), Failure)

    def test_map_order_capacity_and_copy(self):
        it = Runtime(); m = FixedMapVal(capacity=2)
        for k, v in [(2, 20), (1, 10), (2, 21)]: self.assertIs(map_set(it, m, [k, v]), VOID)
        self.assertEqual(map_get(it, m, [2]), 21)
        self.assertEqual(map_set(it, m, [3, 30]).code, 'collection.full')
        self.assertEqual(list(m.entries.values()), [(2, 21), (1, 10)])
        self.assertEqual(it.dropped, [20, 2])
        self.assertEqual(map_remove(it, m, [2]), 21)
        self.assertIsNone(map_remove(it, m, [9]))
        map_set(it, m, [2, 22]); self.assertEqual(list(m.entries.values()), [(1, 10), (2, 22)])
        self.assertEqual(deep_copy(m).capacity, 2)

    def test_codec_bounds_and_tags(self):
        from interpreter import codec
        it = Runtime()
        xs = codec._build_text(("fixedlist", ("int", None, None), 2), [3, 1], it)
        self.assertEqual(codec.to_bytes(xs, it), b"FTB\x01\x08\x02\x03\x06\x03\x02")
        with self.assertRaises(codec.Invalid):
            codec._build_text(("fixedlist", ("int", None, None), 1), [3, 1], it)
        with self.assertRaises(codec.Invalid):
            codec._build_text(("fixedmap", ("int", None, None), ("int", None, None), 2), [[1,2],[1,3]], it)
