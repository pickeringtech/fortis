"""The data review check (conformance/tools/data_review_check.py): a child's deadline separates a hang from a slow
machine (D-1795, D-1792), and on Windows its links, refused renames and omitted causes are as X-1232 says (D-1794)."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from support import forall
import data_review_check as review


class ChildLimit(unittest.TestCase):
    def test_a_quick_check_gives_the_floor(self):
        for reference in (0.0, 0.5, review.BASE / review.REACH):
            self.assertEqual(review.child_limit(reference), review.BASE)

    def test_the_limit_grows_with_the_reference_up_to_the_cap(self):
        self.assertEqual(review.child_limit(3), 3 * review.REACH)
        self.assertEqual(review.child_limit(review.CAP), review.CAP)
        self.assertEqual(review.child_limit(10 ** 6), review.CAP)

    @forall(lambda r: (r.uniform(0.5, 3.0), r.uniform(1.0, 9.0), r.uniform(1.0, 25.0)), cases=300)
    def test_a_slow_machine_slows_the_reference_with_the_child(self, case):
        """A child that an unloaded machine runs within 9 s of a check taking 0.5 to 3 s finishes within its limit at
        any slowdown up to 25 times, as the reference slows with it; at 25 times its run is 225 s, below the cap."""
        check, run, slowdown = case
        self.assertGreaterEqual(review.child_limit(slowdown * check), slowdown * run)

    @forall(lambda r: r.uniform(0, 10 ** 4), cases=200)
    def test_a_hang_always_meets_a_bound(self, reference):
        self.assertLessEqual(review.child_limit(reference), review.CAP)

    def test_a_timeout_names_the_reference_it_was_scaled_from(self):
        with self.assertRaises(AssertionError) as raised:
            review.run([sys.executable, "-I", "-c", "import time; time.sleep(30)"], 0.25, capture_output=True,
                       timeout=0.5)
        self.assertIn("timeout after 0.5s (the check of this source took 0.2s)", str(raised.exception))
        self.assertIn("stdout_bytes=0", str(raised.exception))


class Windows(unittest.TestCase):
    def test_each_omitted_cause_is_one_the_check_makes_and_has_its_reason(self):
        causes = {c for _, cs in review.FIXTURE_CAUSES for c in cs}
        self.assertEqual(set(review.WINDOWS_OMITS), {"ioerr", "replacement_connected"})
        self.assertLessEqual(set(review.WINDOWS_OMITS), causes)
        for cause in causes:
            self.assertEqual(review.omission(cause, "win32"), review.WINDOWS_OMITS.get(cause))
            for host in ("linux", "darwin"):
                self.assertIsNone(review.omission(cause, host), (cause, host))

    def test_the_abort_fixture_keeps_a_cause_on_windows(self):
        abort = dict(review.FIXTURE_CAUSES)["abort"]
        self.assertTrue([c for c in abort if review.omission(c, "win32") is None])

    def test_a_refused_step_is_tried_again_only_on_windows(self):
        def refused():
            raise PermissionError(32, "The process cannot access the file because it is being used by another process")
        with mock.patch.object(review.hostcmd, "windows", return_value=True):
            self.assertFalse(review.attempt(refused))
            self.assertTrue(review.attempt(lambda: None))
            with self.assertRaises(FileExistsError):
                review.attempt(lambda: (_ for _ in ()).throw(FileExistsError("swap.db")))
        with mock.patch.object(review.hostcmd, "windows", return_value=False):
            with self.assertRaises(PermissionError):
                review.attempt(refused)
            self.assertTrue(review.attempt(lambda: None))

    def test_a_step_runs_once_when_it_is_made(self):
        calls = []
        self.assertTrue(review.attempt(lambda: calls.append(1)))
        self.assertEqual(calls, [1])

    def test_links_are_probed_and_cleared(self):
        with tempfile.TemporaryDirectory() as tmp:
            review.links_can_be_made(Path(tmp))
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_an_account_that_cannot_make_links_fails_the_check(self):
        refusal = OSError(1314, "A required privilege is not held by the client")
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(Path, "symlink_to", side_effect=refusal):
            with self.assertRaises(AssertionError) as raised:
                review.links_can_be_made(Path(tmp))
        self.assertIn("cannot make", str(raised.exception))

    def test_fortisc_is_started_by_the_hosts_name(self):
        self.assertEqual(review.hostcmd.command("C:/a/compiler/target/release/fortisc", "win32"),
                         ["C:/a/compiler/target/release/fortisc.exe"])


if __name__ == "__main__":
    unittest.main()
