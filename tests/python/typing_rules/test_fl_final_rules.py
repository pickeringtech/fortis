"""v1.0 stream FL's checker rules, each table shared with fortis-types/tests/fl_final_rules.rs: an associated constant
is an immutable place (X-1333); an aspect specialisation's `R` and callbacks are judged at every level (X-1334); a
count never hides an element, a constant reaches what its holes and derived defaults read, and a type parameter takes
no type arguments (X-1335)."""
import unittest
from support import table_tests
from typing_rules.test_kc_constants import constants_check


class FinalRules(unittest.TestCase):
    pass


table_tests(FinalRules, "types/fl_final_rules.json", constants_check)


if __name__ == "__main__":
    unittest.main()
