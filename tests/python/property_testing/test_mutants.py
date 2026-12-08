"""Mutation testing (R29; X-852 to X-854): the shared table tests/cases/testing/mutants.json, which fortis-vm's
tests/mutants.rs reads too, and the command's options and records."""
import support
import json
import os
import tempfile
import unittest
from unittest.mock import patch
from interpreter import mutants as M
from interpreter import records


class Mutants(unittest.TestCase):
    def test_options_turn_mutation_on_and_refuse_bad_values(self):
        (on, minimum, limit), rest = M.options(['--mutants-min', '90.5', 'pkg', '--seed', '3'])
        self.assertEqual((on, minimum, limit, rest), (True, (905, 10), None, ['pkg', '--seed', '3']))
        self.assertEqual(M.options(['--mutants-limit', '7', 'x'])[0], (True, None, 7))
        self.assertFalse(M.options(['x'])[0][0])
        for bad in (['--mutants-limit', '0'], ['--mutants-limit', '-1'], ['--mutants-limit'], ['--mutants-min', '101'], ['--mutants-min']):
            with self.assertRaises(ValueError):
                M.options(bad)

    def test_records_are_schema_valid(self):
        src = 'func f(n: Int) Bool {\n  return n > 0\n}\n'
        m = M.enumerate_source(src, 'unit.ft')[0]
        for status in ('killed', 'survived', 'no-coverage', 'timeout', 'stillborn'):
            r = records.validate(M.record(m, status))
            self.assertEqual(r['hint'] is not None, status == 'survived')
            self.assertEqual(r['id'], 'unit.ft:2:12:relational-boundary')
        records.validate(M.summary(['killed', 'survived']))

    def test_the_operator_table_names_every_operator_once_in_order(self):
        names = [op['name'] for op in M.TABLE['operators']]
        self.assertEqual(list(dict.fromkeys(names)), M.TABLE['operator_order'])

    def test_a_module_that_does_not_parse_has_no_mutants_and_the_run_reports_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, 'bad.ft')
            with open(path, 'w', encoding='utf-8', newline='') as f:
                f.write('func f( {\n')
            calls = []

            def fake(runner, w, target, args, timeout=None, coverage=False, allowance=None, ceiling=None):
                calls.append(coverage)
                return 1, '{"code": "E-SYN-000", "severity": "error"}\n', '', 0.1
            with patch.object(M, 'run_tests', fake), patch('sys.stderr'), patch('sys.stdout'):
                self.assertEqual(M.main([path], True), 1)
            self.assertEqual(calls, [True])

    def test_a_run_over_its_time_limit_times_out_and_counts_as_detected(self):
        import io
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, 'one.ft')
            with open(path, 'w', encoding='utf-8', newline='') as f:
                f.write('pure func one() Int => 1\n\ntest "one" { expect one() == 1 }\n')
            limits = []

            def fake(runner, w, target, args, timeout=None, coverage=False, allowance=None, ceiling=None):
                limits.append(timeout)
                return (0, '', '', 0.5) if coverage else (None, '', '', 3.5)
            out = io.StringIO()
            with patch.object(M, 'run_tests', fake), patch('sys.stdout', out):
                self.assertEqual(M.main(['--mutants-min', '100', path], True), 0)
            recs = [json.loads(line) for line in out.getvalue().splitlines()]
            self.assertEqual([r['status'] for r in recs[:-1]], ['timeout'])
            self.assertEqual((recs[-1]['timeout'], recs[-1]['score']), (1, '100.0'))
            # a backstop: twenty times the unmutated run, plus two minutes (D-1069)
            self.assertEqual(limits, [None, 130.0])

    def test_a_mutants_allowance_has_its_own_variable_and_the_unmutated_run_counts(self):
        # X-874: the allowance never travels in FORTIS_TEST_STEPS, so the regions' ceilings stay the case limit
        with patch.dict(os.environ, {'FORTIS_TEST_STEPS': '200', 'FORTIS_TEST_ALLOWANCE': '7'}):
            base, mutant = M.run_env(), M.run_env(10002)
        self.assertEqual((base['FORTIS_TEST_STEPS'], 'FORTIS_TEST_ALLOWANCE' in base), ('count', False))
        self.assertEqual((mutant['FORTIS_TEST_STEPS'], mutant['FORTIS_TEST_ALLOWANCE']), ('count', '10002'))
        # X-879: a mutant's regions' ceiling has its own variable too, from the unmutated run's largest region
        with patch.dict(os.environ, {'FORTIS_TEST_CEILING': '7'}):
            base, mutant = M.run_env(), M.run_env(10002, 10040)
        self.assertEqual(('FORTIS_TEST_CEILING' in base, mutant['FORTIS_TEST_CEILING']), (False, '10040'))
        self.assertEqual((M.region_taken('fortis-test-steps: 9\nfortis-test-region: 20\n'), M.region_taken('')), (20, 0))
        self.assertEqual((M.mutant_ceiling(20), M.mutant_ceiling(0), M.mutant_ceiling(4_000_000)), (10_040, 10_000, 5_000_000))

    def test_invalid_invocations_exit_2(self):
        with patch('sys.stderr'):
            self.assertEqual(M.main(['--mutants', 'a.ft', 'b.ft'], False), 2)
            self.assertEqual(M.main(['--mutants', '--coverage', 'a.ft'], False), 2)
            self.assertEqual(M.main(['--mutants', '--no-check', 'a.ft'], False), 2)
            self.assertEqual(M.main(['--mutants', 'no/such/file.ft'], False), 2)
            self.assertEqual(M.main(['--mutants-limit', 'x', 'a.ft'], False), 2)

    def test_layout_mutates_src_and_never_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            pkg = os.path.join(tmp, 'demo')
            for rel in ('src/a.ft', 'src/sub/b.ft', 'tests/t.ft'):
                os.makedirs(os.path.dirname(os.path.join(pkg, rel)), exist_ok=True)
                open(os.path.join(pkg, rel), 'w', encoding='utf-8', newline='').close()
            open(os.path.join(pkg, 'project.yaml'), 'w', encoding='utf-8', newline='').close()
            _, inside, files = M.layout(pkg)
            self.assertEqual((inside, [f[0] for f in files]), ('demo', ['src/a.ft', 'src/sub/b.ft']))
            self.assertEqual(M.layout(os.path.join(pkg, 'tests', 't.ft'))[1:], ('demo/tests/t.ft', []))
            self.assertEqual([f[0] for f in M.layout(os.path.join(pkg, 'src', 'a.ft'))[2]], ['src/a.ft'])


