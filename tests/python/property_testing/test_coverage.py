import support
import unittest
import tempfile
from unittest.mock import patch
from interpreter.eval import Interpreter
from interpreter import testing
from interpreter import coverage


class Coverage(unittest.TestCase):
    def test_disabled_has_no_inventory_or_recording_calls(self):
        it = Interpreter('func f() Int { return 1 }\ntest "f" { expect f() == 1 }', 'unit.ft')
        it.flush_records = lambda: None
        with patch.object(coverage, 'attach', side_effect=AssertionError('coverage disabled')):
            self.assertEqual(it.run_tests(), (1, 0))
        self.assertNotIn('eval', it.__dict__)

    def test_options(self):
        for flags in (['--coverage-min', '-1'], ['--coverage-min', '101'], ['--coverage-min', 'nan'], ['--coverage-min'], ['--coverage-out']):
            with self.assertRaises(ValueError): testing.options(flags)
        for flags in (['--coverage'], ['--coverage-out', 'cover.lcov'], ['--coverage-min', '90']):
            self.assertTrue(testing.options(flags)[0].coverage)

    def test_exact_threshold_and_empty_set(self):
        self.assertFalse(coverage.below(9, 10, 90))
        self.assertTrue(coverage.below(899, 1000, 90))
        self.assertFalse(coverage.below(0, 0, 100))

    @support.forall(lambda r: (r.randrange(100), r.randrange(100)))
    def test_merging_is_idempotent_and_commutative(self, pair):
        a, b = pair
        x, y = coverage.Report(), coverage.Report()
        x.module('m', 'm.ft')['lines'][a + 1] = True
        y.module('m', 'm.ft')['lines'][b + 1] = False
        left, right = coverage.Report(), coverage.Report()
        left.merge(x); left.merge(y); left.merge(x)
        right.merge(y); right.merge(x)
        self.assertEqual(left.records(), right.records())


def check(self, inp, want):
    it = Interpreter(inp['source'], 'unit.ft')
    it.flush_records = lambda: None
    with tempfile.TemporaryDirectory() as tmp:
        opts, _ = testing.options(['--coverage', '--corpus', tmp] + inp['options'])
        self.assertEqual(it.run_tests(opts)[1], 0)
    rec = it.coverage_report.records()[0]
    self.assertEqual([x['line'] for x in rec['line_hits']], want['lines'])
    self.assertEqual([x['line'] for x in rec['line_hits'] if x['hit']], want['hits'])
    self.assertEqual([[x[k] for k in ('line','column','kind','outcome','hit')] for x in rec['branch_hits']], want['branches'])
    self.assertEqual([[x[k] for k in ('function','failure','hit')] for x in rec['failure_hits']], want['failures'])
    from interpreter.records import validate
    for r in it.coverage_report.records(): validate(r)
    lcov = it.coverage_report.lcov()
    self.assertIn('SF:unit.ft\n', lcov)
    self.assertIn('end_of_record\n', lcov)
    self.assertIn(f"LF:{len(want['lines'])}\n", lcov)
    self.assertIn(f"LH:{len(want['hits'])}\n", lcov)

support.table_tests(Coverage, 'testing/coverage.json', check)

class CoverageSchema(unittest.TestCase):
    pass

def check_schema(test, record, expected):
    import diagnostics
    test.assertEqual(not diagnostics.validate_coverage(record), expected)

support.table_tests(CoverageSchema, 'diagnostics/coverage.json', check_schema)
