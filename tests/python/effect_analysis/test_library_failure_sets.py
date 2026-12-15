"""The standard library's closed failure sets (LR 8.1, 4.8, 10.5; D-58.10, X-1401), each row shared with
fortis-types/tests/library_failure_sets.rs: a core operation lists the kinds it raises with `fails`, so a caller's
inferred set is closed, a bound that covers it is accepted and one that leaves a kind out is E-EFF-060 naming it, a
`match` names every kind without a catch-all, a catch-all and an arm outside the set stay accepted, and a decoder, a
method that runs a `try` callback and `Outcome.collect` stay open."""
import unittest
from support import table_tests
from effect_analysis.test_failure_sets import check


class LibraryFailureSets(unittest.TestCase):
    pass


table_tests(LibraryFailureSets, "effects/library_failure_sets.json", check)


if __name__ == "__main__":
    unittest.main()
