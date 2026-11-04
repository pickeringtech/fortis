import unittest
from support import table_tests
from effect_analysis.test_core import check
class Cases(unittest.TestCase):
    pass
table_tests(Cases, "effects/external_boundaries.json", check)
