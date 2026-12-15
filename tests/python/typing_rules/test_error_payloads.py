"""A failure record writes its error's payload and message, so a payload holds no `Secret[T]` or `PasswordHash` at any
depth (LR 10.3; D-3067). Both checkers read the table: fortis-types' tests/error_payloads.rs."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "error_payloads.ft") if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)
    if "count" in expect:
        test.assertEqual(len(found), expect["count"], found)


class ErrorPayloads(unittest.TestCase):
    pass


table_tests(ErrorPayloads, "types/error_payloads.json", check)
