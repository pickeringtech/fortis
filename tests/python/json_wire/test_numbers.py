"""D-1805: the interpreter's JSON reader takes a number only as RFC 8259 writes it, so `01`, `00`, `+1`, `1.` and `.5`
are `codec.invalid` (Platform 4.5), in the canonical text, the codecs' JSON and a request body alike. The shared table
tests/cases/json/numbers.json is read by fortis-vm's and fortis-native's tests/json_numbers.rs and fortis-runtime's
tests/json_numbers.rs too."""
import unittest

from support import table_tests
from interpreter import codec, jsonwire


def read(text):
    """The reader's verdict on the whole text: ok, or the failure's code."""
    r = codec._Reader(text)
    try:
        r.value()
        r.ws()
        return {"ok": True} if r.i == len(r.s) else {"error": "codec.invalid"}
    except codec.Invalid as e:
        return {"error": e.code}


def check(test, data, expect):
    test.assertEqual(read(data["text"]), expect)


def check_grammar(test, data, expect):
    """A row whose text is one bare number: the grammar alone gives the reader's verdict."""
    text = data["text"]
    if text[:1] in "[{":
        return
    test.assertEqual(codec.number_ok(text), expect == {"ok": True})


class Numbers(unittest.TestCase):
    pass


class Grammar(unittest.TestCase):
    pass


table_tests(Numbers, "json/numbers.json", check)
table_tests(Grammar, "json/numbers.json", check_grammar)


class Body(unittest.TestCase):
    """The HTTP kit's request body (Platform 4.1, 4.5): a member with a leading zero is a 422 `codec.invalid` for its
    parameter, never the number it would be without the zero (D-1805's reproduction)."""

    def test_leading_zero_member_is_invalid(self):
        for text in ('{"name":"a","stock":01}', '{"name":"a","stock":00}', '{"name":"a","stock":-01}'):
            with self.subTest(text=text):
                values, failure = jsonwire.decode_body(None, text, [("name", ("string", None, None), False, False, False),
                                                                    ("stock", ("int", None, None, None, None), False, False, False)])
                self.assertIsNone(values)
                self.assertEqual(failure, ("codec.invalid", "stock"))

    def test_canonical_member_decodes(self):
        values, failure = jsonwire.decode_body(None, '{"name":"a","stock":10}', [("name", ("string", None, None), False, False, False),
                                                                                 ("stock", ("int", None, None, None, None), False, False, False)])
        self.assertIsNone(failure)
        self.assertEqual(values, {"name": "a", "stock": 10})


if __name__ == "__main__":
    unittest.main()
