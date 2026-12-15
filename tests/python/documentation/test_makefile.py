"""The Makefile at the root, by which a newcomer builds Fortis (README, the website's Get started): each target is listed by `make help`
with what it does, every page gives the same steps, what is missing is named before anything is built, and a first run is clean."""
import os
import re
import shutil
import subprocess
import tempfile
import time
import unittest

from support import ROOT

MAKE = shutil.which("make")


def text(path):
    with open(os.path.join(str(ROOT), path), encoding="utf-8") as f:
        return f.read()


class Steps(unittest.TestCase):
    def test_every_page_gives_the_same_steps(self):
        for path in ("README.md", "website/src/start.html"):
            with self.subTest(path, way="from source"):
                self.assertRegex(text(path), r"git clone https://github\.com/pickeringtech/fortis\ncd fortis\nmake\b")
        for path in ("README.md", "docs/guide/tour.md", "conformance/tools/site.py", "website/src/start.html", "website/src/index.html"):
            with self.subTest(path, way="a download"):
                self.assertIn("curl -fsSL https://fortis.picktech.co.uk/install.sh | sh\n", text(path))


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


# a cargo that says what cargo says: its progress unless --quiet, and an error when told to fail
CARGO = """#!/bin/sh
case "$*" in "build --release --manifest-path compiler/Cargo.toml"*) ;; *) echo "unexpected: $*" >&2; exit 9 ;; esac
if [ -e broken ]; then echo "error: broken" >&2; exit 101; fi
case "$*" in *--quiet) ;; *) echo "Compiling fortisc" >&2; mkdir -p compiler/target/release ;; esac
"""


@unittest.skipUnless(MAKE and os.name == "posix", "make is needed")
class FirstRun(unittest.TestCase):
    """`make hello` prints what the program prints, a build's progress only when there is something to build, and a
    build's errors always (D-2385)."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.at = directory.name
        for path, body in (("Makefile", text("Makefile")), ("compiler/crates/a.rs", ""), ("tools/cargo", CARGO),
                           ("bin/fortis", '#!/bin/sh\necho "ran $*"\n')):
            full = os.path.join(self.at, path)
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "wb") as f:
                f.write(body.encode("utf-8"))
            os.chmod(full, 0o755)
        self.age(-60)

    def age(self, seconds):
        """Every source is this much newer than now."""
        for folder, _, files in os.walk(os.path.join(self.at, "compiler")):
            if "target" not in folder:
                for path in [folder] + [os.path.join(folder, f) for f in files]:
                    at = time.time() + seconds
                    os.utime(path, (at, at))

    def make(self, *args):
        env = {**os.environ, "PATH": os.path.join(self.at, "tools") + os.pathsep + os.environ["PATH"]}
        r = subprocess.run([MAKE, "-C", self.at, "--no-print-directory", *args], capture_output=True, timeout=60, env=env)
        return r.returncode, r.stdout.decode("utf-8"), r.stderr.decode("utf-8")

    def test_progress_is_shown_only_when_something_is_built(self):
        ran, progress = "ran run examples/01_hello.ft\n", "Compiling fortisc\n"
        self.assertEqual(self.make("hello"), (0, ran, progress))
        self.age(-60)
        self.assertEqual(self.make("hello"), (0, ran, ""))
        self.age(60)
        self.assertEqual(self.make("hello"), (0, ran, progress))

    def test_make_says_what_to_run_next(self):
        for _ in range(2):
            code, out, _ = self.make()
            self.assertEqual((code, out), (0, "Fortis is built. Run a first program with: make hello\n"))

    def test_a_builds_error_is_shown_and_nothing_runs(self):
        self.assertEqual(self.make("hello")[0], 0)
        with open(os.path.join(self.at, "broken"), "wb"):
            pass
        for seconds in (-60, 60):
            self.age(seconds)
            code, out, err = self.make("hello")
            self.assertNotEqual(code, 0)
            self.assertEqual(out, "")
            self.assertIn("error: broken\n", err)


if __name__ == "__main__":
    unittest.main()
