"""D-2300: a binding of a stored function holds it as `alias` does, and its collection alone destroys what it captured."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check


class FunctionElements(unittest.TestCase):
    pass


table_tests(FunctionElements, "runtime/function_elements.json", check)
