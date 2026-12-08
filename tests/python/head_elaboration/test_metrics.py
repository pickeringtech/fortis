"""The `application` head's `metrics:` entry (X-930; v0.3 R12): only a listed schema is counted, and its labels must
have finite domains, judged by both checkers over tests/cases/heads/metrics.json."""
import unittest
from support import table_tests, ROOT
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = check_source(LIB, data["source"], "metrics_head.ft")
    test.assertEqual(sorted(r["code"] for r in found), sorted(expect["codes"]), found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class MetricsHead(unittest.TestCase):
    pass


table_tests(MetricsHead, "heads/metrics.json", check)
