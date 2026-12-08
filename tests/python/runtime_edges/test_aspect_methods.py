import support
import unittest
from support import table_tests
from runtime_edges.test_failure_sets import check
class Methods(unittest.TestCase): pass
table_tests(Methods, "runtime/aspect_methods.json", check)

class Observation(unittest.TestCase):
    def test_method_frame_uses_its_own_schema_and_truncates(self):
        from support import ROOT
        from interpreter.eval import Interpreter
        import os
        from unittest.mock import patch
        source = (ROOT / "conformance/programs/exec_aspect_method_observe.ft").read_text(encoding='utf-8')
        with patch("interpreter.telemetry.diagnostic_values", return_value=True):
            it = Interpreter(source, "method.ft")
            self.assertEqual(it.run_main([]), 0)
        frames = [r for r in it.reports if r['kind'] == 'observation-frame']
        self.assertEqual(len(frames), 1)
        self.assertEqual(frames[0]['function'], 'work')
        self.assertEqual(frames[0]['fields'], {'label': 'abcd'})
        self.assertEqual(frames[0]['truncated'], ['label'])
