"""v0.2 carried runtime defects (D-942, D-948 to D-951, D-959): the definitional interpreter runs each shared program,
behind the reference checker, with the console lines and the trace the VM and native code give too (LR 7.9)."""
import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch
from support import table_tests
from runtime_edges.context import SYNTAX, LIBRARY
from checker.check import check_tree
from interpreter.type_facts import optional_actions, array_sizes
from interpreter.eval import Interpreter, Env
from interpreter.values import Closure
from lexer import lex


def run(source):
    from checker import check as checked
    # Every row shares one file name: drop the previous row's recorded receiver facts.
    checked.CONVERSIONS.pop(os.path.abspath('k2.ft'), None)
    module = SYNTAX.parse(lex(source), 'module')
    assert check_tree(LIBRARY, module, 'k2.ft') == []
    entry = SimpleNamespace(tree=module, key=None, optional_actions=optional_actions(module, LIBRARY, 'k2.ft'),
                            array_sizes=array_sizes(module, LIBRARY, 'k2.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(source, 'k2.ft', linked=(None, entry))
    return runtime


def check(test, data, expect):
    runtime = run(data['source'])
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect['out'])
    test.assertEqual(runtime.trace, expect['trace'])


class V020FeatK2(unittest.TestCase):
    pass


table_tests(V020FeatK2, "runtime/v020_feat_k2.json", check)


class ClosureTemporaries(unittest.TestCase):
    """D-950: a closure that owns a capture is the statement's own until something takes it."""

    @classmethod
    def setUpClass(cls):
        with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
            cls.it = Interpreter("func main() {\n}\n", 'k2.ft')

    def closure(self, owned, is_async=False):
        return Closure(params=[], body=None, env=Env(None), owned=owned, is_async=is_async)

    def test_a_closure_owning_a_capture_joins_the_statement(self):
        temps = {}
        self.it.temps.append(temps)
        try:
            c = self.closure(["r"])
            self.assertIs(self.it.fresh_closure(c), c)
            self.assertIn(id(c), temps)
            self.it.release(c)                     # a binding takes it: no longer the statement's
            self.assertNotIn(id(c), temps)
        finally:
            self.it.temps.pop()

    def test_a_closure_owning_nothing_or_async_is_not_held(self):
        temps = {}
        self.it.temps.append(temps)
        try:
            self.it.fresh_closure(self.closure([]))
            self.it.fresh_closure(self.closure(["r"], is_async=True))
            self.assertEqual(temps, {})
        finally:
            self.it.temps.pop()

    def test_outside_a_statement_nothing_is_recorded(self):
        self.assertEqual(list(self.it.temps), [])     # no statement is running
        c = self.closure(["r"])
        self.assertIs(self.it.fresh_closure(c), c)
        self.assertEqual(list(self.it.temps), [])

    def test_a_call_result_closure_is_held(self):
        temps = {}
        self.it.temps.append(temps)
        try:
            c = self.closure(["r"])
            self.assertIs(self.it.call_result(c, None), c)
            self.assertIn(id(c), temps)
        finally:
            self.it.temps.pop()
