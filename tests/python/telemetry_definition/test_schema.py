"""reference/schemas/telemetry.schema.json (Platform 6.8; X-1412): the documents of tests/cases/telemetry/schema.json,
whole definitions and a snapshot it accepts and mutations it refuses, each with its errors, judged by the evaluator
the published record contracts share (conformance/tools/diagnostics.py)."""
import json
import unittest

from support import ROOT, read_cases, table_tests
import diagnostics

SCHEMA = json.loads((ROOT / "reference" / "schemas" / "telemetry.schema.json").read_text(encoding="utf-8"))


def check(test, data, expect):
    test.assertEqual(diagnostics.schema_errors(data["document"], SCHEMA), expect["errors"])


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/schema.json", check)


class Contract(unittest.TestCase):
    def test_every_definition_is_published_beside_the_other_record_schemas(self):
        self.assertEqual(SCHEMA["$id"], "https://fortis-lang.org/schemas/telemetry.schema.json")
        self.assertEqual(SCHEMA["$defs"]["definition"]["properties"]["schema"]["const"], "fortis.telemetry/v1")
        self.assertEqual(SCHEMA["$defs"]["snapshot"]["properties"]["kind"]["const"], "metrics-snapshot")

    def test_every_reference_names_a_definition(self):
        refs = []

        def walk(node):
            if isinstance(node, dict):
                if "$ref" in node:
                    refs.append(node["$ref"])
                for v in node.values():
                    walk(v)
            elif isinstance(node, list):
                for v in node:
                    walk(v)
        walk(SCHEMA)
        self.assertTrue(refs)
        for ref in refs:
            self.assertTrue(ref.startswith("#/$defs/") and ref[len("#/$defs/"):] in SCHEMA["$defs"], ref)

    def test_the_definition_keys_come_in_the_order_the_document_writes_them(self):
        self.assertEqual(list(SCHEMA["$defs"]["definition"]["properties"]), SCHEMA["$defs"]["definition"]["required"])

    def test_the_evaluator_reads_null_number_and_type_lists(self):
        self.assertEqual(diagnostics.schema_errors(None, {"type": ["string", "null"]}), [])
        self.assertEqual(diagnostics.schema_errors(1.5, {"type": "number"}), [])
        self.assertEqual(diagnostics.schema_errors(True, {"type": "number"}), ["$: expected number"])
        self.assertEqual(diagnostics.schema_errors(3, {"type": ["string", "null"]}), ["$: expected string or null"])
        self.assertEqual(diagnostics.schema_errors(3, {"anyOf": [{"type": "string"}, {"minimum": 5}]}), ["$: below minimum"])
        self.assertEqual(diagnostics.schema_errors(3, {"oneOf": [{"type": "integer"}, {"minimum": 1}]}), ["$: more than one of oneOf holds"])


if __name__ == "__main__":
    unittest.main()
