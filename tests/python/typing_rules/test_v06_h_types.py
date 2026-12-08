"""LR 8.2 and 9.5: dynamic targets and inference at every depth."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source

def check(test, data, expect):
    records = check_source(LIB, data["source"], "mopup.ft")
    test.assertEqual(sorted(set(r["code"] for r in records)), sorted(expect["codes"]), records)
    if "actual_type" in expect:
        targets = [r for r in records if r["code"] == "E-TYP-172"]
        test.assertTrue(targets, records)
        test.assertTrue(all(r["fields"]["actual_type"] == expect["actual_type"] for r in targets), records)

class RoundThreeTypes(unittest.TestCase):
    pass

table_tests(RoundThreeTypes, "types/v06_h_types.json", check)
