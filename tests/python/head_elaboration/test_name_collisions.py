"""D-1137: names that would collide once spelt as a key, a counter or a label (Platform 6.6, 10.1). A configuration
class with two fields of one key (`aB` and `a_b`) is not one (E-TYP-040); a `record` gives each field once
(E-TYP-130); the head's metrics have distinct counters outside the host's `http_` families, and each schema's labels
are distinct (E-APP-004). The case table is shared with fortis-types (tests/name_collisions.rs)."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
from checker.literals import snake_case
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, source, expect):
    records = check_source(LIB, source, "collisions.ft")
    got = sorted([r["code"], r["line"], r["column"]] for r in records if r.get("severity", "error") == "error")
    test.assertEqual(got, sorted(expect), records)


class NameCollisions(unittest.TestCase):
    def test_snake_case_matches_the_runtimes(self):
        from interpreter import config, metrics
        for name in ("aB", "a_b", "poolSize", "OrderPlaced", "HTTPServer", "v2Count", "Foo_Bar", "x"):
            self.assertEqual(snake_case(name), config.snake(name), name)
            self.assertEqual(snake_case(name), metrics.snake(name), name)


table_tests(NameCollisions, "heads/name_collisions.json", check)
