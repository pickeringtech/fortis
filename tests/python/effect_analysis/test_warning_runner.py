import support
import unittest
import api_check


class WarningRunner(unittest.TestCase):
    def test_expected_records_keep_duplicate_warnings(self):
        self.assertEqual(api_check.expected_records('// accept\nexport func f() {} // expect: E-EFF-070, E-EFF-070\n'), [('E-EFF-070', 2), ('E-EFF-070', 2)])

    def test_canonical_records_keep_severity_and_fields(self):
        first = {'file': str(support.ROOT / 'case.ft'), 'line': 2, 'column': 3, 'code': 'E-EFF-070', 'severity': 'warning', 'fields': {'required_contract': 'pure'}}
        other = dict(first, file='case.ft')
        self.assertEqual(api_check.canonical([first]), api_check.canonical([other]))
        self.assertNotEqual(api_check.canonical([first]), api_check.canonical([dict(other, severity='error')]))


class WarningCommandErrors(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import runpy
        cls.command = runpy.run_path(str(support.ROOT / 'bin/fortis'))['main']

    def test_strict_preserves_syntax_diagnostics(self):
        import contextlib, io, json, tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / 'bad.ft'
            source.write_text('func broken(\n', encoding='utf-8', newline='')
            results = []
            for flags in ([], ['--lint-level', 'strict']):
                out, err = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    code = type(self).command(['check', '--format', 'json', str(source)] + flags)
                results.append((code, [json.loads(line) for line in out.getvalue().splitlines()], err.getvalue()))
            self.assertEqual(results[0][0], 1)
            self.assertEqual(results[1], results[0])

    def test_strict_lints_survive_a_warning(self):
        # a warning judges nothing, so `--lint-level strict` still reports the exported function's unwritten claims
        # beside the E-REF-004 of a proved handler, as `fortisc check` does (D-3102; the deep review of 1.1.0, 4.3)
        import contextlib, io, json, tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / 'lint.ft'
            source.write_text('export func twice(x: Int) Int => Int.saturatingAdd(x, x)\n\n'
                              'try func next(step: Int<0..10>) Int {\n  return step + 1 or fail\n}\n\nfunc main() {\n}\n',
                              encoding='utf-8', newline='')
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = type(self).command(['check', '--format', 'json', '--lint-level', 'strict', str(source)])
            records = [json.loads(line) for line in out.getvalue().splitlines()]
            self.assertEqual(code, 0, err.getvalue())
            self.assertEqual(sorted(r['code'] for r in records), ['E-EFF-070', 'E-EFF-070', 'E-REF-004'])


class ProjectLintRunner(unittest.TestCase):
    def test_command_record_extraction_keeps_severity_and_excludes_test_summary(self):
        import lint_settings_check
        from types import SimpleNamespace
        result = SimpleNamespace(stdout='{"kind":"test-summary","passed":1}\n{"code":"E-NAM-007","severity":"error"}\n')
        self.assertEqual(lint_settings_check.records(result), [{'code': 'E-NAM-007', 'severity': 'error'}])
