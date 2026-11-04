"""X-812: unclaimed consumers preserve owned capture destruction."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class IntrinsicAudit(unittest.TestCase):
    pass
table_tests(IntrinsicAudit, "runtime/intrinsic_audit.json", check)
