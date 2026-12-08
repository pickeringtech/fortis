"""v1.0 stream KC's checker rules, each table shared with fortis-types/tests/kc_constants.rs: an associated constant of
a class or an enum is typed, folded, cycle-checked and visibility-checked as a module constant is, and read only as
`Type.name` (LR 5.1, 9.3, 4.4; X-1317, X-1318; D-2070 to D-2073)."""
import unittest
from support import table_tests
from typing_rules.test_v08_round1 import LIB, checker, rules_check


def constants_check(test, data, expect):
    """The record codes and message fragment (`rules_check`), and where the row names them, every correction's edits
    in record order as [line, column, end column, replacement]."""
    rules_check(test, data, expect)
    if "edits" in expect:
        records = checker.check_source(LIB, data["source"], "rules.ft")
        got = [[e["line"], e["column"], e["end_column"], e["replacement"]]
               for r in records if r.get("correction") for e in r["correction"]["edits"]]
        test.assertEqual(got, expect["edits"], records)


class AssociatedConstants(unittest.TestCase):
    pass


table_tests(AssociatedConstants, "types/kc_constants.json", constants_check)


if __name__ == "__main__":
    unittest.main()
