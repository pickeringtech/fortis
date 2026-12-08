"""v0.8 review round 1's checker rules (stream K8), each table shared with fortis-types/tests/v08_round1.rs:
index places and their proof (LR 6.7, 7.2; D-1674, D-1675), aspect arguments and the HTTP kit's `responses:`
statuses (LR 11.8, Platform 4.1; D-1661, D-1646), fixed capacities (LR 6.2; D-1662, D-1663) and Decimal literals
(LR 3.5, 6.5; D-1664, D-1669)."""
import unittest
from support import table_tests
from effect_analysis.test_core import LIB
from checker import check as checker


def rules_check(test, data, expect):
    """The record codes, and where the row names them, every correction's replacement in record order and a message
    fragment."""
    records = checker.check_source(LIB, data["source"], "rules.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]), records)
    if "replacements" in expect:
        got = [e["replacement"] for r in records if r.get("correction") for e in r["correction"]["edits"]]
        test.assertEqual(got, expect["replacements"], records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)


class IndexPlaces(unittest.TestCase):
    pass


table_tests(IndexPlaces, "types/index_places.json", rules_check)


class AspectArguments(unittest.TestCase):
    pass


table_tests(AspectArguments, "types/aspect_arguments.json", rules_check)


class Capacities(unittest.TestCase):
    pass


table_tests(Capacities, "types/capacities.json", rules_check)


class DecimalLiterals(unittest.TestCase):
    pass


table_tests(DecimalLiterals, "types/decimal_literals.json", rules_check)
