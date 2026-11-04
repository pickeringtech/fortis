"""X-763: pool callback permission preserves execution."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class CallbackBlocking(unittest.TestCase):
    pass
table_tests(CallbackBlocking, "runtime/callback_blocking.json", check)
