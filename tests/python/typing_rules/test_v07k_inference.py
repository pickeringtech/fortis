"""X-1137: instantiated dynamic candidates and optional injection."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source

def check(test, data, expect):
    records = check_source(LIB, data["source"], "inference.ft")
    test.assertEqual(records, expect["records"])

class Inference(unittest.TestCase):
    pass

table_tests(Inference, "types/v07k_inference.json", check)
