"""D-2550: a fixture that calls sys.exit is its unit's error, reported by name, and never ends the unit run."""
import io
import sys
import unittest

from support import ROOT  # noqa: F401  (first: it puts the gate's tools on the path)
import unit_check


def exiting_case():
    """A test class whose fixture leaves with sys.exit, as website/build.py's `same_hash` does on a moved example. It is
    made here, not at the module's top, so that discovery never runs it outside the suite below."""
    class Exits(unittest.TestCase):
        @classmethod
        def setUpClass(cls):
            sys.exit(1)

        def test_never_runs(self):
            pass
    return Exits


class UnitExits(unittest.TestCase):
    def test_a_fixture_that_exits_is_the_units_error(self):
        stream = io.StringIO()
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(exiting_case())
        result = unit_check.run_suite(suite, stream, "exits")
        self.assertFalse(result.wasSuccessful())
        self.assertEqual(len(result.errors), 1)
        self.assertIn("exits: SystemExit(1) escaped its tests", stream.getvalue())

    def test_a_suite_that_passes_is_unchanged(self):
        class Fine(unittest.TestCase):
            def test_runs(self):
                pass
        result = unit_check.run_suite(unittest.defaultTestLoader.loadTestsFromTestCase(Fine), io.StringIO(), "fine")
        self.assertTrue(result.wasSuccessful())
        self.assertEqual(result.testsRun, 1)


if __name__ == "__main__":
    unittest.main()
