"""X-812: unclaimed consumers preserve owned capture destruction."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class IntrinsicTransfers(unittest.TestCase):
    pass
table_tests(IntrinsicTransfers, "runtime/authority_transport.json", check)
