"""LR 12.5, 12.7 (D-1612; X-1149): blocking work is judged as the value it is, through wrappers; shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check


class BlockingWork(unittest.TestCase):
    pass


table_tests(BlockingWork, "effects/blocking_work.json", check)
