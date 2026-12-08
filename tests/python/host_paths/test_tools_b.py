"""The conformance tools name a path that leaves them, or that they compare with a `/` path, with `/` on every host
(D-2200): inventories walked from the checkout, report keys, a fixture digest results.json commits, a record's file.
Each is checked here with the Windows path functions (ntpath), as the host where os.path writes `\\`."""
import io
import ntpath
import os
import posixpath
import types
import unittest
from pathlib import PureWindowsPath
from unittest import mock

from support import ROOT  # first: it puts the gate's tools on the path  # noqa: F401
import cite_check
import corrections_check
import daemon_check
import lint_settings_check
import mcp_check
import packages_check
import parity_check
import terms_check
import view_check

WINDOWS_OS = types.SimpleNamespace(**{**vars(os), "path": ntpath, "sep": "\\"})


def walker(tree, path=ntpath):
    """os.walk over a made-up tree {directory: (subdirectories, files)}, top-down, honouring the caller's pruning of
    the subdirectories; a directory is looked up normalised, as the host's file system would find it."""
    def walk(top, *args, **kwargs):
        if path.normpath(top) not in tree:
            return
        dirs, files = tree[path.normpath(top)]
        dirs = list(dirs)
        yield top, dirs, list(files)
        for d in dirs:
            yield from walk(path.join(top, d))
    return walk


def host(tree=None, path=ntpath, sep="\\", **more):
    """This module's `os` on a host whose path functions are `path`, walking `tree`."""
    fake = {**vars(os), "path": path, "sep": sep, **more}
    if tree is not None:
        fake["walk"] = walker(tree, path)
    return types.SimpleNamespace(**fake)


