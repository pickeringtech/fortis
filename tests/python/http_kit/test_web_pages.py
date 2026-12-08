"""Platform 4.1: v0.4 checked web kit rules."""
import unittest
from support import table_tests
from mopup.test_checker import check
class Cases(unittest.TestCase):
    pass
table_tests(Cases, 'http/pages.json', check)

table_tests(Cases, 'http/local_paths.json', check)
