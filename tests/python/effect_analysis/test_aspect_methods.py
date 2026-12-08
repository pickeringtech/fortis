import support
import unittest
from support import table_tests
from mopup.test_checker import check
class Methods(unittest.TestCase): pass
table_tests(Methods, "effects/aspect_methods.json", check)

class ImportedHooks(unittest.TestCase):
    def test_private_helper_arguments_use_the_aspects_scope(self):
        from support import ROOT
        from runtime_edges.context import SYNTAX
        from checker import check as checker
        import resolve
        package = ROOT / 'conformance/packages/hook.method.lexical'
        ps = resolve.PackageSet(str(package), str(package.parent), SYNTAX)
        self.assertEqual([r for r in ps.run() if r.get('severity') == 'error'], [])
        records = checker.check_package_set(ps)
        self.assertEqual({r['code'] for r in records if r.get('severity') == 'error'}, {'E-TYP-040'})
