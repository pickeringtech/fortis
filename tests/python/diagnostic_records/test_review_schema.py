"""v0.9 S0: the guarantee diff's record shape (R3), reference/schemas/review.schema.json, judged by this validator and
by fortis-diag's (tests/cases/diagnostics/review.json, shared with fortis-diag/tests/review.rs). The two valid records
at its head are the day-0 fixture the review view is built against."""
import unittest
from support import table_tests
import diagnostics


def check(test, record, expected):
    test.assertEqual(not diagnostics.validate_review(record), expected, diagnostics.validate_review(record))
    # a record of either kind reaches this schema through the general validator too
    if isinstance(record, dict) and record.get('kind') in ('guarantee', 'diff-summary'):
        test.assertEqual(diagnostics.validate(record), diagnostics.validate_review(record))


class ReviewSchema(unittest.TestCase):
    def test_schema_keeps_to_the_shared_vocabulary(self):
        allowed = {'$schema', '$id', 'title', 'description', 'type', 'required', 'properties', 'enum', 'minimum',
                   'items', 'allOf', 'if', 'then', 'const'}

        def visit(rule):
            self.assertLessEqual(set(rule), allowed)
            for child in rule.get('properties', {}).values():
                visit(child)
            for child in rule.get('allOf', []):
                visit(child)
            for key in ('items', 'if', 'then'):
                if key in rule:
                    visit(rule[key])
        visit(diagnostics.REVIEW_SCHEMA)


table_tests(ReviewSchema, 'diagnostics/review.json', check)
