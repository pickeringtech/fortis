"""`fortis metrics --definitions` (bin/fortis; Platform 6.8; PROG-PRD-66; X-1412): one JSON document on a pipe, valid
against reference/schemas/telemetry.schema.json; the text with `--format text`; a program that does not check gives its
records and exit status 1 and no definition; an invocation it cannot read is exit status 2."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

from support import ROOT
import diagnostics

FORTIS = str(ROOT / "bin" / "fortis")
SCHEMA = json.loads((ROOT / "reference" / "schemas" / "telemetry.schema.json").read_text(encoding="utf-8"))


def fortis(*args, cwd=None):
    return subprocess.run([sys.executable, "-I", FORTIS, "metrics", *args], capture_output=True, text=True, encoding="utf-8",
                          cwd=cwd or str(ROOT), timeout=300)


class Command(unittest.TestCase):
    def test_a_pipe_gets_one_json_document(self):
        out = fortis("--definitions", "reference/templates/web")
        self.assertEqual(out.returncode, 0, out.stderr)
        d = json.loads(out.stdout)
        self.assertEqual(diagnostics.schema_errors(d, SCHEMA), [])
        self.assertEqual((d["package"]["name"], d["service"]["head"]), ("starter", "NotesService"))
        self.assertTrue(out.stdout.startswith('{\n  "schema": "fortis.telemetry/v1",') and out.stdout.endswith("}\n"))

    def test_the_folder_may_come_first_and_the_text_is_asked_for(self):
        out = fortis("reference/templates/web", "--definitions", "--format", "text")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertTrue(out.stdout.startswith("starter 0.1.0: application NotesService (module main)\n"), out.stdout[:200])

    def test_a_program_that_does_not_check_has_no_definition(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "broken.ft")
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("func main() {\n  let x: Int = \"text\"\n}\n")
            out = fortis("--definitions", path)
        self.assertEqual(out.returncode, 1)
        records = [json.loads(line) for line in out.stdout.splitlines()]
        self.assertTrue(records and all(r.get("code") for r in records), out.stdout)
        self.assertIn("no definition", out.stderr)

    def test_an_invocation_it_cannot_read(self):
        for args in (("--grafanna",), ("--definitions", "a", "b")):   # with no switch, the live view (telemetry_live)
            with self.subTest(args=args):
                out = fortis(*args)
                self.assertEqual(out.returncode, 2)
                self.assertIn("usage: fortis metrics --definitions", out.stderr)


if __name__ == "__main__":
    unittest.main()
