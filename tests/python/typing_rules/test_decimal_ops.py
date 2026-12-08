"""LR 6.4, 6.5: Decimal checked regions, shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source

def check(test, data, expect):
    source = data["source"]
    records = check_source(LIB, source, "mopup.ft")
    test.assertEqual(sorted(set(r["code"] for r in records)), sorted(expect["codes"]), records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
    if "correction" in expect:
        edit = records[0]["correction"]["edits"][0]
        test.assertIn(expect["correction"], edit["replacement"])
        if "replacement" in expect:
            test.assertEqual(edit["replacement"], expect["replacement"])
        lines = source.splitlines(keepends=True)
        line = lines[edit["line"] - 1]
        lines[edit["line"] - 1] = line[:edit["column"] - 1] + edit["replacement"] + line[edit["end_column"] - 1:]
        test.assertEqual(check_source(LIB, "".join(lines), "mopup.ft"), [])

class DecimalOps(unittest.TestCase): pass
table_tests(DecimalOps, "types/decimal_ops.json", check)
