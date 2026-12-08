"""D-1553: a lambda contract sees its own authority summary."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source

def check(test, data, expect):
    test.assertEqual(check_source(LIB, data["source"], "lambda.ft"), expect["records"])

class LambdaExcludes(unittest.TestCase):
    pass

table_tests(LambdaExcludes, "effects/lambda_excludes.json", check)
