"""The function IR keeps generated facts tied to their checked source expansion."""
import unittest
import json
import subprocess
import tempfile
from pathlib import Path
from support import ROOT
import ir_check


class HtmlIr(unittest.TestCase):
    def setUp(self):
        self.block = '```html <p>${value}</p>```'
        self.source = 'pure func page() => ' + self.block + '\n'
        self.core = 'Html[Flow](content: renderedValue)'
        self.entry = {'file': 'test.ft', 'line': 1, 'column': 21,
                      'block': self.block, 'core': self.core}
        self.expanded = self.source.replace(self.block, self.core)

    def test_checked_core_matches_its_source_block(self):
        self.assertEqual(ir_check.check_elaborations(self.source, [self.entry], self.expanded), [])

    def test_fabricated_core_cannot_justify_a_fact_name(self):
        entry = dict(self.entry, core=self.core + ' inventedName')
        self.assertTrue(ir_check.check_elaborations(self.source, [entry], self.expanded))

    def test_literal_block_spelling_is_not_a_source_block(self):
        source = 'pure func page() => "' + self.block.replace('${', '$${') + '"\n'
        entry = dict(self.entry, column=22, block=self.block.replace('${', '$${'))
        self.assertTrue(ir_check.check_elaborations(source, [entry], source))

    def test_inconsistent_entries_at_one_anchor_are_refused(self):
        self.assertTrue(ir_check.check_elaborations(self.source, [self.entry, dict(self.entry, core='other')], self.expanded))

    @unittest.skipUnless(Path(ir_check.FORTISC).is_file(), 'the production compiler has not been built')
    def test_application_and_html_share_the_pre_html_source(self):
        source = ('import fortis.web.ssr { Html, Flow }\n'
                  'import fortis.http.server { operations }\n'
                  'class State { n: Int }\n'
                  'application App { state: State\n routes: [operations] }\n'
                  'pure func page(parts: List[String]) Html[Flow] => ```html <p>${parts}</p>```\n')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'mixed.ft'
            path.write_text(source, encoding='utf-8', newline='')
            def run(*args):
                result = subprocess.run([ir_check.FORTISC, *args, str(path)], cwd=ROOT, capture_output=True, text=True, timeout=120, encoding='utf-8')
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stdout
            base = run('elaborate', '--before-html').removesuffix('\n')
            expanded = run('elaborate')
            functions = [json.loads(line) for line in run('ir').splitlines() if line.startswith('{')]
            entries = [entry for fn in functions for entry in fn.get('elaborations', [])]
            self.assertTrue(entries)
            self.assertNotEqual(base, source)
            self.assertIn('class App', base)
            self.assertEqual(ir_check.check_elaborations(base, entries, expanded), [])