class Inventories(unittest.TestCase):
    def test_the_viewed_files_are_slash_paths(self):
        tree = {"C:\\repo\\examples": (["apps", "build"], ["01_hello.ft", "notes.md"]), "C:\\repo\\examples\\apps": ([], ["x.ft"])}
        with mock.patch.object(view_check, "os", host(tree)), mock.patch.object(view_check, "ROOT", "C:\\repo"), \
                mock.patch.object(view_check, "DIRS", ["examples"]):
            self.assertEqual(view_check.files(), ["examples/01_hello.ft", "examples/apps/x.ft"])

    def test_the_daemon_s_packages_and_modules_are_slash_paths(self):
        tree = {"C:\\repo\\examples\\apps": (["orders"], []), "C:\\repo\\examples\\apps\\orders": (["src"], ["project.yaml"]),
                "C:\\w\\pkg\\src": (["sub"], ["app.ft", "x.txt"]), "C:\\w\\pkg\\src\\sub": ([], ["b.ft"]), "C:\\w\\pkg\\tests": ([], ["t.ft"])}
        with mock.patch.object(daemon_check, "os", host(tree)), mock.patch.object(daemon_check, "ROOT", "C:\\repo"), \
                mock.patch.object(daemon_check, "TREES", ("examples/apps",)):
            self.assertEqual(daemon_check.packages(), ["examples/apps/orders"])
            self.assertEqual(daemon_check.modules("C:\\w\\pkg"), ["src/app.ft", "src/sub/b.ft", "tests/t.ft"])

    def test_the_modules_open_lists_are_held_to_slash_paths(self):
        # the daemon's protocol names a module `src/m.ft`, `../dep/src/m.ft` for a dependency's: a daemon that
        # names one with `\\` is not normalised into agreement, so the check reports it
        with mock.patch.object(daemon_check, "os", WINDOWS_OS):
            self.assertEqual(daemon_check.listed_modules({"modules": ["src\\app.ft"]}), ["src\\app.ft"])
        self.assertEqual(daemon_check.listed_modules({"modules": ["src/app.ft"]}), ["src/app.ft"])
        self.assertEqual(daemon_check.listed_modules({}), [])

    def test_the_documentation_pages_are_slash_paths_of_their_mode(self):
        tree = {"C:\\repo\\docs\\guide": ([], ["01-intro.md", "map.txt"]), "C:\\repo\\docs\\agent": ([], ["codes.md"])}
        everything = types.SimpleNamespace(**{**vars(ntpath), "exists": lambda p: True})
        with mock.patch.object(cite_check, "os", host(tree, path=everything)), mock.patch.object(cite_check, "ROOT", "C:\\repo"):
            pages = cite_check.doc_pages()
            scope = cite_check.release_scope()
        self.assertEqual(pages, ["README.md", "docs/guide/01-intro.md", "docs/agent/codes.md", "skills/fortis-code/SKILL.md"])
        self.assertEqual([cite_check.mode_of(p) for p in pages], ["other", "human", "agent", "other"])
        self.assertEqual(scope, ["README.md", "docs/guide/01-intro.md", "docs/guide/map.txt", "docs/agent/codes.md"])

    def test_a_link_s_file_is_named_with_slashes(self):
        with mock.patch.object(cite_check, "os", WINDOWS_OS), mock.patch.object(cite_check, "ROOT", "C:\\repo"):
            self.assertEqual(cite_check.link_file("docs/guide/01-intro.md", "../agent/codes.md"),
                             ("C:\\repo\\docs\\agent\\codes.md", "docs/agent/codes.md"))
            self.assertEqual(cite_check.link_file("docs/guide/01-intro.md", "")[1], "docs/guide/01-intro.md")

    def test_the_terms_scope_matches_its_slash_exemptions(self):
        tree = {"C:\\repo\\compiler": (["crates", "vendor", "target"], ["Cargo.toml", "Cargo.lock"]),
                "C:\\repo\\compiler\\crates": ([], ["lib.rs"]), "C:\\repo\\compiler\\vendor": ([], ["profile.rs"])}
        with mock.patch.object(terms_check, "os", host(tree)), mock.patch.object(terms_check, "ROOT", "C:\\repo"), \
                mock.patch.object(terms_check, "SCOPE", ["compiler"]):
            self.assertEqual(list(terms_check.files()), ["compiler/Cargo.toml", "compiler/crates/lib.rs"])

    def test_the_ownership_corpus_names_the_checker_results_paths(self):
        listing = ["LR-7.3-01.ft", "LR-8.1-01.ft", "LR-7.6-12.ft"]
        with mock.patch.object(parity_check, "os", host(listdir=lambda d: list(listing))), \
                mock.patch.object(parity_check, "ROOT", "C:\\repo"), mock.patch("planning.optional", return_value=None):
            self.assertEqual(parity_check.ownership_corpus(), ["conformance/corpus/LR-7.3-01.ft", "conformance/corpus/LR-7.6-12.ft"])


