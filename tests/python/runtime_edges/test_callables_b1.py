"""B1 callable dispatch regressions shared with the native and VM builders."""
import unittest
from support import table_tests
from runtime_edges.test_function_values import check as check_value
from runtime_edges.test_function_values import SYNTAX, LIBRARY
from interpreter.eval import Interpreter
from interpreter.type_facts import array_sizes
from lexer import lex
from types import SimpleNamespace
from unittest.mock import patch


def check(test, data, expect):
    if "reports" not in data:
        return check_value(test, data, expect)
    module = SYNTAX.parse(lex(data["source"]), "module")
    entry = SimpleNamespace(tree=module, key=None, array_sizes=array_sizes(module, LIBRARY, "b1.ft"))
    with patch("interpreter.eval.fparser.load_grammar", return_value=SYNTAX):
        runtime = Interpreter(data["source"], "b1.ft", linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)
    test.assertEqual([r["message"] for r in runtime.reports if "message" in r], data["reports"])


class CallablesB1(unittest.TestCase):
    pass

table_tests(CallablesB1, "runtime/callables_b1.json", check)

class CallableMatrix(unittest.TestCase):
    pass

table_tests(CallableMatrix, "runtime/callables_matrix.json", check)
