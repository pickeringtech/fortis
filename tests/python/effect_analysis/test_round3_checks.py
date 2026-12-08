"""v0.7 round 3, stream K4: tuple elements, `present`, `owned self`, variant payloads, lambda types; shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check


class Round3Checks(unittest.TestCase):
    pass


table_tests(Round3Checks, "effects/round3_checks.json", check)
