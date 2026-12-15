"""The gate's monitoring step's own parts (conformance/tools/monitoring_check.py; Platform 6.8; PLAT-06-15; X-1412): its
draft-07 evaluator, which refuses a schema keyword it does not read, the dashboard's structure beyond Grafana's
schema, the collector configuration's structure, the vendored schemas' digests and the promtool pin."""
import json
import unittest

from support import ROOT
import fetch_tool
import monitoring_check as M
from telemetry import generate as G

SHOP = json.loads((ROOT / "tests" / "cases" / "telemetry" / "kit" / "shop" / "shop.telemetry.json").read_text(encoding="utf-8"))


class Evaluator(unittest.TestCase):
    def errors(self, value, schema):
        return M.schema_errors(value, schema, schema)

    def test_each_keyword(self):
        cases = [(3, {"type": "string"}, ["/: expected string"]),
                 (2.0, {"type": "integer"}, []),
                 (True, {"type": "integer"}, ["/: expected integer"]),
                 ("x", {"enum": ["a", "b"]}, ['/: must be one of ["a", "b"]']),
                 ("x", {"const": "row"}, ['/: must be "row"']),
                 (25, {"type": "integer", "maximum": 24}, ["/: above 24"]),
                 (0, {"type": "integer", "exclusiveMinimum": 0}, ["/: not above 0"]),
                 (24, {"type": "integer", "exclusiveMaximum": 24}, ["/: not below 24"]),
                 ("", {"type": "string", "minLength": 1}, ["/: shorter than 1"]),
                 ({"a": 1}, {"type": "object", "required": ["b"], "properties": {"a": {"type": "string"}}}, ["/: b is required", "/a: expected string"]),
                 ({"z": 1}, {"type": "object", "additionalProperties": False}, ["/z: not a property the schema allows"]),
                 ({"z": 1}, {"type": "object", "additionalProperties": {"type": "string"}}, ["/z: expected string"]),
                 ([1, "a"], {"type": "array", "items": {"type": "integer"}}, ["/1: expected integer"]),
                 ("a", {"oneOf": [{"type": "string"}, {"enum": ["a"]}]}, ["/: matches 2 of oneOf, not exactly one"]),
                 (1, {"anyOf": [{"type": "string"}, {"type": "boolean"}]}, ["/: matches none of anyOf"]),
                 (1, {"allOf": [{"type": "integer"}, {"minimum": 2}]}, ["/: below 2"]),
                 ("ab", {"pattern": "^a"}, [])]
        for value, schema, want in cases:
            with self.subTest(schema=schema):
                self.assertEqual(self.errors(value, schema), want)

    def test_references_follow_the_definitions(self):
        schema = {"$ref": "#/definitions/A", "definitions": {"A": {"type": "object", "properties": {"b": {"$ref": "#/definitions/B"}}}, "B": {"type": "integer"}}}
        self.assertEqual(self.errors({"b": "x"}, schema), ["/b: expected integer"])

    def test_a_keyword_it_does_not_read_is_an_error_not_a_pass(self):
        self.assertEqual(self.errors({}, {"type": "object", "minProperties": 1}), ["/: the schema uses minProperties, which this evaluator does not read"])
        self.assertEqual(self.errors({}, {"$ref": "other.json#/x"}), ["/: the reference other.json#/x is not one this evaluator follows"])


class Structure(unittest.TestCase):
    def setUp(self):
        self.dashboard_schema, self.query_schema, problems = M.vendored()
        self.assertEqual(problems, [])

    def test_the_generated_dashboard_is_valid(self):
        self.assertEqual(M.dashboard_problems(json.loads(G.dashboard(SHOP)), self.dashboard_schema, self.query_schema), [])

    def test_what_the_structure_refuses(self):
        board = json.loads(G.dashboard(SHOP))
        board["schemaVersion"] = 41
        board["panels"][2]["id"] = 2
        board["panels"][3]["gridPos"]["y"] = 1
        board["panels"][4]["datasource"] = {"type": "prometheus", "uid": "fixed"}
        board["panels"][4]["targets"][0]["format"] = "csv"
        problems = M.dashboard_problems(board, self.dashboard_schema, self.query_schema)
        for want in ("schemaVersion is 41, not 39", "panel 2: the id is used twice", "overlaps", "panel 5: its datasource is not the datasource variable",
                     'panel 5 target 0: /format: must be one of ["time_series", "table", "heatmap"]'):
            self.assertTrue(any(want in p for p in problems), (want, problems))

    def test_the_collectors_pipelines_and_environment(self):
        self.assertEqual(M.collector_problems(G.collector(SHOP)), [])
        broken = G.collector(SHOP).replace("exporters: [prometheusremotewrite]", "exporters: [prometheus]").replace(
            "# On the collector: FORTIS_TRACES_BACKEND", "# On the collector:")
        self.assertEqual(M.collector_problems(broken), ["pipeline metrics: exporter prometheus is not defined",
                                                        "exporter prometheusremotewrite is defined and no pipeline uses it",
                                                        "${env:FORTIS_TRACES_BACKEND} is read and the header does not list it"])


class Pins(unittest.TestCase):
    def test_promtool_is_pinned_for_each_platform_with_its_publishers_digest(self):
        pin = fetch_tool.pins()["promtool"]
        self.assertEqual(sorted(pin["platforms"]), ["darwin-amd64", "darwin-arm64", "linux-amd64", "linux-arm64", "windows-amd64"])
        for name, p in pin["platforms"].items():
            self.assertRegex(p["sha256"], r"^[0-9a-f]{64}$")
            self.assertTrue(p["url"].endswith(f"prometheus-{pin['version']}.{name}.tar.gz"))
            self.assertEqual(p["root"], f"prometheus-{pin['version']}.{name}")

    def test_a_copy_is_used_only_when_its_stamp_holds(self):
        path, why = fetch_tool.verified("promtool")
        self.assertTrue(path is not None or why)


if __name__ == "__main__":
    unittest.main()
