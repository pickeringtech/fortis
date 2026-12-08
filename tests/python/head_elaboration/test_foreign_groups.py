"""D-1133: the head's route groups are expanded in whatever module declares them, so their conflicts and callers are
checked like the head's own; D-1134: a package module's records are mapped back through its head's elaboration by
the file's absolute path, wherever the check runs. The package fixture conformance/packages/bad.app.foreign.groups
holds both checkers to the same records (frontend_check.py)."""
import os
import tempfile
import unittest
from types import SimpleNamespace

from support import ROOT
from checker import check  # noqa: F401  (puts conformance/tools on the path, as the checker reads elaborated modules)
import elaboration


class ForeignGroups(unittest.TestCase):
    def test_report_maps_a_module_outside_the_repository(self):
        # a package outside the repository: its records name the file as the caller spelt it, here absolute
        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "main.ft")
            module = SimpleNamespace(file=src, di_records=[], origins=[9, 10, 11, 12, 1, 2, 3], source_lines=7)
            out = elaboration.report([{"code": "E-HTTP-001", "file": src, "line": 7, "column": 5}], [module])
        self.assertEqual(out[0]["line"], 3)

    def test_report_leaves_a_module_without_origins(self):
        module = SimpleNamespace(file=os.path.join(str(ROOT), "x.ft"), di_records=[], origins=None, source_lines=3)
        out = elaboration.report([{"code": "E-TYP-040", "file": "x.ft", "line": 2, "column": 1}], [module])
        self.assertEqual(out[0]["line"], 2)


if __name__ == "__main__":
    unittest.main()
