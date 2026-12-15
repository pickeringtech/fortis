"""D-2982, D-2983 (LR 6.9, 6.10; X-916): a tuple or a record satisfies no interface, through a type argument and a
container as in a field, so `==`, `<`, a written `equals`, `hash` or `compare` and every `implements` bound judge
the interface at the instantiation, as a set's key does; a written `equals` needs Equatable, as `==` does."""
import unittest
from support import table_tests
from typing_rules.test_v03_grammar import check


class StructuralEqualityInstantiated(unittest.TestCase):
    pass


table_tests(StructuralEqualityInstantiated, "types/structural_equality_instantiated.json", check)
