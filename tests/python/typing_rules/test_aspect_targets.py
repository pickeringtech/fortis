"""An aspect applies to a function or a method (LR 11.8): one above another declaration or member is E-TYP-150 (D-3028). Both checkers read the
table: fortis-types' tests/aspect_targets.rs."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "aspect_targets.ft") if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class AspectTargets(unittest.TestCase):
    pass


table_tests(AspectTargets, "types/aspect_targets.json", check)
