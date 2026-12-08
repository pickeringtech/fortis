"""D-1539: a from result keeps its receiver loan in the future environment."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker import check as checker


def check(test, data, expect):
    records = checker.check_source(LIB, data["source"], "receiver.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]))
    test.assertEqual(records, expect["records"])


class ReceiverLoans(unittest.TestCase): pass
table_tests(ReceiverLoans, "effects/receiver_loans.json", check)
