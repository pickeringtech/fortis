import support
import unittest
from interpreter import testing as t
from interpreter import testing_protocol as p
from interpreter.eval import Interpreter


class Runner(unittest.TestCase):
    def test_default_and_case_selection(self):
        d = {'kind': 'record', 'fields': [['n', {'kind': 'int', 'lo': '0', 'hi': '100'}]]}
        o, rest = t.options(['source.ft', '--seed', '42'])
        self.assertEqual(rest, ['source.ft'])
        seen = []
        def run(v, quiet):
            seen.append(v)
            return 'pass', {}, set()
        records = t.property_run('numbers', d, o, run)
        self.assertEqual(len(seen), 100)
        self.assertEqual(records[0]['case'], '100 cases')
        wanted = seen[41]
        seen.clear()
        o.case = 'case 42'
        t.property_run('numbers', d, o, run)
        self.assertEqual(seen, [wanted])
        saved = t.saved('numbers', d, wanted)
        self.assertEqual(t.replay_input(saved, 'numbers', d), wanted)
        with self.assertRaises(ValueError):
            t.replay_input(saved, 'another property', d)

    def test_generated_objects_are_fresh(self):
        from types import SimpleNamespace
        d = {'kind': 'list', 'lo': 0, 'hi': 8, 'item': {'kind': 'bool'}}
        a = t.decode(SimpleNamespace(), d, [True])
        b = t.decode(SimpleNamespace(), d, [True])
        a.items.clear()
        self.assertEqual(b.items, [True])

    def test_shrinks_own_type_at_same_expectation(self):
        it = Interpreter('class Drink { export size: Int<1..100> }\nproperty "domain" forall (d: Drink) { expect d.size < 10 }', 'unit.ft')
        it.flush_records = lambda: None
        o, _ = t.options(['--seed', '42'])
        self.assertEqual(it.run_tests(o), (0, 1))
        f = next(r for r in it.reports if r['kind'] == 'property-failure')
        self.assertEqual(f['original'], {'d': {'size': 51}})
        self.assertEqual(f['minimal'], {'d': {'size': 10}})
        self.assertEqual(f['evidence']['line'], 2)
        self.assertFalse(f['budget_ended'])

    def test_invalid_options(self):
        for args in (['--cases', '0'], ['--seed', '-1'], ['--seed', str(2**64)], ['--case']):
            with self.assertRaises(ValueError): t.options(args)

    @support.forall(lambda r: r.randrange(2**64))
    def test_mutations_keep_nested_refinements(self, seed):
        d = {'kind': 'record', 'fields': [['n', {'kind': 'list', 'lo': 2, 'hi': 4, 'item': {'kind': 'int', 'lo': '1', 'hi': '10'}}]]}
        rng = p.Rng(seed)
        v = p.generate(d, rng)
        for _ in range(30):
            v = t.mutate(d, v, rng)
            self.assertTrue(p.valid(d, v))

    def test_replay_rejects_duplicate_keys_and_deep_json(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / 'input.json'
            for text in ('{"protocol": 1, "protocol": 1}', '[' * 129 + '0' + ']' * 129):
                path.write_text(text, encoding='utf-8', newline='')
                with self.assertRaises(ValueError): t.read_replay(path)

    def test_array_decoder_keeps_array_representation(self):
        from interpreter.intrinsics import ArrayVal
        from types import SimpleNamespace
        d = {'kind': 'list', 'representation': 'Array', 'lo': 1, 'hi': 1, 'item': {'kind': 'bool'}}
        self.assertIsInstance(t.decode(SimpleNamespace(), d, [True]), ArrayVal)

    def test_nonmatching_generated_case_produces_no_result(self):
        o, _ = t.options(['--case', 'a table row'])
        records = t.property_run('p', {'kind': 'record', 'fields': []}, o, lambda *_: self.fail('unselected body ran'))
        self.assertEqual(records, [])

    def test_refinement_failure_origin_uses_the_running_test(self):
        from interpreter.eval import Refinement
        from types import SimpleNamespace
        it = SimpleNamespace(stack=[], test_label='test "refinement origin"')
        self.assertEqual(Interpreter.validate(it, 0, Refinement(1, 10, None)).origin, it.test_label)
        it.stack = ['validateHelper']
        self.assertEqual(Interpreter.validate(it, 0, Refinement(1, 10, None)).origin, 'validateHelper')

    def test_replay_domain_identity_distinguishes_boolean_bounds(self):
        from copy import deepcopy
        d = {'kind': 'string', 'lo': 0, 'hi': 8}
        saved = t.saved('p', deepcopy(d), '')
        saved['domain']['lo'] = False
        with self.assertRaises(ValueError): t.replay_input(saved, 'p', d)

    def test_replay_reader_budget_error_keeps_its_code(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from types import SimpleNamespace
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / 'large.json'
            path.write_text(' ' * (1048576 + 1), encoding='utf-8', newline='')
            o, _ = t.options(['--replay', str(path)])
            records = []
            it = SimpleNamespace(tests=[], emit=records.append, flush_records=lambda: None)
            self.assertEqual(t.run(it, o), (0, 1))
            self.assertIn('E-LIM-005', records[0]['evidence']['actual'])


class StepBudget(unittest.TestCase):
    """One execution budget in one unit on every runner (LR 14, X-870); tests/cases/testing/step_budget.json runs
    the three runners end to end."""
    def test_a_case_may_take_five_million_steps(self):
        self.assertEqual(t.CASE_STEPS, 5_000_000)
        s = t.Steps('')
        self.assertEqual((s.budget(), s.reporting, s.left), (5_000_000, False, None))

    def test_counting_reports_without_limiting(self):
        s = t.Steps('count')
        self.assertEqual((s.budget(), s.reporting), (5_000_000, True))
        s.spend(5_000_000, 4_999_990)
        self.assertEqual(s.used, 10)

    def test_unbudgeted_regions_have_the_case_limit_or_the_whole_allowance(self):
        # the ceiling of one implicit call and the allowance of an ended case's cleanups (X-873)
        self.assertEqual(t.Steps('').ceiling(), 5_000_000)
        self.assertEqual(t.Steps('count').ceiling(), 5_000_000)
        s = t.Steps('25')
        s.spend(25, 13)
        self.assertEqual(s.ceiling(), 25)
        self.assertEqual(t.Steps('9000000').ceiling(), 5_000_000)

    def test_a_mutants_allowance_bounds_the_run_and_leaves_the_ceilings_at_the_case_limit(self):
        # X-874: FORTIS_TEST_ALLOWANCE shrinks only the run's allowance; implicit calls and cleanups keep 5,000,000
        s = t.Steps('count', '10002')
        self.assertEqual((s.budget(), s.ceiling(), s.reporting), (10_002, 5_000_000, True))
        s.spend(10_002, 2)
        self.assertEqual((s.budget(), s.ceiling()), (2, 5_000_000))
        s = t.Steps(None, '30')
        self.assertEqual((s.budget(), s.ceiling(), s.reporting), (30, 5_000_000, False))
        self.assertEqual(t.Steps('25', '40').budget(), 40)
        self.assertEqual(t.Steps('25', '40').ceiling(), 25)
        self.assertEqual(t.Steps('', 'x').budget(), 5_000_000)

    def test_shared_step_variable_cases(self):
        # the variables are read alike by Python and Rust: ASCII digits only, or `count` (X-870); the same table runs
        # in compiler/crates/fortis-runtime/tests/testing_protocol.rs
        import json, os
        from pathlib import Path
        from unittest.mock import patch
        rows = json.loads((Path(__file__).resolve().parents[2] / 'cases/testing/step_variables.json').read_text(encoding='utf-8'))
        for row in rows:
            x, want = row['input'], row['expect']
            with self.subTest(row['name']), patch.dict(os.environ, {}, clear=False):
                os.environ.pop('FORTIS_TEST_STEPS', None)
                os.environ.pop('FORTIS_TEST_ALLOWANCE', None)
                s = t.Steps(x['steps'], x['allowance'])
                self.assertEqual((s.left, s.bound, s.reporting), (want['left'], want['bound'], want['reporting']))

    def test_an_allowance_is_shared_by_the_run_and_runs_out(self):
        s = t.Steps('25')
        self.assertEqual(s.budget(), 25)
        s.spend(25, 13)
        self.assertEqual((s.budget(), s.used), (13, 12))
        s.spend(13, 0)
        self.assertEqual((s.budget(), s.used), (0, 25))
