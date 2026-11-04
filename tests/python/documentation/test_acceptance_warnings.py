"""Application acceptance follows the baseline warning policy without hiding errors."""
import support
import contextlib
import io
import json
from types import SimpleNamespace
import unittest
from unittest.mock import Mock
from acceptance.run import Harness


class AcceptanceWarnings(unittest.TestCase):
    def check(self, severity, status):
        harness = Harness.__new__(Harness)
        harness.dir, harness.outputs, harness.checks = '/application', {}, []
        record = dict(code='E-NAM-007', severity=severity)
        harness.run = Mock(return_value=SimpleNamespace(returncode=status, stdout=json.dumps(record)))
        with contextlib.redirect_stdout(io.StringIO()):
            harness.check_package()
        return harness.checks[0]['passed']

    def test_warning_with_successful_exit_is_accepted(self):
        self.assertTrue(self.check('warning', 0))

    def test_error_cannot_be_hidden_by_a_successful_exit(self):
        self.assertFalse(self.check('error', 0))

    def test_tool_failure_cannot_be_hidden_by_a_warning(self):
        self.assertFalse(self.check('warning', 2))
