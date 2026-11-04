"""LR 14: attachment and expected-failure grammar."""
import unittest
from support import table_tests
from parsing.test_fragments import fragment
class ExamplesFailures(unittest.TestCase): pass
table_tests(ExamplesFailures, "parser/examples_failures.json", fragment)
