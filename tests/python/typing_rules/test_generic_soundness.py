"""X-750..752: rigid types and async implementation compatibility."""
import unittest
from support import table_tests
from typing_rules.test_rules import assignment
from mopup.test_checker import check
class Rigid(unittest.TestCase): pass
class GenericSoundness(unittest.TestCase): pass
table_tests(Rigid, "types/rigid.json", assignment)
table_tests(GenericSoundness, "types/generic_soundness.json", check)

from support import forall
from checker.literals import assignable
from typing_rules.test_rules import typ

def generated(rng, depth=3):
    if depth == 0 or rng.randrange(3) == 0:
        return rng.choice(['Int', 'Bool', ['param', 'T'], ['param', 'U']])
    inner = generated(rng, depth - 1)
    return rng.choice([['opt', inner], ['named', 'List', inner], ['tuple', inner, 'Bool'],
                       ['record', ['value', inner]], ['fn', [inner], inner, ['async']]])

class RigidProperties(unittest.TestCase):
    @forall(lambda rng: (generated(rng), generated(rng)), cases=512, seed=750)
    def test_reflexivity_and_decidability(self, pair):
        have, want = map(typ, pair)
        self.assertIs(assignable(None, have, have)[0], True)
        self.assertIsNotNone(assignable(None, have, want)[0])
