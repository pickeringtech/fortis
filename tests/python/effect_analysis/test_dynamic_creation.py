"""X-761: charge explicit callable boxing where it is created."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class DynamicCreation(unittest.TestCase):
    pass
table_tests(DynamicCreation, "effects/dynamic_creation.json", check)
