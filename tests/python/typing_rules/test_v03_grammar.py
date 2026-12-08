"""v0.3 stream K, the grammar the owner's answers need (X-889 to X-892): each new form parses, and both checkers
judge it with exactly the records listed, so a form whose meaning is not implemented yet is refused once."""
import unittest
from support import table_tests, ROOT
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    records = check_source(LIB, data["source"], "v03.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)


class V03Grammar(unittest.TestCase):
    pass


table_tests(V03Grammar, "types/v03_grammar.json", check)
