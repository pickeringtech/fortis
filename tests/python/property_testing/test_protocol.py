import support
import unittest
from support import table_tests, forall
from interpreter import testing_protocol as p


def check(test, x, expect):
    d = x['domain']
    if x['op'] == 'generate':
        actual = p.generate(d, p.Rng(x['seed']))
    elif x['op'] == 'shrink':
        actual = p.shrinks(d, x['value'])
    else:
        actual = p.valid(d, x['value'])
    assert actual == expect, (actual, expect)


class Protocol(unittest.TestCase):
    def test_splitmix_vector(self):
        self.assertEqual(p.Rng(0).next(), 0xe220a8397b1dcdaf)

    @forall(lambda r: (r.randrange(2**64), r.randint(-1000, 0), r.randint(1, 1000)))
    def test_generation_and_shrinks_stay_in_domain(self, case):
        seed, lo, hi = case
        d = {'kind': 'int', 'lo': str(lo), 'hi': str(hi)}
        v = p.generate(d, p.Rng(seed))
        self.assertTrue(p.valid(d, v))
        for c in p.shrinks(d, v):
            self.assertTrue(p.valid(d, c))
            self.assertLess(abs(c), abs(v))

    def test_shrinking_retains_failure_site(self):
        d = {'kind': 'record', 'fields': [['n', {'kind': 'int', 'lo': '0', 'hi': '100'}]]}
        def run(v):
            return ('fail', {'line': 2, 'column': 10 if v['n'] < 10 else 30, 'actual': str(v['n']), 'expected': 'false'})
        result = p.minimise(d, {'n': 77}, run, 2000)
        self.assertEqual(result['minimal'], {'n': 10})
        self.assertFalse(result['budget_ended'])

    def test_shrinking_retains_failure_code(self):
        d = {'kind': 'int', 'lo': '1', 'hi': '20'}
        def run(v):
            if v < 5:
                return ('fail', {'line': 20, 'column': 10, 'actual': 'failure demo.low'})
            return ('fail', {'line': 20, 'column': 10, 'actual': 'failure demo.high'}) if v > 10 else ('pass', {})
        self.assertEqual(p.minimise(d, 16, run, 100)['minimal'], 11)

    def test_zero_budget_is_reported(self):
        d = {'kind': 'int', 'lo': '0', 'hi': '100'}
        result = p.minimise(d, 77, lambda _: ('fail', {'line': 1}), 0)
        self.assertTrue(result['budget_ended'])
        self.assertEqual(result['minimal'], 77)


table_tests(Protocol, 'testing/protocol.json', check)

class SizeBudget(unittest.TestCase):
    def test_generation_never_exceeds_budget(self):
        d = {'kind': 'list', 'lo': 0, 'hi': 4096,
             'item': {'kind': 'list', 'lo': 0, 'hi': 4096, 'item': {'kind': 'bool'}}}
        for seed in range(30):
            value = p.generate(d, p.Rng(seed), budget=12)
            self.assertLessEqual(p.value_size(d, value), 12)
            self.assertTrue(p.valid(d, value))

    def test_required_product_exceeding_budget_is_diagnosed(self):
        d = {'kind': 'list', 'lo': 4096, 'hi': 4096,
             'item': {'kind': 'list', 'lo': 4096, 'hi': 4096, 'item': {'kind': 'bool'}}}
        with self.assertRaisesRegex(ValueError, 'E-TST-001'):
            p.generate(d, p.Rng(0))

    def test_large_fixed_collection_stops_at_the_trial_budget(self):
        d = {'kind': 'list', 'lo': 4096, 'hi': 4096, 'item': {'kind': 'bool'}}
        value = [True] * 4096
        self.assertEqual(next(p.iter_shrinks(d, value)), [False] + value[1:])
        result = p.minimise(d, value, lambda _: ('fail', {'line': 1}), 1)
        self.assertEqual(result['attempts'], 1)
        self.assertTrue(result['budget_ended'])
        self.assertEqual(result['minimal'], [False] + value[1:])
