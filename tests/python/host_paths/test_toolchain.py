"""The reference toolchain (bin/fortis, the checker, the interpreter) and the delivery, acceptance and lock tools write
a path that leaves the process, or that is compared with a committed `/` path, with `/` on every host (D-2200): a
record's or a runtime record's file, a replay command, a key the package check's facts are filed under, a digest's
names and order, a review's and a run log's paths, and the files the lock checks expect. Each is checked here with
the Windows path functions (ntpath), as the host where os.path writes `\\`, and against another drive, where
os.path.relpath has no answer."""
import contextlib
import hashlib
import importlib.machinery
import importlib.util
import io
import ntpath
import os
from pathlib import PurePosixPath, PureWindowsPath
import types
import unittest
from unittest import mock

from support import ROOT  # first: it puts the checkout and the gate's tools on the path
from checker import decls
from interpreter import records as runtime_records
from interpreter import testing as property_testing
import resolve

# ntpath's own realpath is abspath off Windows; Python 3.12.6's takes no `strict` there
WINDOWS_PATH = types.SimpleNamespace(**{**vars(ntpath), "realpath": lambda path, strict=False: ntpath.abspath(path)})
WINDOWS_OS = types.SimpleNamespace(**{**vars(os), "path": WINDOWS_PATH, "sep": "\\"})
CHECKOUT = "C:\\repo"


def windows_os(**names):
    """Windows' `os` for a module, with any of its functions (walk, getcwd, symlink...) replaced."""
    return types.SimpleNamespace(**{**vars(WINDOWS_OS), **names})


def load(name, relative):
    """A tool that is no package module (a script, bin/fortis without an extension), loaded under its own name."""
    path = ROOT / relative
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(os.environ):            # acceptance/run.py sets FORTIS_TELEMETRY for its own runs
        loader.exec_module(module)
    return module


def maintainers(name, relative):
    """A maintainers' planning tool (docs/delivery/tools), or None in the public tree, which leaves them out (D-2196)."""
    return load(name, relative) if (ROOT / relative).exists() else None


fortis = load("fortis_toolchain_command", "bin/fortis")
plan_check = maintainers("fortis_plan_check", "docs/delivery/tools/plan_check.py")
safety_review = maintainers("fortis_safety_review", "docs/delivery/tools/safety_review.py")
acceptance = load("fortis_acceptance_run", "acceptance/run.py")
round3_check = load("fortis_lock_round3_check", "conformance/lock/round3_check.py")
round3_walk_check = load("fortis_lock_round3_walk_check", "conformance/lock/round3_walk_check.py")


class CheckoutPaths(unittest.TestCase):
    """checker.decls.root_relative: a module's file as the checker names it, relative to the checkout."""

    def test_a_checkout_path_is_written_with_slashes(self):
        with mock.patch.multiple(decls, os=WINDOWS_OS, ROOT=CHECKOUT):
            self.assertEqual(decls.root_relative("C:\\repo\\tests\\fixtures\\pkg\\src\\a.ft"), "tests/fixtures/pkg/src/a.ft")
            self.assertEqual(decls.root_relative("C:/repo/library/fortis/text.ft"), "library/fortis/text.ft")
            # outside the checkout on its drive: climbs, as os.path.relpath does on POSIX
            self.assertEqual(decls.root_relative("C:\\Users\\me\\app\\src\\a.ft"), "../Users/me/app/src/a.ft")

    def test_another_drive_keeps_the_absolute_path(self):
        # a temporary package on C: and the checkout on D:, as on a Windows runner: no ValueError, no `\\`
        with mock.patch.multiple(decls, os=WINDOWS_OS, ROOT="D:\\a\\lang"):
            self.assertEqual(decls.root_relative("C:\\Temp\\pkg\\src\\a.ft"), "C:/Temp/pkg/src/a.ft")

    def test_posix_is_unchanged(self):
        with mock.patch.object(decls, "ROOT", "/repo"):
            for path in ("/repo/src/a.ft", "/tmp/app/src/a.ft", "/repo/a\\b.ft"):
                self.assertEqual(decls.root_relative(path), os.path.relpath(path, "/repo"))


