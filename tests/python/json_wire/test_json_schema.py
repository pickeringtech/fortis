"""The gate's own JSON Schema 2020-12 validator (conformance/tools/json_schema.py; X-1409): each keyword it applies,
the annotations the `unevaluated` keywords read, references through `$id`, anchors and the dynamic scope, ECMA-262
patterns, and the official OpenAPI 3.1 schemas it validates documents against."""
import json
import unittest

import support  # noqa: F401  (the repository's tools on the import path)
import json_schema
from json_schema import Registry, SchemaError

ROOT = support.ROOT
VENDORED = ROOT / "reference" / "schemas" / "openapi-3.1"
SCHEMA_BASE = "https://spec.openapis.org/oas/3.1/schema-base/2026-11-05"


def check(schema, instance):
    """Whether `instance` satisfies `schema`, registered alone."""
    r = Registry()
    return r.valid(instance, r.add(schema, "urn:test:schema"))


class Keywords(unittest.TestCase):
    """Each assertion keyword, with a value it accepts and one it refuses."""

    CASES = [
        ({"type": "integer"}, [1, 1.0, -7, 10 ** 30], [1.5, "1", True, None]),
        ({"type": "number"}, [1, 1.5], ["1", False]),
        ({"type": ["string", "null"]}, ["a", None], [0, []]),
        ({"type": "boolean"}, [True, False], [0, 1]),
        ({"enum": [1, "a", None, [1]]}, [1, 1.0, "a", None, [1]], [True, 2, [1, 2]]),
        ({"const": {"a": [1, 2]}}, [{"a": [1, 2]}, {"a": [1.0, 2]}], [{"a": [2, 1]}, {"a": [1, 2], "b": 0}]),
        ({"const": False}, [False], [0, None]),
        ({"multipleOf": 0.1}, [0.3, 1, 2.5], [0.35]),
        ({"multipleOf": 3}, [9, -3, 0], [10]),
        ({"minimum": 1, "maximum": 3}, [1, 3, 2.5, "x"], [0, 3.5]),
        ({"exclusiveMinimum": 1, "exclusiveMaximum": 3}, [2, 1.5], [1, 3]),
        ({"minLength": 2, "maxLength": 3}, ["ab", "abc", "\U0001F600\U0001F600", 7], ["a", "abcd"]),
        ({"pattern": "^[0-9]{16,}$"}, ["1234567890123456", 5], ["123", "1234567890123456\n"]),
        ({"pattern": "b"}, ["abc"], ["xyz"]),
        ({"pattern": "^\\d+$"}, ["123"], ["١٢"]),
        ({"minItems": 1, "maxItems": 2}, [[1], [1, 2], "x"], [[], [1, 2, 3]]),
        ({"uniqueItems": True}, [[1, 2], [1, True], [{"a": 1}, {"a": 2}]], [[1, 1.0], [{"a": 1, "b": 2}, {"b": 2, "a": 1}]]),
        ({"minProperties": 1, "maxProperties": 1}, [{"a": 1}], [{}, {"a": 1, "b": 2}]),
        ({"required": ["a", "b"]}, [{"a": 1, "b": None}, []], [{"a": 1}]),
        ({"dependentRequired": {"a": ["b"]}}, [{"b": 1}, {"a": 1, "b": 2}], [{"a": 1}]),
        ({"properties": {"a": {"type": "string"}}}, [{"a": "x"}, {"b": 1}], [{"a": 1}]),
        ({"patternProperties": {"^x-": {"type": "integer"}}}, [{"x-a": 1, "y": "s"}], [{"x-a": "s"}]),
        ({"properties": {"a": True}, "additionalProperties": False}, [{"a": 1}], [{"a": 1, "b": 2}]),
        ({"propertyNames": {"maxLength": 2}}, [{"ab": 1}], [{"abc": 1}]),
        ({"items": {"type": "integer"}}, [[1, 2]], [[1, "2"]]),
        ({"prefixItems": [{"type": "string"}, {"type": "integer"}], "items": False, "minItems": 2},
         [["a", 1]], [["a"], [1, 1], ["a", 1, 2]]),
        ({"contains": {"type": "string"}}, [[1, "a"]], [[1, 2], []]),
        ({"contains": {"type": "string"}, "minContains": 2, "maxContains": 2}, [["a", "b", 1]], [["a"], ["a", "b", "c"]]),
        ({"allOf": [{"minimum": 1}, {"maximum": 2}]}, [1.5], [3]),
        ({"anyOf": [{"type": "string"}, {"minimum": 5}]}, ["a", 6], [4]),
        ({"oneOf": [{"type": "integer"}, {"minimum": 2}]}, [1, 2.5], [3]),
        ({"not": {"type": "null"}}, [0], [None]),
        ({"if": {"minimum": 10}, "then": {"multipleOf": 10}, "else": {"maximum": 5}}, [20, 3], [15, 7]),
        ({"dependentSchemas": {"a": {"required": ["b"]}}}, [{"b": 1}, {"a": 1, "b": 1}], [{"a": 1}]),
        (True, [1, None], []),
        (False, [], [1, None]),
        ({"format": "date-time", "contentEncoding": "base64url", "title": "t"}, ["not a date"], []),
    ]

    def test_each_keyword_accepts_and_refuses(self):
        for schema, good, bad in self.CASES:
            for value in good:
                self.assertTrue(check(schema, value), f"{schema} should accept {value!r}")
            for value in bad:
                self.assertFalse(check(schema, value), f"{schema} should refuse {value!r}")

    def test_an_error_names_the_place_and_the_keyword(self):
        r = Registry()
        uri = r.add({"properties": {"a/b": {"properties": {"c": {"type": "string"}}}}}, "urn:test:x")
        [error] = r.validate({"a/b": {"c": 1}}, uri)
        self.assertEqual(error.path, "/a~1b/c")
        self.assertEqual(error.keyword, "/properties/a~1b/properties/c/type")
        self.assertIn("integer is not string", str(error))

    def test_oneof_says_which_branches_matched(self):
        r = Registry()
        uri = r.add({"oneOf": [{"type": "integer"}, {"type": "number"}]}, "urn:test:x")
        self.assertIn("more than one: 0, 1", r.validate(3, uri)[0].message)
        self.assertIn("none:", r.validate("a", uri)[0].message)


