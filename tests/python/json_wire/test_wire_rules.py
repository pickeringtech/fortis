"""Platform 4.5 (v0.3 R7; X-903, X-904): the JSON wire rules, request bodies and problems, from the shared table that
`fortis-runtime`'s tests read too (tests/cases/json/wire.json)."""
import unittest
from support import table_tests
from interpreter import jsonwire


def outcome(f):
    try:
        return f()
    except jsonwire.Invalid as e:
        return {"error": e.code}


def check(test, data, expect):
    op = data["op"]
    if op == "int_text":
        got = jsonwire.int_text(data["n"])
    elif op == "int_from_number":
        got = outcome(lambda: jsonwire.int_from_number(data["n"]))
    elif op == "int_from_string":
        got = outcome(lambda: jsonwire.int_from_string(data["text"], data["wide"]))
    elif op == "is_wide":
        got = jsonwire.is_wide(data["lo"], data["hi"])
    elif op == "base64url_encode":
        got = jsonwire.base64url_encode(bytes(data["bytes"]))
    elif op == "base64url_decode":
        b = jsonwire.base64url_decode(data["text"])
        got = None if b is None else list(b)
    elif op == "split_object":
        got = outcome(lambda: [list(m) for m in jsonwire.split_object(data["text"])])
    elif op == "bind_body":
        params = [tuple(p) for p in data["params"]]
        got = outcome(lambda: [[n, v] for n, v in jsonwire.bind_body(data["text"], params).items()])
    else:
        got = jsonwire.problem(data["status"], data["code"], data["request"], data["parameter"])
    test.assertEqual(got, expect)


class WireRules(unittest.TestCase):
    pass


table_tests(WireRules, "json/wire.json", check)


class DecodeBody(unittest.TestCase):
    """The interpreter's request-body decoding into a handler's parameters (Platform 4.1, 4.5)."""

    INT = ("int", -(2 ** 63), 2 ** 63 - 1, 1, 100)

    def test_fields_decode_by_their_types(self):
        values, failure = jsonwire.decode_body(None, '{"quantity":2,"note":"tea"}', [
            ("quantity", self.INT, False, False, False), ("note", ("opt", ("string", None, None)), True, False, False)])
        self.assertIsNone(failure)
        self.assertEqual(values, {"quantity": 2, "note": "tea"})

    def test_a_refinement_failure_names_the_parameter(self):
        values, failure = jsonwire.decode_body(None, '{"quantity":200}', [("quantity", self.INT, False, False, False)])
        self.assertIsNone(values)
        self.assertEqual(failure, ("refinement.out_of_range", "quantity"))

    def test_a_wrong_type_is_invalid(self):
        _, failure = jsonwire.decode_body(None, '{"quantity":"2"}', [("quantity", self.INT, False, False, False)])
        self.assertEqual(failure, ("codec.invalid", "quantity"))

    def test_an_unknown_member_names_no_parameter(self):
        _, failure = jsonwire.decode_body(None, '{"quantity":2,"price":1}', [("quantity", self.INT, False, False, False)])
        self.assertEqual(failure, ("codec.unknown_field", None))

    def test_a_problem_carries_no_value(self):
        text = jsonwire.problem(422, "refinement.out_of_range", "r-9", "quantity")
        self.assertNotIn("200", text)
        self.assertIn('"status":422', text)

    def test_round_trip_of_wire_integers(self):
        for n in (0, 1, -1, 2 ** 53 - 1, 2 ** 53, -(2 ** 53), 2 ** 63 - 1, -(2 ** 63)):
            text = jsonwire.to_json(n)
            self.assertEqual(jsonwire.from_json(("int", -(2 ** 63), 2 ** 63 - 1), text, None), n)


if __name__ == "__main__":
    unittest.main()
