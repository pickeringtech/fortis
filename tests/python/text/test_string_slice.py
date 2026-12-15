"""LR 6.6 (the owner's decision of 10 December 2026, review Q7): `String` has `slice` and `scalarAt` with
`StringView`'s signatures and failures; `slice` is a view of the string (`from self`), so it cannot outlive its owner
(E-OWN-051 for a temporary's, E-OWN-053 for a result that names no origin), and each outcome is handled as any is.
Shared with compiler/crates/fortis-types/tests/string_slice.rs."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source


def check(test, data, expect):
    records = check_source(LIB, data["source"], "slice.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)


class StringSlice(unittest.TestCase):
    pass


table_tests(StringSlice, "text/string_slice.json", check)
