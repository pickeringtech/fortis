"""Password storage does not grant public serialisation or display (v0.4 R8)."""
import unittest
import tempfile
from pathlib import Path
from support import ROOT, table_tests
import names
import parser
import resolve
from checker.check import check_package, check_source

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))

def check(test, data, expect):
    if "files" in data:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "project.yaml").write_text("name: shop\nversion: 1.0.0\n", encoding="utf-8", newline="")
            for file, source in data["files"].items():
                path = root / file
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(source, encoding="utf-8", newline="")
            records = check_package(resolve.PackageSet(str(root), str(root / "dependencies"), LIB.rec))
    else:
        records = check_source(LIB, data["source"], "password_checks.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)

class PasswordChecks(unittest.TestCase):
    def test_storage_is_text_and_publicly_copied_elaboration_is_refused(self):
        from checker import models
        from checker.model_sources import package_context
        source = ('import fortis.security { PasswordHash }\n'
                  'model Account { table: "accounts"\nkey id: Int\npassword: PasswordHash\n}\n')
        definitions, _, _ = package_context(source, 'password_checks.ft')
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        statements = models.statements(found[0])
        self.assertIn('"password" TEXT NOT NULL', statements['createTable'])
        self.assertIn('"columns":["Int","String"]', statements['find'])
        generated = models.elaborate(source, 'password_checks.ft')
        records = check_source(LIB, generated.text, 'password_copy.ft')
        self.assertIn('E-TYP-090', [r['code'] for r in records])

table_tests(PasswordChecks, "web/password_checks.json", check)
