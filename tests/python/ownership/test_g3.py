"""X-802: consuming match loans and structural interface arguments."""
import support
import unittest
from support import table_tests
from mopup.test_checker import check

class MatchLoans(unittest.TestCase): pass
class InterfaceBounds(unittest.TestCase): pass

table_tests(MatchLoans, "ownership/g3_match.json", check)
table_tests(InterfaceBounds, "types/g3_bounds.json", check)
