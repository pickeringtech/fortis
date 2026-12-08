"""LR 5.8, 5.7 (D-1122): an intrinsic takes a call's named arguments in its parameters' declaration order, whatever
order the call names them in; a function of the program keeps source order. The shared table
tests/cases/evaluation/named_arguments.json, which fortis-mir's named_arguments.rs also passes."""
import unittest

from support import table_tests
from interpreter.eval import by_declaration, declared_params


def check(test, data, expect):
    # each argument's value is its own name (or a placeholder for a positional one), so the result is the order
    args = [(n, n if n is not None else f"#{i}") for i, n in enumerate(data["names"])]
    got = by_declaration((data["owner"],), data["member"], args)
    params = declared_params().get((data["owner"], data["member"]))
    shown = [g if not g.startswith("#") else params[int(g[1:])] for g in got]
    test.assertEqual(shown, expect["order"])


class NamedArguments(unittest.TestCase):
    def test_a_call_naming_none_keeps_its_order(self):
        self.assertEqual(by_declaration(("Int",), "wrappingSub", [(None, 10), (None, 1)]), [10, 1])

    def test_an_undeclared_member_keeps_source_order(self):
        self.assertEqual(by_declaration(("NoSuchType",), "of", [("b", 2), ("a", 1)]), [2, 1])

    def test_a_kit_constructor_is_declared(self):
        self.assertEqual(declared_params()[("Header", "of")], ["name", "value"])
        self.assertEqual(by_declaration(("Header",), "of", [("value", "hello"), ("name", "X-Test")]), ["X-Test", "hello"])


table_tests(NamedArguments, "evaluation/named_arguments.json", check)


if __name__ == "__main__":
    unittest.main()
