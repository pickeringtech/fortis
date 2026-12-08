"""Accepted examples retain baseline warnings and still reject errors or tool failures."""
import support
import unittest
from unittest.mock import patch
import docset_check as docs


class DiagnosticWarnings(unittest.TestCase):
    def test_form_diagnostic_is_a_rejection_marker(self):
        self.assertEqual(docs.judge_marker('// reject: E-FORM-001'),
                         ('reject', ['E-FORM-001'], 0, None))

    def judge(self, prod, ref, found, reference):
        fixture = dict(id='unit#1', page='unit.md', line=1, verdict='accept',
                       target='example.ft', display='example.ft', src='func main() {}', exit=0)
        with patch.object(docs, 'check_static', return_value=(prod, ref, found, reference)), \
             patch.object(docs, 'run_backend', return_value=(0, '', '')):
            return docs.judge(fixture)

    def test_matching_baseline_warnings_do_not_reject_a_program(self):
        record = dict(severity='warning', code='E-NAM-007', file='example.ft', line=2)
        keys = {('example.ft', 2, 'E-NAM-007')}
        self.assertTrue(self.judge([record], [record], keys, keys)['ok'])

    def test_warning_disagreement_is_still_a_failure(self):
        record = dict(severity='warning', code='E-NAM-007', file='example.ft', line=2)
        self.assertFalse(self.judge([record], [], {('example.ft', 2, 'E-NAM-007')}, set())['ok'])

    def test_errors_and_tool_failures_are_never_filtered_out(self):
        for record in [dict(severity='error', code='E-NAM-007', line=2), dict(code='TOOL', line=0)]:
            with self.subTest(record=record):
                keys = {('example.ft', record['line'], record['code'])}
                self.assertFalse(self.judge([record], [record], keys, keys)['ok'])
