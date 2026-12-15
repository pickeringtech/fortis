"""A hand-written `Encodable` or `Decodable` is encoded by its fields like a derived one, so every field and payload must
be encodable itself (LR 6.10; D-3025): a program's own class that implements no codec stays off the wire inside one that
claims a codec by hand. Both checkers read the table: fortis-types' tests/encodable_fields.rs."""
import unittest

from support import ROOT, table_tests
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


def check(test, data, expect):
    found = [r for r in check_source(LIB, data["source"], "encodable_fields.ft") if r.get("severity", "error") == "error"]
    test.assertEqual(sorted({r["code"] for r in found}), expect["codes"], found)
    if "count" in expect:
        test.assertEqual(len(found), expect["count"], found)


class EncodableFields(unittest.TestCase):
    pass


table_tests(EncodableFields, "types/encodable_fields.json", check)
