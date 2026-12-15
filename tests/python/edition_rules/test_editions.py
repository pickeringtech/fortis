"""Editions (LR 4.8; X-1244, X-1245): the manifest key, the edition table, per-package judgement, and the reading of
`fortis migrate` (X-1246). The same tables drive compiler/crates/fortis-names/tests/editions.rs."""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from support import ROOT, table_tests
import editions
import lexer
import parser
import project
import resolve
import tree

FIXTURES = ROOT / "tests" / "fixtures" / "editions"
LAUNCHER = ROOT / "tests" / "python" / "edition_rules" / "fortis_test_edition.py"
GRAMMAR = parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf"))


def shown_path(path):
    return (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()   # as a record names it (D-2200)


def check_manifest(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "project.yaml"
        path.write_text(data["manifest"], encoding="utf-8", newline="")
        scope = editions.test_edition() if data["test_edition"] else contextlib.nullcontext()
        with scope:
            if "edition" in expect:
                manifest = project.read_manifest(str(path))
                stated = editions.parse(manifest["edition"]) if "edition" in manifest else 1
                test.assertEqual(stated, expect["edition"])
                return
            with test.assertRaises(project.ManifestError) as raised:
                project.read_manifest(str(path))
            record = resolve.manifest_record(raised.exception, str(path))
        want = json.loads(json.dumps(expect["record"]).replace("{manifest}", shown_path(path)))
        test.assertEqual(record, want)


def check_edition_line(test, data, expect):
    test.assertEqual(editions.edition_line(data["manifest"], data["edition"]), expect)


def check_retired(test, data, expect):
    module = GRAMMAR.parse(lexer.lex(data["source"]), "module")
    found = [[t.line, t.col] for t, _ in editions.retired_forms(module, data["entry"], data["edition"])]
    test.assertEqual(found, expect)


def removal_end(source):
    module = GRAMMAR.parse(lexer.lex(source), "module")
    return editions.removal_end(module, tree.tokens(module)[0])


class Removal(unittest.TestCase):
    """The end of the edit that removes a retired `export` (D-2084)."""

    def test_removal_takes_the_blanks_after_export(self):
        self.assertEqual(removal_end("export func main() {}\n"), 8)
        self.assertEqual(removal_end("export   async func main() {}\n"), 10)

    def test_removal_takes_a_tab(self):
        self.assertEqual(removal_end("export\tfunc main() {}\n"), 8)

    def test_a_refusal_quotes_the_value_as_written(self):
        self.assertIn("`edition: [1]` is not an edition", editions.refusal("[1]"))


class Manifest(unittest.TestCase): pass
table_tests(Manifest, "editions/manifest.json", check_manifest)


class EditionLine(unittest.TestCase): pass
table_tests(EditionLine, "editions/edition_line.json", check_edition_line)


class Retired(unittest.TestCase): pass
table_tests(Retired, "editions/retired.json", check_retired)


class Table(unittest.TestCase):
    def test_edition_one_is_the_only_edition_users_see(self):
        self.assertEqual((editions.known(), editions.latest(), editions.known_text()), ([1], 1, "edition 1"))
        self.assertEqual(editions.retires(1), ())

    def test_the_test_edition_is_registered_only_inside_its_block(self):
        with editions.test_edition():
            self.assertEqual((editions.known(), editions.latest()), ([1, 2], 2))
        with self.assertRaises(RuntimeError):
            with editions.test_edition():
                raise RuntimeError("unwind")
        self.assertEqual(editions.known(), [1])

    def test_no_environment_registers_the_test_edition(self):
        # the shipped reference toolchain has no switch for it (X-1328): only the test launcher registers it
        with mock.patch.dict(os.environ, {"FORTIS_TEST_EDITION": "2"}):
            self.assertEqual(editions.known(), [1])

    def test_a_repeated_edition_key_names_the_editions_and_the_correction(self):
        self.assertEqual(editions.stated_twice(), "`edition` is stated twice; this toolchain knows edition 1: state one "
                                                  "of them once, or leave `edition` out for edition 1")
        with editions.test_edition():
            self.assertIn("knows editions 1 and 2:", editions.stated_twice())


def package_records(directory):
    from checker import check
    ps = resolve.PackageSet(str(directory), str(directory.parent), GRAMMAR)
    records = ps.run()
    if not any(r.get("severity", "error") == "error" for r in records):
        records = records + check.check_package_set(ps)
    return ps, [r for r in records if r.get("severity", "error") == "error"]


class TwoEditions(unittest.TestCase):
    """DEL-44's two-edition build fixture, met by the test-only edition (X-1245)."""

    def test_each_module_is_judged_by_its_own_package_edition(self):
        with editions.test_edition():
            ps, errors = package_records(FIXTURES / "edition2.app")
        self.assertEqual(errors, [])
        self.assertEqual({p.name: p.edition for p in ps.packages.values()}, {"edition2.app": 2, "edition1.tool": 1})

    def test_the_retired_form_is_refused_in_an_edition_two_package(self):
        with editions.test_edition():
            _, errors = package_records(FIXTURES / "edition2.retired")
        self.assertEqual([(r["code"], r["rule"], Path(r["file"]).name, r["line"], r["column"]) for r in errors],
                         [("E-NAM-001", "LANG-04-11", "app.ft", 4, 1)])

    def test_the_retired_form_has_the_correction_its_message_names(self):
        # D-2084: the record removes `export` and the blank after it
        with editions.test_edition():
            _, errors = package_records(FIXTURES / "edition2.retired")
        self.assertEqual(errors[0].get("correction"), {"kind": "remove `export`", "edits": [{
            "file": "tests/fixtures/editions/edition2.retired/src/app.ft", "line": 4, "column": 1, "end_line": 4,
            "end_column": 8, "replacement": ""}]})

    def test_without_the_test_edition_its_packages_are_refused(self):
        with self.assertRaises(project.ManifestError) as raised:
            resolve.PackageSet(str(FIXTURES / "edition2.app"), str(FIXTURES), GRAMMAR)
        self.assertIn("`edition: 2` is not an edition this toolchain knows", str(raised.exception))

    def test_the_interpreter_runs_the_two_edition_program(self):
        # its dependency's own entry module also declares `main` (D-1797); the test launcher registers edition 2
        ran = subprocess.run([sys.executable, "-I", str(LAUNCHER), "run", str(FIXTURES / "edition2.app")],
                             capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        self.assertEqual((ran.returncode, ran.stdout), (0, "edition 2!\n"), ran.stderr)

    def test_the_shipped_reference_toolchain_refuses_edition_two_whatever_its_environment(self):
        env = dict(os.environ, FORTIS_TEST_EDITION="2")
        ran = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "check", "--format", "json", str(FIXTURES / "edition2.app")],
                             capture_output=True, text=True, env=env, cwd=ROOT, timeout=300, encoding="utf-8")
        self.assertEqual(ran.returncode, 1, ran.stdout + ran.stderr)
        self.assertIn("`edition: 2` is not an edition this toolchain knows; it knows edition 1", ran.stdout)


class Migrate(unittest.TestCase):
    """The reading of `fortis migrate` (X-1246), with the runs replaced: conformance/tools/migrate.py."""

    def setUp(self):
        import migrate
        self.migrate = migrate
        self.work = Path(tempfile.mkdtemp(prefix="fortis-migrate-unit-"))
        self.addCleanup(shutil.rmtree, self.work, True)
        self.package = self.work / "shop"
        (self.package / "src").mkdir(parents=True)
        (self.package / "project.yaml").write_text("schema: fortis.project/v1\nname: shop\nversion: 1.0.0\nexports: [lib]\n", encoding="utf-8", newline="")
        (self.package / "src" / "lib.ft").write_text("export func one() Int => (1)\n", encoding="utf-8", newline="")

    def run_migrate(self, check=False, before=None, after=None, edits=(("src/lib.ft", "rewritten by fmt"),)):
        lines, observed = [], iter([before or {"tests": {"interpreter": []}, "built": False},
                                    after or {"tests": {"interpreter": []}, "built": False}])

        def observe(*_):
            value = next(observed)
            if isinstance(value, Exception):
                raise value
            return value

        def rewrite(copy, edition):
            for path, _ in edits:
                Path(copy, path).write_text("rewritten\n", encoding="utf-8", newline="")
            Path(copy, "project.yaml").write_text(editions.edition_line(Path(copy, "project.yaml").read_text(encoding="utf-8"), edition), encoding="utf-8", newline="")
            return list(edits) + [("project.yaml", f"edition: {edition}")]

        with mock.patch.object(self.migrate, "observe", observe), mock.patch.object(self.migrate, "rewrite", rewrite):
            code = self.migrate.migrate(str(self.package), check, ["interpreter"], out=lines.append)
        return code, lines

    def files(self):
        return {p: (self.package / p).read_text(encoding="utf-8") for p in ("project.yaml", "src/lib.ft")}

    def test_options(self):
        o = self.migrate.options
        self.assertEqual(o([]), (None, False, ["interpreter"]))
        self.assertEqual(o(["shop", "--check", "--backends", "native,vm"]), ("shop", True, ["vm", "native"]))
        self.assertEqual(o(["--backends=interpreter"]), (None, False, ["interpreter"]))
        for bad in (["--backends", "jit"], ["--backends", "vm,vm"], ["--backends"], ["--write"], ["a", "b"]):
            with self.assertRaises(self.migrate.Usage, msg=bad):
                o(bad)

    def test_target(self):
        t = self.migrate.target
        self.assertEqual(t({"name": "shop"}), ("no edition stated; migrating to edition 1", 1))
        self.assertEqual(t({"edition": "1"}), ("edition 1 is the latest; nothing to do", None))
        with editions.test_edition():
            self.assertEqual(t({"edition": "1"}), ("edition 1; migrating to edition 2", 2))

    def test_both_runs_pass_and_agree_so_the_edits_are_written(self):
        results = {"tests": {"interpreter": [("one", "", "pass")]}, "built": False}
        code, lines = self.run_migrate(before=results, after=results)
        self.assertEqual(code, 0, lines)
        self.assertEqual(lines[-1], f"{self.package}: migrated to edition 1")
        self.assertIn("  before: check passed; 1 test passed (interpreter)", lines)
        self.assertEqual(self.files()["src/lib.ft"], "rewritten\n")
        self.assertIn("\nedition: 1\n", self.files()["project.yaml"])

    def test_nothing_is_written_when_a_run_fails_or_the_results_differ(self):
        failing = self.migrate.Refused("1 test failed (interpreter)")
        cases = [(failing, None, "before: 1 test failed (interpreter)"),
                 (None, failing, "after: 1 test failed (interpreter)"),
                 ({"tests": {"interpreter": [("one", "", "pass")]}, "built": False},
                  {"tests": {"interpreter": [("two", "", "pass")]}, "built": False},
                  "the test results differ before and after (interpreter)")]
        for before, after, why in cases:
            with self.subTest(why):
                was = self.files()
                code, lines = self.run_migrate(before=before, after=after)
                self.assertEqual(code, 1)
                self.assertEqual(lines[-1], f"{self.package}: not migrated, nothing written: {why}")
                self.assertEqual(self.files(), was)

    def test_check_lists_the_edits_and_writes_nothing(self):
        was = self.files()
        code, lines = self.run_migrate(check=True)
        self.assertEqual(code, 1)
        self.assertEqual(lines, [f"{self.package}: no edition stated; migrating to edition 1", "  src/lib.ft: rewritten by fmt",
                                 "  project.yaml: edition: 1", f"{self.package}: 2 edits; nothing written"])
        self.assertEqual(self.files(), was)

    def test_the_latest_edition_has_nothing_to_do(self):
        (self.package / "project.yaml").write_text("name: shop\nversion: 1.0.0\nedition: 1\n", encoding="utf-8", newline="")
        code, lines = self.run_migrate()
        self.assertEqual((code, lines), (0, [f"{self.package}: edition 1 is the latest; nothing to do"]))

    def test_a_stage_keeps_dependencies_and_leaves_out_outputs(self):
        (self.package / "build").mkdir()
        (self.package / "build" / "out").write_text("x", encoding="utf-8", newline="")
        dep = self.work / "dep@1.0.0"
        (dep / "src").mkdir(parents=True)
        (dep / "project.yaml").write_text("name: dep\nversion: 1.0.0\n", encoding="utf-8", newline="")
        copy = self.migrate.stage([str(self.package), str(dep)], str(self.work / "into"))
        self.assertEqual(copy, str(self.work / "into" / "shop"))
        self.assertTrue((self.work / "into" / "dep@1.0.0" / "project.yaml").is_file())
        self.assertFalse((self.work / "into" / "shop" / "build").exists())
        self.assertEqual(self.migrate.sources(copy), ["src/lib.ft"])

    def test_describe(self):
        observed = {"tests": {"interpreter": [], "vm": [("a", "", "pass"), ("b", "", "pass")]}, "built": True}
        self.assertEqual(self.migrate.describe(observed), "check passed; no tests (interpreter); 2 tests passed (vm); built natively")


class MigrateRule(unittest.TestCase):
    """What `fortis migrate` writes, and how (LR 4.8; X-1327): regular files inside the package, through no link and
    never into a dependency, from fresh copies in a private directory, with every run's descendants ended at its
    deadline, and an operating-system error refused, never a crash. compiler/crates/fortisc/src/migrate_cmd.rs's tests
    are the same."""

    def setUp(self):
        import migrate
        self.migrate = migrate
        self.work = Path(tempfile.mkdtemp(prefix="fortis-migrate-unit-"))
        self.addCleanup(shutil.rmtree, self.work, True)

    def write(self, path, text):
        path = self.work / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="")
        return path

    def package(self, name="shop", dependencies=""):
        self.write(f"{name}/project.yaml", f"schema: fortis.project/v1\nname: {name}\nversion: 1.0.0\nexports: [lib]\n"
                                           f"dependencies:\n  fortis: \"1.0\"\n{dependencies}")
        self.write(f"{name}/src/lib.ft", "export func one() Int {\n  return 1\n}\n")
        return self.work / name

    def test_a_format_is_json_or_text_and_never_the_directory(self):
        for argv, fmt in ((["shop"], "yaml"), ([], str(self.work)), ([], "")):
            with self.subTest(fmt), mock.patch("sys.stderr") as err:
                self.assertEqual(self.migrate.main(argv, fmt=fmt), 2)
                self.assertIn("--format takes json or text", "".join(c.args[0] for c in err.write.call_args_list))

    def test_a_dotted_operand_is_named_by_its_normal_path(self):
        app = self.package("app")
        shown = self.migrate.shown_name
        self.assertEqual(shown(None), ".")
        self.assertEqual(shown(str(app)), str(app))
        self.assertEqual(shown(str(app / "src" / "..")), str(app))
        # in the directory itself: Windows' abspath asks the system for the current directory, not os.getcwd (D-2200)
        with contextlib.chdir(app):
            self.assertEqual(shown("."), os.getcwd())
            self.assertTrue(os.path.samefile(shown("."), app))
        self.assertEqual(shown("shop/."), "shop/.")

    def test_dependencies_are_found_beside_the_package_however_it_is_named(self):
        self.package("lib")
        app = self.package("app", '  lib: "1.0.0"\n')
        for spelt in (str(app), str(app / "src" / ".."), str(app) + os.sep + "."):
            with self.subTest(spelt):
                dirs = [os.path.basename(os.path.normpath(d)) for d in self.migrate.package_dirs(spelt)]
                self.assertEqual(dirs, ["app", "lib"])

    @unittest.skipUnless(os.name == "posix", "links and modes")
    def test_a_staged_copy_holds_fresh_files_and_what_the_digest_reads(self):
        import package_lock
        shop = self.package()
        self.write("elsewhere/x.ft", "x")
        self.write("elsewhere/dir/y.ft", "y")
        (shop / "src" / "x.ft").symlink_to(self.work / "elsewhere" / "x.ft")
        (shop / "src" / "dir").symlink_to(self.work / "elsewhere" / "dir")
        self.write("shop/fortis.lock", "lock")
        for f in ("project.yaml", "src/lib.ft"):
            (shop / f).chmod(0o444)
        copy = Path(self.migrate.stage([str(shop)], str(self.work / "into")))
        self.assertEqual((copy / "src" / "x.ft").read_text(encoding="utf-8"), "x")
        self.assertFalse((copy / "src" / "x.ft").is_symlink())
        self.assertFalse((copy / "src" / "dir").exists())
        self.assertTrue((copy / "fortis.lock").is_file())
        for f in ("project.yaml", "src/lib.ft"):
            self.assertTrue((copy / f).stat().st_mode & 0o200, f)
        self.assertEqual(package_lock.dir_digest(copy), package_lock.dir_digest(shop))

    @unittest.skipUnless(os.name == "posix", "links")
    def test_migrate_writes_only_regular_files_inside_the_package_through_no_link(self):
        shop = self.package()
        dependency = self.work / "lib"
        self.write("lib/src/util.ft", "dependency")
        self.write("outside.ft", "outside")
        (shop / "src" / "shared.ft").symlink_to(dependency / "src" / "util.ft")
        (shop / "src" / "out.ft").symlink_to(self.work / "outside.ft")
        (shop / "tests").symlink_to(dependency / "src")
        refused = self.migrate.Refused

        def why(path, dependencies=(str(dependency),), directory=shop):
            with self.assertRaises(refused) as raised:
                self.migrate.destinations(str(directory), [path], list(dependencies))
            return str(raised.exception)

        self.assertIn("reached through a link (src/shared.ft)", why("src/shared.ft"))
        self.assertIn("reached through a link (src/out.ft)", why("src/out.ft"))
        self.assertIn("reached through a link (tests)", why("tests/util.ft"))
        self.assertIn("not a regular file", why("src"))
        self.assertIn("No such file or directory (os error 2)", why("src/missing.ft"))
        self.assertIn("inside a dependency", why("src/lib.ft", dependencies=(str(shop / "src"),)))
        named = self.work / "named"
        named.symlink_to(shop)
        self.assertEqual([p for p, _, _ in self.migrate.destinations(str(named), ["src/lib.ft"], [str(dependency)])], ["src/lib.ft"])
        copy = self.work / "copy"
        self.write("copy/src/lib.ft", "rewritten")
        self.write("copy/src/shared.ft", "rewritten")
        edits = [("src/lib.ft", ""), ("src/shared.ft", "")]
        with self.assertRaises(refused):
            self.migrate.write_back(str(shop), str(copy), edits, [str(dependency)])
        self.assertEqual(((shop / "src" / "lib.ft").read_text(encoding="utf-8"), (dependency / "src" / "util.ft").read_text(encoding="utf-8")),
                         ("export func one() Int {\n  return 1\n}\n", "dependency"))
        self.migrate.write_back(str(shop), str(copy), edits[:1], [str(dependency)])
        self.assertEqual((shop / "src" / "lib.ft").read_text(encoding="utf-8"), "rewritten")

    def edited(self, shop, names=("src/lib.ft", "src/two.ft", "project.yaml")):
        """A package with two modules and a copy rewriting them and its manifest: (the copy, the edits, the originals)."""
        self.write("shop/src/two.ft", "export func two() Int {\n  return 2\n}\n")
        for name in names:
            self.write(f"copy/{name}", f"rewritten {name}\n")
        return self.work / "copy", [(n, "") for n in names], {n: (shop / n).read_bytes() for n in names}

    def leftovers(self, shop):
        return sorted(str(p.relative_to(shop)) for p in shop.rglob(".fortis-migrate-*"))

    @unittest.skipUnless(os.name == "posix", "hard links")
    def test_a_file_another_name_shares_is_refused_whatever_the_package_writes(self):
        """X-1336: a hard link is the package's alone to change only when it has one name; a dependency's file, reached
        through a link from the dependency, is never the package's."""
        shop = self.package()
        lib = self.package("lib")
        refused = self.migrate.Refused

        def why(path, dependencies=(str(lib),)):
            with self.assertRaises(refused) as raised:
                self.migrate.destinations(str(shop), [path], list(dependencies))
            return str(raised.exception)

        # a module hard-linked to a dependency's module, the manifest and the lockfile to files outside the package
        os.link(lib / "src" / "lib.ft", shop / "src" / "shared.ft")
        self.write("outside.yaml", "outside")
        (shop / "project.yaml").unlink()
        os.link(self.work / "outside.yaml", shop / "project.yaml")
        self.write("outside.lock", "lock")
        os.link(self.work / "outside.lock", shop / "fortis.lock")
        self.assertEqual(why("src/shared.ft"), "src/shared.ft: a dependency's file; migrate never rewrites a dependency")
        self.assertEqual(why("project.yaml"), "project.yaml: a file with 2 names (a hard link); migrate writes only files the package alone names")
        self.assertEqual(why("fortis.lock"), "fortis.lock: a file with 2 names (a hard link); migrate writes only files the package alone names")
        # a hard link inside the package is refused too: the other name would keep the old text
        os.link(shop / "src" / "lib.ft", shop / "src" / "again.ft")
        self.assertIn("a file with 2 names", why("src/lib.ft"))
        (shop / "src" / "again.ft").unlink()
        # a dependency whose own module is a link to the package's: the package's file is the dependency's source
        (lib / "src" / "mirror.ft").symlink_to(shop / "src" / "lib.ft")
        self.assertEqual(why("src/lib.ft"), "src/lib.ft: a dependency's file; migrate never rewrites a dependency")
        (lib / "src" / "mirror.ft").unlink()
        self.assertEqual([p for p, _, _ in self.migrate.destinations(str(shop), ["src/lib.ft"], [str(lib)])], ["src/lib.ft"])

    def test_a_dependency_that_cannot_be_resolved_is_refused_never_left_out(self):
        shop = self.package()
        missing = self.work / "gone"
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.destinations(str(shop), ["src/lib.ft"], [str(missing)])
        self.assertEqual(str(raised.exception), f"cannot resolve the dependency {missing}: No such file or directory (os error 2)")
        self.write("plain", "not a directory")
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.destinations(str(shop), ["src/lib.ft"], [str(self.work / "plain")])
        self.assertIn("cannot resolve the dependency", str(raised.exception))

    @unittest.skipUnless(os.name == "posix" and os.geteuid() != 0, "modes, as a user that they bind")
    def test_an_unreadable_dependency_is_refused(self):
        shop = self.package()
        lib = self.package("lib")
        (lib / "src").chmod(0)
        self.addCleanup((lib / "src").chmod, 0o755)
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.destinations(str(shop), ["src/lib.ft"], [str(lib)])
        self.assertIn("cannot resolve the dependency", str(raised.exception))

    def test_a_failed_write_leaves_every_original_and_no_new_file(self):
        """Codex 2's reproduction (X-1336): no space for the second replacement. Nothing is renamed, the first
        replacement is removed, and every original is as it was."""
        import errno
        shop = self.package()
        copy, edits, was = self.edited(shop)
        made = []

        def make(destination, data, inspected):
            if made:
                raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
            made.append(self.migrate._replacement(destination, data, inspected))
            return made[-1]

        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.write_back(str(shop), str(copy), edits, [], make=make)
        self.assertEqual(str(raised.exception), "writing the package: src/two.ft: No space left on device (os error 28)")
        self.assertEqual({n: (shop / n).read_bytes() for n in was}, was)
        self.assertFalse(os.path.exists(made[0]))
        self.assertEqual(self.leftovers(shop), [])

    @unittest.skipUnless(os.name == "posix" and os.geteuid() != 0, "modes, as a user that they bind")
    def test_a_directory_that_refuses_the_new_file_leaves_every_original(self):
        shop = self.package()
        self.write("shop/tests/t.ft", "test \"t\" {\n  expect 1 == 1\n}\n")
        copy, edits, was = self.edited(shop, ("src/lib.ft", "tests/t.ft", "project.yaml"))
        (shop / "tests").chmod(0o555)
        self.addCleanup((shop / "tests").chmod, 0o755)
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.write_back(str(shop), str(copy), edits, [])
        self.assertEqual(str(raised.exception), "writing the package: tests/t.ft: Permission denied (os error 13)")
        self.assertEqual({n: (shop / n).read_bytes() for n in was}, was)
        self.assertEqual(self.leftovers(shop), [])

    def test_a_rename_that_fails_part_way_names_the_files_changed(self):
        import errno
        shop = self.package()
        copy, edits, was = self.edited(shop)
        calls = []

        def rename(source, destination):
            calls.append(destination)
            if len(calls) == 2:
                raise OSError(errno.EIO, os.strerror(errno.EIO))
            os.replace(source, destination)

        with self.assertRaises(self.migrate.Partial) as raised:
            self.migrate.write_back(str(shop), str(copy), edits, [], rename=rename)
        self.assertEqual((str(raised.exception), raised.exception.changed, raised.exception.unchanged),
                         ("src/two.ft: Input/output error (os error 5)", ["src/lib.ft"], ["src/two.ft", "project.yaml"]))
        self.assertEqual((shop / "src" / "lib.ft").read_text(encoding="utf-8"), "rewritten src/lib.ft\n")
        self.assertEqual([(shop / n).read_bytes() for n in ("src/two.ft", "project.yaml")], [was["src/two.ft"], was["project.yaml"]])
        self.assertEqual(self.leftovers(shop), [])
        # a first rename that fails has changed nothing
        calls.clear()
        calls.append("already")
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.write_back(str(shop), str(copy), edits[1:], [], rename=rename)
        self.assertEqual(str(raised.exception), "writing the package: src/two.ft: Input/output error (os error 5)")

    def test_the_command_says_which_files_changed(self):
        shop = self.package()
        partial = self.migrate.Partial("src/two.ft: Input/output error (os error 5)", ["src/lib.ft"], ["src/two.ft", "project.yaml"])
        observed = {"tests": {"interpreter": []}, "built": False}

        def rewrite(copy, edition):
            Path(copy, "src", "lib.ft").write_text("rewritten\n", encoding="utf-8", newline="")
            return [("src/lib.ft", "rewritten by fmt")]

        def write_back(*_):
            raise partial

        records = []
        with mock.patch.object(self.migrate, "observe", lambda *_: observed), mock.patch.object(self.migrate, "rewrite", rewrite), \
                mock.patch.object(self.migrate, "write_back", write_back):
            self.assertEqual(self.migrate.migrate(str(shop), False, ["interpreter"], emit=records.append), 1)
        self.assertEqual(self.migrate.render(records[-1]), f"{shop}: partly migrated: src/two.ft: Input/output error (os error 5); changed: src/lib.ft; unchanged: src/two.ft, project.yaml")
        self.assertEqual((records[-1]["status"], records[-1]["changed"], records[-1]["unchanged"]), ("partly-migrated", ["src/lib.ft"], ["src/two.ft", "project.yaml"]))

    @unittest.skipUnless(os.name == "posix", "modes")
    def test_a_replacement_is_a_new_file_with_the_original_mode(self):
        shop = self.package()
        copy, edits, _ = self.edited(shop, ("src/lib.ft",))
        (shop / "src" / "lib.ft").chmod(0o640)
        before = (shop / "src" / "lib.ft").stat()
        self.migrate.write_back(str(shop), str(copy), edits, [])
        after = (shop / "src" / "lib.ft").stat()
        self.assertEqual(((shop / "src" / "lib.ft").read_text(encoding="utf-8"), after.st_mode & 0o7777, after.st_uid, after.st_nlink),
                         ("rewritten src/lib.ft\n", 0o640, before.st_uid, 1))
        self.assertNotEqual(after.st_ino, before.st_ino)
        self.assertEqual(self.leftovers(shop), [])

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_a_group_that_cannot_be_stopped_is_said(self):
        import errno

        def killpg(*_):
            raise PermissionError(errno.EPERM, os.strerror(errno.EPERM))

        with mock.patch.object(self.migrate.os, "killpg", killpg), self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.run(["sleep", "30"], "check", 0.2)
        self.assertEqual(str(raised.exception), "check did not finish in 0.2 s, and its process group was not stopped: Operation not permitted (os error 1)")

    def test_json_lines_are_the_records_of_the_text_lines(self):
        """X-1338: `--format json` prints each line as a record, whose text is the line `--format text` prints."""
        shop = self.package()
        observed = {"tests": {"interpreter": [("one", "", "pass")]}, "built": False}

        def rewrite(copy, edition):
            Path(copy, "src", "lib.ft").write_text("rewritten\n", encoding="utf-8", newline="")
            Path(copy, "project.yaml").write_text(editions.edition_line(Path(copy, "project.yaml").read_text(encoding="utf-8"), edition), encoding="utf-8", newline="")
            return [("src/lib.ft", "rewritten by fmt"), ("project.yaml", f"edition: {edition}")]

        records, lines = [], []
        with mock.patch.object(self.migrate, "observe", lambda *_: observed), mock.patch.object(self.migrate, "rewrite", rewrite):
            self.migrate.migrate(str(shop), True, ["interpreter"], emit=records.append)
            self.migrate.migrate(str(shop), True, ["interpreter"], out=lines.append)
        self.assertEqual([self.migrate.render(r) for r in records], lines)
        self.assertEqual([r["kind"] for r in records], ["migrate-plan", "migrate-edit", "migrate-edit", "migrate-result"])
        self.assertEqual(self.migrate.json_line(records[0]),
                         json.dumps({"edition": None, "kind": "migrate-plan", "message": "no edition stated; migrating to edition 1", "package": str(shop), "target": 1}, separators=(",", ":")))
        self.assertEqual((records[-1]["status"], records[-1]["edits"]), ("edits-listed", 2))

    @unittest.skipUnless(os.name == "posix" and os.geteuid() != 0, "modes, as a user that they bind")
    def test_an_operating_system_error_is_a_refusal_and_nothing_is_written(self):
        shop = self.package()
        (shop / "project.yaml").chmod(0o444)
        was = {f: (shop / f).read_text(encoding="utf-8") for f in ("project.yaml", "src/lib.ft")}

        def rewrite(copy, edition):
            Path(copy, "src", "lib.ft").write_text("rewritten\n", encoding="utf-8", newline="")
            Path(copy, "project.yaml").write_text(editions.edition_line(Path(copy, "project.yaml").read_text(encoding="utf-8"), edition), encoding="utf-8", newline="")
            return [("src/lib.ft", "rewritten by fmt"), ("project.yaml", f"edition: {edition}")]

        observed = {"tests": {"interpreter": []}, "built": False}
        lines = []
        with mock.patch.object(self.migrate, "observe", lambda *_: observed), mock.patch.object(self.migrate, "rewrite", rewrite):
            code = self.migrate.migrate(str(shop), False, ["interpreter"], out=lines.append)
        self.assertEqual(code, 1)
        self.assertEqual(lines[-1], f"{shop}: not migrated, nothing written: project.yaml: Permission denied (os error 13)")
        self.assertEqual({f: (shop / f).read_text(encoding="utf-8") for f in was}, was)

    def test_a_deadline_ends_every_process_the_run_started(self):
        # the run's process group on POSIX and its process tree on Windows (`stop_group`, X-1336): on every host the
        # run's descendant, which would finish four seconds in, never does (D-2215)
        import time
        started, finished = self.work / "started", self.work / "finished"
        grandchild = 'import sys, time\nopen(sys.argv[1], "wb").close()\ntime.sleep(4)\nopen(sys.argv[2], "wb").close()\n'
        child = 'import subprocess, sys\nsubprocess.run([sys.executable, "-c"] + sys.argv[1:])\n'
        begun = time.monotonic()
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.run([sys.executable, "-c", child, grandchild, started, finished], "check", 2)
        self.assertEqual(str(raised.exception), "check did not finish in 2 s")
        if not started.exists():
            self.skipTest("this machine did not start the run's descendant within the deadline")
        time.sleep(max(0.0, 5.0 - (time.monotonic() - begun)))
        self.assertFalse(finished.exists(), "the run's descendant outlived its deadline")

    def test_a_lockfile_is_relocked_only_when_its_package_pins_hold(self):
        import package_lock
        self.package("lib")
        app = self.package("app", '  lib: "1.0.0"\n')
        lock, _ = package_lock.Lock.compute(str(app), str(self.work))
        stale = package_lock.Lock(lock.root, "fortisc 0.3.1 sha256:" + "a" * 64, "fortis 1.0 sha256:" + "b" * 64, "none", lock.packages)
        (app / "fortis.lock").write_text(stale.render(), encoding="utf-8", newline="")
        self.migrate.relock(str(app))
        self.assertEqual((app / "fortis.lock").read_text(encoding="utf-8").split("packages:")[1], stale.render().split("packages:")[1])
        self.assertNotEqual((app / "fortis.lock").read_text(encoding="utf-8"), stale.render())
        self.write("lib/src/lib.ft", "export func one() Int {\n  return 2\n}\n")
        with self.assertRaises(self.migrate.Refused) as raised:
            self.migrate.relock(str(app))
        self.assertIn("the lockfile does not hold: E-NAM-021", str(raised.exception))


