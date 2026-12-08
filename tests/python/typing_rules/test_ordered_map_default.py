"""An `OrderedMap` field has a derived default (LR 6.10; D-1648), the table shared with
fortis-types/tests/ordered_map_default.rs. Each accepted form stands beside the neighbours that stay refused, with their codes."""
import unittest
from support import table_tests
from typing_rules.test_kc_constants import constants_check


class OrderedMapDefault(unittest.TestCase):
    pass


table_tests(OrderedMapDefault, "types/ordered_map_default.json", constants_check)


if __name__ == "__main__":
    unittest.main()
