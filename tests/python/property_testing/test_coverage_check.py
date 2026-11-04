import support
import unittest
from unittest.mock import patch
import subprocess
import coverage_check


class CoverageCheck(unittest.TestCase):
    def test_comparison_rejects_missing_records_and_different_hits(self):
        self.assertFalse(coverage_check.agree([], []))
        r = {'kind': 'coverage', 'module': 'total', 'lines': {'hit': 1, 'total': 2}}
        self.assertTrue(coverage_check.agree([r], [dict(r)]))
        self.assertFalse(coverage_check.agree([r], [dict(r, lines={'hit': 2, 'total': 2})]))

    def test_discovery_excludes_rejections_and_includes_properties(self):
        rows = [{'path': 'a.ft', 'verdict': 'accept', 'stage': 'core'},
                {'path': 'b.ft', 'verdict': 'reject', 'stage': 'core'}]
        with patch.object(coverage_check.run, 'programs', return_value=rows), \
                patch.object(coverage_check.subprocess, 'run', return_value=subprocess.CompletedProcess([],0,
                    '{"kind":"match","path":"a.ft","query":"tests"}\n','')) as child:
            self.assertEqual(coverage_check.corpus(), ['a.ft'])
        self.assertIn('a.ft', child.call_args.args[0])
        self.assertNotIn('b.ft', child.call_args.args[0])
        self.assertLessEqual(child.call_args.kwargs['timeout'], 60)

    def test_lcov_rejects_truncated_wrong_totals_and_unknown_fields(self):
        valid='TN:\nSF:unit.ft\nDA:1,1\nDA:2,0\nBRDA:1,0,0,1\nBRDA:1,0,1,0\nLF:2\nLH:1\nBRF:2\nBRH:1\nend_of_record\n'
        self.assertEqual(coverage_check.lcov_errors(valid), [])
        for bad in (valid.replace('end_of_record\n',''),valid.replace('LH:1','LH:2'),valid.replace('DA:1,1','DA:0,1'),valid.replace('TN:','BAD:'),valid+valid):
            self.assertTrue(coverage_check.lcov_errors(bad),bad)
