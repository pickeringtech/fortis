"""v0.9 round 3 (X-1293; D-1950): the one mapping from a package's files to its modules and refusals, checked by the
reference loader (tests/cases/names/module_map.json, shared with fortis-names/tests/module_map.rs)."""
import os
import tempfile
import unittest
from types import SimpleNamespace
from support import read_cases, table_tests
from conformance.generated.fortis_parser import FortisParser
from lexer import lex
from names import LibraryModule, Resolver
import project


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        write(os.path.join(folder, "project.yaml"), "name: shop\nversion: 1.0.0\n")
        for d in data.get("dirs", []):
            os.makedirs(os.path.join(folder, d), exist_ok=True)
        for n in data.get("nested", []):
            write(os.path.join(folder, n, "project.yaml"), "name: inner\nversion: 1.0.0\n")
        for f in data["files"]:
            write(os.path.join(folder, f), "func f() {}\n")
        with project.with_test_modules(True):
            if expect["error"] is not None:
                with test.assertRaises(project.ManifestError) as raised:
                    project.Package(folder)
                test.assertTrue(str(raised.exception).startswith("E-NAM-011: "), str(raised.exception))
                test.assertIn(expect["error"], str(raised.exception))
                return
            p = project.Package(folder)
        got = [[key, os.path.relpath(m.file, folder).replace(os.sep, "/"), key in p.test_paths] for key, m in p.modules.items()]
    test.assertEqual(got, expect["modules"])


class ModuleMap(unittest.TestCase):
    def test_module_key_maps_the_two_roots_only(self):
        self.assertEqual(project.module_key("src/a/b.ft"), "a.b")
        self.assertEqual(project.module_key("tests/a/b.ft"), "tests.a.b")
        self.assertEqual(project.module_key("src/tests/a.ft"), "tests.a")
        for none in ["scripts/a.ft", "src", "src/", "src/.ft", "src/a.txt", "src//a.ft", "src/../a.ft", "a.ft", "src/a/./b.ft"]:
            self.assertIsNone(project.module_key(none), none)

    def test_a_file_outside_the_roots_names_its_package(self):
        """D-1954, as fortis-names' `outside_package` and `outside_import` read it."""
        with tempfile.TemporaryDirectory() as folder:
            write(os.path.join(folder, "shop/project.yaml"), 'name: shop.app\nversion: 1.0.0\ndependencies:\n  fortis: "1.0"\n  prices: 1.0.0\n')
            write(os.path.join(folder, "shop/src/main.ft"), "func main() {}\n")
            write(os.path.join(folder, "shop/scripts/tool.ft"), "func main() {}\n")
            write(os.path.join(folder, "shop/src/inner/project.yaml"), "name: inner\nversion: 1.0.0\n")
            write(os.path.join(folder, "broken/project.yaml"), "name: broken\n")
            write(os.path.join(folder, "broken/scripts/x.ft"), "func main() {}\n")
            shop = ("shop.app", ["prices"])
            self.assertEqual(project.outside_package(os.path.join(folder, "shop/scripts/tool.ft")), shop)
            self.assertEqual(project.outside_package(os.path.join(folder, "shop/scripts/../scripts/tool.ft")), shop)
            self.assertIsNone(project.outside_package(os.path.join(folder, "shop/src/main.ft")))
            self.assertIsNone(project.outside_package(os.path.join(folder, "shop/tests/t.ft")))
            self.assertEqual(project.outside_package(os.path.join(folder, "shop/src/inner/x.ft")), ("inner", []))
            self.assertIsNone(project.outside_package(os.path.join(folder, "broken/scripts/x.ft")))
            self.assertIsNone(project.outside_package(os.path.join(folder, "elsewhere.ft")))
        self.assertEqual(project.outside_import(["shop", "app", "orders"], shop), "shop.app")
        self.assertEqual(project.outside_import(["shop", "app"], shop), "shop.app")
        self.assertEqual(project.outside_import(["prices", "lines"], shop), "prices")
        self.assertIsNone(project.outside_import(["shop", "other"], shop))
        self.assertIsNone(project.outside_import(["fortis", "host"], shop))


    @unittest.skipUnless(hasattr(os, "symlink"), "needs symbolic links")
    def test_a_file_below_a_directory_link_is_no_module(self):
        """D-2022, as fortis-names' `module_of_file` reads it: the walk follows no directory link below the roots, so a
        file under one is no module and lies outside its package; a link at a root, and a file link, are followed."""
        with tempfile.TemporaryDirectory() as folder:
            write(os.path.join(folder, "shop/project.yaml"), "name: shop\nversion: 1.0.0\n")
            write(os.path.join(folder, "shop/src/main.ft"), "func main() {}\n")
            write(os.path.join(folder, "extra/z.ft"), "func z() {}\n")
            write(os.path.join(folder, "roots/t.ft"), "func t() {}\n")
            os.symlink("../../extra", os.path.join(folder, "shop/src/link"))
            os.symlink(os.path.join(folder, "extra/z.ft"), os.path.join(folder, "shop/src/file.ft"))
            os.symlink(os.path.join(folder, "roots"), os.path.join(folder, "shop/tests"))
            shop = os.path.join(folder, "shop")
            self.assertIsNone(project.module_of_file(os.path.join(shop, "src/link/z.ft")))
            self.assertIsNone(project.module_of_file(os.path.join(shop, "src/link/deeper/y.ft")))
            self.assertTrue(project.below_directory_link(shop, "src/link/z.ft"))
            self.assertFalse(project.below_directory_link(shop, "src/file.ft"))
            self.assertEqual(project.module_of_file(os.path.join(shop, "src/file.ft")), (shop, "file"))
            self.assertEqual(project.module_of_file(os.path.join(shop, "tests/t.ft")), (shop, "tests.t"))
            self.assertEqual(project.outside_package(os.path.join(shop, "src/link/z.ft")), ("shop", []))
            files, _, _ = project.layout(shop)
            self.assertNotIn("src/link/z.ft", files)
            self.assertIn("src/file.ft", files)

    def test_an_import_of_its_package_from_outside_the_roots_is_refused(self):
        """D-1954: the resolver refuses, at the import, a file beside its package that imports the package or one of
        its dependencies; a module of the package, and a file in no package, are judged as before."""
        sources = read_cases("names/modules.json")[0]["input"]
        modules = {key: LibraryModule(key, None, FortisParser(lex(src)).parse("module")) for key, src in sources.items()}
        lib = SimpleNamespace(modules=modules, prelude=modules["fortis.prelude"], rec=None)
        source = "import shop.app.orders { price }\nimport prices { line }\nimport other.thing { x }\n\nfunc main() {}\n"
        with tempfile.TemporaryDirectory() as folder:
            write(os.path.join(folder, "shop/project.yaml"), "name: shop.app\nversion: 1.0.0\ndependencies:\n  prices: 1.0.0\n")
            records = {}
            for where in ("shop/scripts/tool.ft", "shop/src/main.ft", "lone.ft"):
                found = Resolver(lib, os.path.join(folder, where)).resolve_module(FortisParser(lex(source)).parse("module"))
                records[where] = [(r["code"], r["line"], r["column"], r["rule"]) for r in found if r["code"] == "E-NAM-001"]
        self.assertEqual(records["shop/scripts/tool.ft"], [("E-NAM-001", 1, 8, "LANG-04-01"), ("E-NAM-001", 2, 8, "LANG-04-01")])
        self.assertEqual(records["shop/src/main.ft"], [])
        self.assertEqual(records["lone.ft"], [])


table_tests(ModuleMap, "names/module_map.json", check)
