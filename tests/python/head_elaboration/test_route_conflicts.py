"""Platform 4.1 over the `application` head's `routes:` (X-901): two routes from different entries that match one
request are E-HTTP-001 at the later entry; a group's own conflict stays the group's. The case table is shared with
fortis-types (tests/route_conflicts.rs)."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, source, expect):
    records = check_source(LIB, source, "routes.ft")
    got = sorted([r["code"], r["line"], r["column"]] for r in records if r["code"].startswith("E-HTTP"))
    test.assertEqual(got, sorted(expect), records)
    test.assertFalse([r for r in records if r["code"] not in ("E-HTTP-001",)], records)


class RouteConflicts(unittest.TestCase):
    pass


table_tests(RouteConflicts, "heads/route_conflicts.json", check)
