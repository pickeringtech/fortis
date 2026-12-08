"""v0.7 async routes and their authority, observation and blocking rules, shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check
class AsyncCheck(unittest.TestCase):
    pass
table_tests(AsyncCheck, "http/async.json", check)
