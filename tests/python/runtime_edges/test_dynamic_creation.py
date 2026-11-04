"""X-761: dynamic callable creation and transfer keep their behaviour."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class DynamicCreation(unittest.TestCase):
    pass
table_tests(DynamicCreation, "runtime/dynamic_creation.json", check)
