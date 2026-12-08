"""v0.5 R3: activation timing uses independent system and monotonic clocks."""
import json
import tempfile
import unittest
from unittest.mock import patch
import support
from interpreter import records, telemetry, timing
from runtime_edges.context import checked_runtime


class ObservationTiming(unittest.TestCase):
    def test_clock_duration_ignores_wall_clock_changes(self):
        with patch.object(timing.time, "time_ns", return_value=123), patch.object(timing.time, "monotonic_ns", side_effect=[50, 93]):
            clock = timing.Clock.start()
            self.assertEqual(clock.finish(), (123, 43))

    def test_frame_records_have_integer_timing(self):
        source = "observation S {}\n@observe(S)\nfunc observed() {}\nfunc main() { observed() }\n"
        runtime = checked_runtime(source, "timing.ft")
        self.assertEqual(runtime.run_main([]), 0)
        frame = next(r for r in runtime.reports if r["kind"] == "observation-frame")
        self.assertGreater(frame["start"], 0)
        self.assertGreaterEqual(frame["duration"], 0)
        self.assertIs(type(frame["start"]), int)
        self.assertIs(type(frame["duration"]), int)

    def test_record_validation_requires_nonnegative_integer_timing(self):
        frame = {"kind": "observation-frame", "schema": "S", "function": "f", "fields": {}, "outcome": "success", "truncated": [], "rule": "LANG-13-02", "start": 123, "duration": 0}
        self.assertEqual(records.validate(frame), frame)
        for field in ("start", "duration"):
            for value in (True, -1, "123", None):
                with self.subTest(field=field, value=value), self.assertRaises(records.RecordError):
                    records.validate(dict(frame, **{field: value}))
            broken = dict(frame)
            del broken[field]
            with self.assertRaises(records.RecordError):
                records.validate(broken)

    def test_policy_keeps_frame_timing_and_events_have_none(self):
        with tempfile.TemporaryDirectory() as folder:
            p = telemetry.Policy(folder + "/records", "k", bytes(32), "ab" * 16, {})
            try:
                frame = json.loads(p.canonical("S", 1, "f", "success", [], [], 123, 43))
                self.assertEqual((frame["start"], frame["duration"]), (123, 43))
                event = json.loads(p.canonical("S", 1, None, None, [], []))
                self.assertNotIn("start", event)
                self.assertNotIn("duration", event)
            finally:
                p.channel.close()

    def test_comparisons_validate_timing_even_when_both_backends_omit_it(self):
        from vm_check import timing_problems
        self.assertTrue(timing_problems([{"kind": "observation-frame"}]))
        good = {"kind": "observation-frame", "start": 10, "duration": 20}
        self.assertEqual(timing_problems([good]), [])
        for value in (True, -1, 2.5, "10", None):
            self.assertTrue(timing_problems([dict(good, start=value)]))
        self.assertEqual(timing_problems([dict(good, start="10", duration="20")], string_fields=True), [])

    def test_pipeline_rejects_missing_or_ill_typed_timing(self):
        from types import SimpleNamespace
        from telemetry.pipeline import validate
        registry = SimpleNamespace(latest=lambda _: 1, fields=lambda *_: {})
        plan = SimpleNamespace(action=lambda *_: "permit")
        frame = {"fields": {}, "function": "f", "id": {"producer": "ab" * 16, "seq": 1}, "kind": "observation-frame", "outcome": "success", "schema": "S", "truncated": [], "version": 1, "withheld": 0, "start": 12, "duration": 4}
        self.assertEqual(validate(json.dumps(frame).encode(), registry, plan), (frame, None))
        for field in ("start", "duration"):
            for value in (True, -1, "12", None):
                broken = dict(frame, **{field: value})
                self.assertEqual(validate(json.dumps(broken).encode(), registry, plan)[1], "malformed")
            broken = dict(frame)
            del broken[field]
            self.assertEqual(validate(json.dumps(broken).encode(), registry, plan)[1], "malformed")

    def test_span_receives_only_the_adapter_permitted_fields(self):
        from interpreter import tracing
        source = "observation S { value: Int required: none }\n@observe(S)\nfunc observed() { capture value = 42 }\nfunc main() { observed() }\n"
        runtime = checked_runtime(source, "timing.ft")
        span = object()
        with patch.object(tracing, "start", return_value=span) as start, patch.object(tracing, "finish") as finish, patch.object(telemetry, "observe", return_value={"value": "[redacted]"}):
            self.assertEqual(runtime.run_main([]), 0)
        start.assert_called_once_with("main.observed", 1, {"fortis.schema": "S.v1"})
        finish.assert_called_once_with(span, {"value": "[redacted]"})

    def test_never_started_has_zero_timing_and_no_span(self):
        from interpreter import tracing
        runtime = checked_runtime("func main() {}\n", "timing.ft")
        with patch.object(tracing, "start") as start:
            runtime.observation("S", "late", {}, "not_started", [])
        frame = runtime.reports[-1]
        self.assertEqual((frame["start"], frame["duration"]), (0, 0))
        start.assert_not_called()

    def test_task_inherits_launch_context_and_restores_worker_context(self):
        from types import SimpleNamespace
        from interpreter import tracing
        from interpreter.executor import FutureVal, Scheduler
        parent = tracing.Context("1" * 32, "2" * 16, True, "")
        later = tracing.Context("3" * 32, "4" * 16, True, "")
        seen = []
        interp = SimpleNamespace(trace=[], run_future=lambda _: seen.append(tracing.capture()))
        scheduler = Scheduler(interp)
        future = SimpleNamespace(fname="child", task=None, polled=False)
        with tracing.activate(parent):
            task = scheduler.launch(future, None)
        with tracing.activate(later), patch.object(scheduler, "_pick_next"):
            task.wake.set()
            scheduler._body(task)
            self.assertEqual(tracing.capture(), later)
        self.assertEqual(seen, [parent])

    def test_diagnostic_timing_normalisation_preserves_captured_fields(self):
        from telemetry_check import normalise_frame_timing
        frame = {"kind": "observation-frame", "fields": {"start": "SECRET", "duration": "captured"}, "start": 123, "duration": 45}
        got = json.loads(normalise_frame_timing((json.dumps(frame) + "\n").encode()))
        self.assertEqual(got, dict(frame, start=0, duration=0))
        vm = b"record: kind=observation-frame; fields=start=123; start=123; duration=45\n"
        self.assertEqual(normalise_frame_timing(vm), b"record: kind=observation-frame; fields=start=123; start=0; duration=0\n")
        with self.assertRaises(ValueError):
            normalise_frame_timing(b'{"kind":"observation-frame"}\n')