LIB = {
    "lib/project.yaml": "schema: fortis.project/v1\nname: lib\nversion: 1.0.0\nexports: [util]\ndependencies:\n  fortis: \"1.0\"\n",
    "lib/src/util.ft": "export pure func twice(n: Int<0..1000>) Int {\n  return n*2\n}\n",
    "app/project.yaml": "schema: fortis.project/v1\nname: app\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n  lib: \"1.0.0\"\n",
    "app/src/main.ft": "import fortis.host { Console }\nimport lib.util { twice }\n\nfunc main(console: Console) {\n  console.print(\"twice ${twice(3)}\")\n}\n",
    "app/tests/main_test.ft": "import lib.util { twice }\n\ntest \"app uses twice\" {\n  expect twice(5) == 10\n}\n",
}
FORTISC = ROOT / "compiler" / "target" / "release" / ("fortisc.exe" if os.name == "nt" else "fortisc")


def lock_records(out):
    """The records a run wrote, JSON lines on either stream (a native run's `record: ` lines too)."""
    found = []
    for line in out.splitlines():
        line = line.strip()
        line = line[len("record: "):] if line.startswith("record: ") else line
        if not line.startswith("{"):
            continue
        try:
            r = json.loads(line)
        except json.JSONDecodeError:
            continue
        if "code" in r:
            found.append([r["code"], r.get("severity"), r.get("fields", {}).get("name")])
    return found


