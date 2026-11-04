"""v0.2.0-rc.2b runtime fixes (D-944, D-945, D-946, D-947, D-952): the definitional interpreter runs each shared
program, behind the reference checker and with the program's representation facts, as the VM and native code do."""
import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch
from support import table_tests
from runtime_edges.context import SYNTAX, LIBRARY
from checker.check import check_tree
from interpreter.type_facts import optional_actions, array_sizes
from interpreter.eval import Interpreter
from interpreter.intrinsics import MapVal, SetVal, freeze
from lexer import lex


def check(test, data, expect):
    from checker import check as checked
    # Every row shares one file name: drop the previous row's recorded receiver facts.
    checked.CONVERSIONS.pop(os.path.abspath('h1.ft'), None)
    module = SYNTAX.parse(lex(data['source']), 'module')
    test.assertEqual(check_tree(LIBRARY, module, 'h1.ft'), [])
    entry = SimpleNamespace(tree=module, key=None, optional_actions=optional_actions(module, LIBRARY, 'h1.ft'),
                            array_sizes=array_sizes(module, LIBRARY, 'h1.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(data['source'], 'h1.ft', linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)


class V020Rc2bH1(unittest.TestCase):
    pass


table_tests(V020Rc2bH1, "runtime/v020_rc2b_h1.json", check)


def a_map(*entries):
    m = MapVal()
    for k, v in entries:
        m.entries[freeze(k)] = (k, v)
    return m


def a_set(*items):
    s = SetVal()
    for x in items:
        s.items[freeze(x)] = x
    return s


class MapAndSetValues(unittest.TestCase):
    """D-945, D-946: the kernel's display and equality of the hash containers (6.7; X-850, X-851)."""

    @classmethod
    def setUpClass(cls):
        with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
            cls.it = Interpreter("func main() {\n}\n", 'h1.ft')

    def test_display_is_in_first_insertion_order(self):
        self.assertEqual(self.it.show(a_map(("b", 2), ("a", 1))), "{b: 2, a: 1}")
        self.assertEqual(self.it.show(a_set(3, 1)), "{3, 1}")
        self.assertEqual(self.it.show(a_map()), "{}")
        self.assertEqual(self.it.show(a_set()), "{}")
        self.assertEqual(a_map((1, "x")).display(), "{1: x}")
        self.assertEqual(a_set("a", "b").display(), "{a, b}")

    def test_nested_containers_show_each_part(self):
        self.assertEqual(self.it.show(a_map((1, a_set(2)))), "{1: {2}}")

    def test_equality_ignores_insertion_order(self):
        self.assertTrue(self.it.equal(a_map((1, 10), (2, 20)), a_map((2, 20), (1, 10))))
        self.assertTrue(self.it.equal(a_set(1, 2, 3), a_set(3, 2, 1)))
        self.assertTrue(self.it.equal(a_map(), a_map()))

    def test_equality_compares_sizes_keys_and_values(self):
        self.assertFalse(self.it.equal(a_map((1, 10)), a_map((1, 11))))
        self.assertFalse(self.it.equal(a_map((1, 10)), a_map((2, 10))))
        self.assertFalse(self.it.equal(a_map((1, 10)), a_map((1, 10), (2, 20))))
        self.assertFalse(self.it.equal(a_set(1, 2), a_set(1, 3)))
        self.assertFalse(self.it.equal(a_set(), a_set(1)))


if __name__ == "__main__":
    unittest.main()
