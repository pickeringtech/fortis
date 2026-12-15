"""The `application` head's `jobs:` (Platform 2.3, 5.5; X-1410): its schema (E-APP-001), its entries (E-APP-002), the
job counter it reserves (E-APP-004), its payloads and queues (E-APP-005) and the clock its `run` then requires, judged by
both checkers over tests/cases/heads/jobs.json; each row gives the records as [code, line, column, entry or property]."""
import unittest

from support import table_tests, ROOT
from checker import heads
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = check_source(LIB, data["source"], "jobs_head.ft")
    got = sorted([r["code"], r["line"], r["column"], r["fields"].get("property", r["fields"].get("entry", ""))] for r in found)
    test.assertEqual(got, expect["records"], found)


class JobsHead(unittest.TestCase):
    def test_the_clock_has_no_default_with_jobs(self):
        src = "application Shop {\n  state: Ledger\n  routes: [Ledger.total]\n  jobs: [Ledger.tick]\n}\n"
        e = heads.elaborate(src)
        run = next(line for line in e.text.split("\n") if "func run(" in line)
        self.assertIn(f"clock: {heads.HOST_ALIAS}.Clock, port:", run)
        plain = heads.elaborate(src.replace("  jobs: [Ledger.tick]\n", ""))
        run = next(line for line in plain.text.split("\n") if "func run(" in line)
        self.assertIn(f"clock: {heads.HOST_ALIAS}.Clock? = null, port:", run)


table_tests(JobsHead, "heads/jobs.json", check)
