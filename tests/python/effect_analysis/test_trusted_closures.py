"""LANG-11-04 (D-1760): `trusted` declares a standard package's bodiless operation; on a program's lambda or function
type it is E-EFF-001 at the word, as on a program's function, in tree order (tests/cases/effects/trusted_closures.json,
shared with fortis-types' tests/trusted_closures.rs)."""
import os
import unittest
from functools import lru_cache
from support import ROOT, table_tests


@lru_cache(maxsize=1)
def library():
    import names
    import parser
    return names.Library(parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf")))


def check(test, data, expect):
    from checker import check as checker
    records = checker.check_source(library(), data["source"], "trusted.ft")
    got = [[r["code"], r["line"], r["column"], r["fields"]["witness_path"]] for r in records
           if r["code"] == "E-EFF-001" and r["fields"].get("violating_effect") == "trusted"]
    test.assertEqual(got, expect["records"])
    others = [r for r in records if not (r["code"] == "E-EFF-001" and r["fields"].get("violating_effect") == "trusted")]
    test.assertEqual(others, [] if not expect["records"] else others)


class TrustedClosures(unittest.TestCase):
    pass


table_tests(TrustedClosures, "effects/trusted_closures.json", check)
