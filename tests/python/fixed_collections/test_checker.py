import unittest
from support import table_tests
from effect_analysis.test_core import check
class FixedChecker(unittest.TestCase): pass
table_tests(FixedChecker, "types/fixed_collections.json", check)
