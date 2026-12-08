"""Cheap checks of the v0.9 checkout showcase's harness (its check.py) and of its place in the showcase step; the
showcase step runs the real tools and backends."""
import support

import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import docset_check as docset
import showcase_check as showcase

ROOT = Path(__file__).resolve().parents[3]
SHOWCASE = ROOT / "examples/showcase/v0.9.0-checkout"
spec = importlib.util.spec_from_file_location("checkout_check", SHOWCASE / "check.py")
checkout = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checkout)


class TranscriptSections(unittest.TestCase):
    def test_sections_keep_blank_lines_inside_an_output(self):
        text = "$ fortis a\none\n\ntwo\n\n$ fortis b\nthree\n"
        self.assertEqual(checkout.transcript_sections(text), [("fortis a", "one\n\ntwo\n"), ("fortis b", "three\n")])

    def test_the_committed_transcript_runs_the_guides_commands(self):
        commands = [c for c, _ in checkout.transcript_sections((SHOWCASE / "transcript.txt").read_text(encoding="utf-8"))]
        self.assertEqual(commands, ["fortis diff before checkout", "fortis review before checkout --explain",
                                    "fortis trace before/", "fortis trace checkout/",
                                    "fortis view --spec CHK-03 checkout/", "fortis view --why checkout/src/orders.ft:44"])

    def test_a_command_is_run_as_the_terminal_shows_it(self):
        with patch.object(checkout, "run", return_value=(0, "out\n", "")) as run:
            checkout.tool_output("fortis trace checkout/")
        self.assertEqual(run.call_args.args[0][1:], ["trace", "checkout/", "--format", "text"])


class GuideComparison(unittest.TestCase):
    def setUp(self):
        self.page = (ROOT / "docs/guide/scale.md").read_text(encoding="utf-8")
        self.sections = checkout.transcript_sections((SHOWCASE / "transcript.txt").read_text(encoding="utf-8"))

    def test_the_guide_shows_the_package_and_every_output(self):
        failed = [what for what, ok in checkout.guide_problems(self.page, self.sections, SHOWCASE / "checkout") if not ok]
        self.assertEqual(failed, [])

    def test_a_changed_output_a_changed_file_or_a_second_copy_is_found(self):
        command, output = self.sections[0]
        faults = {
            "output": self.page.replace(output, output.replace("breaking", "compatible", 1), 1),
            "file": self.page.replace("console.print(\"paid ${due}\")", "console.print(\"due ${due}\")", 1),
            "copy": self.page + "\n```fortis\n// accept\n// file: showcase.checkout/src/main.ft\nfunc main() {}\n```\n",
            "extra": self.page + "\n```fortis\n// accept\n// file: showcase.checkout/src/extra.ft\nfunc f() {}\n```\n",
        }
        for fault, page in faults.items():
            with self.subTest(fault=fault):
                self.assertNotEqual(page, self.page)
                failed = [what for what, ok in checkout.guide_problems(page, self.sections, SHOWCASE / "checkout") if not ok]
                self.assertTrue(failed, fault)

    def test_fences_are_read_by_language_with_their_whole_text(self):
        blocks = checkout.guide_blocks("x\n```text\n$ fortis a\none\n```\n````json\n{}\n````\n")
        self.assertEqual(blocks, [("text", "$ fortis a\none\n"), ("json", "{}\n")])


class GitForm(unittest.TestCase):
    def test_records_compare_without_their_places(self):
        a = {"kind": "guarantee", "group": "authority", "file": "checkout/src/orders.ft", "line": 41,
             "old": {"file": "before/src/orders.ft", "line": 30}}
        b = dict(a, file="/elsewhere/checkout/src/orders.ft", old={"file": "/tmp/x/src/orders.ft", "line": 30})
        self.assertEqual(checkout.comparable([a]), checkout.comparable([b]))
        self.assertNotEqual(checkout.comparable([a]), checkout.comparable([dict(b, line=42)]))


class ShowcaseStep(unittest.TestCase):
    def test_the_package_is_discovered_once_and_its_previous_version_is_not_an_app(self):
        packages = showcase.showcase_packages(ROOT / "examples/showcase")
        self.assertIn(SHOWCASE / "checkout", packages)
        self.assertEqual(sum(p.parent.name == "v0.9.0-checkout" for p in packages), 1)
        self.assertNotIn(SHOWCASE / "before", packages)

    def test_the_step_fails_when_check_py_fails(self):
        for status in (0, 1):
            def run(cmd, **kwargs):
                if str(SHOWCASE / "check.py") in cmd:
                    return status, "checkout showcase: " + ("PASS" if status == 0 else "FAIL") + "\n", ""
                return 0, "", ""
            with self.subTest(status=status), patch.object(docset, "run", side_effect=run) as invoked, \
                    patch.object(docset, "run_tests", return_value=(True, "pass", "")):
                row = showcase.judge_package(SHOWCASE / "checkout")
                self.assertEqual(row["ok"], status == 0)
                self.assertEqual(sum(str(SHOWCASE / "check.py") in c.args[0] for c in invoked.call_args_list), 1)


if __name__ == "__main__":
    unittest.main()
