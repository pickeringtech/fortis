"""D-2378: a store through a captured binding destroys the value it replaces, once, and a loan or nothing never (LR 7.9)."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check


class CapturedStores(unittest.TestCase):
    pass


table_tests(CapturedStores, "runtime/captured_stores.json", check)
