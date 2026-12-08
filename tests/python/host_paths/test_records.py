"""A path that leaves the toolchain is a `/` path on every host (D-2200): a record's file, a trace's spec and module
files, a saved finding's path. Each is checked here with the Windows path functions (ntpath), as the host where
os.path writes `\\`."""
import ntpath
import os
from pathlib import PureWindowsPath
import types
import unittest
from unittest import mock

from support import ROOT  # first: it puts the gate's tools on the path
import diagnostics
import resolve
import soundness_check
import trace_check

WINDOWS_OS = types.SimpleNamespace(**{**vars(os), "path": ntpath, "sep": "\\"})


class Records(unittest.TestCase):
    def rel(self, file):
        with mock.patch.object(resolve, "os", WINDOWS_OS), mock.patch.object(resolve, "ROOT", "C:\\repo"):
            return resolve.rel(file)

    def test_a_file_in_the_checkout_is_named_relative_to_it_with_slashes(self):
        self.assertEqual(self.rel("C:\\repo\\conformance\\packages\\..\\packages\\bad.export"), "conformance/packages/bad.export")
        self.assertEqual(self.rel("C:/repo/tests/fixtures/editions/edition2.retired/src/app.ft"),
                         "tests/fixtures/editions/edition2.retired/src/app.ft")

    def test_a_file_outside_it_is_named_absolute_with_slashes(self):
        self.assertEqual(self.rel("C:\\Users\\me\\AppData\\Local\\Temp\\tmp1\\project.yaml"),
                         "C:/Users/me/AppData/Local/Temp/tmp1/project.yaml")

    def test_a_file_on_another_drive_is_outside_the_checkout(self):
        # os.path.relpath refuses to relate two drives; the file is outside, as on POSIX one outside the root is
        self.assertEqual(self.rel("D:\\work\\shop\\project.yaml"), "D:/work/shop/project.yaml")

    def test_the_record_constructor_writes_its_file_with_slashes(self):
        with mock.patch.object(diagnostics, "os", WINDOWS_OS):
            record = diagnostics.make("E-NAM-001", "m", "LANG-04-10", "build\\tmp\\project.yaml", 1, 1, {"name": "", "candidates": []})
        self.assertEqual(record["file"], "build/tmp/project.yaml")

    def test_on_posix_a_backslash_is_part_of_a_name(self):
        if os.sep == "/":
            self.assertEqual(diagnostics.make("E-NAM-001", "m", "R", "a\\b.ft", 1, 1, {})["file"], "a\\b.ft")


class Corrections(unittest.TestCase):
    def test_a_correction_s_edit_names_its_file_with_slashes(self):
        from checker import check
        records = [{"file": "src/app.ft", "correction": {"kind": "k", "edits": [{"file": "C:\\repo\\src\\app.ft", "line": 1}]}},
                   {"file": "src/app.ft"}]
        with mock.patch.object(check, "os", WINDOWS_OS):
            out = check.portable_corrections(records)
        self.assertEqual(out[0]["correction"]["edits"][0]["file"], "C:/repo/src/app.ft")
        self.assertEqual(out[1], {"file": "src/app.ft"})


class Trace(unittest.TestCase):
    def test_a_manifest_path_stays_a_slash_path(self):
        # the same spec named by the manifest and found by walking the package is one file, read once (D-2200)
        with mock.patch.object(trace_check, "os", WINDOWS_OS):
            self.assertEqual(trace_check.normal("specs/./checkout.md"), "specs/checkout.md")
            self.assertEqual(trace_check.shown("conformance/trace/shop/", "specs/../specs/checkout.md"),
                             "conformance/trace/shop/specs/checkout.md")
            self.assertEqual(trace_check.normal(""), ".")


class Findings(unittest.TestCase):
    def test_a_saved_finding_is_named_with_slashes(self):
        with mock.patch.object(soundness_check, "Path", PureWindowsPath), \
                mock.patch.object(soundness_check, "ROOT", PureWindowsPath("C:\\repo")):
            self.assertEqual(soundness_check.portable_path("C:\\repo\\build\\finding.json"), "build/finding.json")
            self.assertEqual(soundness_check.portable_path("D:\\elsewhere\\finding.json"), "D:/elsewhere/finding.json")
        self.assertEqual(soundness_check.portable_path(ROOT / "build" / "finding.json"), "build/finding.json")


if __name__ == "__main__":
    unittest.main()
