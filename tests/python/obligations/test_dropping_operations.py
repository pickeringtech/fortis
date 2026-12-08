"""LR 10.7 (X-1177, X-1181; D-1660): a prelude collection operation that may drop an element is E-OBL-003 at a
linear type, for `Map`, `OrderedMap`, `Set`, `List`, `Array` and the fixed collections alike."""
import unittest
from support import table_tests
from effect_analysis.test_core import check


class DroppingOperations(unittest.TestCase):
    pass


table_tests(DroppingOperations, "obligations/dropping_operations.json", check)
