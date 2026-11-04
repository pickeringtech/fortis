"""D-902: `sleep` on a `Shared[Clock]` suspends on the interpreter as on the VM and natively (7.8)."""
import unittest
from types import SimpleNamespace
from unittest.mock import patch
from support import table_tests
from evaluation.context import Syntax
from interpreter.eval import Interpreter
from interpreter.type_facts import array_sizes
from lexer import lex
import names

SYNTAX = Syntax()
LIBRARY = names.Library(SYNTAX)


def check(test, data, expect):
    module = SYNTAX.parse(lex(data['source']), 'module')
    entry = SimpleNamespace(tree=module, key=None, array_sizes=array_sizes(module, LIBRARY, 'shared_clock.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(data['source'], 'shared_clock.ft', linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)


class SharedClock(unittest.TestCase):
    pass


table_tests(SharedClock, "runtime/shared_clock.json", check)