class RuntimeRecordFiles(unittest.TestCase):
    """interpreter.records.shown_path: the file a failure origin, a coverage record and a test's report name."""

    def shown(self, file, package_dir=None, cwd="C:\\work"):
        fake = windows_os(getcwd=lambda: cwd)
        with mock.patch.object(runtime_records, "os", fake):
            return runtime_records.shown_path(file, package_dir)

    def test_a_package_module_is_named_relative_to_its_package_with_slashes(self):
        self.assertEqual(self.shown("C:\\pkg\\src\\orders\\main.ft", "C:\\pkg"), "src/orders/main.ft")
        self.assertEqual(self.shown("C:\\deps\\util\\src\\u.ft", "C:\\pkg"), "../deps/util/src/u.ft")

    def test_a_dependency_on_another_drive_is_named_absolute_as_fortisc_names_it(self):
        self.assertEqual(self.shown("D:\\deps\\util\\src\\u.ft", "C:\\pkg"), "D:/deps/util/src/u.ft")

    def test_a_standalone_module_is_named_relative_to_the_working_directory(self):
        self.assertEqual(self.shown("C:\\work\\tests\\fixtures\\x.ft"), "tests/fixtures/x.ft")
        self.assertEqual(self.shown("C:\\elsewhere\\x.ft"), "x.ft")


class ReplayCommand(unittest.TestCase):
    """A fuzz failure's record names the saved input its replay command reads, with `/`."""

    class WindowsPath(PureWindowsPath):
        written = []

        def mkdir(self, parents=False, exist_ok=False):
            pass

        def write_text(self, text, encoding=None, newline=None):
            self.written.append(str(self))

        def is_dir(self):
            return False

    def test_the_replay_names_the_saved_input_with_slashes(self):
        domain = {"kind": "record", "fields": [["n", {"kind": "int", "lo": "0", "hi": "100"}]]}
        options, _ = property_testing.options(["--fuzz", "--budget", "3", "--shrink-budget", "5"])
        with mock.patch.object(property_testing, "Path", self.WindowsPath):
            records = property_testing.property_run("numbers", domain, options, lambda v, quiet: ("fail", {}, set()))
        failure = next(r for r in records if r.get("kind") == "property-failure")
        self.assertTrue(self.WindowsPath.written and "\\" in self.WindowsPath.written[-1])
        self.assertRegex(failure["replay"], r"^fortis test --replay '\.fortis/fuzz/[^'\\]+/failures/[0-9a-f]{16}\.json'$")


class PackageCheckFacts(unittest.TestCase):
    """bin/fortis reads a package's implied `or fail` positions and snapshot kinds under the key check_package_set
    files them under, resolve.rel's spelling of the module's file."""

    def package(self, file):
        module = types.SimpleNamespace(file=file)
        return types.SimpleNamespace(root=types.SimpleNamespace(modules={"orders": module}))

    def facts(self, ps, implied, kinds):
        from checker import check

        def unexpected(_):
            raise AssertionError("the check ran again: the key missed the facts it filed")
        with mock.patch.dict(check.IMPLIED, implied, clear=True), \
                mock.patch.dict(check.SNAPSHOT_KINDS, kinds, clear=True), \
                mock.patch.object(check, "check_package_set", unexpected):
            return fortis.package_implied(ps, "orders"), fortis.package_snapshot_kinds(ps, "orders")

    def test_a_module_in_the_checkout_on_windows(self):
        ps = self.package("C:\\repo\\tests\\fixtures\\shop\\src\\orders.ft")
        with mock.patch.multiple(resolve, os=WINDOWS_OS, ROOT=CHECKOUT):
            got = self.facts(ps, {"tests/fixtures/shop/src/orders.ft": {(3, 5)}},
                             {"tests/fixtures/shop/src/orders.ft": {(4, 1): "text"}})
        self.assertEqual(got, ({(3, 5)}, {(4, 1): "text"}))

    def test_a_package_outside_the_checkout(self):
        # filed under the absolute path, as resolve.rel names a file outside the checkout; a key relative to the
        # checkout (`../../tmp/...`) missed it, so a test lost its implied `or fail`, on Linux as elsewhere
        file = os.path.join(os.path.dirname(str(ROOT)), "elsewhere", "shop", "src", "orders.ft")
        got = self.facts(self.package(file), {file: {(3, 5)}}, {file: {}})
        self.assertEqual(got, ({(3, 5)}, {}))


