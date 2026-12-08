"""D-1367 and D-1373: checker-chosen needs and hook failure frames."""
import support
import unittest
from support import table_tests, ROOT
from runtime_edges.context import checked_runtime

def check(test, data, expect):
    runtime = checked_runtime(data['source'], 'needs.ft')
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)

class Needs(unittest.TestCase): pass
table_tests(Needs, 'runtime/aspect_needs.json', check)

class Frames(unittest.TestCase):
    def test_before_failure_and_handler_have_their_own_frames(self):
        source = (ROOT / 'conformance/programs/exec_aspect_hook_failure_origin.ft').read_text(encoding='utf-8')
        runtime = checked_runtime(source, 'origin.ft')
        self.assertEqual(runtime.run_main([]), 0)
        reports = [r for r in runtime.reports if r['kind'] == 'runtime-failure']
        self.assertEqual(len(reports), 2)
        for report, target in zip(reports, ['method Counter.work', 'function work']):
            self.assertEqual(report['origin']['function'], f'aspect cover before@10 for main::{target}')
            self.assertEqual(report['reported_by'], 'report')
        self.assertEqual(runtime.stack, [])
