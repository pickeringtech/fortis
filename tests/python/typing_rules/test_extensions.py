"""LR 9.9 (X-1403): extension methods, judged by both checkers from one case table: targets, members, names, reach,
the refined receiver's proof, `editable self` invariance, and what an extension is not."""
import unittest
from support import table_tests
from mopup.test_checker import check


class Extensions(unittest.TestCase):
    pass


table_tests(Extensions, "types/extensions.json", check)
