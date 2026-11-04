import support
import unittest
from support import table_tests
from mopup.test_checker import check
class Domains(unittest.TestCase):
    pass
table_tests(Domains, 'testing/domains.json', check)
