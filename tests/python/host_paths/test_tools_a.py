"""A path a conformance tool writes into a report, a record, a message or a `git show` is a `/` path on every host
(D-2200): the syntax runner's program inventory, the file a diagnosed record names, the execution results, the diff,
DI, formatter, stability, LSP, differential and parser-generator checks' names, and the coverage report's files. Each
is checked here with the Windows path functions (ntpath), as the host where os.path writes `\\`."""
import io
import ntpath
import os
from pathlib import PureWindowsPath
import types
import unittest
from unittest import mock

from support import ROOT  # noqa: F401  (first: it puts the gate's tools on the path)
import coverage_report
import diagnose
import diff_check
import fmt_check
import gen_parser
import lsp_check
import run
import stability_check

# importing these sets FORTIS_TELEMETRY for their own runs; the tests' environment stays as it was
with mock.patch.dict(os.environ):
    import di_check
    import differential
    import execute_check

WINDOWS_OS = types.SimpleNamespace(**{**vars(os), "path": ntpath, "sep": "\\"})
CHECKOUT = "C:\\repo"


def windows(module, **names):
    """The module's `os` as Windows', with its checkout at C:\\repo, and any other of its names replaced."""
    return mock.patch.multiple(module, os=WINDOWS_OS, ROOT=CHECKOUT, **names)


class Helpers(unittest.TestCase):
    """Each tool's one helper that turns a checkout path into the text it writes."""

    CASES = [
        ("C:\\repo\\conformance\\programs\\exec_main.ft", "conformance/programs/exec_main.ft"),
        ("C:\\repo\\conformance\\diff\\api\\old\\surface.ft", "conformance/diff/api/old/surface.ft"),
        ("C:/repo/conformance/di/packages/wired", "conformance/di/packages/wired"),
    ]

    def check(self, module, helper):
        with windows(module):
            for path, want in self.CASES:
                self.assertEqual(helper(path), want, (module.__name__, path))

    def test_every_helper_writes_a_checkout_path_with_slashes(self):
        for module, helper in ((diagnose, "shown"), (execute_check, "rel"), (diff_check, "rel"), (di_check, "relative"),
                               (gen_parser, "shown"), (stability_check, "shown"), (lsp_check, "named"),
                               (differential, "shown")):
            with self.subTest(module=module.__name__):
                self.check(module, lambda p, m=module, h=helper: getattr(m, h)(p))

    def test_a_path_on_another_drive_keeps_its_absolute_name(self):
        # os.path.relpath refuses to relate two drives; the helpers that may meet one name it absolute, with `/`
        for module, helper in ((diagnose, "shown"), (execute_check, "rel"), (gen_parser, "shown"),
                               (stability_check, "shown"), (differential, "shown")):
            with self.subTest(module=module.__name__), windows(module):
                self.assertEqual(getattr(module, helper)("D:\\scratch\\out\\bad.ft"), "D:/scratch/out/bad.ft")

    def test_a_record_file_given_relative_is_written_with_slashes(self):
        # `diagnose.py tests\fixtures\a.ft` names its records' (and their corrections') file `tests/fixtures/a.ft`
        with windows(diagnose):
            self.assertEqual(diagnose.shown("tests\\fixtures\\a.ft"), "tests/fixtures/a.ft")

    def test_on_posix_the_helpers_are_what_they_were(self):
        if os.sep != "/":
            self.skipTest("a POSIX host")
        path = os.path.join(str(ROOT), "conformance", "programs", "a\\b.ft")
        self.assertEqual(execute_check.rel(path), os.path.relpath(path, str(ROOT)))
        self.assertEqual(diagnose.shown("x\\y.ft"), "x\\y.ft")


class SyntaxInventory(unittest.TestCase):
    def test_the_programs_inventory_names_each_program_with_slashes(self):
        # the records of a fixture are kept by `r["file"] == fx["path"]`; a record's file is `/` on every host, so the
        # inventory's path must be too, or Windows keeps none of them
        fake = types.SimpleNamespace(**{**vars(WINDOWS_OS), "listdir": lambda path: ["b.ft", "a.ft", "notes.md"],
                                        "path": types.SimpleNamespace(**{**vars(ntpath), "isdir": lambda path: True})})
        source = lambda path, *args, **kwargs: io.StringIO("// execute: hello\nfunc main() {}\n")  # noqa: E731
        with mock.patch.multiple(run, os=fake, ROOT=CHECKOUT, PROGRAMS=CHECKOUT + "\\conformance\\programs"), \
                mock.patch.object(run, "open", source, create=True):
            programs = run.programs()
        self.assertEqual([p["path"] for p in programs], ["conformance/programs/a.ft", "conformance/programs/b.ft"])
        self.assertEqual([p["id"] for p in programs], ["PRG-a", "PRG-b"])


