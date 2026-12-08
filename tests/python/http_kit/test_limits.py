"""The v0.5 limits declarations and their constant checks (X-1050)."""
import unittest
from support import table_tests
from mopup.test_checker import check
class Limits(unittest.TestCase):
    pass
table_tests(Limits, "http/limits.json", check)
