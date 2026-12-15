"""A program's own types named as the library's (`Scope`, `Shared`, `Mutex`, `VariantMap`, `ObservationSchema`) are its
own: they neither gain nor lose the library's treatment, which both checkers give by identity (D-3024). Both checkers
read the table: fortis-types' tests/builtin_names.rs."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "builtin_names.ft") if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)


class BuiltinNames(unittest.TestCase):
    pass


table_tests(BuiltinNames, "types/builtin_names.json", check)
