"""One command path has one file identity (D-1484, D-1495)."""
import contextlib
import io
import json
import os
import runpy
import tempfile
import unittest
from pathlib import Path
from support import ROOT


class RoundThreePaths(unittest.TestCase):
    # on Windows the lexical file is the only one: `..` never follows a link there, for fortisc as for Python (D-2217)
    @unittest.skipIf(os.name == 'nt', "POSIX path resolution: `..` after a link is the parent of the link's target; Windows resolves `..` in the path's text")
    def test_commands_refuse_distinct_lexical_file_before_reading(self):
        command = runpy.run_path(str(ROOT / 'bin/fortis'))['main']
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'real/sub').mkdir(parents=True)
            (base / 'alias').mkdir()
            (base / 'alias/link').symlink_to(base / 'real/sub', target_is_directory=True)
            for folder in ('real', 'alias'):
                (base / folder / 'main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
            path = base / 'alias/link/../main.ft'
            for action in ('check', 'run', 'test', 'lock'):
                with self.subTest(action=action), contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(io.StringIO()):
                    self.assertEqual(command([action, '--format', 'json', str(path)]), 1)
                    records = [json.loads(line) for line in out.getvalue().splitlines()]
                    self.assertEqual([r['code'] for r in records], ['E-NAM-001'])
                    self.assertIn(str(path), records[0]['message'])
                    self.assertIn(str(base / 'alias/main.ft'), records[0]['message'])

    def test_package_records_do_not_normalise_shown_paths_twice(self):
        from checker import check
        from types import SimpleNamespace
        from unittest.mock import patch
        record = {'file': 'build/app/project.yaml', 'code': 'E-NAM-001', 'severity': 'error'}
        with patch('os.getcwd', return_value=str(ROOT / 'compiler')):
            records = check.check_package(SimpleNamespace(run=lambda: [record]))
        self.assertEqual(records[0]['file'], 'build/app/project.yaml')

    def test_enclosing_module_collapses_parent_components(self):
        enclosing = runpy.run_path(str(ROOT / 'bin/fortis'))['enclosing_package']
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'src/sub').mkdir(parents=True)
            (p / 'project.yaml').write_text('name: app\nversion: 1\nentry: main\n', encoding='utf-8', newline='')
            (p / 'src/main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
            self.assertEqual(enclosing(str(p / 'src/sub/../main.ft')), (str(p), 'main'))
