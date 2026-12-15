"""The module that writes a name decides what it means (LR 4.3), in programs of several modules on the interpreter: the
packages step checks these fixtures and does not run them (D-2292, D-2359, D-2365, D-2367). The VM's twin is
compiler/crates/fortis-vm/tests/package_names.rs."""
import contextlib
import io
import json
import runpy
import unittest

from support import ROOT


class PackageNames(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.command = runpy.run_path(str(ROOT / "bin/fortis"))

    def run_package(self, name):
        package = ROOT / "conformance" / "packages" / name
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            status = self.command["main"](["run", str(package)])
        expected = json.loads((package / "expect.json").read_text(encoding="utf-8"))["expected"]
        self.assertEqual(out.getvalue().rstrip("\n").replace("\n", "|"), expected)
        self.assertIn(status, (0, None))

    def test_a_name_means_what_its_module_wrote(self):
        self.run_package("exec.writernames")

    def test_a_bare_variant_is_its_declared_enum_s(self):
        self.run_package("exec.enumowner")


if __name__ == "__main__":
    unittest.main()
