"""A call's loan of a trivial value is returned as that value (LR 7.6; D-1647), the table shared with
fortis-types/tests/returned_values.rs. Each accepted form stands beside the neighbours that stay refused, with their codes."""
import unittest
from support import table_tests
from typing_rules.test_kc_constants import constants_check


class ReturnedValues(unittest.TestCase):
    pass


table_tests(ReturnedValues, "types/returned_values.json", constants_check)


if __name__ == "__main__":
    unittest.main()
