"""D-668: source identities survive a caller's working directory."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from support import ROOT
from runtime_edges.context import SYNTAX
from checker import check
from interpreter.link import link
from interpreter.eval import Interpreter
import resolve


class PackageFactsB2(unittest.TestCase):
    def test_conversion_facts_are_absolute_outside_checkout(self):
        package = ROOT / 'conformance/packages/exec.b2.cwd'
        old = Path.cwd()
        with tempfile.TemporaryDirectory() as work:
            try:
                os.chdir(work)
                ps = resolve.PackageSet(str(package), str(package.parent), SYNTAX)
                self.assertEqual([r for r in ps.run() if r.get('code')], [])
                self.assertEqual(check.check_package_set(ps), [])
                linked, entry = link(ps, SYNTAX, 'main')
                self.assertIn(str(package / 'src/main.ft'), check.CONVERSIONS)
                with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
                    runtime = Interpreter('', entry.file, linked=(linked, entry))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual(runtime.out, ['2'])
            finally:
                os.chdir(old)
