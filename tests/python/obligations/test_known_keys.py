"""LR 6.7 (X-1160, X-1400): `Map.of` and `OrderedMap.of` judge their keys at the call. A key the checker can see
written twice is E-TYP-070; at a linear value, a key it cannot see is E-OBL-003."""
import unittest
from support import table_tests
from effect_analysis.test_core import check


class KnownKeys(unittest.TestCase):
    pass


table_tests(KnownKeys, "obligations/known_keys.json", check)
