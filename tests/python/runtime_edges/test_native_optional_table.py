"""Run the shared optional oracle through compiled native programs (X-800)."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock
from support import ROOT
import sys
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import native_check

class NativeOptionalTable(unittest.TestCase):
    def run_table(self, observed):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            table = root / 'cases.json'
            table.write_text(json.dumps([{'name': 'inner_absent', 'input': {'source': 'func main() {}'},
                                          'expect': ['0:1']}]), encoding='utf-8', newline='')
            path = str(root / 'build/shared-runtime/optional_layers/inner_absent.ft')
            runner = Mock(return_value=f'=== {path}\nobserved: {observed}\nevidence: rustc=generated_checked\n')
            rows = native_check.optional_layer_cases(root, table, runner)
            runner.assert_called_once_with('native', [path], timeout=300)
            self.assertEqual(Path(path).read_text(encoding='utf-8'), 'func main() {}')
            return rows

    def test_compiled_result_matches_the_shared_oracle(self):
        self.assertTrue(self.run_table('0:1')[0]['agree'])

    def test_a_wrong_result_fails_the_native_gate(self):
        result = self.run_table('0:2')[0]
        self.assertFalse(result['agree'])
        self.assertIn("expected '0:1'", result['problems'][0])
