"""v0.3 R4, DQ7 (X-933; D-1027): every route reads the state through `self`. A route the head lists that takes
`editable self` or `owned self` is E-APP-002 at its entry, and an endpoint of the state's type that does is E-APP-002
where it is declared, so no route group serves it; a method of the state's type that is no endpoint may take either.
The case table is shared with fortis-types (tests/route_receivers.rs)."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, source, expect):
    records = check_source(LIB, source, "receivers.ft")
    got = sorted([r["code"], r["line"], r["column"]] for r in records if r.get("severity", "error") == "error")
    test.assertEqual(got, sorted(expect), records)


class RouteReceivers(unittest.TestCase):
    pass


table_tests(RouteReceivers, "heads/route_receivers.json", check)
