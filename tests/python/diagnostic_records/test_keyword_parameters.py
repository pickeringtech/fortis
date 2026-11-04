"""LR 3.4, D-54.6: one keyword parameter diagnostic before execution."""
import unittest
from support import ROOT, table_tests
import parser, run

class KeywordParameters(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))

def check(test, source, expect):
    old_file, old_records = run.CURRENT_FILE[0], list(run.RECORDS)
    try:
        run.CURRENT_FILE[0] = 'unit.ft'
        run.RECORDS.clear()
        test.assertFalse(run.try_parse(test.grammar, source, 'module')[0])
        test.assertEqual(run.RECORDS, expect)
    finally:
        run.CURRENT_FILE[0] = old_file
        run.RECORDS[:] = old_records

table_tests(KeywordParameters, 'parser/keyword_records.json', check)