def check_lock_runner(test, data, expect):
    """Every command that reads a package's lockfile reports its records the same way (LR 4.1; X-1326, X-1337):
    tests/cases/editions/lock_runners.json, which compiler/crates/fortisc/tests/editions.rs also reads."""
    import package_lock
    if (data["command"] == "fortisc" or "--vm" in data["args"]) and not FORTISC.is_file():
        test.skipTest("the production tools are not built")
    with tempfile.TemporaryDirectory(prefix="fortis-lock-runners-") as folder:
        work = Path(folder)
        for name, text in LIB.items():
            (work / name).parent.mkdir(parents=True, exist_ok=True)
            (work / name).write_text(text, encoding="utf-8", newline="")
        tag = "".join(c if c.isalnum() else "_" for c in data["command"] + "_".join(data["args"]))
        app = work / f"app_{tag}_py"
        (work / "app").rename(app)
        lock, records = package_lock.Lock.compute(str(app), str(work))
        test.assertEqual(records, [])
        text = "".join(f"compiler: fortisc 1.0.0 sha256:{'0' * 64}\n" if l.startswith("compiler: ") else l + "\n" for l in lock.render().splitlines())
        (app / "fortis.lock").write_text(text, encoding="utf-8", newline="")
        args = [a.replace("{app}", str(app)).replace("{module}", str(app / "src" / "main.ft")).replace("{out}", str(work / "program")) for a in data["args"]]
        program = [sys.executable, "-I", str(ROOT / "bin" / "fortis")] if data["command"] == "fortis" else [str(FORTISC)]
        ran = subprocess.run(program + args, capture_output=True, text=True, cwd=ROOT, timeout=900,
                             env={k: v for k, v in os.environ.items() if k != "FORTIS_TEST_EDITION"}, encoding="utf-8")
    shown = f"{args}\nstdout: {ran.stdout}\nstderr: {ran.stderr}"
    test.assertEqual(ran.returncode, expect["exit"], shown)
    test.assertEqual(lock_records(ran.stdout + "\n" + ran.stderr), expect["records"], shown)
    if expect["output"] is not None:
        test.assertIn(expect["output"], ran.stdout.splitlines(), shown)
    if expect["text"] is not None:
        test.assertEqual(ran.stderr.count(expect["text"]), 1, shown)
        test.assertNotIn("E-NAM-021", ran.stdout, shown)


