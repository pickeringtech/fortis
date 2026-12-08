"""The container images' files (docker/, X-1361), without Docker: docker/check.py builds and runs them. Every place that names an
image names this release's, the toolchain's image is given every folder the toolchain reads, and the example checks and
passes its tests."""
import os
import re
import subprocess
import sys
import unittest

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
EXAMPLE = os.path.join(ROOT, "docker", "example")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
NAMING = ("docker/README.md", "docker/example/Dockerfile", "docs/guide/production.md", "docs/agent/production.md")


def read(path):
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read()


class Images(unittest.TestCase):
    def test_every_image_named_is_this_release(self):
        version = re.search(r'^version = "([^"]+)"', read("compiler/Cargo.toml"), re.M).group(1)
        for path in NAMING:
            with self.subTest(path):
                tags = re.findall(r"ghcr\.io/pickeringtech/fortis(?:-runtime)?:([\w.-]+)", read(path))
                self.assertGreaterEqual(len(tags), 2)
                self.assertEqual(set(tags), {version})

    def test_the_bases_are_pinned(self):
        for path in ("docker/fortis.Dockerfile", "docker/fortis-runtime.Dockerfile"):
            for line in re.findall(r"^FROM .*$", read(path), re.M):
                with self.subTest(path, line=line):
                    self.assertRegex(line, r"^FROM [\w./-]+:[\w.-]+@sha256:[0-9a-f]{64}( AS build)?$")

    def test_the_context_holds_what_the_toolchain_reads_and_nothing_internal(self):
        lines = [line for line in read("docker/fortis.Dockerfile.dockerignore").splitlines() if line and not line.startswith("#")]
        self.assertEqual(lines[0], "*")
        kept = {line[1:] for line in lines if line.startswith("!")}
        self.assertLessEqual({".cargo", "LICENSE", "bin", "checker", "compiler", "conformance/generated", "conformance/tools", "interpreter", "library", "reference"}, kept)
        self.assertEqual([k for k in kept if k.startswith(("docs", ".git", "acceptance"))], [])
        for k in kept:
            self.assertTrue(os.path.exists(os.path.join(ROOT, k)), k)
        # a folder named `build` or `target` may be source: only the build's own are left out
        self.assertEqual([line for line in lines if line.startswith("**/")], ["**/__pycache__"])

    @unittest.skipUnless(os.path.isfile(FORTISC), "the production compiler has not been built")
    def test_the_example_checks_and_passes_its_tests(self):
        for command in ([FORTISC, "check"], [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis"), "check"], [FORTISC, "fmt", "--check"], [FORTISC, "test"]):
            with self.subTest(command[-2:]):
                r = subprocess.run(command + [EXAMPLE], cwd=ROOT, capture_output=True, timeout=180)
                self.assertEqual(r.returncode, 0, (r.stdout + r.stderr).decode("utf-8")[-1500:])


if __name__ == "__main__":
    unittest.main()
