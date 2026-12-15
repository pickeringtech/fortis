"""The command in a download's bin folder (install/fortis, X-1368), with a toolchain that only says how it was started: where
it keeps its cache, and when it keeps none because another user could have filled it."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from support import ROOT

SAYS = b'import os, sys\nprint(os.environ.get("FORTIS_ROOT"), sys.pycache_prefix, sys.flags.isolated, *sys.argv[1:], sep="|")\n'


@unittest.skipUnless(os.name == "posix" and os.geteuid(), "a POSIX shell, and a user from whom a folder can be kept")
class Launcher(unittest.TestCase):
    def setUp(self):
        self.top = Path(os.path.realpath(tempfile.mkdtemp()))
        self.addCleanup(shutil.rmtree, self.top, True)
        self.root, self.home, self.tools = self.top / "fortis" / "lib" / "fortis", self.top / "home", self.top / "tools"
        for folder in (self.top / "fortis" / "bin", self.root / "bin", self.root / ".cargo", self.root / "compiler/target/release", self.home, self.tools):
            folder.mkdir(parents=True)
        for command in ("fortis", "fortisc"):
            shutil.copy(ROOT / "install" / "fortis", self.top / "fortis" / "bin" / command)
        (self.root / "bin" / "fortis").write_bytes(SAYS)
        (self.root / "release.json").write_bytes(b"{}\n")
        compiler = self.root / "compiler/target/release/fortisc"
        compiler.write_bytes(b'#!/bin/sh\necho "${FORTIS_ROOT:-None}|$*"\n')
        compiler.chmod(0o755)
        self.root.chmod(0o555)
        self.addCleanup(self.root.chmod, 0o755)

    def run_it(self, command="fortis", *args, path=None, **env):
        r = subprocess.run([str(path or self.top / "fortis" / "bin" / command), *args], cwd=self.top, capture_output=True, encoding="utf-8", timeout=60,
                           env={"HOME": str(self.home), "PATH": f"{self.tools}{os.pathsep}{os.environ['PATH']}", **env})
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        return r.stdout.rstrip("\n").split("|")

    def test_the_cache_is_the_users_alone(self):
        root, python, isolated, *args = self.run_it("fortis", "run", "a b")
        self.assertEqual((isolated, args), ("1", ["run", "a b"]))
        cache, = (self.home / ".cache" / "fortis").iterdir()
        self.assertEqual((root, python), (f"{cache}/root", f"{cache}/python"))
        self.assertEqual([p.stat().st_mode & 0o777 for p in (cache, cache.parent)], [0o700, 0o700])
        self.assertEqual(sorted(p.name for p in (cache / "root").iterdir()), [".cargo", "bin", "build", "compiler", "release.json"])
        self.assertEqual(self.run_it("fortisc", "x"), [f"{cache}/root", "x"])

    def test_a_toolchain_that_can_be_written_to_keeps_its_own(self):
        self.root.chmod(0o755)
        self.assertEqual(self.run_it()[:2], ["None", "None"])
        self.assertEqual(os.listdir(self.home), [])

    def test_a_cache_that_another_user_could_fill_is_not_used(self):
        self.run_it()
        cache, = (self.home / ".cache" / "fortis").iterdir()
        for folder, mode, used in ((cache, 0o777, False), (cache, 0o770, False), (cache, 0o702, False), (cache, 0o1777, False), (cache.parent, 0o777, False), (cache.parent, 0o1777, False),
                                   (cache.parent, 0o755, True), (cache.parent.parent, 0o777, False), (cache.parent.parent, 0o1777, True), (cache.parent.parent, 0o755, True)):
            with self.subTest(folder.name, mode=oct(mode)):
                was = folder.stat().st_mode & 0o7777
                folder.chmod(mode)
                self.assertEqual([x != "None" for x in self.run_it()[:2]], [used, used])
                self.assertEqual(self.run_it("fortisc")[0] != "None", used)
                folder.chmod(was)

    def test_another_users_folder_is_not_used(self):
        # this user by another number: what is there belongs to someone else
        (self.tools / "id").write_bytes(b"#!/bin/sh\necho 54321\n")
        (self.tools / "id").chmod(0o755)
        shared = self.top / "shared"
        (shared / "fortis").mkdir(parents=True)
        self.assertEqual(self.run_it(XDG_CACHE_HOME=str(shared))[:2], ["None", "None"])
        self.assertEqual(os.listdir(shared / "fortis"), [])

    def test_it_finds_its_own_toolchain_through_every_link(self):
        own = self.run_it("fortisc", "x")
        # beside the link is another toolchain, which must not run
        other = self.top / "other"
        (other / "lib/fortis/compiler/target/release").mkdir(parents=True)
        wrong = other / "lib/fortis/compiler/target/release/fortisc"
        wrong.write_bytes(b"#!/bin/sh\necho wrong\n")
        wrong.chmod(0o755)
        (other / "tools").symlink_to(self.top / "fortis" / "bin")
        (other / "bin").mkdir()
        (other / "bin" / "fortisc").symlink_to("../tools/fortisc")
        (other / "whole").symlink_to(self.top / "fortis")
        for path in ("tools/fortisc", "bin/fortisc", "whole/bin/fortisc", "tools/../bin/fortisc", "bin/../bin/fortisc"):
            with self.subTest(path):
                self.assertEqual(self.run_it("fortisc", "x", path=other / path), own)


if __name__ == "__main__":
    unittest.main()
