import hashlib
import json
import os
import tempfile
import unittest

import daemon_check
import gate


class DaemonCheck(unittest.TestCase):
    """v0.9 R1, R13: the gate step that holds the daemon's records to `fortisc check DIR`'s."""

    def test_the_step_runs_in_both_tiers(self):
        for tier in ("quick", "full"):
            self.assertIn("daemon", [name for name, _, _ in gate.tier_steps(tier)], tier)

    def test_packages_are_every_manifest_of_the_three_trees(self):
        found = daemon_check.packages()
        self.assertIn("conformance/packages/acme.app", found)
        self.assertIn("examples/showcase/v0.6.0-orders/orders", found)
        self.assertIn("examples/showcase/v0.6.0-orders/pricing@1.0.0", found)
        self.assertIn("examples/apps/orders", found)
        self.assertEqual(found, sorted(found))
        self.assertFalse([p for p in found if "/src/" in p or "/tests/" in p])

    def test_modules_are_the_packages_own_in_path_order(self):
        with tempfile.TemporaryDirectory() as d:
            for f in ("src/b.ft", "src/a/c.ft", "tests/t.ft", "src/notes.md", "build/x.ft"):
                os.makedirs(os.path.dirname(os.path.join(d, f)), exist_ok=True)
                open(os.path.join(d, f), "w", encoding="utf-8", newline="").close()
            self.assertEqual(daemon_check.modules(d), ["src/a/c.ft", "src/b.ft", "tests/t.ft"])

    def test_the_kit_scan_reads_slots_and_contexts(self):
        cases = [
            ("export class Clock {\n  inject now: Int\n}\n", True),
            ("export context Session {\n}\n", True),
            ("server context Session {}\n", True),
            ("// a comment that says context\nfunc f() {}\n", False),
            ('func f() String => "inject"\n', False),
            ("func injected() {}\n", False),
            ("let context = 1\n", False),
            ("// inject a value here\nfunc f() {}\n", False),
        ]
        for text, want in cases:
            self.assertEqual(daemon_check.uses_di(text), want, text)

    def test_edits_cover_the_first_and_last_modules_and_restore_them(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "src"))
            for f, text in (("src/a.ft", "func a() {}\n"), ("src/b.ft", "func b() {}\n")):
                with open(os.path.join(d, f), "w", encoding="utf-8", newline="") as h:
                    h.write(text)
            edits = daemon_check.edits_of(d, ["src/a.ft", "src/b.ft"])
            self.assertEqual([f for f, _, _ in edits], ["src/a.ft"] * 4 + ["src/b.ft"] * 4)
            self.assertEqual(edits[3][1], "func a() {}\n")
            self.assertEqual(edits[-1][1], "func b() {}\n")
            self.assertEqual(edits[2][1], "")
            self.assertTrue(edits[1][1].endswith("func a() {}\n") and edits[1][1].count("\n") == 2)
            self.assertEqual(len(daemon_check.edits_of(d, ["src/a.ft"])), 4)

    def test_a_reply_is_compared_line_for_line_with_its_digest(self):
        lines = ['{"code": "E-NAM-001"}', '{"code": "E-TYP-040"}']
        reply = {"ok": True, "records": lines, "digest": hashlib.sha256("\n".join(lines).encode()).hexdigest()}
        self.assertEqual(daemon_check.compare("open", lines, reply), [])
        notes = daemon_check.compare("open", list(reversed(lines)), reply)
        self.assertIn("   the same records in another order", notes)
        self.assertTrue(daemon_check.compare("open", lines[:1], reply)[0].startswith("open: daemon 2 records, batch 1"))
        bad = dict(reply, digest="0" * 64)
        self.assertEqual(daemon_check.compare("edit", lines, bad), ["edit: the digest is not that of the records"])
        self.assertEqual(daemon_check.compare("edit", lines, {"ok": False, "error": "no"}), ["edit: no"])
        self.assertEqual(json.loads(json.dumps(reply))["records"], lines)


if __name__ == "__main__":
    unittest.main()
