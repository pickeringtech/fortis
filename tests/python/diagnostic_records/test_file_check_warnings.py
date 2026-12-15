"""D-2362: a warning on a package's manifest or lockfile judges no module. A lockfile that pins another compiler of its
compatibility set warns on every check (X-1326), and `fortis check FILE` still type-checks the module (fortisc's
tests/workspace.rs holds the production command, the language server and the agent protocol to the same)."""
import contextlib
import io
import json
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from support import ROOT
import diagnostics
import package_lock

_loader = SourceFileLoader("fortis_file_check_cli", str(ROOT / "bin" / "fortis"))
CLI = module_from_spec(spec_from_loader(_loader.name, _loader))
_loader.exec_module(CLI)


class FileCheckWarnings(unittest.TestCase):
    def check(self, source):
        with tempfile.TemporaryDirectory() as folder:
            shop = Path(folder) / "shop"
            (shop / "src").mkdir(parents=True)
            (shop / "project.yaml").write_text("name: shop\nversion: 1.0.0\nentry: main\n", encoding="utf-8", newline="")
            (shop / "src/main.ft").write_text(source, encoding="utf-8", newline="")
            warning = diagnostics.make("E-NAM-021", "another compiler", "PROG-ARC-04", str(shop / "fortis.lock"), 1, 1,
                                       {"name": "the compiler", "candidates": []}, severity="warning")
            out = io.StringIO()
            with mock.patch.object(package_lock, "load_records", lambda *_: [warning]), contextlib.redirect_stdout(out):
                status = CLI.main(["check", "--format", "json", str(shop / "src/main.ft")])
        return [json.loads(line)["code"] for line in out.getvalue().splitlines() if line.startswith("{")], status

    def test_a_wrong_module_is_refused_beside_the_warning(self):
        self.assertEqual(self.check('func main() {\n  let n: Int = "a"\n}\n'), (["E-NAM-021", "E-TYP-040"], 1))

    def test_effects_leaves_the_warning_to_the_next_command(self):
        # `effects` leaves the pins out of what it reads; on two threads its tests and these share a process
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(CLI.main(["effects", str(ROOT / "examples" / "01_hello.ft")]), 0)
        self.assertEqual(self.check("func main() {\n}\n"), (["E-NAM-021"], 0))

    def test_a_right_module_has_the_warning_alone(self):
        self.assertEqual(self.check("func main() {\n}\n"), (["E-NAM-021"], 0))


if __name__ == "__main__":
    unittest.main()
