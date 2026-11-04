"""R30 (X-856): the claims `fmt --claims` writes leave the reference checker's verdict and every inferred effect
unchanged. The case table is shared with compiler/crates/fortis-fmt/tests/claims.rs, which runs the formatter."""
import unittest
import support  # noqa: F401
from support import table_tests
from mopup.test_checker import LIB
import lexer
from checker import check as checker
from checker import effect_report, plans


def report(test, source):
    records = checker.check_source(LIB, source, "claims.ft")
    test.assertEqual(effect_report.error_records(records), None, records)
    planned = plans.check(LIB, LIB.rec.parse(lexer.lex(source), "module"), "claims.ft")
    return effect_report.rows(checker.LAST_TYPER, "claims.ft"), planned


def check(test, data, expect):
    before, planned_before = report(test, data["source"])
    after, planned_after = report(test, expect["output"])
    test.assertEqual(planned_after, planned_before)
    test.assertEqual([(r["name"], r["line"], r["inferred"]) for r in after], [(r["name"], r["line"], r["inferred"]) for r in before])
    for b, a in zip(before, after):
        eligible = bool(b["adds"]) and not b["implements"] and (data["all"] or not b["exported"])
        if b["name"] in expect["added"]:
            test.assertTrue(eligible, b)
            test.assertEqual(a["written"], b["could_be"], b["name"])
            test.assertEqual(a["adds"], [], b["name"])
        else:
            test.assertEqual(a["written"], b["written"], b["name"])
            # an eligible row is either written or named as left out
            test.assertEqual(eligible, b["name"] in expect["left"], b["name"])


class Claims(unittest.TestCase):
    pass


table_tests(Claims, "formatting/claims.json", check)


if __name__ == "__main__":
    unittest.main()
