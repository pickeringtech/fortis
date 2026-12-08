"""DI source staging leaves model generation and private provenance to Python."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from support import ROOT
import elaboration
import lexer
from checker import models

FORTISC = ROOT / 'compiler/target/release' / ('fortisc.exe' if os.name == 'nt' else 'fortisc')
# The reference command runs through this interpreter: Windows cannot execute the script itself (X-1241).
REFERENCE = [sys.executable, str(ROOT / 'bin/fortis')]
FIXTURE = ROOT / 'tests/fixtures/data/mixed_context.ft'


class ModelStages(unittest.TestCase):
    @unittest.skipUnless(FORTISC.is_file(), 'the production compiler has not been built')
    def test_models_from_other_working_directory_and_relocated_compiler(self):
        import os
        import shutil
        fixture = ROOT / 'conformance/packages/data.public.models'
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            copied = directory / FORTISC.name
            shutil.copy2(FORTISC, copied)
            env = dict(os.environ, FORTIS_ROOT=str(ROOT))
            # A copied compiler uses the ordinary installed-library override. Neither its
            # location nor its current directory is within the checkout.
            for command in (REFERENCE, [str(FORTISC)], [str(copied)]):
                result = subprocess.run([*command, 'check', '--format', 'json', str(fixture)],
                                        capture_output=True, text=True, timeout=60, cwd=directory, env=env, encoding='utf-8')
                self.assertEqual(result.returncode, 0, str(command) + result.stdout + result.stderr)
            # Exercise actual library discovery after copying the library to an independent
            # installation root: no model source can read the build checkout's library.
            installed = directory / 'installed'
            shutil.copytree(ROOT / 'reference/library', installed / 'reference/library')
            shutil.copytree(ROOT / 'library', installed / 'library')
            shutil.copy2(FORTISC, installed / FORTISC.name)
            env.pop('FORTIS_ROOT', None)
            source = directory / 'item.ft'
            source.write_text('import fortis.prelude as p\nmodel Item { table: "items"\nkey id: Int\namount: p.Int<0..10>\n}\nfunc main() {}\n', encoding='utf-8', newline='')
            result = subprocess.run([str(installed / FORTISC.name), 'check', '--format', 'json', str(source)],
                                    capture_output=True, text=True, timeout=60, cwd=directory, env=env, encoding='utf-8')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_execution_harness_runs_checked_model_elaboration(self):
        from execute_check import run_fixture
        observed, interpreter = run_fixture(str(ROOT / 'conformance/programs/data_model_codec.ft'))
        self.assertEqual(observed, 'true|false|true|true')
        self.assertIsNotNone(interpreter)
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / 'invalid.ft'
            file.write_text('import fortis.data\nmodel Item { table: "items"\n}\n', encoding='utf-8', newline='')
            observed, interpreter = run_fixture(str(file))
            self.assertEqual(observed, 'refused:E-DATA-002')
            self.assertIsNone(interpreter)

    def test_import_warning_and_edit_keep_authored_lines(self):
        import names
        import parser
        from checker import check
        grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
        source = 'import fortis.data\nmodel Item { table: "items"\nkey id: Int\n}\n'
        for strict in (False, True):
            records = names.with_import_lints(strict, lambda: check.check_source(names.Library(grammar), source, 'model-warning.ft'))
            self.assertEqual([(r['code'], r['line']) for r in records], [('E-NAM-007', 1)])
            for edit in records[0].get('correction', {}).get('edits', []):
                self.assertEqual(edit['line'], 1)
        import resolve
        with tempfile.TemporaryDirectory() as directory:
            package = Path(directory)
            (package / 'src').mkdir()
            (package / 'project.yaml').write_text('name: warning\nversion: 1.0.0\nroot: rows\nexports: [rows]\n', encoding='utf-8', newline='')
            (package / 'src/rows.ft').write_text(source, encoding='utf-8', newline='')
            ps = resolve.PackageSet(str(package), str(package.parent), grammar)
            records = names.with_import_lints(False, lambda: check.check_package(ps))
            self.assertEqual([(r['code'], r['line']) for r in records], [('E-NAM-007', 1)])

    def test_failed_stage_is_not_accepted_as_an_empty_module(self):
        result = subprocess.CompletedProcess([], 1, b'', b'stage failed')
        with patch.object(elaboration.subprocess, 'run', return_value=result):
            with self.assertRaisesRegex(RuntimeError, 'exit 1'):
                elaboration.elaborate('mixed-model.ft', 'context Wiring {}\n')

    @unittest.skipUnless(FORTISC.is_file(), 'the production compiler has not been built')
    def test_stage_preserves_bare_cr_in_source_snapshot(self):
        source = 'context Wiring {}\nfunc text() String => "a\rb"\n// a\rb\n'
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / 'cr.ft'
            file.write_bytes(source.encode())
            staged, records, _, _ = elaboration.elaborate(str(file), source)
        self.assertEqual(records, [])
        self.assertEqual(staged.count('\r'), 2)
        self.assertIn('"a\rb"', staged)

    def test_python_owns_model_calls_after_di_stage(self):
        source = 'import fortis.data\nmodel Item { table: "items"\nkey id: Int\n}\ncontext Wiring {}\n'
        staged = source.replace('context Wiring {}', 'class Wiring {}')
        with patch.object(elaboration, 'elaborate', return_value=(staged, [], list(range(1, 7)), 6)):
            text, records, origins, _ = elaboration.read('mixed-model.ft', source)
        self.assertEqual(records, [])
        calls = [t for t in lexer.lex(text) if t.text in ('execute', 'query')]
        self.assertTrue(calls)
        self.assertTrue(all(models.intrinsic_allowed('mixed-model.ft', t, 'fortis.data', t.text) for t in calls))
        self.assertTrue(all(1 <= n <= 6 for n in origins))

    @unittest.skipUnless(FORTISC.is_file(), 'the production compiler has not been built')
    def test_stage_uses_snapshot_and_compares_original_locations(self):
        source = FIXTURE.read_text(encoding='utf-8')
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / 'mixed.ft'
            file.write_text('class DiskSnapshot {}\n', encoding='utf-8', newline='')
            text, records, origins, _ = elaboration.read(str(file), source)
            self.assertEqual(records, [])
            self.assertIn('export class Item', text)
            self.assertNotIn('DiskSnapshot', text)
            self.assertEqual(len(origins), len(text.split('\n')))
            self.assertTrue(all(1 <= n <= len(source.split('\n')) for n in origins))
            # A source diagnostic composed through both stages has one location.
            file.write_text(source.replace('export enum Kind', 'enum Kind'), encoding='utf-8', newline='')
            errors = []
            for command in (REFERENCE, [str(FORTISC)]):
                result = subprocess.run([*command, 'check', '--format', 'json', str(file)],
                                        capture_output=True, text=True, timeout=60, cwd=ROOT, encoding='utf-8')
                self.assertEqual(result.returncode, 1, result.stderr)
                errors.append([json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')])
            self.assertEqual(errors[0], errors[1])

    @unittest.skipUnless(FORTISC.is_file(), 'the production compiler has not been built')
    def test_mixed_cli_check_and_interpreter(self):
        for command in (REFERENCE, [str(FORTISC)]):
            result = subprocess.run([*command, 'check', '--format', 'json', str(FIXTURE)],
                                    capture_output=True, text=True, timeout=60, cwd=ROOT, encoding='utf-8')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        result = subprocess.run([*REFERENCE, 'run', str(FIXTURE)],
                                capture_output=True, text=True, timeout=60, cwd=ROOT, encoding='utf-8')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout, '{"id":7,"kind":"Tea"}\n3\n')
