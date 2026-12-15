"""D-2960: a refined integer whose interval the expected integer type's range does not contain, `Int<0..1000>` where
a `UInt8` is expected, is E-TYP-040 (LR 6.13), at an argument, an initialiser, an assigned or returned value and a
constructor's field alike; in a `try` function the record's correction converts it (`a as UInt8 or fail`), and the
corrected program checks. A refinement within the range, or narrowed into it by a test, widens. Shared with
compiler/crates/fortis-types/tests/refined_integer_conversions.rs."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source
from diagnostics_check import apply_edits


def check(test, data, expect):
    records = check_source(LIB, data["source"], "narrowing.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)
    corrections = [r["correction"] for r in records if r.get("correction")]
    if expect["replacement"] is None:
        test.assertEqual(corrections, [], records)
        return
    test.assertEqual(len(corrections), 1, records)
    test.assertEqual([e["replacement"] for e in corrections[0]["edits"]], [expect["replacement"]])
    fixed = apply_edits(data["source"], corrections[0]["edits"])
    test.assertEqual(check_source(LIB, fixed, "narrowing.ft"), [], fixed)


class RefinedIntegerConversions(unittest.TestCase):
    pass


table_tests(RefinedIntegerConversions, "types/refined_integer_conversions.json", check)
