"""The cross-backend test comparison keeps public evidence and cleanup logs."""
import support
import unittest
from conformance.tools.property_check import canonical


class PortableRecords(unittest.TestCase):
    def test_native_trace_is_separate_from_portable_records(self):
        summary = {"kind": "test-summary", "passed": 0, "failed": 1}
        log = {"kind": "log", "message": "drop", "function": "cleanup Token"}
        failure = {"kind": "test-result", "status": "fail", "evidence": {"line": 23, "column": 19}}
        trace = {"kind": "executor-trace", "events": ["loans-end", "defer", "drop Token"]}
        self.assertEqual(canonical([summary, log, failure, trace]), [log, failure, summary])

    def test_comparison_keeps_cleanup_order_and_failure_position(self):
        before = {"kind": "log", "message": "defer"}
        after = {"kind": "log", "message": "drop"}
        failure = {"kind": "test-result", "evidence": {"line": 23, "column": 19}}
        wrong_site = {"kind": "test-result", "evidence": {"line": 0}}
        self.assertNotEqual(canonical([before, after, failure]), canonical([after, before, failure]))
        self.assertNotEqual(canonical([before, after, failure]), canonical([before, after, wrong_site]))
