"""D-1371: the checked constant's complete policy reaches the route table."""
import unittest
from support import table_tests
from interpreter.eval import Interpreter
from interpreter.http_host import ProgramHost

class LimitsExtraction(unittest.TestCase):
    pass

def check(test, source, expect):
    from checker.check import check_source
    from mopup.test_checker import LIB
    test.assertEqual(check_source(LIB, source, "limits_extraction.ft"), [])
    route = ProgramHost(Interpreter(source, 'limits_extraction.ft')).routes[0]
    limits = route.limits
    test.assertEqual([limits.body_bytes, limits.timeout_ns,
                      [limits.rate.requests, limits.rate.per_ns] if limits.rate is not None else None], expect)

table_tests(LimitsExtraction, 'http/limits_extraction.json', check)
