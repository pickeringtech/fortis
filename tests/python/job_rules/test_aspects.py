"""The job kit's aspects and signatures (Platform 5.5; X-1410): E-JOB-001 and E-JOB-002, judged by both checkers over
tests/cases/jobs/aspects.json; each row gives the records as [code, line, column, property]."""
import unittest

from support import table_tests, ROOT
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def records(source, file):
    found = check_source(LIB, source, file)
    return sorted([r["code"], r["line"], r["column"], r["fields"].get("property", r["fields"].get("entry", ""))] for r in found), found


def check(test, data, expect):
    got, found = records(data["source"], "job_aspects.ft")
    test.assertEqual(got, expect["records"], found)


class JobAspects(unittest.TestCase):
    pass


table_tests(JobAspects, "jobs/aspects.json", check)
