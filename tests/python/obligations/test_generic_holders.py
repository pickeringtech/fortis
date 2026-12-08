"""LR 10.7 (D-1890): a generic function whose `editable` parameter holds its type parameter `T` by value may drop
one, so it is E-OBL-003 to instantiate it at a linear type unless it declares `T: linear`, for every shape (a list, a
map, a class field, a nested list, a method's own parameter); `wipe[Int]` stays legal. A generic class's or enum's own
`T` is judged the same way at each member, by the owner's `T: linear` (D-2010): an associated call, explicit or
inferred, a constructor expression or variant (a temporary included), and a function value."""
import unittest
from support import table_tests
from effect_analysis.test_core import check


class GenericHolders(unittest.TestCase):
    pass


table_tests(GenericHolders, "obligations/generic_holders.json", check)
