"""X-762: distinguish persistent captures from each activation's storage."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class CaptureWrites(unittest.TestCase):
    pass
table_tests(CaptureWrites, "effects/capture_writes.json", check)
