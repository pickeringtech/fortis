"""X-754: aggregate loans, deferred loans, Void inference and valid marker hints."""
import support
import unittest
from support import table_tests
from ownership.test_loans import typer, typ, codes
from lexer import Token
from mopup.test_checker import check

class AggregateTargets(unittest.TestCase): pass
class G2Rules(unittest.TestCase): pass

def target(test, data, expected):
    t = typer()
    t.loan_into_owned(typ(data['have']), typ(data['want']) if data['want'] is not None else None, Token('LOWER', 'value', 1, 1), 'value')
    test.assertEqual(codes(t), expected)

def rule(test, data, expected):
    check(test, data, expected)
    if 'message' in expected:
        from mopup.test_checker import LIB, check_source
        records = check_source(LIB, data['source'], "mopup.ft")
        test.assertFalse(any('copy parse' in r['message'] for r in records))

table_tests(AggregateTargets, 'ownership/aggregate_targets.json', target)
table_tests(G2Rules, 'ownership/g2_rules.json', rule)

from support import forall
from checker.types import Named, LoanT, OptionalT, TupleT, RecordT

class AggregateProperties(unittest.TestCase):
    @forall(lambda rng: [rng.randrange(3) for _ in range(rng.randrange(1, 9))], cases=128, seed=754)
    def test_wrappers_preserve_constituent_ownership(self, wrappers):
        have = LoanT(Named('String'), 'alias', 'xs')
        owned = Named('String')
        for shape in wrappers:
            wrap = (lambda t: OptionalT(t)) if shape == 0 else (lambda t: TupleT((Named('Int'), t))) if shape == 1 else (lambda t: RecordT((('value', t),)))
            have, owned = wrap(have), wrap(owned)
        for want, expected in ((have, []), (owned, ['E-OWN-001'])):
            t = typer()
            t.loan_into_owned(have, want, Token('LOWER', 'value', 1, 1), 'value')
            self.assertEqual(codes(t), expected)
