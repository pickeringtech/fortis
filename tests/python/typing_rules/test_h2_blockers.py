"""v1.0 stream H2's checker rules, each table shared with fortis-types/tests/h2_blockers.rs: a declaration name passed
as an aspect argument is typed as every value is (LR 11.8; D-1678, X-1313), and a decoder of a generic type writes all
its type arguments (LR 6.10; D-1651, X-1314)."""
import unittest
from support import table_tests
from typing_rules.test_v08_round1 import rules_check


class Blockers(unittest.TestCase):
    pass


table_tests(Blockers, "types/h2_blockers.json", rules_check)


if __name__ == "__main__":
    unittest.main()
