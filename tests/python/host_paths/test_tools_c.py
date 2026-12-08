"""The gate's tools name the paths they report, digest or match with `/` on every host (D-2200): the release record's
digests, evidence and contract manifests, the hygiene check's file list, the kits' records joined to their modules,
a rename correction's file and the API check's records. Each is checked here with the Windows path functions
(ntpath), as the host where os.path writes `\\`."""
import io
import json
import ntpath
import os
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from support import ROOT  # noqa: F401  (first: it puts the gate's tools on the path)
import api_check
import diagnostics
import elaboration
import hygiene_check
import names
import release_record

WINDOWS_OS = types.SimpleNamespace(**{**vars(os), "path": ntpath, "sep": "\\"})


def windows_tree(top, tree):
    """os.walk over `tree` ({name: subtree, or bytes for a file}) as Windows walks it from `top`: top-down, with the
    caller's pruning of `dirs` honoured, and every path joined with `\\`. Returns (walk, the files' bytes by path)."""
    files = {}

    def collect(base, node):
        for name, sub in node.items():
            if isinstance(sub, bytes):
                files[ntpath.join(base, name)] = sub
            else:
                collect(ntpath.join(base, name), sub)
    collect(top, tree)

    def walk(start):
        assert start == top, start
        pending = [(top, tree)]
        while pending:
            base, node = pending.pop(0)
            dirs = [n for n, s in node.items() if not isinstance(s, bytes)]
            yield base, dirs, [n for n, s in node.items() if isinstance(s, bytes)]
            pending[:0] = [(ntpath.join(base, d), node[d]) for d in dirs]
    return walk, files


class ReleaseRecord(unittest.TestCase):
    TREE = {"top.txt": b"t", "a": {"x.txt": b"x", "z": {"y.txt": b"y"}}, "a1": {"w.txt": b"w"}}

    def test_a_tree_has_one_digest_on_every_host(self):
        # `a/z` sorts before `a1` with `/` and after it with `\`: the walk is ordered by its `/` relative paths, and
        # each path is hashed with `/`, so Windows gives Linux's digest
        with tempfile.TemporaryDirectory() as folder:
            for rel, data in (("top.txt", b"t"), ("a/x.txt", b"x"), ("a/z/y.txt", b"y"), ("a1/w.txt", b"w")):
                (Path(folder) / rel).parent.mkdir(parents=True, exist_ok=True)
                (Path(folder) / rel).write_bytes(data)
            posix = release_record.sha_tree(folder)
        walk, files = windows_tree("C:\\repo\\library\\fortis", self.TREE)
        windows_os = types.SimpleNamespace(**{**vars(WINDOWS_OS), "walk": walk})
        with mock.patch.object(release_record, "os", windows_os), \
                mock.patch.object(release_record, "open", lambda p, mode="r": io.BytesIO(files[p]), create=True):
            self.assertEqual(release_record.sha_tree("C:\\repo\\library\\fortis"), posix)

    def test_evidence_is_named_relative_to_the_checkout_with_slashes(self):
        with mock.patch.object(release_record, "os", WINDOWS_OS), mock.patch.object(release_record, "ROOT", "C:\\repo"), \
                mock.patch.object(release_record, "TIER1_DIR", "C:\\repo\\build\\tier1"):
            self.assertEqual(release_record.shown("C:\\repo\\build\\tier1"), "build/tier1")
            self.assertEqual(release_record.shown("C:\\repo\\compiler\\crates\\fortisc\\src\\main.rs"), "compiler/crates/fortisc/src/main.rs")
            # a host's reports read from another drive (a test's temporary directory) are named, never a crash
            self.assertEqual(release_record.shown("D:\\Temp\\tier1\\linux-arm64.json"), "D:/Temp/tier1/linux-arm64.json")
            self.assertEqual(release_record.judge_host("windows-x86_64", "quick", [], "0" * 40, inventory=[]),
                             (False, "windows-x86_64 (quick): no gate report in build/tier1"))

    def test_a_contract_manifest_names_each_file_with_slashes(self):
        # fortisc names a file it found under a directory with the host's separator (`Path::display`)
        decl = {"declaration": "func", "head": "pure func total() Int", "modifiers": ["pure"], "contracts": [],
                "name": "total", "line": 3, "path": "acceptance\\a\\src\\orders.ft"}

        def run(cmd, timeout=3600, **kw):
            return (0, json.dumps(decl) + "\n", "") if "view" in cmd else (1, "", "")
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "acceptance" / "a").mkdir(parents=True)
            with mock.patch.object(release_record, "os", types.SimpleNamespace(**{**vars(os), "sep": "\\"})), \
                    mock.patch.object(release_record, "ROOT", folder), mock.patch.object(release_record, "run", run):
                doc = release_record.contract_manifest("a")
        self.assertEqual([g["file"] for g in doc["guarantees"]], ["acceptance/a/src/orders.ft"])


