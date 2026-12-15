"""D-2516: a checked operation of `Int` or a sized type takes an argument of an integer type whose range its type
contains, which widens as at any call, and refuses any other with E-TYP-040 (LR 6.4, 6.13); in a `try` function the
first record's correction converts each refused argument (`a as Int or fail`), and the corrected program checks.
Shared with compiler/crates/fortis-types/tests/int_family_arguments.rs."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source
from diagnostics_check import apply_edits


def check(test, data, expect):
    records = check_source(LIB, data["source"], "family.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)
    corrections = [r["correction"] for r in records if r.get("correction")]
    if not expect["replacements"]:
        test.assertEqual(corrections, [], records)
        return
    test.assertEqual(len(corrections), 1, records)
    test.assertIs(records[0].get("correction"), corrections[0], records)
    test.assertEqual([e["replacement"] for e in corrections[0]["edits"]], expect["replacements"])
    fixed = apply_edits(data["source"], corrections[0]["edits"])
    test.assertEqual(check_source(LIB, fixed, "family.ft"), [], fixed)


class IntFamilyArguments(unittest.TestCase):
    pass


table_tests(IntFamilyArguments, "types/int_family_arguments.json", check)
