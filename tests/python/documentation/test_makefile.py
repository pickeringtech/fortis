"""The Makefile at the root, by which a newcomer builds Fortis (README, the website's Get started): each target is listed by `make help`
with what it does, every page gives the same steps, and what is missing is named before anything is built."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest

from support import ROOT

MAKE = shutil.which("make")


def text(path):
    with open(os.path.join(str(ROOT), path), encoding="utf-8") as f:
        return f.read()


class Steps(unittest.TestCase):
    def test_every_page_gives_the_same_steps(self):
        for path in ("README.md", "conformance/tools/site.py", "website/src/start.html", "website/src/index.html"):
            with self.subTest(path):
                self.assertRegex(text(path), r"git clone https://github\.com/pickeringtech/fortis\ncd fortis\nmake\b")


@unittest.skipUnless(MAKE and os.name == "posix", "make is needed")
class Targets(unittest.TestCase):
    def make(self, *args, path=None):
        env = {**os.environ, **({"PATH": path} if path else {})}
        return subprocess.run([MAKE, "-C", str(ROOT), "--no-print-directory", *args], capture_output=True, timeout=120, env=env)

    def test_help_lists_every_target(self):
        phony = re.search(r"^\.PHONY: (.*)$", text("Makefile"), re.M).group(1).split()
        shown = self.make("help").stdout.decode("utf-8")
        self.assertEqual([line.split()[1] for line in shown.splitlines()], phony)

    def test_what_is_missing_is_named(self):
        with tempfile.TemporaryDirectory() as d:
            os.symlink(shutil.which("sh"), os.path.join(d, "sh"))
            r = self.make("build", path=d)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(b"Python 3.12 or later", r.stderr)
            with open(os.path.join(d, "python3"), "wb") as f:
                f.write(b"#!/bin/sh\nexit 0\n")
            os.chmod(os.path.join(d, "python3"), 0o755)
            r = self.make("build", path=d)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(b"https://rustup.rs", r.stderr)


if __name__ == "__main__":
    unittest.main()
