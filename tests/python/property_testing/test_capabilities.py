import support
import unittest
from support import table_tests
from mopup.test_checker import check
class Capabilities(unittest.TestCase):
    pass
table_tests(Capabilities, "testing/capabilities.json", check)
