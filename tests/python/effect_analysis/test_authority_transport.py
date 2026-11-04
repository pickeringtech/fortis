import unittest
from support import table_tests
from effect_analysis.test_core import check
class Cases(unittest.TestCase):
    pass
table_tests(Cases, "effects/authority_transport.json", check)

from checker.effects import Summary
from copy import deepcopy

def permissions(test, data, expect):
    a, b, c = [Summary(authorities=set(p['exact']), authority_exclusions=None if p['except'] is None else set(p['except'])) for p in data]
    def join(a, b):
        result = deepcopy(a)
        result.imports(b)
        return result
    key = lambda s: s.semantic_key()
    test.assertEqual(key(join(a, a)), key(a))
    test.assertEqual(key(join(a, b)), key(join(b, a)))
    result = join(join(a, b), c)
    test.assertEqual(key(result), key(join(a, join(b, c))))
    test.assertEqual([result.may_use_authority(f'A{n}') for n in range(9)], expect)

class PermissionLaws(unittest.TestCase):
    pass
table_tests(PermissionLaws, 'effects/authority_permissions.json', permissions)
