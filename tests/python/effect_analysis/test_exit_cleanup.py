"""R5, X-822: an owned binding's cleanup is charged only at the exits, unwinds and code-running statements it may
still be owned at; every other exit and unwind kind stays charged."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class ExitCleanup(unittest.TestCase):
    pass
table_tests(ExitCleanup, "effects/exit_cleanup.json", check)
