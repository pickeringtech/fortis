"""The full-pipe guard detects a missing marker, wrong bytes and failed exits."""
import sys
import tempfile
import unittest
import support
from output_check import blocked_pipe


class OutputHarnessTests(unittest.TestCase):
    def run_child(self, body, **kwargs):
        with tempfile.TemporaryDirectory() as root:
            code = 'import os, pathlib, sys\n' + body
            return blocked_pipe([sys.executable, '-I', '-c', code], root, seconds=5, **kwargs)

    marker = 'pathlib.Path(os.environ["FORTIS_DEV_ROOT"], "marker").write_bytes(b"ready")\n'

    def test_stdout_and_stderr_are_checked(self):
        for stream in ('stdout', 'stderr'):
            with self.subTest(stream=stream):
                result = self.run_child(self.marker + f'sys.{stream}.buffer.write(b"payload")',
                                        stream=stream, expected=b'payload')
                self.assertEqual(result, dict(bytes=7, marker=True, exit=0))

    def test_exit_without_marker_fails(self):
        with self.assertRaisesRegex(AssertionError, 'marker absent:.*exit=2.*refused'):
            self.run_child('sys.stderr.write("refused")\nsys.exit(2)', expected=b'')

    def test_wrong_bytes_fail(self):
        with self.assertRaisesRegex(AssertionError, 'stdout_bytes=5'):
            self.run_child(self.marker + 'sys.stdout.write("wrong")', expected=b'right')

    def test_failed_exit_is_not_a_pass(self):
        with self.assertRaisesRegex(AssertionError, 'exit=7'):
            self.run_child(self.marker + 'sys.exit(7)', expected=b'')

    def test_guard_rows_keep_the_native_report_schema(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        from output_check import check
        with patch('output_check.subprocess.run', return_value=SimpleNamespace(returncode=0)), \
             patch('output_check.blocked_pipe', return_value=dict(bytes=266240, marker=True, exit=0)), \
             patch('builtins.print'):
            rows = check()
        self.assertEqual(len(rows), 12)
        # native_check's clone/evidence summary reads this field on every row.
        self.assertFalse(any('unattributed' in row['audit'] for row in rows))
        self.assertTrue(all(row['agree'] and not row['problems'] for row in rows))
