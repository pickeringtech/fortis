"""X-811: invocation claims cannot hide owned environment destruction."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class CallableCleanup(unittest.TestCase):
    pass
table_tests(CallableCleanup, "effects/callable_cleanup.json", check)

from support import forall
from checker.effects import Summary
from checker.futures import Deferred, join, facts, parameter_type, bind_parameters
from checker.types import FnT, Named, OptionalT, TupleT


def destruction(bits):
    effects = Summary()
    for i, effect in enumerate(('alloc', 'io', 'mutate', 'nondet', 'block')):
        if bits & (1 << i): effects.add(effect)
    return Deferred(Summary(), effects)


class CallableAlgebra(unittest.TestCase):
    @forall(lambda rng: [rng.randrange(32) for _ in range(3)], cases=200, seed=811)
    def test_environment_join_and_identity(self, bits):
        a, b, c = map(destruction, bits)
        key = lambda x: x.destroy.semantic_key()
        self.assertEqual(key(join(a, a)), key(a))
        self.assertEqual(key(join(a, b)), key(join(b, a)))
        self.assertEqual(key(join(join(a, b), c)), key(join(a, join(b, c))))
        plain = FnT((), Named('Void'), modifiers=('pure', 'noalloc'))
        carried = FnT((), Named('Void'), modifiers=('pure', 'noalloc'), deferred=a)
        self.assertEqual(plain, carried)
        self.assertEqual(hash(plain), hash(carried))
        self.assertEqual(repr(plain), repr(carried))
        self.assertNotEqual(facts(plain), facts(carried))

    def test_only_value_environment_is_parameterised(self):
        value = FnT((Named('Future', (Named('Int'),)),), FnT((), Named('Void')))
        value = TupleT((OptionalT(value),))
        symbolic = parameter_type(value, 'work')
        mapping = {}
        bind_parameters(symbolic, 'work', mapping)
        self.assertEqual(set(mapping), {'$callable:work.0.inner'})
        parameter, callback = next(iter(mapping.items()))
        self.assertFalse(callback.deferred.poll.terms)
        self.assertEqual(callback.deferred.destroy.terms, {(parameter, 'destroy'): {}})
        self.assertIsNone(callback.params[0].deferred)
        self.assertIsNone(callback.ret.deferred)