class Unevaluated(unittest.TestCase):
    """`unevaluatedProperties` and `unevaluatedItems` see what the applicators beside them evaluated, and only
    through subschemas that passed."""

    def test_properties_seen_through_ref_and_allof(self):
        schema = {"$defs": {"x": {"patternProperties": {"^x-": True}}}, "$ref": "#/$defs/x",
                  "allOf": [{"properties": {"a": True}}], "unevaluatedProperties": False}
        self.assertTrue(check(schema, {"a": 1, "x-b": 2}))
        self.assertFalse(check(schema, {"a": 1, "c": 2}))

    def test_a_failed_branch_evaluates_nothing(self):
        schema = {"anyOf": [{"properties": {"a": {"type": "string"}}, "required": ["a"]}, {"properties": {"b": True}}],
                  "unevaluatedProperties": False}
        self.assertTrue(check(schema, {"b": 1}))
        self.assertFalse(check(schema, {"a": 1, "b": 1}))           # the first branch fails, so `a` is unevaluated

    def test_items_after_prefix_and_contains(self):
        schema = {"prefixItems": [True], "contains": {"type": "string"}, "unevaluatedItems": False}
        self.assertTrue(check(schema, [1, "a", "b"]))
        self.assertFalse(check(schema, [1, "a", 2]))

    def test_if_then_annotations(self):
        schema = {"if": {"properties": {"kind": {"const": "a"}}}, "then": {"properties": {"x": True}},
                  "unevaluatedProperties": False}
        self.assertTrue(check(schema, {"kind": "a", "x": 1}))
        self.assertFalse(check(schema, {"kind": "b", "x": 1}))