def check(self, inp, want):
    kind = inp['kind']
    if kind == 'enumerate':
        got = [[m['line'], m['column'], m['operator'], m['original'], m['mutated'], m['hint']] for m in M.enumerate_source(inp['source'], 'unit.ft')]
        self.assertEqual(got, want['mutants'])
    elif kind == 'apply':
        m = M.enumerate_source(inp['source'], 'unit.ft')[inp['index']]
        self.assertEqual((m['operator'], M.apply(inp['source'], m)), (want['operator'], want['source']))
        # the mutant keeps every line where it was
        self.assertEqual(want['source'].count('\n'), inp['source'].count('\n'))
    elif kind == 'percent':
        self.assertEqual(M.percent(inp['detected'], inp['killable']), want['score'])
    elif kind == 'below':
        self.assertEqual(M.below(M.parse_min(inp['value']), inp['detected'], inp['killable']), want['below'])
    elif kind == 'min':
        try:
            M.parse_min(inp['value'])
            valid = True
        except ValueError:
            valid = False
        self.assertEqual(valid, want['valid'])
    elif kind == 'classify':
        self.assertEqual(M.classify(inp['code'], inp['stdout'], timed_out=inp['code'] is None), want['status'])
    elif kind == 'limit':
        self.assertEqual(M.limited(list(range(inp['count'])), inp['limit']), want['indices'])
    elif kind == 'text':
        self.assertEqual(M.text(inp['records'], inp['summary']), want['text'])
        for r in inp['records']:
            records.validate(r)
    elif kind == 'summary':
        self.assertEqual(json.dumps(M.summary(inp['statuses']), sort_keys=True), json.dumps(want['summary'], sort_keys=True))
    elif kind == 'steps':
        taken = M.steps_taken(inp['stderr'])
        self.assertEqual((taken, M.mutant_steps(taken)), (want['taken'], want['allowance']))
    elif kind == 'deadline':
        self.assertEqual(M.mutant_millis(inp['base_millis']), want['millis'])
    elif kind == 'refused':
        self.assertEqual(inp['option'] in M.REFUSED or inp['option'] == '--no-check', want['refused'])
    else:
        self.fail(f'unknown case kind {kind}')


support.table_tests(Mutants, 'testing/mutants.json', check)

if __name__ == '__main__':
    unittest.main()
