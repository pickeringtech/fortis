"""`--format json` writes every record compactly, no space after `,` and `:`, the same values on every command of both
toolchains and every backend (the owner's decision of 27 November 2026, v1.1.0); D-2470, D-2471."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT
import diagnostics
from interpreter import mutants, records


def compact(line, ascii_):
    """The line as the writers write it: the record's value, keys sorted, compact."""
    return diagnostics.record_json(json.loads(line), ascii=ascii_)


class CompactLines(unittest.TestCase):
    def fortis(self, *arguments, cwd=None):
        return subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), *arguments], capture_output=True,
                              text=True, encoding="utf-8", timeout=300, cwd=cwd)

    def test_the_writers_write_no_space_after_a_comma_or_a_colon(self):
        self.assertEqual(diagnostics.record_json({"b": [1, {"c": None}], "a": "é"}), '{"a":"é","b":[1,{"c":null}]}')
        self.assertEqual(records.json_line({"b": [1, 2], "a": "é"}), '{"a":"\\u00e9","b":[1,2]}')
        self.assertEqual(diagnostics.to_json_line({"z": 1, "a": {"y": 2, "b": 3}}), '{"a":{"b":3,"y":2},"z":1}')

    def test_check_run_and_test_write_compact_lines(self):
        with tempfile.TemporaryDirectory() as work:
            Path(work, "bad.ft").write_text("func main() {\n  let x = 1\n  x = 2\n}\n", encoding="utf-8", newline="")
            Path(work, "log.ft").write_text('func main() {\n  log.info("é", n: 1)\n}\n', encoding="utf-8", newline="")
            Path(work, "t.ft").write_text('test "one" {\n  expect 1 == 2\n}\n', encoding="utf-8", newline="")
            checked = self.fortis("check", "--format", "json", "bad.ft", cwd=work)
            ran = self.fortis("run", "--format", "json", "log.ft", cwd=work)
            tested = self.fortis("test", "--format", "json", "t.ft", cwd=work)
        self.assertEqual(checked.returncode, 1, checked.stderr)
        lines = [l for l in checked.stdout.splitlines() if l]
        self.assertTrue(lines)
        self.assertEqual(lines, [compact(l, False) for l in lines])
        self.assertEqual(ran.stderr.splitlines(), ['{"fields":{"n":"1"},"function":"main","kind":"log","level":"info","message":"\\u00e9","rule":"LANG-13-04"}'])
        self.assertEqual(tested.stdout, '{"failed":1,"kind":"test-summary","passed":0,"rule":"PROG-TST-01"}\n')
        results = [l for l in tested.stderr.splitlines() if l.startswith("{")]
        self.assertTrue(results)
        self.assertEqual(results, [compact(l, True) for l in results])

    def test_a_packages_selection_error_is_the_vms_line(self):
        # D-2470: a package's run of no test wrote its error record with its keys unsorted, where the VM sorts them
        p = self.fortis("test", "--format", "json", "conformance/testing/acme.coverage", "--test", "nope", cwd=ROOT)
        lines = [l for l in p.stderr.splitlines() if '"selection"' in l]
        self.assertTrue(lines, p.stderr)
        for line in lines:
            self.assertEqual(line, compact(line, True))
            self.assertTrue(line.startswith('{"case":"selection","evidence":{"actual":'), line)

    def test_a_mutant_record_writes_each_character_as_itself(self):
        # D-2471: the reference escaped every character outside ASCII in a mutant record, where fortisc writes it
        record = {"kind": "mutant", "original": 'console.print("café")', "mutated": ""}
        self.assertEqual(mutants.record_line(record), '{"kind":"mutant","mutated":"","original":"console.print(\\"café\\")"}')


if __name__ == "__main__":
    unittest.main()
