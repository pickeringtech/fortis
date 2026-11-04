import unittest
from support import table_tests, forall
from interpreter.intrinsics import METHODS

class SplitOnce(unittest.TestCase):
    @forall(lambda rng: (''.join(rng.choice('abé,') for _ in range(rng.randint(0,30))), ','))
    def test_reconstruct(self, case):
        text, delimiter = case
        result = METHODS['String', 'splitOnce'](None, text, [delimiter])
        if result is not None:
            self.assertEqual(result[0] + delimiter + result[1], text)
            self.assertNotIn(delimiter, result[0])

def check(test, data, expect):
    for receiver in ('String', 'StringView'):
        actual = METHODS[receiver, 'splitOnce'](None, data['text'], [data['delimiter']])
        test.assertEqual(list(actual) if actual is not None else None, expect)

table_tests(SplitOnce, 'text/split_once.json', check)
