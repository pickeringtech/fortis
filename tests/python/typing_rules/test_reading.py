"""v0.2 reading forms, shared with the production checker."""
import unittest
from support import table_tests
from mopup.test_checker import check

class Reading(unittest.TestCase): pass
table_tests(Reading, "types/reading.json", check)