class SkillInstall(unittest.TestCase):
    """`fortis skill install --scope user` links the skill into a home directory, which on Windows may be on another
    drive than the checkout: the link is then absolute, and a directory link."""

    def test_a_home_on_another_drive_gets_an_absolute_directory_link(self):
        made = []
        fake = windows_os(makedirs=lambda d, exist_ok=False: None,
                          symlink=lambda src, dst, target_is_directory=False: made.append((src, dst, target_is_directory)))
        skill = "D:\\a\\lang\\skills\\fortis-code"
        with mock.patch.multiple(fortis, os=fake, SKILL=skill, ROOT="D:\\a\\lang"), \
                mock.patch.dict(os.environ, {"USERPROFILE": "C:\\Users\\me"}), \
                contextlib.redirect_stdout(io.StringIO()):
            code = fortis.skill(["install", "--agent", "claude", "--scope", "user"])
        self.assertEqual(code, 0)
        self.assertEqual(len(made), 1)
        src, dst, directory = made[0]
        self.assertEqual((src, directory), (skill, True))
        self.assertTrue(dst.endswith("fortis-code"))


@unittest.skipIf(plan_check is None, "the maintainers' plan check is absent from the public tree")
class FixtureDigest(unittest.TestCase):
    """plan_check.dir_hash: a package fixture's digest, compared with the one the results hold, is the same on every
    host: its files are hashed by their `/` names, in the order of those names."""

    # a directory whose name sorts after `src/x` on POSIX but before `src\\x` on Windows (`/` < `0` < `\\`)
    FILES = {"project.yaml": b"name: shop\n", "src/a.ft": b"a", "src/x/b.ft": b"b", "src0/c.ft": b"c"}
    WALK = [("src0", [], ["c.ft"]), ("src/x", [], ["b.ft"]), ("", ["src", "src0"], ["project.yaml"]), ("src", ["x"], ["a.ft"])]

    def digest(self, top, host_os):
        """dir_hash of FILES below `top`, walked in os.walk's own order, with the host's path functions."""
        sep = host_os.sep
        walk = [(top + (sep + base.replace("/", sep) if base else ""), dirs, files) for base, dirs, files in self.WALK]
        data = {host_os.path.join(top, *rel.split("/")): body for rel, body in self.FILES.items()}
        fake = types.SimpleNamespace(**{**vars(host_os), "walk": lambda d: iter(walk)})
        opened = lambda p, mode="r": io.BytesIO(data[p])  # noqa: E731
        with mock.patch.object(plan_check, "os", fake), mock.patch.object(plan_check, "open", opened, create=True):
            return plan_check.dir_hash(top)

    def test_windows_and_posix_agree_with_the_digest_linux_always_wrote(self):
        # as Linux always wrote it: the walk sorted by its base path, each file hashed by its relative path
        h = hashlib.sha256()
        for base in sorted({str(PurePosixPath("/pkg", rel).parent) for rel in self.FILES}):
            for rel in sorted(r for r in self.FILES if str(PurePosixPath("/pkg", r).parent) == base):
                h.update(rel.encode()); h.update(self.FILES[rel])
        linux = h.hexdigest()
        self.assertEqual(self.digest("/pkg", os), linux)
        # as plan_check joins it: the checkout's `\\` path and the fixture's `/` one
        self.assertEqual(self.digest("C:\\repo\\conformance/packages/shop", WINDOWS_OS), linux)


