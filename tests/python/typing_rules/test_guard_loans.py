"""A mutex guard's loans, judged by both checkers over one table (tests/cases/types/guard_loans.json; LR 12.3, 12.7).
D-1131: a closure's blocks do not end the enclosing body's guards, so a guard still live after the closure is reported
at the next `await`. D-1132: a guard owns its lock, so a value read from it bare or with `alias` (`let again = g`,
`recover g`, `give g`) is a loan of the guard binding, which cannot leave the function; `move g` hands the guard on."""
import unittest
from support import table_tests, ROOT
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "guard_loans.ft") if r.get("severity") != "warning"]
    test.assertEqual(sorted(r["code"] for r in found), sorted(expect["codes"]), found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class GuardLoans(unittest.TestCase):
    pass


table_tests(GuardLoans, "types/guard_loans.json", check)
