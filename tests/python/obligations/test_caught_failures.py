"""LR 10.4, 12.4, D-904: a caught failure is consumed before its handler leaves by another failure; D-907 and D-908:
the corrections for text into a refined newtype and for a discarded failure. Shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check


class CaughtFailures(unittest.TestCase):
    pass


table_tests(CaughtFailures, "obligations/caught_failures.json", check)
