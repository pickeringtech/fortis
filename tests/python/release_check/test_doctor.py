"""`fortis doctor` (X-1373) on a stand-in for an install that install.sh made, with stand-ins for Rust, the C compiler and
Visual Studio Code on a PATH of the test's own: each check passes, and each problem is found and named with its fix."""
import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import socket
import tempfile
import unittest
from unittest.mock import patch

from support import ROOT  # noqa: F401  (puts conformance/tools on the path)
import doctor
import installation

RUSTC = '''#!/bin/sh
pwd > "$0.where"
if [ -n "${BROKEN:-}" ]; then echo "error: toolchain '$RUSTUP_TOOLCHAIN' is not installed" >&2; exit 1; fi
printf 'rustc 1.99.1\\nrelease: 1.99.1\\nhost: x86_64-unknown-linux-gnu\\n'
'''


def executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="")
    path.chmod(0o755)


@unittest.skipUnless(os.name == "posix", "an install of install.sh is for Linux and macOS")
class Doctor(unittest.TestCase):
    VERSION = "1.0.2"

    def setUp(self):
        self.tmp = Path(os.path.realpath(tempfile.mkdtemp()))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.home, self.tools, self.work = self.tmp / "home", self.tmp / "tools", self.tmp / "work"
        self.work.mkdir()
        self.fortis = self.home / ".fortis"
        self.root = self.version_folder(self.VERSION)
        (self.fortis / "bin").mkdir()
        for name in installation.COMMANDS:
            (self.fortis / "bin" / name).symlink_to(f"../{self.VERSION}/bin/{name}")
        for name in ("rustc", "cargo"):
            executable(self.tools / name, RUSTC)
        for name in ("cc", "xcode-select"):
            executable(self.tools / name, "#!/bin/sh\n")
        self.env = {"HOME": str(self.home), "PATH": f"{self.tools}{os.pathsep}{self.fortis / 'bin'}", "SHELL": "/bin/bash"}

    def version_folder(self, version, at=None):
        """A download as install.sh unpacks it: launchers in bin, and a toolchain whose fortisc says its version."""
        top = at or self.fortis / version
        root = top / "lib" / "fortis"
        for name in installation.COMMANDS:
            executable(top / "bin" / name, f"#!/bin/sh\necho {name} {version}\n")
        executable(root / "compiler" / "target" / "release" / "fortisc", f"#!/bin/sh\necho fortisc {version}\n")
        (root / "release.json").write_text(json.dumps({"host": "linux-x86_64", "version": version}, sort_keys=True) + "\n", encoding="utf-8", newline="")
        return root

    def checks(self, **env):
        with patch.dict(os.environ, dict(self.env, **env), clear=True):
            found = doctor.checks(str(self.root), str(self.root / "compiler/target/release/fortisc"), str(self.work))
        return {r["check"]: r for r in found}

    def problem(self, check, **env):
        r = self.checks(**env)[check]
        self.assertEqual(r["status"], "problem", r)
        self.assertTrue(r["fix"], r)
        return r

    def test_every_check_passes_on_a_whole_install(self):
        found = self.checks()
        self.assertEqual(list(found), ["install", "python", "fortisc", "commands", "path", "rust", "linker"])
        self.assertEqual(found["install"]["message"], f"Fortis {self.VERSION}, installed by install.sh in {self.fortis}")
        self.assertEqual([r["status"] for r in found.values()], ["info"] + ["ok"] * 6, found)
        self.assertIn("this Fortis", found["commands"]["message"])
        # Rust is asked in the toolchain's root, as fortis build starts it (D-2430), never in the folder the command runs in
        self.assertEqual((self.tools / "rustc.where").read_text(encoding="utf-8").strip(), str(self.root))

    def test_the_command_says_each_check_once_and_its_status(self):
        out = io.StringIO()
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(out), patch("os.getcwd", lambda: str(self.work)):
            code = doctor.main([], str(self.root), str(self.root / "compiler/target/release/fortisc"), "json")
        lines = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(code, 0)
        self.assertEqual({tuple(sorted(r)) for r in lines}, {("check", "fix", "kind", "message", "status")})
        self.assertEqual({r["kind"] for r in lines}, {"doctor"})
        out = io.StringIO()
        with patch.dict(os.environ, dict(self.env, PATH=str(self.tools)), clear=True), contextlib.redirect_stdout(out), \
                patch("os.getcwd", lambda: str(self.work)):
            code = doctor.main([], str(self.root), str(self.root / "compiler/target/release/fortisc"), "text")
        text = out.getvalue().splitlines()
        self.assertEqual(code, 1)
        self.assertEqual(text[-1], "2 problems")
        self.assertIn('problem  path      ', "\n".join(text))
        self.assertIn('; fix: add this line to your shell\'s start-up file, then open a new terminal: export PATH="$HOME/.fortis/bin:$PATH"', "\n".join(text))
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(doctor.main(["--fix"], str(self.root), "fortisc"), 2)

    def test_it_uses_no_network(self):
        def refused(*_a, **_k):
            raise AssertionError("doctor opened a socket")
        with patch.object(socket, "socket", refused), patch.object(socket, "create_connection", refused):
            self.assertEqual(len(self.checks()), 7)

    def test_the_commands_must_be_on_path_and_of_one_install(self):
        r = self.problem("commands", PATH=str(self.tools))
        self.assertEqual(r["message"], "fortis and fortisc are not on your PATH")
        self.assertTrue(r["fix"].endswith('export PATH="$HOME/.fortis/bin:$PATH"'), r)
        self.assertTrue(self.problem("path", PATH=str(self.tools), SHELL="/usr/bin/fish")["fix"].endswith(f'fish_add_path "$HOME/.fortis/bin"'))
        # an older download earlier on PATH gives fortisc
        other = self.tmp / "other"
        self.version_folder("1.0.1", other)
        (self.tmp / "early").mkdir()
        (self.tmp / "early" / "fortisc").symlink_to(other / "bin" / "fortisc")
        r = self.problem("commands", PATH=f"{self.tmp / 'early'}{os.pathsep}{self.env['PATH']}")
        self.assertIn("fortisc is 1.0.1", r["message"])
        # a program of another name
        executable(self.tmp / "early" / "fortis", "#!/bin/sh\n")
        self.assertIn("not a Fortis that doctor knows", self.problem("commands", PATH=f"{self.tmp / 'early'}{os.pathsep}{self.env['PATH']}")["message"])

    def test_fortisc_must_run_and_be_this_version(self):
        compiler = self.root / "compiler/target/release/fortisc"
        executable(compiler, "#!/bin/sh\necho fortisc 1.0.1\n")
        self.assertIn("this fortis is 1.0.2", self.problem("fortisc")["message"])
        executable(compiler, "#!/bin/sh\necho broken >&2\nexit 3\n")
        r = self.problem("fortisc")
        self.assertEqual((r["message"], r["fix"]), ("fortisc does not run: broken", f"install it again: {doctor.INSTALL}"))
        compiler.unlink()
        self.assertIn("missing", self.problem("fortisc")["message"])

    def test_a_fortisc_older_than_its_sources_is_a_problem(self):
        # F-14 (D-2971): beside its sources, a fortisc built before one of them changed answers for other sources; an
        # install has none, and the checks above pass
        compiler = self.root / "compiler/target/release/fortisc"
        source = self.root / "compiler/crates/fortis-x/src/lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text("", encoding="utf-8", newline="")
        (compiler.parent / "fortisc.d").write_text(f"{compiler}: {source}\n", encoding="utf-8", newline="")
        os.utime(compiler, (2_000_000, 2_000_000))
        os.utime(source, (1_000_000, 1_000_000))
        self.assertEqual(self.checks()["fortisc"]["status"], "ok")
        os.utime(source, (3_000_000, 3_000_000))
        r = self.problem("fortisc")
        self.assertEqual((r["message"], r["fix"]), ("fortisc is older than compiler/crates/fortis-x/src/lib.rs, a source it is built from",
                                                     f"run `make` in {self.root}"))

    def test_native_builds_need_rust_and_a_linker(self):
        (self.tools / "rustc").unlink()
        r = self.problem("rust")
        self.assertEqual(r["fix"], f"install Rust: {doctor.RUSTUP}")
        executable(self.tools / "rustc", RUSTC)
        r = self.problem("rust", RUSTUP_TOOLCHAIN="1.100.1", BROKEN="1")
        self.assertEqual(r["fix"], "rustup toolchain install 1.100.1, or unset RUSTUP_TOOLCHAIN")
        self.assertIn("as RUSTUP_TOOLCHAIN=1.100.1 chooses", self.checks(RUSTUP_TOOLCHAIN="1.100.1")["rust"]["message"])
        (self.tools / "cc").unlink()
        self.assertIn("no C compiler", self.problem("linker")["message"])

    def test_visual_studio_code_is_for_information(self):
        executable(self.tools / "code", "#!/bin/sh\necho ms-python.python\n")
        r = self.checks()["vscode"]
        self.assertEqual((r["status"], r["message"]), ("info", "Visual Studio Code does not have the Fortis extension"))
        executable(self.tools / "code", "#!/bin/sh\necho PickeringTech.fortis\n")
        self.assertEqual(self.checks()["vscode"]["message"], "Visual Studio Code has the Fortis extension")

    def test_a_package_folder_has_its_manifest_read(self):
        (self.work / "src").mkdir()
        (self.work / "project.yaml").write_text("schema: fortis.project/v1\nname: shop\nversion: 0.1.0\nedition: 1\nentry: main\ndependencies:\n  fortis: \"1.0\"\n", encoding="utf-8", newline="")
        r = self.checks()["package"]
        self.assertEqual((r["status"], r["message"]), ("ok", "project.yaml reads: package shop 0.1.0"), r)
        (self.work / "project.yaml").write_text("name: shop\nname: shop\n", encoding="utf-8", newline="")
        r = self.problem("package")
        self.assertIn("project.yaml", r["message"])
        self.assertIn("fortis check .", r["fix"])
        # whatever else stops the package from loading is a problem too, never the end of the command
        with patch("project.Package", side_effect=RuntimeError("no layout")):
            self.assertEqual(self.problem("package")["message"], "the package does not load: no layout")

    def test_what_kind_of_fortis_it_is(self):
        self.assertEqual(installation.of(str(self.root)).kind, "install.sh")
        unpacked = self.version_folder("1.0.2", self.tmp / "fortis-1.0.2-linux-x86_64")
        self.assertEqual(installation.of(str(unpacked)).kind, "download")
        # a version folder that nothing links to is not an install of the script's
        for name in installation.COMMANDS:
            (self.fortis / "bin" / name).unlink()
        self.assertEqual(installation.of(str(self.root)).kind, "download")
        self.assertEqual(installation.of(str(ROOT)).kind, "checkout" if (ROOT / ".git").exists() else "copy")



class Command(unittest.TestCase):
    def test_fortis_runs_it_and_its_help_names_it(self):
        import runpy
        command = runpy.run_path(str(ROOT / "bin" / "fortis"))
        calls = []
        with patch.object(doctor, "main", lambda argv, root, fortisc, fmt=None: calls.append((argv, root, fortisc, fmt)) or 0):
            self.assertEqual(command["command_main"](["doctor", "--format", "json"]), 0)
        self.assertEqual(calls, [([], command["ROOT"], command["FORTISC"], "json")])
        self.assertIn("fortis doctor [--format json|text]", command["__doc__"])


if __name__ == "__main__":
    unittest.main()
