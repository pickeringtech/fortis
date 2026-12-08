"""D-1964, PROG-DIA-05: `fortis` writes a diagnostic record's JSON line as the reference renderer and `fortisc` write it
(tests/cases/diagnostics/wire.json), each character as itself."""
import contextlib
import io
import json
import os
import runpy
import tempfile
import unittest
from pathlib import Path

from support import ROOT
import diagnostics

COMMAND = runpy.run_path(str(ROOT / "bin/fortis"))


class RecordLines(unittest.TestCase):
    def output(self, *arguments):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            status = COMMAND["main"](list(arguments))
        return status, out.getvalue()

    def test_check_writes_a_character_as_itself(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "caf\u00e9.ft"
            path.write_text("func main() {\n  discard caf\u00e9\n}\n", encoding="utf-8", newline="")
            status, text = self.output("check", "--format", "json", str(path))
        self.assertEqual(status, 1)
        record = json.loads(text)
        self.assertEqual((record["code"], record["fields"]["found_token"]), ("E-SYN-000", "\u00e9"))
        self.assertEqual(text, diagnostics.to_json_line(record) + "\n")
        self.assertIn("caf\u00e9.ft", text)

    def test_effect_rows_name_the_file_as_itself(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "caf\u00e9.ft"
            path.write_text("func one() Int => 1\n", encoding="utf-8", newline="")
            status, text = self.output("effects", "--format", "json", str(path))
        self.assertEqual(status, 0)
        self.assertIn("caf\u00e9.ft", text)
        self.assertEqual(text, diagnostics.to_json_line(json.loads(text)) + "\n")

    def test_a_byte_that_is_no_character_keeps_its_escape(self):
        record = {"file": os.fsdecode(b"a\xff.ft") if os.name == "posix" else "a\udcff.ft", "message": "\u00e9"}
        line = COMMAND["record_line"](record)
        line.encode("utf-8")
        self.assertEqual(line, '{"file": "a\\udcff.ft", "message": "\u00e9"}')
        self.assertEqual(json.loads(line), record)


if __name__ == "__main__":
    unittest.main()
