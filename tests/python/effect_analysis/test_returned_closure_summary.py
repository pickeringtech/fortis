import support
import unittest
from support import table_tests
from mopup.test_checker import check

# LR 11.3, D-1509: only the lambda a binding holds supplies the binding's computed summary; a closure a call returns,
# even with a lambda among the call's arguments, contributes what its type permits.
class ReturnedClosures(unittest.TestCase): pass
table_tests(ReturnedClosures, "effects/returned_closure_summary.json", check)
