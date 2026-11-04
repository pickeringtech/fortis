"""X-761, LR 11.4: actual observation lowering is allocating."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
import lexer
from checker import plans


def check(test, data, expect):
    if 'package' in data:
        from pathlib import Path
        from support import ROOT
        from checker.check import check_package_set_plans
        import resolve
        root = ROOT / data['package']
        ps = resolve.PackageSet(str(root), str(root.parent), LIB.rec)
        test.assertFalse(ps.records, ps.records)
        records = check_package_set_plans(ps)
    else:
        tree = LIB.rec.parse(lexer.lex(data['source']), 'module')
        records = plans.check(LIB, tree, 'policy.ft')
    test.assertEqual([r['code'] for r in records], expect['codes'], records)
    for record in records:
        test.assertEqual(record['line'], expect['line'])
        test.assertIn('observation frame', record['message'])
        test.assertIn('drop `noalloc`', record['message'])


class Plans(unittest.TestCase): pass
table_tests(Plans, 'effects/observation_plans.json', check)
