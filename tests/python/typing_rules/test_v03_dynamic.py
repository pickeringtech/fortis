"""v0.3 stream K, the `dynamic` and linearity design pass (X-889 DQ1 to DQ7, X-894; D-996, D-1004 to D-1009): one rule
for `dynamic I` in every position, judged by both checkers with exactly the records listed."""
import unittest
from support import table_tests
from typing_rules.test_v03_grammar import check


class V03Dynamic(unittest.TestCase):
    pass


table_tests(V03Dynamic, "types/v03_dynamic.json", check)
