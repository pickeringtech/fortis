"""X-762: persistent and consuming captures keep their runtime behaviour."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check
class CaptureWrites(unittest.TestCase):
    pass
table_tests(CaptureWrites, "runtime/capture_writes.json", check)
