"""D-2980 (LR 6.11): `List.at` hands back an owned copy of an element it only reads, so both checkers require a
Copyable element type at every call (E-TYP-090), as for `Array.filled`; `get` and a proved index lend instead."""
import unittest
from support import table_tests
from typing_rules.test_v03_grammar import check


class ListAtCopy(unittest.TestCase):
    pass


table_tests(ListAtCopy, "types/list_at_copy.json", check)
