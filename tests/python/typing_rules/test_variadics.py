"""A variadic parameter is the standard library's form (LR 6.2): a program's is E-TYP-187 (D-3027). Both checkers read the
table: fortis-types' tests/variadics.rs."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "variadics.ft") if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class Variadics(unittest.TestCase):
    pass


table_tests(Variadics, "types/variadics.json", check)
