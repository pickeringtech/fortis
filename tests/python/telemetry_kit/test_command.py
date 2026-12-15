"""`fortis metrics`'s kit switches and query check (bin/fortis; Platform 6.8; PLAT-06-14, PLAT-06-15; X-1412), on the web
starter: one kind on standard output, every file with --out and only generated files overwritten, --check's records
and exit status, the refusal of a program with nothing on /metrics (E-TEL-013), and the invocations it cannot read."""
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest

from support import ROOT
import diagnostics
from telemetry import definition as D
from telemetry import generate as G

FORTIS = str(ROOT / "bin" / "fortis")
STARTER = "reference/templates/web"


def fortis(*args, cwd=None):
    return subprocess.run([sys.executable, "-I", FORTIS, "metrics", *args], capture_output=True, text=True, encoding="utf-8",
                          cwd=cwd or str(ROOT), timeout=300)


def toolchain():
    with open(ROOT / "compiler" / "Cargo.toml", "rb") as f:
        return tomllib.load(f)["workspace"]["package"]["version"]


class Kit(unittest.TestCase):
    def test_one_kind_on_standard_output(self):
        out = fortis(STARTER, "--grafana")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stdout, G.dashboard(D.derive(str(ROOT / STARTER), toolchain())))

    def test_out_writes_every_file_and_overwrites_only_its_own(self):
        with tempfile.TemporaryDirectory() as root:
            folder = os.path.join(root, "monitoring")
            first = fortis(STARTER, "--out", folder)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(sorted(os.listdir(folder)), ["collector.yml", "notes_service.dashboard.json", "notes_service.rules.test.yml",
                                                          "notes_service.rules.yml", "notes_service.telemetry.json", "prometheus.yml"])
            again = fortis(STARTER, "--out", folder, "--prometheus")
            self.assertEqual(again.returncode, 0, again.stderr)
            self.assertIn("prometheus.yml, notes_service.rules.yml, notes_service.rules.test.yml", again.stderr)
            with open(os.path.join(folder, "prometheus.yml"), "w", encoding="utf-8", newline="") as f:
                f.write("# mine\nglobal: {}\n")
            refused = fortis(STARTER, "--out", folder)
            self.assertEqual(refused.returncode, 2)
            self.assertIn("was not generated", refused.stderr)
            with open(os.path.join(folder, "prometheus.yml"), encoding="utf-8") as f:
                self.assertEqual(f.read(), "# mine\nglobal: {}\n")

    def test_check_writes_a_record_for_each_finding_and_exit_status_1(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "mine.rules.yml")
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: http_requests_total{route=\"/notes/1\"} > 0\n")
            out = fortis(STARTER, "--check", path, "--format", "json")
            self.assertEqual(out.returncode, 1, out.stderr)
            records = [json.loads(line) for line in out.stdout.splitlines()]
            self.assertEqual([(r["code"], r["fields"]["value"]) for r in records], [("E-TEL-010", "/notes/1")])
            self.assertEqual(diagnostics.validate(records[0]), [])
            self.assertIn("1 file, 1 query checked; 1 finding", out.stderr)
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: http_requests_total{route=\"/notes/{id}\"} > 0\n")
            self.assertEqual(fortis(STARTER, "--check", path, "--format", "json").returncode, 0)

    def test_a_program_that_runs_and_ends_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "tool.ft")
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("func main() {\n  let x = 1\n}\n")
            out = fortis(path, "--prometheus", "--format", "json")
        self.assertEqual(out.returncode, 1)
        record = json.loads(out.stdout)
        self.assertEqual((record["code"], record["rule"], record["line"]), ("E-TEL-013", "PLAT-06-15", 1))
        self.assertEqual(diagnostics.validate(record), [])
        self.assertIn("exit status and its records", record["fields"]["correction"])

    def test_invocations_it_cannot_read(self):
        for args in (("--grafana", "--collector"), ("--check",), ("--out",), ("--definitions", "--grafana"), ("--foreign", "x", "--grafana"),
                     ("--check", "a", "--foreign"), ("--grafana", "--grafana"), ("--grafana", "a", "b")):
            with self.subTest(args=args):
                out = fortis(*args)
                self.assertEqual(out.returncode, 2, out.stderr)
                self.assertIn("usage: fortis metrics --definitions", out.stderr)


if __name__ == "__main__":
    unittest.main()
