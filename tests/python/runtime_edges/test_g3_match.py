"""X-802: matching loan and owned payload cleanup, including trace evidence."""
import support
import unittest
from support import table_tests
from runtime_edges.context import checked_runtime

class MatchCleanup(unittest.TestCase): pass

def check(test, data, expected):
    runtime = checked_runtime(data["source"], "rc1.ft")
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expected)
    test.assertEqual(runtime.trace, data["trace"])

table_tests(MatchCleanup, "runtime/g3_match.json", check)
