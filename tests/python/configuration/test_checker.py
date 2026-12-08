"""v0.3 R8 (Platform 10.1, MM-Q6, X-905): `Config.load` takes its type argument from the annotated binding it
initialises, which must be a configuration class; both checkers judge the table tests/cases/config/checker.json."""
import unittest
from support import table_tests, ROOT
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = check_source(LIB, data["source"], "config.ft")
    test.assertEqual(sorted(r["code"] for r in found), sorted(expect["codes"]), found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class ConfigChecker(unittest.TestCase):
    pass


table_tests(ConfigChecker, "config/checker.json", check)
