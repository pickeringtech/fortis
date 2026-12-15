"""LR 3.4, D-54.6: one keyword parameter diagnostic before execution; D-2975: every keyword used as a name is reported,
in source order, then the first other syntax error past them."""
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


class KeywordBound(unittest.TestCase):
    def test_keyword_records_are_bounded(self):
        """D-2975: a source gets at most MAX_KEYWORD_RECORDS keyword records (100, as fortis-syntax's), the first in
        source order, and nothing after them. Each record costs a parse of the source, so the bound is lowered here to
        keep the test cheap; fortis-mir's keyword_records.rs runs the real one."""
        self.assertEqual(run.MAX_KEYWORD_RECORDS, 100)
        grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
        source = "func main() {\n" + "  let model = 1\n" * 4 + "  let x = = 1\n}\n"
        old_file, old_records, old_bound = run.CURRENT_FILE[0], list(run.RECORDS), run.MAX_KEYWORD_RECORDS
        try:
            run.CURRENT_FILE[0] = 'unit.ft'
            run.RECORDS.clear()
            run.MAX_KEYWORD_RECORDS = 3
            self.assertFalse(run.try_parse(grammar, source, 'module')[0])
            self.assertEqual([(r['code'], r['line']) for r in run.RECORDS], [('E-SYN-002', 2), ('E-SYN-002', 3), ('E-SYN-002', 4)])
        finally:
            run.CURRENT_FILE[0] = old_file
            run.RECORDS[:] = old_records
            run.MAX_KEYWORD_RECORDS = old_bound
