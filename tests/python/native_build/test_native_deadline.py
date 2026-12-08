"""D-1832: every program the harnesses run natively gets its own deadline (vm_check.run_env), which `fortisc native`
reads from FORTIS_NATIVE_DEADLINE (compiler/crates/fortisc/src/deadline.rs), so one program that never ends is
stopped and named instead of holding the parity step."""
import os
import unittest
from unittest import mock

from support import ROOT  # noqa: F401  (puts conformance/tools on the path)
import vm_check


class NativeDeadline(unittest.TestCase):
    def test_native_runs_get_the_default_deadline(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("FORTIS_NATIVE_DEADLINE", None)
            env = vm_check.run_env("native")
        self.assertEqual(env["FORTIS_NATIVE_DEADLINE"], str(vm_check.NATIVE_DEADLINE))
        self.assertGreater(vm_check.NATIVE_DEADLINE, 0)

    def test_a_deadline_the_caller_sets_is_kept(self):
        self.assertEqual(vm_check.run_env("native", {"FORTIS_NATIVE_DEADLINE": "9", "X": "1"}),
                         {"FORTIS_NATIVE_DEADLINE": "9", "X": "1"})

    def test_the_caller_s_environment_is_kept_and_not_changed(self):
        given = {"FORTIS_NATIVE_LIBRARY_BODIES": "0"}
        env = vm_check.run_env("native", given)
        self.assertEqual(env["FORTIS_NATIVE_LIBRARY_BODIES"], "0")
        self.assertEqual(given, {"FORTIS_NATIVE_LIBRARY_BODIES": "0"})

    def test_other_commands_are_unchanged(self):
        self.assertIsNone(vm_check.run_env("vm"))
        given = {"A": "1"}
        self.assertIs(vm_check.run_env("vm", given), given)

    def test_run_split_hands_the_deadline_to_fortisc_native(self):
        seen = []

        def fake_run(argv, **kw):
            seen.append((argv[1], kw.get("env")))
            return mock.Mock(stdout="")

        with mock.patch.object(vm_check.subprocess, "run", fake_run), \
                mock.patch.object(vm_check, "marked_tests", lambda p: False):
            vm_check.run_split("native", ["a.ft"])
            vm_check.run_split("vm", ["a.ft"])
        self.assertEqual(seen[0][0], "native")
        self.assertEqual(seen[0][1]["FORTIS_NATIVE_DEADLINE"], str(vm_check.NATIVE_DEADLINE))
        self.assertEqual(seen[1], ("vm", None))


if __name__ == "__main__":
    unittest.main()
