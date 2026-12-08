import subprocess
import sys
import tomllib
import unittest
from support import ROOT

class Version(unittest.TestCase):
    def test_cli_version_matches_workspace(self):
        version = tomllib.loads((ROOT / "compiler/Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
        result = subprocess.run([sys.executable, str(ROOT / "bin/fortis"), "--version"], capture_output=True, text=True, timeout=60, encoding="utf-8")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, f"fortis {version}\n")
        self.assertEqual(result.stderr, "")
