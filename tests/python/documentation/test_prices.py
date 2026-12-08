"""Cheap checks of the v1.0 prices showcase's harness (its check.py), of its place in the showcase step, and of its
packages; the showcase step runs the real migration, tools and backends."""
import support

import importlib.util
import json
from pathlib import Path
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from unittest.mock import patch

import docset_check as docset
import showcase_check as showcase

ROOT = Path(__file__).resolve().parents[3]
SHOWCASE = ROOT / "examples/showcase/v1.0.0-prices"
spec = importlib.util.spec_from_file_location("prices_check", SHOWCASE / "check.py")
prices = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prices)


def transcript_outputs(text):
    """The output of each `$ command` section of transcript.txt."""
    sections = text.split("$ ")[1:]
    return [section.split("\n", 1)[1] for section in sections]


class Packages(unittest.TestCase):
    def test_the_edition_is_stated_only_by_the_migrated_package(self):
        self.assertIn("\nedition: 1\n", (SHOWCASE / "prices/project.yaml").read_text(encoding="utf-8"))
        self.assertNotIn("edition:", (SHOWCASE / "before/project.yaml").read_text(encoding="utf-8"))

    def test_both_versions_have_the_same_modules(self):
        self.assertEqual(sorted(prices.files(SHOWCASE / "before")), sorted(prices.files(SHOWCASE / "prices")))

    def test_files_are_relative_paths_with_their_bytes(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "src").mkdir()
            Path(d, "src/a.ft").write_bytes(b"x\n")
            Path(d, "project.yaml").write_bytes(b"y\n")
            self.assertEqual(prices.files(Path(d)), {"project.yaml": b"y\n", "src/a.ft": b"x\n"})


class Transcript(unittest.TestCase):
    def test_both_toolchains_list_the_same_edits_and_the_migration_is_shown(self):
        text = (SHOWCASE / "transcript.txt").read_text(encoding="utf-8")
        commands = [line[2:] for line in text.splitlines() if line.startswith("$ ")]
        self.assertEqual(commands, ["fortis migrate prices --check", "fortisc migrate prices --check",
                                    "fortis migrate prices"])
        check, check_rs, migrated = transcript_outputs(text)
        self.assertEqual(check, check_rs)
        self.assertTrue(check.endswith("prices: 4 edits; nothing written\n"))
        self.assertTrue(migrated.endswith("prices: migrated to edition 1\n"))

    def test_the_guide_shows_every_output_exactly_once(self):
        outputs = transcript_outputs((SHOWCASE / "transcript.txt").read_text(encoding="utf-8"))
        self.assertEqual(prices.guide_problems(prices.GUIDE.read_text(encoding="utf-8"), outputs), [])

    def test_a_changed_or_repeated_output_is_found(self):
        page = prices.GUIDE.read_text(encoding="utf-8")
        outputs = transcript_outputs((SHOWCASE / "transcript.txt").read_text(encoding="utf-8"))
        changed = page.replace("prices: 4 edits; nothing written", "prices: 3 edits; nothing written", 1)
        repeated = page + "\n```text\n" + outputs[2] + "```\n"
        for fault, text in (("changed", changed), ("repeated", repeated)):
            with self.subTest(fault=fault):
                self.assertNotEqual(text, page)
                self.assertTrue(prices.guide_problems(text, outputs))


class Overlap(unittest.TestCase):
    def test_native_code_always_asks_for_the_rendezvous(self):
        self.assertEqual(prices.path_for("native", False), "/overlap")
        self.assertEqual(prices.path_for("interpreter", False), "/price")
        self.assertEqual(prices.path_for("vm", False), "/price")
        self.assertEqual(prices.path_for("vm", True), "/overlap")

    def serve(self, directory, rendezvous):
        server = threading.Thread(target=prices.suppliers, args=(directory, rendezvous, 30.0), daemon=True)
        server.start()
        ports = Path(directory, "ports.json")
        for _ in range(200):
            if ports.exists():
                break
            threading.Event().wait(0.05)
        return server, json.loads(ports.read_text(encoding="utf-8"))

    @staticmethod
    def get(port, path):
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=10) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def test_the_rendezvous_answers_overlapping_requests_and_refuses_one_after_another(self):
        with tempfile.TemporaryDirectory() as d:
            server, ports = self.serve(d, 2.0)
            try:
                self.assertEqual([self.get(p, "/price") for p in ports], [(200, "17"), (200, "19"), (200, "15")])
                together = [None] * 3

                def ask(i):
                    together[i] = self.get(ports[i], "/overlap")
                askers = [threading.Thread(target=ask, args=(i,)) for i in range(3)]
                for a in askers:
                    a.start()
                for a in askers:
                    a.join(10)
                self.assertEqual(together, [(200, "17"), (200, "19"), (200, "15")])
                # one request on its own: the barrier is broken by its deadline, as when calls run one at a time
                self.assertEqual(self.get(ports[0], "/overlap"), (500, "requests did not overlap"))
            finally:
                Path(d, "stop").touch()
                server.join(10)
                self.assertFalse(server.is_alive())


class ShowcaseStep(unittest.TestCase):
    def test_the_package_is_discovered_once_and_its_v0x_form_is_not(self):
        packages = showcase.showcase_packages(ROOT / "examples/showcase")
        self.assertIn(SHOWCASE / "prices", packages)
        self.assertEqual(sum(p.parent.name == "v1.0.0-prices" for p in packages), 1)
        self.assertNotIn(SHOWCASE / "before", packages)

    def test_the_step_fails_when_check_py_fails(self):
        for status in (0, 1):
            def run(cmd, **kwargs):
                if str(SHOWCASE / "check.py") in cmd:
                    return status, "prices: " + ("PASS" if status == 0 else "FAIL") + "\n", ""
                return 0, "", ""
            with self.subTest(status=status), patch.object(docset, "run", side_effect=run) as invoked, \
                    patch.object(docset, "run_tests", return_value=(True, "pass", "")):
                row = showcase.judge_package(SHOWCASE / "prices")
                self.assertEqual(row["ok"], status == 0)
                self.assertEqual(sum(str(SHOWCASE / "check.py") in c.args[0] for c in invoked.call_args_list), 1)


if __name__ == "__main__":
    unittest.main()
