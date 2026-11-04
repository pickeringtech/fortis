"""Nested outcome layers agree with the shared MIR/VM/native cases (D-750)."""
import unittest
from support import table_tests
from runtime_edges.test_function_values import check

class BackendsB2(unittest.TestCase):
    pass

table_tests(BackendsB2, "runtime/backends_b2.json", check)

from support import forall
from interpreter.values import Failure, OutcomeSuccess, outcome_success, outcome_value
from evaluation.context import evaluator
from lexer import Token

class OutcomeLayers(unittest.TestCase):
    @forall(lambda rng: rng.randint(1, 64), cases=200, seed=793)
    def test_success_layers_preserve_inner_failure(self, depth):
        failure = Failure('b2.bad')
        value = failure
        for _ in range(depth):
            value = outcome_success(value)
        for _ in range(depth):
            self.assertIsInstance(value, OutcomeSuccess)
            self.assertNotIsInstance(value, Failure)
            value = outcome_value(value)
        self.assertIs(value, failure)

    def test_implied_consumption_removes_one_success_layer(self):
        runtime = evaluator()
        runtime.implied = {(1, 1)}
        failure = Failure('b2.bad')
        self.assertIs(runtime.implied_fail(outcome_success(failure), Token('LOWER', 'call', 1, 1)), failure)

    def test_collect_unwraps_one_success_layer(self):
        from interpreter.intrinsics import outcome_collect
        from interpreter.values import ListVal
        failure = Failure('b2.bad')
        result = outcome_collect(None, [ListVal([outcome_success(failure)])])
        self.assertIsInstance(result, ListVal)
        self.assertIs(result.items[0], failure)

    def test_collect_preserves_outer_failure(self):
        from interpreter.intrinsics import outcome_collect
        from interpreter.values import ListVal
        failure = Failure('b2.bad')
        self.assertIs(outcome_collect(None, [ListVal([outcome_success(failure), failure])]), failure)

    def test_only_current_statement_owns_its_temporary(self):
        from interpreter.values import ListVal
        runtime = evaluator()
        value = ListVal([1, 9])
        runtime.temps.extend([{id(value): value}, {}])
        self.assertFalse(runtime._statement_temp(value))
        runtime.temps[-1][id(value)] = value
        self.assertTrue(runtime._statement_temp(value))
