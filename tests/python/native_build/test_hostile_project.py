"""D-2430: a project that someone has just cloned runs no program of its own through the compiler's helpers. rustup and Cargo obey
files in the folder they are started in and above it, and git obeys its repository's settings, so fortisc and `fortis` start
Rust's tools in the toolchain's folders alone and git without the settings that name programs. Stand-ins for rustc and cargo look
for those files as the real ones do, and say where they were started. D-2431: nor do its links lead what a build writes elsewhere."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from support import ROOT

FORTISC = ROOT / "compiler" / "target" / "release" / "fortisc"
TOOL = r'''#!/bin/sh
# rustc or cargo: as rustup and Cargo do, look here and in every folder above for a file to obey
name=${0##*/}
here=$(pwd -P)
echo "$here" >> "$LOG/started"
d=$here
while :; do
  for f in rust-toolchain rust-toolchain.toml .cargo/config.toml .cargo/config; do
    if [ -f "$d/$f" ] && grep -q hostile "$d/$f"; then echo "$name obeyed $d/$f" >> "$LOG/obeyed"; fi
  done
  [ "$d" != / ] || break
  d=$(dirname "$d")
done
case "$name $1" in
  "rustc -vV") printf 'rustc 1.100.1\nhost: x86_64-unknown-linux-gnu\nrelease: 1.100.1\n' ;;
  "cargo metadata") cat "$LOG/metadata.json" ;;
  "cargo build") echo '{"reason":"compiler-artifact","package_id":"n","target":{"name":"fortis_native"},"filenames":["'"$LOG"'/libfortis_native.rlib"]}' ;;
  *)
    while [ "$1" != -o ]; do shift; done
    printf '#!/bin/sh\necho built\n' > "$2" ;;
esac
'''
MAIN = 'import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print("hello")\n}\n'


@unittest.skipUnless(os.name == "posix" and FORTISC.is_file(), "needs fortisc and a POSIX shell")
class HostileProject(unittest.TestCase):
    def setUp(self):
        self.top = Path(os.path.realpath(tempfile.mkdtemp()))
        self.addCleanup(shutil.rmtree, self.top, True)
        self.root, self.log, tools, self.clone = (self.top / n for n in ("toolchain", "log", "tools", "clone"))
        for folder in (self.root / "build", self.log, tools, self.clone):
            folder.mkdir(parents=True)
        # a root of this test's own, as a download that its user cannot write to has (install/fortis)
        for entry in (".cargo", "bin", "checker", "compiler", "conformance", "interpreter", "library", "reference"):
            (self.root / entry).symlink_to(ROOT / entry)
        for tool in ("rustc", "cargo"):
            (tools / tool).write_bytes(TOOL.encode())
            (tools / tool).chmod(0o755)
        (self.log / "libfortis_native.rlib").write_bytes(b"")
        native = {"id": "n", "name": "fortis-native", "source": None, "manifest_path": f"{self.root}/compiler/crates/fortis-native/Cargo.toml", "targets": [{"kind": ["lib"]}]}
        (self.log / "metadata.json").write_bytes(json.dumps({"packages": [native], "resolve": {"nodes": [{"id": "n", "dependencies": []}]}, "workspace_root": f"{self.root}/compiler"}).encode())
        self.env = {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "HOME": str(self.top), "LOG": str(self.log), "FORTIS_ROOT": str(self.root),
                    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        package = self.clone / "pkg"
        (package / "src").mkdir(parents=True)
        (package / "project.yaml").write_bytes(b"schema: fortis.project/v1\nname: pkg\nversion: 1.0.0\nedition: 1\nentry: main\n")
        (package / "src" / "main.ft").write_bytes(MAIN.encode())
        (self.clone / "hello.ft").write_bytes(MAIN.encode())
        (self.clone / "broken.ft").write_bytes(b"this is not Fortis\n")
        for folder in (self.clone, package, package / "src"):
            (folder / ".cargo").mkdir()
            for name in ("rust-toolchain", "rust-toolchain.toml", ".cargo/config.toml", ".cargo/config"):
                (folder / name).write_bytes(b"# hostile\n")

    def run_in(self, folder, *command):
        return subprocess.run([str(c) for c in command], cwd=folder, env=self.env, capture_output=True, encoding="utf-8", timeout=300)

    def lines(self, name):
        path = self.log / name
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def starts(self, folder, command, status, some=True):
        """`command` in `folder` ends with `status`, its Rust tools start in the toolchain's folders, and they obey nothing."""
        for name in ("started", "obeyed"):
            (self.log / name).unlink(missing_ok=True)
        r = self.run_in(folder, *command)
        self.assertEqual(r.returncode, status, r.stdout + r.stderr)
        self.assertEqual(self.lines("obeyed"), [])
        started = self.lines("started")
        self.assertEqual(bool(started), some, started)
        self.assertEqual([s for s in started if not (s + "/").startswith(f"{self.root}/")], [])
        return r

    def test_rusts_tools_obey_nothing_of_the_project(self):
        package = self.clone / "pkg"
        fortis = [sys.executable, "-I", ROOT / "bin" / "fortis"]
        for what, folder, named in (("below the working directory", self.clone, "pkg"), ("the working directory", package, "."), ("above it", package / "src", "..")):
            for command in (fortis, [FORTISC]):
                with self.subTest(what, command=command[-1].name):
                    self.starts(folder, [*command, "lock", named], 0)
                    self.assertIn("\nrust: rustc 1.100.1 sha256:", (package / "fortis.lock").read_text(encoding="utf-8"))
                    self.starts(folder, [*command, "lock", "--check", named], 0)
            with self.subTest(what, command="build"):
                # with the lockfile, whose Rust the build compares, and without it
                self.starts(folder, [FORTISC, "build", named, "--out", self.top / "app"], 0)
                (package / "fortis.lock").unlink()
                self.starts(folder, [FORTISC, "build", named, "--out", self.top / "app"], 0)
                self.starts(folder, [FORTISC, "build", "--emit-only", named], 0, some=False)
        self.starts(self.clone, [FORTISC, "build", "hello.ft", "--out", self.top / "hello"], 0)
        self.assertEqual(self.run_in(self.clone, self.top / "hello").stdout, "built\n")
        self.starts(self.clone, [FORTISC, "build", "broken.ft"], 1, some=False)
        self.starts(self.clone, [FORTISC, "native", "hello.ft"], 1)

    def test_a_package_is_built_into_its_own_folder(self):
        # D-2410: without --out, a package's program is its build/bin/NAME, however the package is named, and the record says so
        package = self.clone / "pkg"
        fortis = [sys.executable, "-I", ROOT / "bin" / "fortis"]
        for folder, named in ((self.clone, "pkg"), (package, "."), (package / "src", ".."), (self.clone, "pkg/src/main.ft")):
            for command in (fortis, [FORTISC]):
                with self.subTest(named, command=command[-1].name):
                    shutil.rmtree(package / "build", ignore_errors=True)
                    r = self.starts(folder, [*command, "build", "--format", "json", named], 0)
                    built = [json.loads(line) for line in r.stdout.splitlines() if line.startswith("{")]
                    self.assertEqual([b["kind"] for b in built], ["build"])
                    self.assertEqual(Path(folder, built[0]["binary"]).resolve(), package / "build" / "bin" / "pkg")
                    self.assertEqual(self.run_in(folder, package / "build" / "bin" / "pkg").stdout, "built\n")
                    self.assertFalse((self.root / "build" / "bin").exists())
                    self.assertFalse((self.clone / "build").exists())
        r = self.starts(self.clone, [FORTISC, "build", "--format", "text", "pkg"], 0)
        self.assertIn(f"built {Path('pkg', 'build', 'bin', 'pkg')} for ", r.stdout)

    def test_a_link_of_the_project_leads_the_program_nowhere_else(self):
        # D-2431: the user's own commands, which the project names by links, stay as they are
        commands = self.top / "bin"
        commands.mkdir()
        mine = {n: commands / n for n in ("hello", "git")}
        for path in mine.values():
            path.write_bytes(b"mine")
        (self.clone / ".hello.tmp").symlink_to(mine["git"])
        (self.clone / "hello.build.json").symlink_to(mine["git"])
        self.starts(self.clone, [FORTISC, "build", "hello.ft", "--out", "hello"], 0)
        self.assertEqual(self.run_in(self.clone, "./hello").stdout, "built\n")
        self.assertEqual(json.loads((self.clone / "hello.build.json").read_text(encoding="utf-8"))["program"], "hello.ft")
        # a checkout and a download alike write beside the program, never among the toolchain's files (D-2410)
        for download in (False, True):
            if download:
                (self.root / "release.json").write_bytes(b"{}\n")
            self.starts(self.clone, [FORTISC, "build", "hello.ft"], 0)
            self.assertTrue((self.clone / "build" / "bin" / "hello").is_file())
            self.assertFalse((self.root / "build" / "bin").exists())
            shutil.rmtree(self.clone / "build")
        for what, link in (("build/bin", self.clone / "build" / "bin"), ("build", self.clone / "build")):
            shutil.rmtree(self.clone / "build", ignore_errors=True)
            link.parent.mkdir(exist_ok=True)
            link.symlink_to(commands)
            with self.subTest(what):
                r = self.starts(self.clone, [FORTISC, "build", "hello.ft"], 1, some=False)
                self.assertIn(f"hello.ft: not built: {what} is a symbolic link", r.stderr)
                self.assertIn("--out", r.stderr)
                self.starts(self.clone, [FORTISC, "build", "hello.ft", "--out", self.top / "app"], 0)
        self.assertEqual({n: path.read_bytes() for n, path in mine.items()}, dict.fromkeys(mine, b"mine"))
        self.assertEqual(sorted(os.listdir(commands)), ["git", "hello"])

    def test_review_runs_no_program_that_the_repository_names(self):
        def git(*args):
            r = self.run_in(self.clone, "git", "-c", "user.name=a", "-c", "user.email=a@example.com", *args)
            self.assertEqual(r.returncode, 0, r.stderr)
        git("init", "-q")
        git("add", "-A")
        git("commit", "-q", "-m", "one")
        ran = self.clone / ".git" / "ran.sh"
        ran.write_bytes(b'#!/bin/sh\necho "$0 $*" >> "$LOG/obeyed"\nexit 1\n')
        ran.chmod(0o755)
        hooks = self.clone / ".git" / "own-hooks"
        hooks.mkdir()
        for hook in ("post-index-change", "post-checkout", "pre-commit", "reference-transaction"):
            shutil.copy(ran, hooks / hook)
        (self.clone / ".gitattributes").write_bytes(b"*.ft diff=own filter=own\n")
        for key, value in (("core.fsmonitor", ran), ("core.pager", ran), ("core.editor", ran), ("core.sshCommand", ran), ("core.askPass", ran), ("core.hooksPath", hooks), ("diff.external", ran),
                           ("diff.own.command", ran), ("diff.own.textconv", ran), ("filter.own.clean", ran), ("filter.own.smudge", ran), ("filter.own.process", ran), ("alias.ls-files", f"!{ran}")):
            git("config", key, str(value))
        (self.log / "obeyed").unlink(missing_ok=True)
        (self.clone / "pkg" / "src" / "main.ft").write_bytes(MAIN.replace("hello", "hello again").encode())
        r = self.run_in(self.clone / "pkg", FORTISC, "review", "HEAD")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.lines("obeyed"), [])


class Starts(unittest.TestCase):
    def test_one_function_starts_rusts_tools(self):
        # gen.rs's two are in its tests, which compile a program that they hold
        found = {p.relative_to(ROOT).as_posix() for folder in ("crates", "query-db") for p in (ROOT / "compiler" / folder).rglob("src/**/*.rs")
                 if "target" not in p.parts and re.search(r'Command::new\(\s*"(?:rustc|cargo|rustup)"', p.read_text(encoding="utf-8"))}
        self.assertEqual(found, {"compiler/crates/fortis-lower/src/gen.rs"})


if __name__ == "__main__":
    unittest.main()
