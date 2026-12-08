"""LR 6.7 and 8.1: constructor facts and callable runtime regressions."""
import unittest
import os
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
    from checker.check import check_tree
    records = check_tree(LIBRARY, module, 'rc1.ft')
    test.assertEqual(records, [])
    entry = SimpleNamespace(tree=module, key=None,
                            array_sizes=array_sizes(module, LIBRARY, 'rc1.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(data['source'], 'rc1.ft', linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)


class FailureSets(unittest.TestCase): pass
table_tests(FailureSets, "runtime/failure_sets.json", check)
