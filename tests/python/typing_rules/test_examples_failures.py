"""LR 14, X-770 to X-772: attached examples and outcome assertions."""
import unittest
from support import table_tests
from mopup.test_checker import check
class ExamplesFailures(unittest.TestCase): pass
table_tests(ExamplesFailures, "testing/examples_failures.json", check)
