"""v0.7 R2/R3: complete task environments and cancellation summaries."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class Concurrency(unittest.TestCase): pass
table_tests(Concurrency, "effects/concurrency.json", check)

class CancellationFacts(unittest.TestCase):
    def test_summary_import_and_fixed_point_key(self):
        from checker.effects import Summary
        from checker.types import Named, TypeParam
        a, b = Summary(), Summary(cancels=True)
        b.cancel_params.add('$callable:work')
        b.cancel_guards.add((Named('List', (TypeParam('T'),)), False, frozenset({'$callable:work'})))
        before = a.semantic_key()
        a.imports(b)
        self.assertNotEqual(before, a.semantic_key())
        self.assertEqual(a.semantic_key(), b.semantic_key())
        a.imports(b)
        self.assertEqual(a.semantic_key(), b.semantic_key())

    def test_environment_join_needs_both_proofs(self):
        from checker.effects import Summary
        from checker.futures import Deferred, join, facts
        from checker.types import Named
        safe = Deferred(Summary(), Summary(), True)
        unknown = Deferred(Summary(), Summary())
        self.assertTrue(join(safe, safe).pool_safe)
        self.assertFalse(join(safe, unknown).pool_safe)
        self.assertNotEqual(facts(Named('Future', deferred=safe)), facts(Named('Future', deferred=unknown)))

    def test_parameter_proofs_wait_on_their_arguments(self):
        # D-1612: a parameter's value is pool-safe pending its argument; a join keeps every parameter it waits on
        from checker.effects import Summary
        from checker.futures import Deferred, join, facts, parameter_type
        from checker.types import FnT, Named
        from checker.typer import Typer
        work = parameter_type(FnT((), Named('Int'), 'fn once'), 'work')
        self.assertTrue(work.deferred.pool_safe)
        self.assertEqual(work.deferred.pool_params, frozenset({'$callable:work'}))
        self.assertEqual(Typer.env_proof(work), frozenset({'$callable:work'}))
        other = Deferred(Summary(), Summary(), True, frozenset({'$callable:other'}))
        both = join(work.deferred, other)
        self.assertTrue(both.pool_safe)
        self.assertEqual(both.pool_params, frozenset({'$callable:work', '$callable:other'}))
        self.assertFalse(join(both, Deferred(Summary(), Summary())).pool_safe)
        self.assertNotEqual(facts(Named('Future', deferred=both)), facts(Named('Future', deferred=Deferred(Summary(), Summary(), True))))
        self.assertIsNone(Typer.env_proof(FnT((), Named('Int'), 'fn mut', deferred=Deferred(Summary(), Summary(), True))))
        self.assertEqual(Typer.env_proof(FnT((), Named('Int'), 'fn once', deferred=Deferred(Summary(), Summary(), True))), frozenset())

    def test_generated_cancellation_shape_round_trip(self):
        from checker.effects import cancellation_type
        from checker.parametric import cancellation_type as encode
        shapes = [['parameter', 'T'], ['named', 'List', [['parameter', 'T']], ''],
                  ['optional', ['parameter', 'T']], ['tuple', [['parameter', 'T']]],
                  ['record', [['work', ['parameter', 'T']]]]]
        for shape in shapes:
            self.assertEqual(encode(cancellation_type(shape)), shape)
