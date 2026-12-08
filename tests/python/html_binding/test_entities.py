"""The Rust verifier's generated data stays identical to Python's source table."""
import unittest
from support import ROOT
import html_entities


class EntityTable(unittest.TestCase):
    def test_generated_table_matches_source(self):
        self.assertEqual((ROOT / 'reference/html/entities.json').read_text(encoding="utf-8"), html_entities.generated())
