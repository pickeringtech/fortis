"""Platform 4.1, 4.5 (v0.3 R5, R10, R11, R20): the HTTP kit's validator judges each endpoint and route group."""
import unittest
from support import table_tests
from mopup.test_checker import check


class Endpoints(unittest.TestCase):
    pass


table_tests(Endpoints, "http/endpoints.json", check)