class Hygiene(unittest.TestCase):
    def test_a_walked_tree_names_its_files_as_git_does(self):
        # a tree that is not a git checkout: its files relative to it with `/`, so the internal set, the vendored
        # prefix and the build-output rules (all `/` patterns) match them on Windows too
        tree = {"docs": {"agent": {"library.md": b""}}, "build": {"x.json": b""},
                "compiler": {"crates": {"c": {"target": {"o.rlib": b""}, "src": {"lib.rs": b""}}}}}
        walk, _ = windows_tree("C:\\repo", tree)
        with mock.patch.object(hygiene_check, "os", types.SimpleNamespace(**{**vars(WINDOWS_OS), "walk": walk})), \
                mock.patch.object(hygiene_check, "ROOT", "C:\\repo"):
            files = hygiene_check.walked_files()
        self.assertEqual(sorted(files), ["compiler/crates/c/src/lib.rs", "docs/agent/library.md"])


class Elaboration(unittest.TestCase):
    def module(self, file):
        return types.SimpleNamespace(file=file, di_records=[], origins=[7, 9], source_lines=2)

    def test_a_record_finds_its_module_by_the_name_records_give_it(self):
        # a record names a file of the checkout relative to it with `/` (resolve.rel), wherever the check runs
        m = self.module("C:\\repo\\conformance\\programs\\di_app.ft")
        record = {"file": "conformance/programs/di_app.ft", "line": 2, "column": 1, "code": "E-TYP-001"}
        with mock.patch.object(elaboration, "os", WINDOWS_OS), mock.patch.object(elaboration, "ROOT", "C:\\repo"):
            out = elaboration.report([record], [m])
        self.assertEqual(out[0]["line"], 9)

    def test_a_module_on_another_drive_is_found_by_its_absolute_path(self):
        # os.path.relpath refuses to relate two drives: such a module is matched by its absolute path alone
        m = self.module("D:\\work\\shop\\src\\app.ft")
        record = {"file": "D:/work/shop/src/app.ft", "line": 2, "column": 1, "code": "E-TYP-001"}
        with mock.patch.object(elaboration, "os", WINDOWS_OS), mock.patch.object(elaboration, "ROOT", "C:\\repo"):
            out = elaboration.report([record], [m])
        self.assertEqual(out[0]["line"], 9)


class Corrections(unittest.TestCase):
    def test_a_rename_names_the_file_as_its_record_does(self):
        from effect_analysis.test_core import LIB
        src = "func main() {\n  let total = 1\n  let x = totl\n  discard x\n}\n"
        with mock.patch.object(diagnostics, "os", WINDOWS_OS):
            records = names.resolve_source(LIB, src, "shop\\src\\app.ft")
        record = next(r for r in records if r["code"] == "E-NAM-001")
        self.assertEqual(record["file"], "shop/src/app.ft")
        self.assertEqual([e["file"] for e in record["correction"]["edits"]], ["shop/src/app.ft"])


class ApiCheck(unittest.TestCase):
    def test_records_and_expectations_are_named_with_slashes(self):
        # a record names a file of the checkout relative to it, as the check runs at the checkout (cwd)
        with mock.patch.object(api_check, "os", WINDOWS_OS), mock.patch.object(api_check, "ROOT", "C:\\repo"), \
                mock.patch.object(os, "getcwd", return_value="C:\\repo"):
            self.assertEqual(api_check.shown("conformance/api/purity/new.ft"), "conformance/api/purity/new.ft")
            self.assertEqual(api_check.shown("C:\\repo\\conformance\\api\\purity\\new.ft"), "conformance/api/purity/new.ft")
            out = api_check.canonical([{"file": "conformance/api/purity/new.ft", "line": 2, "code": "E-EFF-070"}])
        self.assertEqual(out[0]["file"], "conformance/api/purity/new.ft")


if __name__ == "__main__":
    unittest.main()
