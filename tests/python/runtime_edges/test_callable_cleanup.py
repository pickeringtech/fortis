"""X-811: unclaimed consumers preserve owned capture destruction."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class CallableCleanup(unittest.TestCase):
    pass
table_tests(CallableCleanup, "runtime/callable_cleanup.json", check)
