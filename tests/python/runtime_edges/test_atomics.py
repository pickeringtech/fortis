"""v0.7 R6: atomic updates are indivisible and compareExchange returns a Bool."""
import unittest
from interpreter.intrinsics import ASSOC, METHODS

class Atomics(unittest.TestCase):
    def test_operations_and_compare_exchange(self):
        for kind, start, changed in (("AtomicInt", 4, 9), ("AtomicBool", False, True)):
            value = ASSOC[(kind, "create")](None, [start])
            self.assertEqual(METHODS[(kind, "load")](None, value, []), start)
            cas = METHODS[(kind, "compareExchange")]
            self.assertFalse(cas(None, value, [changed, start]))
            self.assertTrue(cas(None, value, [start, changed]))
            self.assertEqual(METHODS[(kind, "load")](None, value, []), changed)
            METHODS[(kind, "store")](None, value, [start])
            self.assertEqual(value.value, start)
    def test_fetch_add_wraps(self):
        value = ASSOC[("AtomicInt", "create")](None, [2**63 - 1])
        self.assertEqual(METHODS[("AtomicInt", "fetchAdd")](None, value, [1]), 2**63 - 1)
        self.assertEqual(value.value, -2**63)
