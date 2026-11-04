"""Text parsing and range validation preserve failure identity."""
import unittest
from support import table_tests, forall
from interpreter.eval import Interpreter, Env
from interpreter.values import Failure
from lexer import lex

RUNTIME = Interpreter('func main() {}', 'reading.ft')
def check(test, data, expect):
    node = RUNTIME.rec.parse(lex('text as Int<1..9>'), 'asExpr')
    env = Env(RUNTIME.globals)
    env.declare('text', data['text'])
    # The checker records the intrinsic identity at the as token.
    from checker import check as facts
    import os
    facts.CONVERSIONS[os.path.abspath(RUNTIME.file)] = {(1, 6): {'kind': 'parse_refined', 'from': 'StringView', 'to': 'Int<1..9>', 'fallible': True}}
    value = RUNTIME.eval(node, env)
    test.assertEqual(value.code if isinstance(value, Failure) else str(value), expect)

class Reading(unittest.TestCase):
    @forall(lambda rng: rng.randint(-100,100))
    def test_parse_then_validate(self, n):
        check(self, {'text': str(n)}, str(n) if 1 <= n <= 9 else 'refinement.out_of_range')

table_tests(Reading, 'runtime/reading.json', check)
