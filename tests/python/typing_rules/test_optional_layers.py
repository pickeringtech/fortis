"""LR 6.8: one null test proves one optional layer, shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check

class OptionalLayers(unittest.TestCase):
    pass

table_tests(OptionalLayers, "types/optional_layers.json", check)

from support import forall
from checker.intervals import Facts

class PresenceFacts(unittest.TestCase):
    @forall(lambda rng: (rng.randint(0, 16), rng.randint(0, 16)), cases=200, seed=801)
    def test_join_retains_only_common_proven_layers(self, depths):
        a, b = depths
        left = Facts(present={'x': a})
        right = Facts(present={'x': b})
        self.assertEqual(left.join(right).present.get('x', 0), min(a, b))
        self.assertEqual(left.join(right), right.join(left))
        joined = left.join(right)
        joined.invalidate('x')
        self.assertFalse(joined.present)

    def test_narrowing_retains_inner_loan_identity(self):
        from checker.typer import Typer
        from checker.types import OptionalT, LoanT, STRING
        typer = object.__new__(Typer)
        typer.facts = Facts(present={'x': 1})
        payload = LoanT(STRING, 'alias', 'xs')
        self.assertEqual(typer.fact_type('x', OptionalT(payload)), payload)
