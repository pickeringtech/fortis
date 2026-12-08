"""LR 12.7: operation-specific atomic ordering enums."""
import unittest
from support import table_tests
from mopup.test_checker import check
class AtomicOrderings(unittest.TestCase):
    pass
table_tests(AtomicOrderings, "types/atomic_orderings.json", check)
