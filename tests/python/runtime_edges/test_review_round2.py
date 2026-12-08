"""Shared real-program regressions for the interpreter, VM and native conformance tier."""
import unittest
from support import ROOT, table_tests
from interpreter.eval import Interpreter
from interpreter import testing
from checker import heads


class ReviewRound2(unittest.TestCase):
    pass


def check(test, case, expected):
    source = (ROOT / case['fixture']).read_bytes().decode()
    elaborated = heads.elaborate(source)
    test.assertFalse(elaborated.problems)
    runtime = Interpreter(elaborated.text, case['fixture'])
    runtime.flush_records = lambda: None
    options, errors = testing.options(['--test', case['test']])
    test.assertFalse(errors)
    runtime.run_tests(options)
    records = [r for r in runtime.reports if r['kind'] == 'test-result']
    test.assertEqual(len(records), 1, runtime.reports)
    test.assertEqual(records[0]['status'], expected, records)


table_tests(ReviewRound2, 'runtime/review_round2.json', check)
