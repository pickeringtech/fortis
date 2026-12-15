"""parallel_check.py (D-1809, D-1810; LR 12.5, 12.7): the hand-written parallel fixtures hold each backend to the
results and each task's own order, never to one interleaving, and a `together` fixture whose tasks never run at once
fails unless the native build said so with `E-INT-004`. Silence is a failure."""
import os
import unittest
from pathlib import Path
from unittest import mock

from support import ROOT  # noqa: F401  (puts conformance/tools on the path)
import parallel_check

HEADER = "// parallel: together\n// order: a arrives|a leaves|a closed\n// order: b arrives|b leaves\n// records: runtime-failure meet.late\n// result: met 2\n"
FAILURE = '{"kind":"runtime-failure","code":"meet.late"}\n'


class Observation(unittest.TestCase):
    def setUp(self):
        self.want = parallel_check.observation(HEADER)

    def test_the_header_names_the_mode_the_orders_the_records_and_the_result(self):
        self.assertEqual(self.want["mode"], "together")
        self.assertEqual(self.want["orders"], [["a arrives", "a leaves", "a closed"], ["b arrives", "b leaves"]])
        self.assertEqual((self.want["records"], self.want["result"]), ([("runtime-failure", "meet.late")], "met 2"))
        with self.assertRaises(ValueError):
            parallel_check.observation("// order: a\n")

    def test_any_interleaving_that_keeps_each_task_s_order_holds(self):
        for lines in (["a arrives", "a leaves", "a closed", "b arrives", "b leaves"],
                      ["a arrives", "b arrives", "b leaves", "a leaves", "a closed"],
                      ["b arrives", "a arrives", "a leaves", "b leaves", "a closed"]):
            self.assertEqual(parallel_check.problems(self.want, "\n".join(lines + ["met 2"]) + "\n", FAILURE), [], lines)

    def test_a_task_out_of_order_a_lost_or_repeated_line_or_a_wrong_last_line_fails(self):
        cases = {
            "out of order": ["a leaves", "a arrives", "a closed", "b arrives", "b leaves", "met 2"],
            "lost": ["a arrives", "a leaves", "b arrives", "b leaves", "met 2"],
            "cleanup twice": ["a arrives", "a leaves", "a closed", "a closed", "b arrives", "b leaves", "met 2"],
            "result not last": ["a arrives", "a leaves", "a closed", "b arrives", "met 2", "b leaves"],
        }
        for name, lines in cases.items():
            self.assertNotEqual(parallel_check.problems(self.want, "\n".join(lines) + "\n", FAILURE), [], name)

    def test_the_failure_record_is_written_once(self):
        lines = "a arrives\na leaves\na closed\nb arrives\nb leaves\nmet 2\n"
        self.assertNotEqual(parallel_check.problems(self.want, lines, ""), [])
        self.assertNotEqual(parallel_check.problems(self.want, lines, FAILURE * 2), [])


class Silence(unittest.TestCase):
    def fixture(self, directory, mode):
        path = Path(directory) / f"meet_{mode.replace('-', '_')}.ft"
        path.write_text(HEADER.replace("together", mode), encoding="utf-8", newline="")
        return path

    def judge(self, mode, runs):
        """check_fixture over a fixture of `mode`, the build and runs answered by `runs` in turn."""
        import tempfile
        with tempfile.TemporaryDirectory(dir=os.path.join(ROOT, "build") if os.path.isdir(os.path.join(ROOT, "build")) else None) as directory, \
                mock.patch.object(parallel_check, "ROOT", Path(directory)), mock.patch.object(parallel_check, "run", side_effect=runs):
            return parallel_check.check_fixture(self.fixture(directory, mode), "fortisc", Path(directory))

    def test_together_tasks_that_never_end_with_no_record_fail(self):
        row = self.judge("together", [(0, "", ""), (None, "a arrives\nb arrives\n", "")])
        self.assertFalse(row["agree"])
        self.assertEqual(row["audit"], "", "a row of the native step")
        self.assertIn("no record said", row["problems"][0])

    def test_together_tasks_named_by_the_build_s_warning_are_not_run(self):
        warning = "meet.ft:9:1: warning E-INT-004 [LANG-12-05] (Internal defect, violated): `launchParallel` runs `meet` on the scheduler's thread natively"
        row = self.judge("together", [(0, "", warning)])
        self.assertTrue(row["agree"], row)
        self.assertIn("E-INT-004", row["notes"][0])
        # the check's record comes on the build's standard output
        row = self.judge("together", [(0, warning, "")])
        self.assertTrue(row["agree"], row)

    def test_together_tasks_that_end_are_held_to_the_observation(self):
        good = "a arrives\nb arrives\na leaves\nb leaves\na closed\nmet 2\n"
        self.assertTrue(self.judge("together", [(0, "", ""), (0, good, FAILURE)])["agree"])
        self.assertFalse(self.judge("together", [(0, "", ""), (0, good.replace("a closed\n", ""), FAILURE)])["agree"])

    def test_together_tasks_counted_at_once_need_the_count(self):
        # a fixture whose tasks share nothing that changes: the runtime's count of pooled work running at once is the
        # observation, read from `FORTIS_POOL_REPORT` with a pool at least that large (review findings of 11 December)
        header = "// parallel: together\n// at-once: 2\n// records: log a closed\n// result: mixed 1 2\n"
        log = '{"kind":"log","message":"a closed"}\n'
        import tempfile
        for count, holds in ((2, True), (1, False), (None, False)):
            report = "" if count is None else f"pool: at most {count} pieces of pooled work ran at once\n"
            calls = []

            def run(command, seconds, env=None, answers=[(0, "", ""), (0, "mixed 1 2\n", log + report)]):
                calls.append(env)
                return answers[len(calls) - 1]
            with tempfile.TemporaryDirectory(dir=os.path.join(ROOT, "build") if os.path.isdir(os.path.join(ROOT, "build")) else None) as directory, \
                    mock.patch.object(parallel_check, "ROOT", Path(directory)), mock.patch.object(parallel_check, "run", side_effect=run):
                path = Path(directory) / "mixed.ft"
                path.write_text(header, encoding="utf-8", newline="")
                row = parallel_check.check_fixture(path, "fortisc", Path(directory))
            self.assertEqual(row["agree"], holds, (count, row))
            self.assertEqual(calls[1], {"FORTIS_POOL_REPORT": "1", "FORTIS_PARALLEL_WORKERS": "2"})
        self.assertEqual(parallel_check.observation(header)["records"], [("log", "a closed")])
        # a warning that keeps such work on the scheduler's thread fails it (review findings of 11 December)
        with tempfile.TemporaryDirectory(dir=os.path.join(ROOT, "build") if os.path.isdir(os.path.join(ROOT, "build")) else None) as directory, \
                mock.patch.object(parallel_check, "ROOT", Path(directory)), mock.patch.object(parallel_check, "run", return_value=(0, "warning E-INT-004 spurious", "")):
            path = Path(directory) / "mixed.ft"
            path.write_text(header, encoding="utf-8", newline="")
            row = parallel_check.check_fixture(path, "fortisc", Path(directory))
        self.assertFalse(row["agree"], row)

    def test_in_turn_runs_every_backend(self):
        good = "a arrives\na leaves\na closed\nb arrives\nb leaves\nmet 2\n"
        row = self.judge("in-turn", [(0, "", ""), (0, good, FAILURE), (0, good, FAILURE), (None, "", "")])
        self.assertEqual(row["problems"], [f"native: did not end within {parallel_check.RUN_SECONDS} s"])


if __name__ == "__main__":
    unittest.main()
