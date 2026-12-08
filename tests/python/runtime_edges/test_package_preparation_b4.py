"""Prepare package syntax and optional facts once; keep each test module's state fresh."""
import contextlib
import copy
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

from support import ROOT
from interpreter import link as linking, type_facts
from runtime_edges.context import LIBRARY, SYNTAX


class PackagePreparation(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.command = runpy.run_path(str(ROOT / 'bin/fortis'))

    def setUp(self):
        # These tests exercise package preparation, not library parsing. Share
        # immutable core declarations, with a fresh module map for each package.
        def library(rec):
            result = copy.copy(LIBRARY)
            result.modules = dict(LIBRARY.modules)
            return result
        self.enterContext(patch('names.Library', side_effect=library))
        self.enterContext(patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX))
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.package = Path(self.tmp.name)
        (self.package / 'src').mkdir()
        (self.package / 'project.yaml').write_text(
            'schema: fortis.project/v1\nname: preparation\nversion: 0.1.0\n'
            'exports: []\ndependencies:\n  fortis: "1.0"\n', encoding='utf-8', newline='')
        self.a = self.package / 'src/a.ft'
        self.a.write_text('''
class State { value: Int }
export pure func value() (Int?)? {
  let inner: Int? = null
  return inner
}
test "local optional" {
  let inner = value() ?? 1
  expect inner == null
}
''', encoding='utf-8', newline='')
        (self.package / 'src/b.ft').write_text('''
import preparation.a { value }
class State { value: Int }
pure func local() (Int?)? {
  let inner: Int? = null
  return inner
}
test "imported optional" {
  let inner = value() ?? 1
  expect inner == null
  let own = local() ?? 1
  expect own == null
}
''', encoding='utf-8', newline='')

    def run_command(self, passed=2):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = self.command['main'](['test', str(self.package), '--format', 'json'])
        self.assertEqual(code, 0, out.getvalue() + err.getvalue())
        records = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(records[-1]['passed'], passed)
        return records

    def test_each_module_is_analysed_once_per_command(self):
        with patch.object(linking, 'link', wraps=linking.link) as prepare, \
             patch.object(type_facts, 'optional_actions', wraps=type_facts.optional_actions) as facts:
            self.run_command()
        self.assertEqual(prepare.call_count, 1)
        self.assertEqual(facts.call_count, 2)
        self.assertEqual({Path(call.args[2]).name for call in facts.call_args_list}, {'a.ft', 'b.ft'})

    def test_reuse_preserves_module_facts_and_isolates_runtime_state(self):
        ps = self.command['package_set'](str(self.package))
        self.assertEqual(self.command['package_records'](ps), [])
        prepared = []
        original = linking.link
        def capture(*args):
            linked, entry = original(*args)
            prepared.append((linked, {key: dict(m.optional_actions) for key, m in linked.modules.items()}))
            return linked, entry
        with patch.object(linking, 'link', side_effect=capture):
            first = self.command['package_interpreter'](ps, 'a')
        linked, facts = prepared[0]
        self.assertEqual({key: m.optional_actions for key, m in linked.modules.items()}, facts)
        second = self.command['package_interpreter'](ps, 'b', linked)
        self.assertIs(first.link, second.link)
        self.assertIs(second.module, next(m.tree for m in linked.modules.values() if m.file.endswith('/b.ft')))
        self.assertEqual(first.optional_actions, second.optional_actions)
        for field in ('optional_actions', 'array_sizes', 'property_domains', 'consts', 'assoc_consts', 'classes'):
            self.assertIsNot(getattr(first, field), getattr(second, field))
        first.consts['sentinel'] = [1]
        self.assertNotIn('sentinel', second.consts)
        for key in first.classes:
            self.assertIsNot(first.classes[key], second.classes[key])
        for runtime in (first, second):
            runtime.json_out = True
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(runtime.run_tests(), (1, 0))
        self.assertEqual({key: m.optional_actions for key, m in linked.modules.items()}, facts)

    def test_another_command_reads_changed_sources(self):
        with patch.object(linking, 'link', wraps=linking.link) as prepare:
            first = self.run_command()
            self.a.write_text(self.a.read_text(encoding='utf-8') + '\ntest "new test" { expect true }\n', encoding='utf-8', newline='')
            second = self.run_command(passed=3)
        self.assertEqual(prepare.call_count, 2)
        self.assertNotEqual(first, second)
