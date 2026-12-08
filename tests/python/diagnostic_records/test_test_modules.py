"""R24 shared package loading and test-only import rules (X-815, X-816)."""
import tempfile
import unittest
from pathlib import Path
from support import ROOT, table_tests
import names, parser, project, resolve
from checker import check as checker

REC = parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf"))

def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        (root / "project.yaml").write_text("name: shop\nversion: 1.0.0\n" + data.get("manifest", ""), encoding="utf-8", newline="")
        for directory in data.get("dirs", []):
            (root / directory).mkdir(parents=True, exist_ok=True)
        for file, source in data["files"].items():
            path = root / file
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(source, encoding="utf-8", newline="")
        search = root / "dependencies"
        for dep, files in data.get("dependencies", {}).items():
            for file, source in files.items():
                target = search / dep / file
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(source, encoding="utf-8", newline="")
        with project.with_test_modules(not data.get("production", False)):
            try:
                ps = resolve.PackageSet(str(root), str(search), REC)
                if "modules" in data:
                    test.assertEqual(sorted(ps.root.modules), data["modules"])
                def checked():
                    recs = ps.run()
                    return recs if any(r["severity"] == "error" for r in recs) else recs + checker.check_package_set(ps)
                records = names.with_import_lints(False, checked) if data.get("lint") else checked()
            except project.ManifestError as error:
                records = [resolve.manifest_record(error, str(root / "project.yaml"))]
        test.assertEqual(sorted(set(r["code"] for r in records)), expect["codes"], records)
        if "message" in expect:
            test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
        if "bound" in expect:
            uses = [r for r in records if r["code"] == "E-TYP-120"]
            test.assertEqual(len(uses), 1, records)
            test.assertEqual([uses[0]["line"], uses[0]["column"]], expect["bound"])
            test.assertEqual(uses[0]["fields"]["import"], "shop.tests.limits")
        for record in records:
            test.assertTrue((ROOT / record["file"]).is_relative_to(root), record)
            if record["code"] == "E-NAM-008":
                test.assertEqual(record["severity"], "warning")
            if record["code"] == "E-TYP-120" and "helper_expect" not in test.id():
                test.assertIn("test-only import", record["message"])

class TestModules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.library = names.Library(REC)

    def setUp(self):
        import copy
        from unittest.mock import patch
        def library(rec):
            result = copy.copy(self.library)
            result.modules = dict(self.library.modules)
            result.test_modules = set()
            return result
        self.enterContext(patch("names.Library", side_effect=library))
table_tests(TestModules, "names/test_modules.json", check)


class TestModuleProjection(unittest.TestCase):
    def test_mode_restored_after_nested_failure(self):
        with project.with_test_modules(False):
            with self.assertRaises(RuntimeError):
                with project.with_test_modules(True):
                    self.assertTrue(project._TEST_MODULES.get())
                    raise RuntimeError("unwind")
            self.assertFalse(project._TEST_MODULES.get())
        self.assertTrue(project._TEST_MODULES.get())

    def test_program_tree_keeps_declaration_and_operand_identity(self):
        import lexer, tree
        source = 'func value() Int => (7)\nexamples { test "example" { expect true } }\ntest "separate" { expect false }\n'
        parsed = REC.parse(lexer.lex(source), "module")
        function = tree.declarations(parsed)[0]["node"]
        before = tree.tokens(function)
        project.program_tree(parsed)
        declarations = tree.declarations(parsed)
        self.assertEqual([d["kind"] for d in declarations], ["func"])
        self.assertIs(declarations[0]["node"], function)
        self.assertEqual(tree.tokens(function), before)

    def test_enclosing_test_file_retains_package_path(self):
        import runpy
        command = runpy.run_path(str(ROOT / "bin/fortis"))
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "project.yaml").touch()
            for relative, expected in [("src/tests.ft", "tests"), ("tests/nested/price.ft", "tests.nested.price")]:
                file = root / relative
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
                self.assertEqual(command["enclosing_package"](str(file)), (str(root), expected))
                self.assertEqual(command["package_dir_of"](str(file)), str(root))
            other = root / "ignored.ft"
            other.touch()
            self.assertIsNone(command["enclosing_package"](str(other)))
