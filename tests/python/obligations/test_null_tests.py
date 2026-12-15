"""Q58 (the owner's answer A of 9 December 2026; X-1400): a null test written alone discharges the absent case of a
linear optional held in a local binding, on the path where it is null; the present path still consumes it."""
import unittest
from support import table_tests
from effect_analysis.test_core import check


class NullTests(unittest.TestCase):
    pass


table_tests(NullTests, "obligations/null_tests.json", check)
