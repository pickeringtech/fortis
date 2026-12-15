"""website/server (X-1366): the program that serves the website passes its own tests, over a small site in
place of the built one, which is not in the repository; and the commands website/README.md gives name what it is made of."""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

from support import ROOT

SERVER = ROOT / "website" / "server"
PAGES = {"index.html": "<h1>Fortis</h1>\n", "docs/index.html": "<h1>Documentation</h1>\n", "robots.txt": "User-agent: *\n", "sitemap.xml": "<urlset/>\n",
         "docs/library/fortis/host.ft": "func published() Int => 1\n"}


class SiteServerTests(unittest.TestCase):
    def test_the_server_passes_its_tests_over_a_small_site(self):
        with tempfile.TemporaryDirectory(prefix="fortis-website-") as base:
            package = os.path.join(base, "website")
            shutil.copytree(SERVER, package, ignore=shutil.ignore_patterns("public", ".fortis"))
            for path, text in PAGES.items():
                at = os.path.join(package, "public", *path.split("/"))
                os.makedirs(os.path.dirname(at), exist_ok=True)
                with open(at, "w", encoding="utf-8", newline="") as f:
                    f.write(text)
            done = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "test", "--format", "text", package], capture_output=True, encoding="utf-8", timeout=120)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn("4 passed, 0 failed", done.stdout)
        self.assertNotIn("E-NAM-008", done.stdout)

    def test_the_readme_and_the_package_agree(self):
        readme = (ROOT / "website" / "README.md").read_text(encoding="utf-8")
        source = (SERVER / "src" / "main.ft").read_text(encoding="utf-8")
        self.assertIn("cp -R website/dist website/server/public", readme)
        self.assertIn('files: "public"', source)
        self.assertIn("website/server/public/", (ROOT / ".gitignore").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