class Reports(unittest.TestCase):
    def test_the_mcp_report_names_a_package_with_slashes(self):
        with mock.patch.object(mcp_check, "os", WINDOWS_OS), mock.patch.object(mcp_check, "ROOT", "C:\\repo"):
            self.assertEqual(mcp_check.shown("C:\\repo\\conformance\\packages\\acme.app"), "conformance/packages/acme.app")
            self.assertEqual(mcp_check.shown("C:\\repo\\examples\\apps\\orders\\src\\orders.ft"), "examples/apps/orders/src/orders.ft")

    def test_a_correction_s_edit_is_matched_to_its_slash_fixture(self):
        rec = {"correction": {"edits": [{"file": "conformance\\corpus\\LR-6.1-01.ft", "line": 1},
                                        {"file": "conformance/corpus/LR-6.1-01.ft", "line": 2},
                                        {"file": "conformance\\corpus\\other.ft", "line": 3}]}}
        # a record names its file with `/` on every host (D-2200): an edit spelt with `\\` changes nothing here
        with mock.patch.object(corrections_check, "os", WINDOWS_OS):
            self.assertEqual([e["line"] for e in corrections_check.edits_for(rec, "conformance/corpus/LR-6.1-01.ft")], [2])

    def test_an_absolute_record_file_in_the_checkout_is_the_relative_one(self):
        lines = ['{"code": "E-NAM-007", "file": "C:\\\\repo\\\\conformance\\\\packages\\\\t6\\\\project.yaml"}',
                 '{"code": "E-NAM-007", "file": "C:/repo/conformance/packages/t6/project.yaml"}',
                 '{"code": "E-NAM-007", "file": "D:/elsewhere/project.yaml"}']
        result = types.SimpleNamespace(stdout="\n".join(lines), stderr="")
        with mock.patch.object(lint_settings_check, "os", WINDOWS_OS), mock.patch.object(lint_settings_check, "ROOT", PureWindowsPath("C:/repo")):
            files = [r["file"] for r in lint_settings_check.records(result)]
        # a `\\` spelling is a toolchain that does not write records' files with `/` (D-2200): kept, so the check reports it
        self.assertEqual(sorted(files), ["C:\\repo\\conformance\\packages\\t6\\project.yaml", "D:/elsewhere/project.yaml",
                                         "conformance/packages/t6/project.yaml"])


class PackageResults(unittest.TestCase):
    """packages_check writes conformance/packages/results.json, which is committed."""

    def digest(self, path, sep, top):
        # a/x/f1 and a0/f2: `\\` sorts after the digit where `/` sorts before it, so a walk ordered by the host's
        # own paths would hash the files in another order
        rel = {"top": b"t", f"a{sep}x{sep}f1": b"1", f"a0{sep}f2": b"2"}
        tree = {top: (["a", "a0"], ["top"]), path.join(top, "a"): (["x"], []), path.join(top, "a", "x"): ([], ["f1"]),
                path.join(top, "a0"): ([], ["f2"])}
        content = {path.join(top, r): b for r, b in rel.items()}
        with mock.patch.object(packages_check, "os", host(tree, path=path, sep=sep)), \
                mock.patch.object(packages_check, "open", lambda p, mode="r": io.BytesIO(content[p]), create=True):
            return packages_check.dir_hash(top)

    def test_a_fixture_s_digest_is_the_same_on_every_host(self):
        self.assertEqual(self.digest(ntpath, "\\", "C:\\repo\\conformance\\packages\\demo"),
                         self.digest(posixpath, "/", "/repo/conformance/packages/demo"))

    def test_an_at_place_is_a_record_s_slash_file(self):
        with mock.patch.object(packages_check, "os", WINDOWS_OS):
            self.assertEqual(packages_check.at_places(["bad.export/src/app.ft:3"]), {("conformance/packages/bad.export/src/app.ft", 3)})

    def test_a_committed_message_names_a_checkout_path_with_slashes(self):
        message = "C:\\repo\\conformance\\packages\\bad.t3.collision/project.yaml: `tests/` and `src/tests/` cannot coexist"
        with mock.patch.object(packages_check, "os", WINDOWS_OS), mock.patch.object(packages_check, "ROOT", "C:\\repo"):
            self.assertEqual(packages_check.committed_message(message),
                             "conformance/packages/bad.t3.collision/project.yaml: `tests/` and `src/tests/` cannot coexist")
            self.assertEqual(packages_check.committed_message("ver.lib@1.4.0/ver.lib.lib.Invoice and a\\b"), "ver.lib@1.4.0/ver.lib.lib.Invoice and a\\b")

    def test_on_posix_a_message_loses_only_the_checkout_prefix(self):
        if os.sep == "/":
            root = packages_check.ROOT
            self.assertEqual(packages_check.committed_message(f"{root}/conformance/packages/x/project.yaml: `a\\b`"),
                             "conformance/packages/x/project.yaml: `a\\b`")


if __name__ == "__main__":
    unittest.main()
