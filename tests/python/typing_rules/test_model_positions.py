"""D-1169/D-1219: model methods and surrounding code name authored lines."""
import unittest
from support import ROOT, table_tests
import names
import parser
from checker import models
from checker.check import check_source

GRAMMAR = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))


def check(test, data, expect):
    source = data['source']
    elaborated = models.elaborate(source, 'model-positions.ft')
    test.assertEqual(elaborated.problems, [])
    test.assertEqual(len(elaborated.origins), len(elaborated.text.split('\n')))
    records = check_source(names.Library(GRAMMAR), source, 'model-positions.ft')
    test.assertEqual(sorted([r['code'], r['line']] for r in records), sorted(expect['records']), records)


class ModelPositions(unittest.TestCase):
    pass


table_tests(ModelPositions, 'data/positions.json', check)
