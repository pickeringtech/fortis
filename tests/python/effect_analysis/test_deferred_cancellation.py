"""D-1540 to D-1542: cancellation while an enclosing activation owns a value."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source

def check(test, data, expect):
    records = check_source(LIB, data["source"], "effects.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]))
    test.assertEqual(records, expect["records"])

class DeferredCancellation(unittest.TestCase): pass
table_tests(DeferredCancellation, "effects/deferred_cancellation.json", check)
