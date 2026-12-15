"""The first cut of proof inference (LR 6.3, 6.4, 6.13; X-1402): each program of tests/cases/proofs/rules.json gives
the checker's records as `[code, severity, line]`, the table fortis-types' tests/proofs.rs reads too."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    records = check_source(LIB, data["source"], "proofs.ft")
    test.assertEqual(sorted([r["code"], r.get("severity", "error"), r["line"]] for r in records), sorted(expect["records"]))


class ProofRules(unittest.TestCase):
    pass


table_tests(ProofRules, "proofs/rules.json", check)


if __name__ == "__main__":
    unittest.main()
