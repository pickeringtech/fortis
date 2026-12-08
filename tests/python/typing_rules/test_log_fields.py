"""v0.3 Q8 (X-889), R9: a log statement's named fields, each Encodable and never a Secret, judged by both checkers over
one table (tests/cases/types/log_fields.json); the record's field text, as every backend writes it."""
import unittest
from support import table_tests, ROOT
from checker.check import check_source
from interpreter import records
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = check_source(LIB, data["source"], "log_fields.ft")
    test.assertEqual(sorted(r["code"] for r in found), sorted(expect["codes"]), found)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in found), found)


class LogFields(unittest.TestCase):
    def test_field_text_unquotes_only_a_string(self):
        self.assertEqual(records.field_text('"Ada \\"L\\""'), 'Ada "L"')
        self.assertEqual(records.field_text("3"), "3")
        self.assertEqual(records.field_text('{"x":1}'), '{"x":1}')
        self.assertEqual(records.field_text("null"), "null")

    def test_render_lists_fields_in_order(self):
        rec = {"kind": "log", "level": "info", "message": "order placed", "function": "main", "rule": "LANG-13-04",
               "fields": {"id": "3", "large": "false"}}
        self.assertEqual(records.render(records.validate(rec)), "info: order placed (id: 3, large: false)")

    def test_render_without_fields_unchanged(self):
        rec = {"kind": "log", "level": "warn", "message": "a", "function": "main", "rule": "LANG-13-04"}
        self.assertEqual(records.render(records.validate(rec)), "warn: a")


table_tests(LogFields, "types/log_fields.json", check)