@unittest.skipIf(safety_review is None, "the maintainers' safety review generator is absent from the public tree")
class SafetyReviewPaths(unittest.TestCase):
    """The safety review names the files that cite a defect, and the checks that keep a fix, as repository paths."""

    def test_a_citing_file_is_named_with_slashes_and_a_package_by_its_directory(self):
        top = {"conformance\\packages": [("C:\\repo\\conformance/packages\\acme.shop\\src", [], ["orders.ft"])],
               "tests\\python": [("C:\\repo\\tests/python\\release_check", [], ["test_cites.py"]),
                                 ("C:\\repo\\tests/python\\checker", [], ["test_fix.py"])]}
        fake = windows_os(walk=lambda d: iter(top.get(d[len("C:\\repo\\"):].replace("/", "\\"), [])))
        opened = lambda p, encoding=None: io.StringIO("fixed by D-12")  # noqa: E731
        with mock.patch.multiple(safety_review, os=fake, ROOT=CHECKOUT), \
                mock.patch.object(safety_review, "open", opened, create=True):
            index = safety_review.cite_index()
        self.assertEqual(index, {"D-12": ["conformance/packages/acme.shop", "tests/python/checker/test_fix.py"]})

    def test_a_program_a_record_names_is_a_check(self):
        present = {"conformance/programs/bare_name.ft"}
        with mock.patch.multiple(safety_review, os=WINDOWS_OS, ROOT=CHECKOUT,
                                 exists=lambda rel: rel.rstrip("/") in present):
            self.assertEqual(safety_review.named_checks({"note": "kept by bare_name.ft"}), ["conformance/programs/bare_name.ft"])


class AcceptanceLog(unittest.TestCase):
    """The acceptance run log is committed: its digests' keys and its commands name repository paths with `/`, and no
    local directory in either spelling."""

    def test_the_digest_keys_are_repository_paths(self):
        walk = [("C:\\repo\\checker", ["sub"], ["a.py", "a.pyc"]), ("C:\\repo\\checker\\sub", [], ["b.py"])]
        fake = windows_os(walk=lambda d: iter(walk), **{"path": types.SimpleNamespace(**{**vars(ntpath), "isfile": lambda p: False})})
        with mock.patch.multiple(acceptance, os=fake, ROOT=CHECKOUT):
            self.assertEqual(list(acceptance.files_under("checker")), ["checker/a.py", "checker/sub/b.py"])

    def test_a_command_names_its_paths_with_slashes_and_hides_local_directories(self):
        with mock.patch.multiple(acceptance, os=WINDOWS_OS, ROOT=CHECKOUT), \
                mock.patch.object(acceptance.tempfile, "gettempdir", lambda: "C:\\Temp"):
            self.assertEqual(acceptance.shown_arg("C:\\repo\\bin\\fortis"), "bin/fortis")
            self.assertEqual(acceptance.shown_arg("--format"), "--format")
            built = acceptance.shown_arg("C:\\Temp\\acceptance-a-bin-1\\a")
            self.assertEqual(acceptance.relative(built), "<tmp>/acceptance-a-bin-1/a")
            # a record names a file outside the checkout absolute, with `/` (resolve.rel)
            self.assertEqual(acceptance.relative("C:/Temp/acceptance-a-1/shop/src/a.ft:3"), "<tmp>/acceptance-a-1/shop/src/a.ft:3")
            self.assertEqual(acceptance.relative("see C:/repo/acceptance/a/src/x.ft and C:\\repo"), "see acceptance/a/src/x.ft and .")


class LockExpectations(unittest.TestCase):
    """The lock checks expect each command's record to name its file as diagnostics.make writes it, with `/`."""

    def windows(self, module):
        return mock.patch.multiple(module, os=WINDOWS_OS, Path=PureWindowsPath, ROOT=PureWindowsPath(CHECKOUT))

    def test_the_identity_refusal_names_its_file_with_slashes_and_quotes_the_host_paths(self):
        with self.windows(round3_check):
            record = round3_check.expected_path_record(PureWindowsPath("C:/repo/app/src/hole/../target"))
        self.assertEqual(record["file"], "app/src/target")
        self.assertIn("C:\\repo\\app\\src\\target", record["message"])
        with self.windows(round3_check):
            record = round3_check.expected_path_record(PureWindowsPath("D:/app/src/hole/../target"))
        self.assertEqual(record["file"], "D:/app/src/target")

    def test_a_package_entry_refusal_names_the_manifest_with_slashes(self):
        with self.windows(round3_walk_check):
            record = round3_walk_check.expected_record(PureWindowsPath("C:/repo/build/case/app/project.yaml"))
        self.assertEqual((record["file"], record["message"]),
                         ("build/case/app/project.yaml", "build/case/app/project.yaml: cannot read package entry"))
        with self.windows(round3_walk_check):
            record = round3_walk_check.expected_record(PureWindowsPath("D:/tmp/app/project.yaml"))
        self.assertEqual(record["file"], "D:/tmp/app/project.yaml")


if __name__ == "__main__":
    unittest.main()
