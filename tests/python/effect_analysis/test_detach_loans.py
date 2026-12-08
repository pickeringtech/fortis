"""D-1572/D-1591, D-1593 to D-1595, D-1598, D-1840: async receivers and arguments retain loans through launch and detach."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker import check as checker


def check(test, data, expect):
    records = checker.check_source(LIB, data['source'], 'detach.ft')
    test.assertEqual(records, expect['records'])


class DetachLoans(unittest.TestCase): pass
table_tests(DetachLoans, 'effects/detach_loans.json', check)