class References(unittest.TestCase):
    """`$ref` by pointer, `$id`, `$anchor` and URN bases; `$dynamicRef` through the dynamic scope."""

    def test_pointer_id_and_anchor(self):
        r = Registry()
        r.add({"$id": "https://example.com/a", "$defs": {"n": {"$anchor": "num", "type": "number"},
                                                         "s": {"$id": "s", "type": "string"}}})
        uri = r.add({"$id": "https://example.com/b", "properties": {"x": {"$ref": "a#num"}, "y": {"$ref": "s"},
                                                                    "z": {"$ref": "a#/$defs/n"}}})
        self.assertTrue(r.valid({"x": 1, "z": 2}, uri))
        self.assertFalse(r.valid({"x": "1"}, uri))
        # `s` resolves against b to https://example.com/s, the resource a's `$id: s` made
        self.assertTrue(r.valid({"y": "a"}, uri))
        self.assertFalse(r.valid({"y": 1}, uri))
        with self.assertRaises(SchemaError):
            r.validate(1, "https://example.com/a#nothing")

    def test_urn_base_and_escaped_pointer(self):
        r = Registry()
        uri = r.add({"$defs": {"a/b": {"type": "integer"}, "c%d": {"type": "string"}},
                     "properties": {"x": {"$ref": "#/$defs/a~1b"}, "y": {"$ref": "#/$defs/c%25d"}}}, "urn:fortis:test")
        self.assertTrue(r.valid({"x": 1, "y": "s"}, uri))
        self.assertFalse(r.valid({"x": "1"}, uri))
        self.assertTrue(r.valid(2, "urn:fortis:test#/$defs/a~1b"))

    def test_dynamic_ref_takes_the_outermost_dynamic_anchor(self):
        r = Registry()
        r.add({"$id": "https://example.com/list", "$defs": {"item": {"$dynamicAnchor": "item"}},
               "type": "array", "items": {"$dynamicRef": "#item"}})
        uri = r.add({"$id": "https://example.com/strings", "$ref": "list",
                     "$defs": {"item": {"$dynamicAnchor": "item", "type": "string"}}})
        self.assertTrue(r.valid(["a"], uri))
        self.assertFalse(r.valid([1], uri))
        self.assertTrue(r.valid([1], "https://example.com/list"))      # alone, the list's own anchor applies

    def test_a_cycle_that_consumes_nothing_is_refused(self):
        r = Registry()
        uri = r.add({"$defs": {"a": {"$ref": "#/$defs/b"}, "b": {"$ref": "#/$defs/a"}}, "$ref": "#/$defs/a"}, "urn:x")
        with self.assertRaises(SchemaError):
            r.validate(1, uri)

    def test_recursion_over_the_instance_is_allowed(self):
        r = Registry()
        uri = r.add({"type": "object", "properties": {"next": {"$ref": "#"}}, "additionalProperties": False}, "urn:x")
        self.assertTrue(r.valid({"next": {"next": {}}}, uri))
        self.assertFalse(r.valid({"next": {"next": {"other": 1}}}, uri))

    def test_unknown_resources_and_draft_2019_keywords_are_refused(self):
        r = Registry()
        with self.assertRaises(SchemaError):
            r.validate(1, "https://example.com/none")
        uri = r.add({"$recursiveRef": "#"}, "urn:old")
        with self.assertRaises(SchemaError):
            r.validate(1, uri)
        uri = r.add({"allOf": 3}, "urn:bad")
        with self.assertRaises(SchemaError):
            r.validate(1, uri)
        with self.assertRaises(SchemaError):
            Registry().add({"type": "string"})


class Patterns(unittest.TestCase):
    def test_ecma_translation(self):
        self.assertEqual(json_schema.ecma("^a$"), "^a\\Z")
        self.assertEqual(json_schema.ecma("[$]\\d"), "[$][0-9]")
        self.assertEqual(json_schema.ecma("[\\d]"), "[0-9]")
        self.assertEqual(json_schema.ecma("(?<y>a)(?<=b)"), "(?P<y>a)(?<=b)")
        with self.assertRaises(SchemaError):
            json_schema.compiled("(")


class OpenApiSchemas(unittest.TestCase):
    """The vendored official schemas, through this validator: a valid document passes, and each kind of mistake is
    reported where it is."""

    @classmethod
    def setUpClass(cls):
        cls.r = Registry()
        for path in sorted(VENDORED.rglob("*.json")):
            cls.r.add(json.loads(path.read_text(encoding="utf-8")))

    def document(self):
        return {"openapi": "3.1.1", "info": {"title": "T", "version": "1"},
                "paths": {"/a/{id}": {"get": {"parameters": [{"name": "id", "in": "path", "required": True, "schema": {"type": "integer"}}],
                                              "responses": {"200": {"description": "OK", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/A"}}}}}}}},
                "components": {"schemas": {"A": {"type": "object", "properties": {"n": {"type": "string"}}, "x-fortis-type": "m.A"}},
                               "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}}}}

    def test_a_valid_document(self):
        self.assertEqual(self.r.validate(self.document(), SCHEMA_BASE), [])

    def test_mistakes_are_found(self):
        def broken(change):
            d = self.document()
            change(d)
            return [str(e) for e in self.r.validate(d, SCHEMA_BASE)]
        op = lambda d: d["paths"]["/a/{id}"]["get"]  # noqa: E731
        self.assertTrue(broken(lambda d: op(d)["parameters"][0].update(required=False)))      # a path parameter is required
        self.assertTrue(broken(lambda d: op(d)["responses"]["200"].pop("description")))
        self.assertTrue(broken(lambda d: d["info"].update(extra=1)))                          # only x- members beside the fixed ones
        self.assertTrue(broken(lambda d: d["components"]["schemas"]["A"].update(type="objekt")))   # the dialect applies inside
        self.assertTrue(broken(lambda d: d["components"]["schemas"]["A"].update(discriminator={})))  # and the OAS vocabulary
        self.assertTrue(broken(lambda d: d["components"]["securitySchemes"]["bearer"].pop("scheme")))
        self.assertTrue(broken(lambda d: d.update(openapi="3.0.3")))
        self.assertTrue(broken(lambda d: op(d)["responses"].update({"20x": {"description": "?"}})))
        self.assertEqual(broken(lambda d: d["components"]["schemas"]["A"].update({"x-anything": 1})), [])


if __name__ == "__main__":
    unittest.main()
