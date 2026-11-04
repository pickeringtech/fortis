"""D-898: each package target's records are those of checking it alone, a dependency's unused-import warning included
(tests/cases/names/batch_lints.json, shared with compiler/crates/fortisc/tests/batch_lints.rs)."""
import json
import unittest
from support import ROOT
import names, parser, resolve
from checker import check

REC = parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf"))


class BatchLints(unittest.TestCase):
    def test_dependency_warning_in_every_target(self):
        for case in json.loads((ROOT / "tests/cases/names/batch_lints.json").read_text()):
            for target in case["input"]["targets"]:
                full = ROOT / target
                ps = resolve.PackageSet(str(full), str(full.parent), REC)
                records = names.with_import_lints(False, lambda: check.check_package(ps))
                got = sorted([r["code"], str((ROOT / r["file"]).resolve().relative_to(ROOT)), r["line"]] for r in records)
                self.assertEqual(got, sorted(case["expect"][target]), target)
