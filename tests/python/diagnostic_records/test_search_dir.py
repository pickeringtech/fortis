"""D-2030 (X-1275): a package's dependencies are found in the directory that holds it, however the package directory
is spelt: `.`, `..`, `../NAME` and its absolute path give one search directory, as fortis-query-db's `search_dir` and
fortisc's operand normalisation give it. D-2119 (X-1108): a `..` after a link resolves as the operating system
resolves it (tests/cases/names/search_dir.json, shared with fortis-names/tests/search_dir.rs), for a package directory
and for a module file named through one."""
import contextlib
import io
import json
import os
import runpy
import tempfile
import unittest
from pathlib import Path

import project
from support import ROOT, table_tests


class SearchDir(unittest.TestCase):
    def test_every_spelling_of_a_package_searches_the_directory_that_holds_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            holder = Path(tmp).resolve()
            package = holder / "acme.app"
            (package / "src").mkdir(parents=True)
            before = os.getcwd()
            try:
                os.chdir(package)
                for spelling in (".", "./", "../acme.app", str(package), project.absolute_path(".")):
                    with self.subTest(spelling=spelling):
                        self.assertEqual(project.search_dir(spelling), str(holder))
                os.chdir(package / "src")
                self.assertEqual(project.search_dir(".."), str(holder))
                self.assertEqual(project.search_dir(project.absolute_path("..")), str(holder))
            finally:
                os.chdir(before)

    def test_a_plain_relative_spelling_keeps_its_parent(self):
        with tempfile.TemporaryDirectory() as tmp:
            holder = Path(tmp).resolve()
            (holder / "acme.app").mkdir()
            before = os.getcwd()
            try:
                os.chdir(holder)
                self.assertEqual(project.search_dir("acme.app"), str(holder))
            finally:
                os.chdir(before)


def check_case(test, data, expect):
    if data["links"] and os.name == "nt":
        # fortis-names/tests/search_dir.rs is Unix's too (D-2217)
        test.skipTest("POSIX path resolution: `..` after a link is the parent of the link's target; Windows resolves `..` in the path's text")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        for d in data["dirs"]:
            (root / d).mkdir(parents=True, exist_ok=True)
        for link, target in data["links"].items():
            (root / link).symlink_to(root / target, target_is_directory=True)
        path = os.path.join(root, data["path"])
        shown = lambda p: os.path.relpath(p, root).replace(os.sep, "/")
        got = {"resolved": shown(project.resolve_parents(path)), "search": shown(project.search_dir(path))}
    test.assertEqual(got, expect, path)


class SearchDirCases(unittest.TestCase):
    pass


table_tests(SearchDirCases, "names/search_dir.json", check_case)


class ModuleThroughLink(unittest.TestCase):
    """A module file named through `alias/link/../app`, `alias/link` a link to `real/sub`, is a module of the package
    the operating system resolves, `real/app`, whose dependencies are beside it in `real/`; `alias/app`, a link to
    `real/app` with no `..`, keeps its spelling and searches `alias/` (D-2119), whose `value` gives a `Bool`."""

    @unittest.skipIf(os.name == "nt", "POSIX path resolution: `..` after a link is the parent of the link's target; Windows resolves `..` in the path's text (D-2217)")
    def test_the_module_and_its_package_search_beside_the_resolved_package(self):
        command = runpy.run_path(str(ROOT / "bin/fortis"))["main"]
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            for folder, value in (("real", "Int => 1"), ("alias", "Bool => true")):
                (base / folder / "dep/src").mkdir(parents=True)
                (base / folder / "dep/project.yaml").write_text("name: dep\nversion: 1.0.0\nexports: [value]\n", encoding="utf-8", newline="")
                (base / folder / "dep/src/value.ft").write_text(f"export pure func value() {value}\n", encoding="utf-8", newline="")
            (base / "real/app/src").mkdir(parents=True)
            (base / "real/sub").mkdir()
            (base / "real/app/project.yaml").write_text("name: app\nversion: 1.0.0\nentry: main\ndependencies:\n  dep: 1.0.0\n", encoding="utf-8", newline="")
            (base / "real/app/src/main.ft").write_text("import dep.value { value }\n\nfunc main() {\n  let n: Int = value()\n}\n", encoding="utf-8", newline="")
            (base / "alias/link").symlink_to(base / "real/sub", target_is_directory=True)
            (base / "alias/app").symlink_to(base / "real/app", target_is_directory=True)

            def codes(path):
                with contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(io.StringIO()):
                    status = command(["check", "--format", "json", str(path)])
                return status, [json.loads(line)["code"] for line in out.getvalue().splitlines() if line.startswith("{")]

            for path in (base / "alias/link/../app", base / "alias/link/../app/src/main.ft"):
                with self.subTest(path=str(path)):
                    self.assertEqual(codes(path), (0, []))
            for path in (base / "alias/app", base / "alias/app/src/main.ft"):
                with self.subTest(path=str(path)):
                    self.assertEqual(codes(path), (1, ["E-TYP-040"]))


if __name__ == "__main__":
    unittest.main()