class LockRunners(unittest.TestCase): pass
table_tests(LockRunners, "editions/lock_runners.json", check_lock_runner)


if __name__ == "__main__":
    unittest.main()


class MigrationCorpus(unittest.TestCase):
    """conformance/migrations/v1.0, which migration_check.py migrates on copies (X-1246)."""

    def setUp(self):
        import migration_check
        self.check = migration_check

    def test_the_corpus_lists_its_packages(self):
        self.assertEqual(self.check.edition_packages(), ["ledger", "shop", "stated"])

    def run_check(self, name, migrated=True, again=0):
        from types import SimpleNamespace

        def command(args, cwd=None, env=None, seconds=120):
            copy = Path(args[2])
            if "--backends" not in args:
                return SimpleNamespace(returncode=again, stdout=f"{copy}: edition 1 is the latest; nothing to do\n", stderr="")
            if "edition:" in (copy / "project.yaml").read_text(encoding="utf-8"):
                return SimpleNamespace(returncode=0, stdout=f"{copy}: edition 1 is the latest; nothing to do\n", stderr="")
            if migrated:
                (copy / "project.yaml").write_text(editions.edition_line((copy / "project.yaml").read_text(encoding="utf-8"), 1), encoding="utf-8", newline="")
            last = "migrated to edition 1" if migrated else "not migrated, nothing written: before: 1 test failed (vm)"
            return SimpleNamespace(returncode=0 if migrated else 1, stderr="",
                                   stdout=f"{copy}: no edition stated; migrating to edition 1\n  src/app.ft: rewritten by fmt\n{copy}: {last}\n")

        with mock.patch.object(self.check, "command", side_effect=command):
            return self.check.check_edition(name)

    def test_a_package_without_an_edition_must_migrate_and_then_have_nothing_to_do(self):
        row = self.run_check("shop")
        self.assertTrue(row["ok"], row)
        self.assertEqual((row["kind"], row["changed"], row["lines"][-1]), ("migrated", ["src/app.ft"], "shop: migrated to edition 1"))
        self.assertFalse(self.run_check("shop", migrated=False)["ok"])
        self.assertFalse(self.run_check("shop", again=1)["ok"])

    def test_a_package_at_edition_one_has_nothing_to_do(self):
        row = self.run_check("stated")
        self.assertTrue(row["ok"], row)
        self.assertEqual(row["lines"], ["stated: edition 1 is the latest; nothing to do"])
