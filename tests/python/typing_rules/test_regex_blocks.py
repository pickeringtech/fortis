"""The regex binding at the ordinary checker boundary (LR 16.2; X-1405): tests/cases/regex/blocks.json, whose records
fortis-types' regex.rs gives too, record for record."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser
import run

LIB = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))


def check(test, data, expect):
    run.RECORDS.clear()
    syntax = run.try_parse(LIB.rec, data['source'])
    records = check_source(LIB, data['source'], 'regex_shared.ft') if syntax[0] else list(run.RECORDS)
    fields = ('code', 'line', 'column', 'message', 'fields')
    test.assertEqual([{key: r[key] for key in fields} for r in records if r.get('severity') != 'warning'], expect['records'])


class RegexBlocks(unittest.TestCase):
    pass


table_tests(RegexBlocks, 'regex/blocks.json', check)


if __name__ == '__main__':
    unittest.main()