class Formatter(unittest.TestCase):
    def test_the_files_are_named_with_slashes(self):
        # a row names its file, and the file's path seeds its random re-indentation: the same on every host
        tree = [(CHECKOUT + "\\examples", ["sub"], ["b.ft", "a.ft", "README.md"]), (CHECKOUT + "\\examples\\sub", [], ["c.ft"])]
        fake = types.SimpleNamespace(**{**vars(WINDOWS_OS), "walk": lambda top: iter(tree)})
        with mock.patch.multiple(fmt_check, os=fake, ROOT=CHECKOUT, DIRS=["examples"]):
            self.assertEqual(fmt_check.files(), ["examples/a.ft", "examples/b.ft", "examples/sub/c.ft"])


class Stability(unittest.TestCase):
    def test_the_frozen_baseline_is_read_from_the_tag_by_a_slash_path(self):
        # `git show TAG:conformance\stability\...` names no tree path: every baseline file would differ from the tag
        shown = []

        def git(args, **kwargs):
            shown.append(args)
            return types.SimpleNamespace(returncode=0, stdout="{}\n")
        with windows(stability_check, BASELINE=CHECKOUT + "\\conformance\\stability\\1.0", tagged=lambda tag=None: True,
                     subprocess=types.SimpleNamespace(run=git)):
            problems = stability_check.frozen_problems(tag="v1.0.0")
        files = [p + ".json" for p in stability_check.PARTS] + ["exceptions.json"]
        self.assertEqual([a for a in shown], [["git", "show", f"v1.0.0:conformance/stability/1.0/{f}"] for f in files])
        # no file is in this (imagined) checkout, so each differs, named with slashes
        self.assertEqual([s for s, _ in problems], [f"baseline conformance/stability/1.0/{f}" for f in files])


class Coverage(unittest.TestCase):
    def test_python_files_are_grouped_and_named_with_slashes(self):
        data = {"executed_lines": [1, 2], "missing_lines": [3]}
        raw = {"files": {"C:\\repo\\checker\\check.py": data, "interpreter\\eval.py": data, "D:\\elsewhere\\x.py": data,
                         "C:\\repo\\tests\\python\\support.py": data}}
        with mock.patch.multiple(coverage_report, os=WINDOWS_OS, Path=PureWindowsPath, ROOT=PureWindowsPath(CHECKOUT)):
            groups = coverage_report.python_lines(raw)
        self.assertEqual(sorted(groups["checker"]["files"]), ["checker/check.py"])
        self.assertEqual(sorted(groups["interpreter"]["files"]), ["interpreter/eval.py"])
        self.assertEqual(groups["checker"]["lines"], 3)

    def test_rust_files_are_matched_to_their_crate_with_slashes(self):
        class WindowsPath(PureWindowsPath):
            def resolve(self):
                return self
        raw = {"data": [{"files": [
            {"filename": "C:\\repo\\compiler\\crates\\fortis-vm\\src\\lib.rs", "summary": {"lines": {"count": 4, "covered": 3}}},
            {"filename": "C:\\Users\\me\\.cargo\\registry\\x.rs", "summary": {"lines": {"count": 9, "covered": 9}}}]}]}
        with mock.patch.multiple(coverage_report, Path=WindowsPath, ROOT=WindowsPath(CHECKOUT),
                                 workspace_crates=lambda: {"compiler/crates/fortis-vm": "fortis-vm"}):
            groups = coverage_report.rust_lines(raw)
        self.assertEqual(list(groups), ["fortis-vm"])
        self.assertEqual(list(groups["fortis-vm"]["files"]), ["compiler/crates/fortis-vm/src/lib.rs"])


if __name__ == "__main__":
    unittest.main()
