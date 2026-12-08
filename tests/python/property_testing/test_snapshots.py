"""Snapshot assertions (LR 14, X-858 to X-861): the checker's rules, the line diff, the names and the files, from the
shared tables the Rust frontend, the runtime and the VM also run."""
import support
import io
import os
import tempfile
import unittest
from support import table_tests
from mopup.test_checker import check
from interpreter import snapshots, testing
from interpreter.eval import Interpreter


class Checker(unittest.TestCase):
    pass


table_tests(Checker, "testing/snapshots.json", check)


def diff(self, data, expected):
    self.assertEqual(snapshots.diff(data["old"], data["new"]), expected)


def names(self, data, expected):
    self.assertEqual(snapshots.valid_name(data), expected)


def files(self, data, expected):
    """One module's tests on the interpreter in a fresh folder: the records, then every file under it."""
    with tempfile.TemporaryDirectory() as root:
        for path, text in data["files"].items():
            os.makedirs(os.path.dirname(os.path.join(root, path)), exist_ok=True)
            with open(os.path.join(root, path), "w", encoding="utf-8", newline="") as f:
                f.write(text)
        it = Interpreter(data["source"], os.path.join(root, "unit.ft"))
        it.flush_records = lambda: None
        it.stream = io.StringIO()
        args = ["--seed", "42"] + (["--update-snapshots"] if data["update"] else [])
        it.run_tests(testing.options(args)[0])
        self.assertEqual([r for r in it.reports if r["kind"] == "test-result"], expected["records"])
        found = {}
        for folder, _, names_ in os.walk(root):
            for n in names_:
                path = os.path.join(folder, n)
                if n != "unit.ft":
                    with open(path, encoding="utf-8", newline="") as f:
                        found[os.path.relpath(path, root).replace(os.sep, "/")] = f.read()   # the table names files with `/` (D-2200)
        self.assertEqual(found, expected["files"])


class Runtime(unittest.TestCase):
    def test_store_locations(self):
        single = snapshots.Store.for_file(os.path.join("a", "report.ft"))
        self.assertEqual((single.dir, single.shown, single.file_name("s")), (os.path.join("a", "snapshots"), "snapshots", "report.s.txt"))
        package = snapshots.Store.for_package("pkg", "orders.report")
        self.assertEqual((package.dir, package.shown, package.file_name("s")), (os.path.join("pkg", "tests", "snapshots"), "tests/snapshots", "orders.report.s.txt"))

    def test_update_flag(self):
        self.assertTrue(testing.options(["--update-snapshots"])[0].update_snapshots)
        self.assertFalse(testing.options([])[0].update_snapshots)

    @support.forall(lambda r: ["\n".join(r.choice("abc") for _ in range(r.randrange(0, 8))) for _ in range(2)])
    def test_diff_is_empty_only_for_equal_text(self, pair):
        old, new = pair
        self.assertEqual(snapshots.diff(old, new) == [], old == new)


table_tests(Runtime, "testing/snapshot_diff.json", diff)
table_tests(Runtime, "testing/snapshot_names.json", names)
table_tests(Runtime, "testing/snapshot_files.json", files)
