"""X-764: future construction, poll and destruction preserve execution."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class FutureTransfer(unittest.TestCase):
    pass
table_tests(FutureTransfer, "runtime/future_transfer.json", check)
