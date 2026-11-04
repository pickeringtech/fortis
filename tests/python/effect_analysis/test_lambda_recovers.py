"""LR 8.4 and 11.3: a lambda writes `recovers` when it discharges a failure unreported (D-51.7), shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check

class LambdaRecovers(unittest.TestCase):
    pass

table_tests(LambdaRecovers, "effects/lambda_recovers.json", check)
