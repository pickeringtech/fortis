"""The core maths module appears in both generated references without a runtime preview."""
import unittest
import support
import libref


class MathReferenceTests(unittest.TestCase):
    def model(self):
        module, about, cite = next(row for row in libref.MODULES if row[0] == "numeric.math")
        return [(module, about, cite, [], [])]

    def test_agent_inventory(self):
        page = libref.agent_page(self.model())
        self.assertIn("## `fortis.numeric.math`", page)
        self.assertIn("ULP tolerance", page)
        self.assertNotIn("Preview:", page)

    def test_human_inventory(self):
        page = libref.guide_page(self.model())
        self.assertIn("## `fortis.numeric.math`", page)
        self.assertIn("`ln` for the natural logarithm", page)
        self.assertNotIn("Preview:", page)
