"""v0.2.0-rc.2 runtime fixes (D-921, D-930, D-931, D-938): the definitional interpreter runs each shared program,
behind the reference checker and with the program's representation facts, as the VM and native code do."""
import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch
from support import table_tests
from runtime_edges.context import SYNTAX, LIBRARY
from checker.check import check_tree
from interpreter.type_facts import optional_actions, array_sizes
from interpreter.eval import Interpreter
from lexer import lex


def check(test, data, expect):
    from checker import check as checked
    # Every row shares one file name: drop the previous row's recorded receiver facts.
    checked.CONVERSIONS.pop(os.path.abspath('rc1.ft'), None)
    module = SYNTAX.parse(lex(data['source']), 'module')
    test.assertEqual(check_tree(LIBRARY, module, 'rc1.ft'), [])
    entry = SimpleNamespace(tree=module, key=None, optional_actions=optional_actions(module, LIBRARY, 'rc1.ft'),
                            array_sizes=array_sizes(module, LIBRARY, 'rc1.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(data['source'], 'rc1.ft', linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)


class V020Rc2G1(unittest.TestCase):
    pass


table_tests(V020Rc2G1, "runtime/v020_rc2_g1.json", check)
