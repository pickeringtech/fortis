"""R14: contextual failure bounds in every signature form."""
import support
import unittest
from support import table_tests
from parsing.test_fragments import fragment
class FailureSets(unittest.TestCase): pass
table_tests(FailureSets, "parser/failure_sets.json", fragment)
