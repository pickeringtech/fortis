"""D-1393: the observed activation includes hooks and failure mapping."""
import unittest
from unittest.mock import patch
from support import ROOT
from runtime_edges.context import checked_runtime
from execute_check import REPORTS, REPORTS_LAST, reports_match


class ObservationWeave(unittest.TestCase):
    def test_outer_completion_matrix(self):
        for path in sorted((ROOT / 'conformance/programs').glob('exec_r3_observe_*.ft')):
            with self.subTest(case=path.stem):
                source = path.read_text(encoding="utf-8")
                runtime = checked_runtime(source, str(path))
                with patch('interpreter.telemetry.diagnostic_values', return_value=True):
                    self.assertEqual(runtime.run_main([]), 0)
                frames = [r for r in runtime.reports if r['kind'] == 'observation-frame']
                self.assertEqual(len(frames), 1, runtime.reports)
                last = REPORTS_LAST.search(source)
                want = last or REPORTS.search(source)
                self.assertTrue(reports_match(want.group(1), runtime.reports[-1:] if last else runtime.reports), runtime.reports)
                self.assertGreater(frames[0]['start'], 0)
                self.assertGreaterEqual(frames[0]['duration'], 0)

    def test_span_error_follows_the_completed_frame(self):
        from interpreter import tracing
        from unittest.mock import Mock
        runtime = checked_runtime("func main() {}", "weave.ft")
        for outcome in ("success", "failure", "cancelled", "defect", "not_started"):
            with self.subTest(outcome=outcome):
                span = Mock()
                runtime.observation("Seen", "visit", {}, outcome, [], 10, 20, span=span)
                if outcome == "failure":
                    span.error.assert_called_once_with("failure")
                else:
                    span.error.assert_not_called()
                span.finish.assert_called_once()

    def test_comparisons_keep_the_owning_activation_and_outcome(self):
        from vm_check import observation_outcomes
        record = {"kind": "observation-frame", "schema": "Seen", "function": "visit", "outcome": "success"}
        self.assertEqual(observation_outcomes([record]), [("Seen", "visit", "success")])
        self.assertNotEqual(observation_outcomes([record]), observation_outcomes([dict(record, outcome="failure")]))
        self.assertNotEqual(observation_outcomes([record]), observation_outcomes([dict(record, function="body")]))
        self.assertEqual(observation_outcomes([dict(record, kind="observation-event")]), [])
