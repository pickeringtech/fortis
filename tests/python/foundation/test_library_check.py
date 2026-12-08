"""D-1181: effect rows cover private kit intrinsics without exporting them."""
import contextlib
import io
import unittest
from unittest.mock import patch
from support import ROOT
import library_check


class PrivateIntrinsicEffects(unittest.TestCase):
    def audit(self, name):
        with patch('checker.effects.effect_data', return_value={('fortis.data', None, name): ['io', 'block']}):
            with contextlib.redirect_stdout(io.StringIO()):
                return library_check.effect_data_problems({})

    def test_private_intrinsics_have_effect_rows(self):
        for name in ('execute', 'query'):
            with self.subTest(name=name):
                self.assertEqual(self.audit(name), [])

    def test_missing_operation_is_still_rejected(self):
        self.assertIn('names no operation', self.audit('missingOperation')[0])

    def test_public_signature_inventory_stays_public(self):
        public = library_check.signatures(str(ROOT / 'reference/library/kits/fortis.data.ft'))
        self.assertIn('Database.connect', public)
        self.assertNotIn('execute', public)
        self.assertNotIn('query', public)
