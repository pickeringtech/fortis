import support
import io
import unittest
from interpreter.eval import Interpreter
from interpreter import testing


def check(self, data, expected):
    from mopup.test_checker import LIB
    from checker.check import check_source
    self.assertEqual(check_source(LIB, data['source'], 'unit.ft'), [])
    it = Interpreter(data['source'], 'unit.ft')
    it.flush_records = lambda: None
    it.stream = io.StringIO()
    opts, _ = testing.options(['--seed', data['seed']])
    it.run_tests(opts)
    records = [r for r in it.reports if r['kind'] == 'test-result']
    self.assertEqual(records, expected)
    self.assertEqual(it.stream.getvalue(), '')
    self.assertEqual(it.out, [])


class Runtime(unittest.TestCase):
    def test_printed_is_registered_without_a_live_console_path(self):
        from interpreter import intrinsics
        from interpreter.values import Capability, FortisError
        self.assertIn(('Console', 'printed'), intrinsics.METHODS)
        with self.assertRaises(FortisError):
            intrinsics.lookup_method(Capability('console'), 'printed')(None, Capability('console'), [])

    def test_ordinary_tests_need_no_capability_resolution(self):
        from unittest.mock import patch
        from mopup.test_checker import LIB
        from lexer import lex
        from interpreter.type_facts import test_capabilities
        module = LIB.rec.parse(lex('test "ordinary" { expect true }'), 'module')
        with patch('interpreter.type_facts.DeclChecker', side_effect=AssertionError('unnecessary declaration walk')):
            self.assertEqual(test_capabilities(module, LIB, 'unit.ft'), {})

    def test_folders_removed_after_pass_and_fail(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        from pathlib import Path
        paths = []
        def folder(**kwargs):
            value = TemporaryDirectory(**kwargs)
            paths.append(value.name)
            self.assertEqual(list(Path(value.name).iterdir()), [])
            return value
        for assertion in ('true', 'false'):
            source = 'import fortis.host { FileSystem }\ntest "cleanup" (fs: FileSystem) { expect ' + assertion + ' }'
            it = Interpreter(source, 'unit.ft')
            it.flush_records = lambda: None
            with patch('interpreter.test_capabilities.TemporaryDirectory', folder):
                it.run_tests()
            self.assertTrue(paths)
            self.assertTrue(all(not Path(path).exists() for path in paths))

    @support.forall(lambda r: [r.randrange(-1000, 1001) for _ in range(20)])
    def test_virtual_advances_compose(self, durations):
        from interpreter.test_capabilities import Supplied, TestSleep
        with Supplied([('clock', 'Clock')], 42) as supplied:
            clock = supplied.values['clock']
            for ns in durations: TestSleep(clock, ns).advance()
            self.assertEqual(clock.state['frozen'].ns, sum(max(0, ns) for ns in durations))

    def test_virtual_sleep_is_deferred_and_single_use(self):
        from interpreter.test_capabilities import Supplied, TestSleep
        from interpreter.values import FortisError
        with Supplied([('clock', 'Clock')], 42) as supplied:
            clock = supplied.values['clock']
            pending = TestSleep(clock, 100)
            self.assertEqual(clock.state['frozen'].ns, 0)
            pending.advance()
            self.assertEqual(clock.state['frozen'].ns, 100)
            with self.assertRaises(FortisError): pending.advance()

    def test_seed_selection_replays(self):
        source = 'import fortis.host { Random, Console }\ntest "draw" (r: Random, c: Console) { c.print("${r.below(1000000)}")\nexpect false }'
        runs = []
        for seed in ('42', '43', '42'):
            it = Interpreter(source, 'unit.ft')
            it.flush_records = lambda: None
            it.run_tests(testing.options(['--test', 'draw', '--seed', seed])[0])
            runs.append(next(r for r in it.reports if r['kind'] == 'test-result'))
        self.assertEqual(runs[0], runs[2])
        self.assertNotEqual(runs[0]['printed'], runs[1]['printed'])

    def test_optional_record_fields_are_typed(self):
        from interpreter.records import validate, RecordError
        base = testing.result('case', '', 'pass', {})
        for key, value in (('capabilities', [1]), ('seed', 42), ('clock', 0), ('printed', [None]), ('typo', [])):
            with self.assertRaises(RecordError): validate(dict(base, **{key: value}))
        validate(dict(base, capabilities=['Clock'], seed='42', clock='0'))

support.table_tests(Runtime, 'testing/capability_runtime.json', check)


class PassedEnvironment(unittest.TestCase):
    """`fortis test --env NAME` (LR 14; X-1407): the named variables reach every test's Environment, as secrets, and
    Config.load with it; every other name stays absent, as without the option."""

    SOURCE = ('import fortis.host { Environment }\n'
              'test "passed" (environment: Environment) {\n'
              '  expect environment.get("FORTIS_UNIT_PASSED") != null\n'
              '  expect environment.get("FORTIS_UNIT_OTHER") == null\n'
              '}\n')

    def run_with(self, argv):
        from unittest.mock import patch
        import os
        it = Interpreter(self.SOURCE, 'unit.ft')
        it.flush_records = lambda: None
        it.stream = io.StringIO()
        opts, rest = testing.options(argv)
        self.assertEqual(rest, [])
        with patch.dict(os.environ, {'FORTIS_UNIT_PASSED': 'postgres://a@b/c', 'FORTIS_UNIT_OTHER': 'x'}):
            it.run_tests(opts)
        return [r['status'] for r in it.reports if r['kind'] == 'test-result']

    def test_a_passed_variable_reaches_the_test_and_no_other(self):
        self.assertEqual(self.run_with(['--env', 'FORTIS_UNIT_PASSED']), ['pass'])

    def test_without_the_option_the_environment_is_empty(self):
        self.assertEqual(self.run_with([]), ['fail'])

    def test_the_option_needs_a_name(self):
        for argv in (['--env'], ['--env', ''], ['--env', 'A=B'], ['--env', '1A'], ['--env', 'A-B'], ['--env', 'É']):
            with self.assertRaises(ValueError):
                testing.options(argv)
        opts, _ = testing.options(['--env', 'A', '--env', 'B', '--env', 'A'])
        self.assertEqual(opts.env, ['A', 'B', 'A'])
