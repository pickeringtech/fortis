"""The docpages gate step (conformance/tools/docpages_check.py; X-1411): its checks pass on pages made from a model, and each
fails when the pages or the command's output lack what it checks. fortis doc and fortisc are given here: the model is
tests/cases/docpages/shop.jsonl."""
import json
import os
import subprocess
import tempfile
import unittest
from unittest import mock

from support import ROOT
import docpages
import docpages_check

MODEL = (ROOT / "tests" / "cases" / "docpages" / "shop.jsonl").read_text(encoding="utf-8")


class Judge(unittest.TestCase):
    def setUp(self):
        (ROOT / "build").mkdir(exist_ok=True)
        self.folder = tempfile.TemporaryDirectory(dir=ROOT / "build")
        self.addCleanup(self.folder.cleanup)
        self.out = os.path.relpath(os.path.join(self.folder.name, "doc"), ROOT)

    def judge(self, records=(), after=None):
        """The checks, with `fortis doc` writing the shop's pages (then AFTER changing them) and printing RECORDS."""
        def run(command):
            if command[0] == docpages_check.FORTISC:
                return subprocess.CompletedProcess(command, 0, MODEL, "")
            model = docpages.read_model(MODEL.split("\n"))
            pages = docpages.write(model, os.path.join(ROOT, self.out))
            if after:
                after(os.path.join(ROOT, self.out))
            lines = [json.dumps(r) for r in records] + [json.dumps({"kind": "doc-summary", "pages": pages, "warnings": len(records)})]
            return subprocess.CompletedProcess(command, 0, "\n".join(lines) + "\n", "")
        with mock.patch.object(docpages_check, "run", side_effect=run):
            return {name: ok for name, ok, _ in docpages_check.judge("shop", self.out)}

    def test_pages_made_from_the_model_pass(self):
        checks = self.judge()
        self.assertTrue(all(checks.values()), [n for n, ok in checks.items() if not ok])
        self.assertGreaterEqual(len(checks), 9)

    def test_an_e_doc_record_fails(self):
        record = {"file": "src/orders.ft", "line": 1, "column": 1, "code": "E-DOC-001", "message": "`X` names nothing", "severity": "warning"}
        checks = self.judge([record])
        self.assertFalse(checks["no E-DOC record at the baseline level"])

    def test_a_missing_page_or_entry_fails(self):
        checks = self.judge(after=lambda out: os.remove(os.path.join(out, "shop.errors.html")))
        self.assertFalse(checks["every module has its page, and every entry its section"])
        self.assertFalse([ok for n, ok in checks.items() if n.startswith("every link")][0])

    def test_a_missing_example_or_row_fails(self):
        def cut(out):
            for name, old in (("shop.orders.html", "<span>Example: two lines</span>"), ("agent.md", "`export pure func linePrice")):
                path = os.path.join(out, name)
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                with open(path, "w", encoding="utf-8", newline="") as f:
                    f.write(text.replace(old, "removed"))
        checks = self.judge(after=cut)
        self.assertFalse(checks["every attached example is shown under its entry"])
        self.assertFalse(checks["agent.md has every module and every entry"])


if __name__ == "__main__":
    unittest.main()
