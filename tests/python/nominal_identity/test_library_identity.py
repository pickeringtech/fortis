"""The standard library is known by identity, never by spelling (D-3020 to D-3023): a package named `fortisapp` is a
program's like any other, a package named `fortis` or `fortis.…` is refused (LR 4.1), and a constant calls only the
library's `of` and a derived `default` (LR 5.1). Both checkers read the table: fortis-types' tests/library_identity.rs."""
import tempfile
import unittest
from pathlib import Path

from support import ROOT, table_tests
from checker import check as checker
import names
import parser
import resolve

REC = parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf"))
LIB = names.Library(REC)


def records_of(data):
    if "source" in data:
        return checker.check_source(LIB, data["source"], "library_identity.ft")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) / "package"
        (folder / "src").mkdir(parents=True)
        (folder / "project.yaml").write_text(data["manifest"], encoding="utf-8", newline="")
        for module, text in data["files"].items():
            (folder / "src" / (module + ".ft")).write_text(text, encoding="utf-8", newline="")
        return checker.check_package(resolve.PackageSet(str(folder), temp, REC))


def check(test, data, expect):
    found = [r for r in records_of(data) if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)
    if "line" in expect:
        named = [r for r in found if r["code"] == "E-NAM-001"]
        test.assertEqual([(r["line"], r["file"].endswith("project.yaml"), r["fields"]["candidates"]) for r in named],
                         [(expect["line"], True, expect["candidates"])], named)


class LibraryIdentity(unittest.TestCase):
    def test_name_line_is_the_name_key(self):
        self.assertEqual(resolve.name_line("schema: fortis.project/v1\nname: fortis.x\n"), 2)
        self.assertEqual(resolve.name_line("'name' : x\n"), 1)
        self.assertEqual(resolve.name_line("names: x\nversion: 1\n"), 1)


table_tests(LibraryIdentity, "types/library_identity.json", check)
