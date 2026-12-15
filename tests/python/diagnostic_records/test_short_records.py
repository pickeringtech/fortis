"""`check --format json --short` (X-1374): a diagnostic record's fields at the defaults
reference/schemas/diagnostic.schema.json publishes are left out, and the defaults fill the record back whole; the
production toolchain writes the same short lines (tests/cases/diagnostics/short.json, fortis-diag tests/short.rs)."""
import json
import subprocess
import sys
import unittest
from pathlib import Path

from support import ROOT, table_tests
import diagnostics
import hostcmd

FORTISC = Path(hostcmd.executable(ROOT / "compiler" / "target" / "release" / "fortisc"))


def check(test, record, expect):
    test.assertEqual(diagnostics.short(record), expect)
    test.assertEqual(diagnostics.filled(expect), record)
    test.assertEqual(diagnostics.to_short_line(record), diagnostics.record_json(expect))


class ShortTable(unittest.TestCase):
    pass


table_tests(ShortTable, "diagnostics/short.json", check)


class ShortRecords(unittest.TestCase):
    def test_every_default_is_a_required_field_of_its_branch(self):
        # a default of a field a record may lack would put back a field the record never had
        def visit(rule, required, where):
            for key, child in rule.get("properties", {}).items():
                if "default" in child:
                    self.assertIn(key, required, f"{where}.{key}")
                visit(child, child.get("required", []), f"{where}.{key}")
            for branch in rule.get("allOf", []):
                visit(branch.get("then", {}), required, where)
        visit(diagnostics.SCHEMA, diagnostics.SCHEMA["required"], "$")
        defaults = [(c["name"], f) for b in diagnostics.SCHEMA["allOf"] for c in diagnostics.CLASSES
                    if b.get("if", {}).get("properties", {}).get("class", {}).get("const") == c["name"]
                    for f, child in b["then"].get("properties", {}).get("fields", {}).get("properties", {}).items() if "default" in child]
        for name, field in defaults:
            self.assertIn(field, next(c["fields"] for c in diagnostics.CLASSES if c["name"] == name), (name, field))
        self.assertGreater(len(defaults), 10)

    def test_the_corpus_records_fill_back(self):
        # the syntax runner's records of the whole corpus (conformance/diagnostics.jsonl)
        lines = (ROOT / "conformance" / "diagnostics.jsonl").read_text(encoding="utf-8").splitlines()
        self.assertTrue(lines)
        for line in lines:
            record = json.loads(line)
            self.assertEqual(diagnostics.filled(diagnostics.short(record)), record, line)
            self.assertLessEqual(len(diagnostics.to_short_line(record)), len(diagnostics.to_json_line(record)), line)

    def fortis(self, *arguments):
        return subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), *arguments], capture_output=True,
                              text=True, encoding="utf-8", timeout=300, cwd=ROOT)

    def test_check_writes_short_lines_that_fill_back(self):
        full = self.fortis("check", "--format", "json", "examples/10_rejected.ft")
        short = self.fortis("check", "--format", "json", "--short", "examples/10_rejected.ft")
        self.assertEqual((full.returncode, short.returncode), (1, 1), short.stderr)
        records = [json.loads(l) for l in full.stdout.splitlines()]
        self.assertTrue(records)
        self.assertEqual(short.stdout.splitlines(), [diagnostics.to_short_line(r) for r in records])
        self.assertEqual([diagnostics.filled(json.loads(l)) for l in short.stdout.splitlines()], records)
        self.assertNotIn('"severity"', short.stdout)
        # the text is the text whatever `--short` says
        self.assertEqual(self.fortis("check", "--format", "text", "--short", "examples/10_rejected.ft").stdout,
                         self.fortis("check", "--format", "text", "examples/10_rejected.ft").stdout)

    @unittest.skipUnless(FORTISC.is_file(), "the production compiler has not been built")
    def test_both_toolchains_write_the_same_short_lines(self):
        for target in ("examples/10_rejected.ft", "conformance/packages/bad.signature"):
            reference = self.fortis("check", "--format", "json", "--short", target)
            production = subprocess.run([str(FORTISC), "check", "--format", "json", "--short", target], capture_output=True,
                                        text=True, encoding="utf-8", timeout=300, cwd=ROOT)
            self.assertEqual((production.returncode, production.stdout), (reference.returncode, reference.stdout), target)
            self.assertTrue(reference.stdout, target)


if __name__ == "__main__":
    unittest.main()
