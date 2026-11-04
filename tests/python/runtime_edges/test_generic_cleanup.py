"""D-771, D-862: a value of a type parameter is destroyed in its owner's turn, and only the instance announces it."""
import unittest
from support import table_tests
from runtime_edges.context import checked_runtime

class GenericCleanup(unittest.TestCase): pass

def check(test, data, expected):
    runtime = checked_runtime(data["source"], "rc1.ft")
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expected)
    test.assertEqual([e for e in runtime.trace if e != "loans-end"], data["trace"])

table_tests(GenericCleanup, "runtime/generic_cleanup.json", check)
