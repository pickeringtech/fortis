"""R5: parameter destruction, borrowed success payloads and cleanup defects."""
import unittest
from support import ROOT
from runtime_edges.context import checked_runtime
from execute_check import REPORTS, reports_match
from interpreter.executor import DefectSignal


class WeaveLifetimes(unittest.TestCase):
    def test_completed_records_in_order(self):
        for path in sorted((ROOT / 'conformance/programs').glob('exec_r5_*.ft')):
            with self.subTest(case=path.stem):
                source = path.read_text(encoding='utf-8')
                runtime = checked_runtime(source, str(path))
                if 'cleanup_defect' in path.stem:
                    with self.assertRaises(DefectSignal):
                        runtime.run_main([])
                    self.assertEqual(runtime.frames, [])
                    self.assertEqual(runtime.stack, [])
                else:
                    self.assertEqual(runtime.run_main([]), 0)
                self.assertTrue(reports_match(REPORTS.search(source).group(1), runtime.reports), runtime.reports)

    def test_ordered_record_assertions_reject_reordering_and_wrong_payload(self):
        from vm_check import ordered_record_problems
        source = '// records: ordered\n// reports: log:message=drop|log:message=after,value=true'
        records = [{'kind': 'log', 'message': 'drop'},
                   {'kind': 'log', 'message': 'after', 'fields': '{"value": "true"}'}]
        self.assertEqual(ordered_record_problems(source, records), [])
        self.assertTrue(ordered_record_problems(source, list(reversed(records))))
        self.assertTrue(ordered_record_problems(source, [records[0], dict(records[1], fields='{"value": "false"}')]))
