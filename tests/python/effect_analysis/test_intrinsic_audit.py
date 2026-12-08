"""X-812: actual target allocations and intrinsic effect lower bounds."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class IntrinsicAudit(unittest.TestCase):
    pass
table_tests(IntrinsicAudit, "effects/intrinsic_audit.json", check)

class IntrinsicInventory(unittest.TestCase):
    def test_inventory_matches_declarations_and_metadata(self):
        import json
        from unittest.mock import patch
        from conformance.generated.fortis_parser import FortisParser
        from checker.intrinsic_audit import derive, PATH
        from library_check import MODULES
        parse = FortisParser.parse
        with patch.object(FortisParser, 'parse', autospec=True, side_effect=parse) as parsed:
            actual = derive()
        self.assertEqual(parsed.call_count, len(MODULES),
                         'audit each core body once with the generated parser')
        self.assertEqual(json.loads(PATH.read_text(encoding='utf-8')), actual,
                         "regenerate: python3 -I checker/intrinsic_audit.py --write")
        self.assertGreaterEqual(len(actual['operations']), 190)
        self.assertTrue(all(row['interpreter_registered'] for row in actual['operations']))

    def test_lowering_table_is_shared_and_cached(self):
        from checker.effects import lowering_allocations, lowering_allocates
        self.assertIs(lowering_allocations(), lowering_allocations())
        for pattern in ('decimal_literal', 'Decimal.equals', 'Decimal.compare', 'failure_payload'):
            self.assertTrue(lowering_allocates(pattern))
        self.assertFalse(lowering_allocates('Int.wrappingAdd'))
