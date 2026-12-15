"""The container images' files (docker/, X-1361), without Docker: docker/check.py builds and runs them. Every place that names an
image names this release's, the toolchain's image is given every folder the toolchain reads, and the example checks and
passes its tests. docker/publish.py, with a stand-in for `docker`, pushes one tag for both architectures or nothing (X-1368)."""
import contextlib
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import unittest
from unittest import mock

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
EXAMPLE = os.path.join(ROOT, "docker", "example")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
NAMING = ("docker/README.md", "docker/example/Dockerfile", "docs/guide/production.md", "docs/agent/production.md", "reference/templates/web/Dockerfile")


def read(path):
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read()


spec = importlib.util.spec_from_file_location("fortis_publish", os.path.join(ROOT, "docker", "publish.py"))
publish = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publish)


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
            for line in re.findall(r"^FROM (?!scratch ).*$", read(path), re.M):      # `scratch` is nothing at all
                with self.subTest(path, line=line):
                    self.assertRegex(line, r"^FROM [\w./-]+:[\w.-]+@sha256:[0-9a-f]{64}( AS build)?$")

    def test_the_context_holds_what_the_toolchain_reads_and_nothing_internal(self):
        lines = [line for line in read("docker/fortis.Dockerfile.dockerignore").splitlines() if line and not line.startswith("#")]
        self.assertEqual(lines[0], "*")
        kept = {line[1:] for line in lines if line.startswith("!")}
        self.assertLessEqual({".cargo", "LICENSE", "bin", "checker", "compiler", "conformance/generated", "conformance/tools", "interpreter", "library", "reference"}, kept)
        # of the documentation, the agent mode, whose table of codes `fortis mcp` reads and whose pages the skill reads
        # (D-2415), and the site's stylesheets and scripts, which `fortis doc` copies into a package's pages (X-1411)
        self.assertEqual(sorted(k for k in kept if k.startswith(("docs", ".git", "acceptance"))), ["docs/agent", "docs/site"])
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


class Publish(unittest.TestCase):
    COMMIT, OTHER = "a" * 40, "b" * 40
    ALL = ["r/o/fortis:1.0.2-amd64", "r/o/fortis:1.0.2-arm64", "r/o/fortis-runtime:1.0.2-amd64", "r/o/fortis-runtime:1.0.2-arm64", "r/o/fortis:1.0.2", "r/o/fortis-runtime:1.0.2"]

    def publish(self, registry=(), local=("amd64", "arm64"), wrong=False, refuse=None, down=False, version="1.0.2", of=COMMIT, saved=COMMIT, pushed_of=COMMIT):
        """Run the script with a registry that has `registry`, each labelled `pushed_of`: its status and what it pushed."""
        there, pushed = set(registry), []

        def docker(*args, timeout=1800, check=True):
            code, out, err = 0, "", ""
            if args[:4] == ("buildx", "imagetools", "inspect", "--format"):
                config = {"architecture": "x", "config": {"Env": [], **({"Labels": {publish.REVISION: pushed_of}} if pushed_of else {})}}
                out = json.dumps({"linux/amd64": config} if args[5].endswith("amd64") else config)      # both forms that buildx gives
            elif args[:3] == ("buildx", "imagetools", "inspect"):
                code, err = (1, "error: 503 Service Unavailable") if down else (0, "") if args[3] in there else (1, f"ERROR: {args[3]}: not found")
            elif args[:3] == ("buildx", "imagetools", "create"):
                self.assertLessEqual(set(args[5:]), there)
                pushed.append(args[4])
                there.add(args[4])
            elif args[:2] == ("image", "inspect"):
                arch = args[4].rsplit("-", 1)[1]
                out = f"linux/{'amd64' if wrong else arch} {saved}\n" if arch in local else ""
            elif args[0] == "push":
                if args[2] == refuse:
                    code = 1
                else:
                    self.assertNotIn(args[2], there)
                    pushed.append(args[2])
                    there.add(args[2])
            if check and code:
                raise SystemExit(f"docker {args}")
            return subprocess.CompletedProcess(args, code, out, err)
        with mock.patch.object(publish, "docker", docker), contextlib.redirect_stdout(io.StringIO()):
            try:
                code = publish.main([version, "--revision", of, "--to", "r/o", "a.tar.gz", "b.tar.gz"])
            except SystemExit as e:
                code = e.code
        return code, pushed

    def test_one_tag_for_both_after_all_four_images(self):
        self.assertEqual(self.publish(), (0, self.ALL))

    def test_nothing_is_pushed_unless_both_architectures_passed_at_the_commit(self):
        for options in ({"local": ("amd64",)}, {"local": ()}, {"wrong": True}, {"down": True}, {"version": "1.0.2-rc.1"}, {"saved": self.OTHER}, {"saved": ""}, {"of": "v1.0.2"}):
            with self.subTest(options):
                code, pushed = self.publish(**options)
                self.assertEqual(pushed, [])
                self.assertNotEqual(code, 0)

    def test_what_exists_stays_and_a_run_that_stopped_goes_on(self):
        self.assertEqual(self.publish(registry=self.ALL), (0, []))
        code, pushed = self.publish(refuse=self.ALL[2])
        self.assertEqual(pushed, self.ALL[:2])
        self.assertNotEqual(code, 0)
        self.assertEqual(self.publish(registry=self.ALL[:2]), (0, self.ALL[2:]))
        self.assertEqual(self.publish(registry=self.ALL[:2] + self.ALL[4:5]), (0, self.ALL[2:4] + self.ALL[5:]))

    def test_an_image_of_another_commit_is_not_taken_for_this_one(self):
        for there in (self.ALL[:1], self.ALL[3:4]):
            for label in (self.OTHER, None):
                with self.subTest(there, label=label):
                    code, pushed = self.publish(registry=there, pushed_of=label)
                    self.assertEqual(pushed, [])
                    self.assertIn("nothing is pushed", str(code))


if __name__ == "__main__":
    unittest.main()
