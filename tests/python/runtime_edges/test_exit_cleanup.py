"""R5, X-822: a value moved out on every exit is destroyed by its new owner, where that owner's cleanup is charged."""
import unittest
from support import table_tests
from runtime_edges.context import checked_runtime

class ExitCleanupRuntime(unittest.TestCase): pass

def check(test, data, expected):
    runtime = checked_runtime(data["source"], "rc1.ft")
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expected)
    test.assertEqual([e for e in runtime.trace if e != "loans-end"], data["trace"])

table_tests(ExitCleanupRuntime, "runtime/exit_cleanup.json", check)
