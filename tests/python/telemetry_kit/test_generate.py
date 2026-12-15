"""The monitoring kit's generators (telemetry/generate.py; Platform 6.8; PLAT-06-15; X-1412): the same bytes for the same
definition, equal to the golden files of tests/cases/telemetry/kit/, the layout and the rules they follow, and the
programs they refuse (E-TEL-013)."""
import copy
import json
import unittest
from pathlib import Path

from support import ROOT
from telemetry import definition as D
from telemetry import generate as G
from telemetry import yamlread as Y

KIT = ROOT / "tests" / "cases" / "telemetry" / "kit"
PACKAGES = {"shop": "examples/showcase/v0.5.0-shop", "orders": "examples/showcase/v0.3.1-persistent-orders",
            "quotes": "examples/showcase/v0.7.0-quotes"}


def kit_definition(name):
    """The definition the golden files were made from (written beside them as <stem>.telemetry.json)."""
    return json.loads(next((KIT / name).glob("*.telemetry.json")).read_text(encoding="utf-8"))


class Goldens(unittest.TestCase):
    def test_each_package_generates_its_golden_files(self):
        """Derived under toolchain 1.1.0, as the definition's own goldens are; monitoring_check.py --write rewrites
        them after a deliberate change."""
        for name, path in PACKAGES.items():
            with self.subTest(package=name):
                files = G.files(D.derive(str(ROOT / path), "1.1.0"))
                self.assertEqual(sorted(p.name for p in (KIT / name).iterdir()), sorted(f for f, _ in files))
                for file, text in files:
                    self.assertEqual((KIT / name / file).read_text(encoding="utf-8"), text, file)

    def test_two_runs_write_the_same_bytes(self):
        d = kit_definition("shop")
        self.assertEqual(G.files(d), G.files(copy.deepcopy(d)))


class Dashboard(unittest.TestCase):
    def board(self, name):
        return json.loads(G.dashboard(kit_definition(name)))

    def test_rows_follow_the_families(self):
        rows = {name: [p["title"] for p in self.board(name)["panels"] if p["type"] == "row"] for name in PACKAGES}
        self.assertEqual(rows["shop"], ["Requests", "Readiness", "Database", "Counted events", "Tracing"])
        self.assertEqual(rows["quotes"], ["Requests", "Readiness", "Outgoing HTTP", "Tracing"])
        self.assertEqual(rows["orders"], ["Requests", "Readiness", "Database", "Counted events", "Tracing"])

    def test_a_mailer_adds_an_outgoing_mail_row_whose_queries_hold(self):
        """X-1419: a service that imports fortis.mail gets an Outgoing mail row, and the query check accepts its
        dashboard and rules against its definition."""
        import tempfile
        from telemetry import querycheck as Q
        d = D.derive(str(ROOT / "tests" / "cases" / "telemetry" / "receipts"), "1.1.0")
        board = json.loads(G.dashboard(d))
        self.assertEqual([p["title"] for p in board["panels"] if p["type"] == "row"], ["Requests", "Readiness", "Outgoing mail", "Tracing"])
        with tempfile.TemporaryDirectory() as root:
            paths = []
            for file, text in G.files(d):
                (Path(root) / file).write_text(text, encoding="utf-8", newline="")
                paths.append(str(Path(root) / file))
            records, _ = Q.check(d, paths)
        self.assertEqual(records, [])

    def test_ids_run_from_one_and_panels_never_overlap(self):
        for name in PACKAGES:
            panels = self.board(name)["panels"]
            self.assertEqual([p["id"] for p in panels], list(range(1, len(panels) + 1)))
            boxes = [(p["gridPos"]["x"], p["gridPos"]["y"], p["gridPos"]["w"], p["gridPos"]["h"]) for p in panels]
            for i, (x, y, w, h) in enumerate(boxes):
                self.assertLessEqual(x + w, 24)
                for (a, b, c, d) in boxes[:i]:
                    self.assertFalse(x < a + c and a < x + w and y < b + d and b < y + h, (name, i))

    def test_every_query_selects_the_job_and_instance_and_leaves_out_the_operational_routes_from_errors_and_latency(self):
        board = self.board("shop")
        for p in board["panels"]:
            for t in p.get("targets", []):
                self.assertIn('job="$job", instance=~"$instance"', t["expr"])
                if p["title"].startswith(("Server errors", "Failures", "Request duration")):
                    self.assertIn('route!~"/health|/ready|/metrics"', t["expr"])
        self.assertEqual(board["uid"], "fortis-showcase-shop")
        self.assertEqual(board["templating"]["list"][1]["current"], {"text": "Shop", "value": "Shop"})

    def test_a_schema_with_two_fields_is_one_panel_by_both(self):
        d = kit_definition("orders")
        fam = next(f for f in d["metrics"] if f.get("schema"))
        fam["labels"].append({"name": "size", "values": ["Single", "Few", "Many"], "exact": True, "field": "size", "type": "Size"})
        panel = next(p for p in json.loads(G.dashboard(d))["panels"] if p["title"].startswith(fam["schema"]))
        self.assertEqual(panel["title"], "OrderPlaced per second, by large and size")
        self.assertEqual(panel["targets"][0]["legendFormat"], "large={{large}} size={{size}}")
        self.assertTrue(panel["targets"][0]["expr"].startswith("sum by (large, size) (rate(order_placed_total{"))


class Prometheus(unittest.TestCase):
    def test_standard_output_holds_the_three_files_each_after_its_line(self):
        text = G.stdout_text(kit_definition("shop"), "prometheus")
        self.assertEqual([line for line in text.split("\n") if line.startswith("# file: ")],
                         ["# file: prometheus.yml", "# file: shop.rules.yml", "# file: shop.rules.test.yml"])

    def test_the_alerts_follow_the_families(self):
        names = {name: [a["alert"] for a in G.alerts(kit_definition(name))] for name in PACKAGES}
        self.assertEqual(names["shop"], ["ShopDown", "ShopNotReady", "ShopServerErrors", "ShopSlowRequests", "ShopSlowDatabase", "ShopSpansDropped"])
        self.assertEqual(names["quotes"], ["QuoteServiceDown", "QuoteServiceNotReady", "QuoteServiceServerErrors", "QuoteServiceSlowRequests",
                                           "QuoteServiceOutgoingErrors", "QuoteServiceSpansDropped"])

    def test_every_alert_has_a_case_that_fires_and_one_that_does_not(self):
        for name in PACKAGES:
            d = kit_definition(name)
            tests = Y.read(G.rule_tests(d)).plain()["tests"]
            for a in G.alerts(d):
                cases = [t["alert_rule_test"][0] for t in tests if t["alert_rule_test"][0]["alertname"] == a["alert"]]
                self.assertEqual(sorted(bool(c["exp_alerts"]) for c in cases), [False, True], (name, a["alert"]))

    def test_the_scrape_target_follows_where_the_service_listens(self):
        d = kit_definition("shop")
        cases = [({"from": "default", "value": "127.0.0.1"}, {"from": "literal", "value": 9000}, "127.0.0.1:9000", "the port main passes run"),
                 ({"from": "literal", "value": "0.0.0.0"}, {"from": "default", "value": 8080}, "127.0.0.1:8080", "the host's default port"),
                 ({"from": "configuration", "setting": "APP__ADDRESS", "flag": "--address", "value": "10.0.0.5"},
                  {"from": "configuration", "setting": "APP__PORT", "flag": "--port"}, "10.0.0.5:0",
                  "the port is APP__PORT or --port, which has no default: put it here in place of 0"),
                 (None, None, "127.0.0.1:0", "the port is known only when it runs: put it here in place of 0"),
                 ({"from": "literal", "value": "::1"}, {"from": "literal", "value": 8443}, "[::1]:8443", "the port main passes run")]
        for address, port, where, note in cases:
            with self.subTest(where=where):
                d["service"]["listens"].update(address=address, port=port)
                got, notes = G.target(d)
                self.assertEqual((got, notes[-1]), (where, note))


class Refusals(unittest.TestCase):
    def test_a_program_that_serves_no_metrics_is_refused(self):
        d = kit_definition("shop")
        d["endpoints"] = {"metrics": None, "health": None, "ready": None, "absent_because": "x"}
        with self.assertRaises(G.NothingToWatch) as caught:
            G.dashboard(d)
        self.assertIn("serves no /metrics", str(caught.exception))
        self.assertIn("operations", caught.exception.correction)
        d["service"] = None
        with self.assertRaises(G.NothingToWatch) as caught:
            G.rules(d)
        self.assertIn("runs and ends", str(caught.exception))


class Header(unittest.TestCase):
    def test_generated_files_are_known_by_their_header(self):
        d = kit_definition("shop")
        for name, text in G.files(d):
            self.assertTrue(G.generated(text), name)
        self.assertFalse(G.generated("groups: []\n"))
        self.assertFalse(G.generated('{"panels": [], "description": "mine"}'))

    def test_a_header_alone_is_not_a_difference_but_anything_else_is(self):
        d = kit_definition("shop")
        older = copy.deepcopy(d)
        older["toolchain"] = "1.0.9"
        for r in older["traces"]["resource"]:
            if r["key"] == "telemetry.sdk.version":
                r["value"] = "1.0.9"
        for (name, now), (_, before) in zip(G.files(d), G.files(older)):
            self.assertTrue(G.same(before, now), name)
        # a package's version is in the header of every file, and in the definition itself
        released = copy.deepcopy(d)
        released["package"]["version"] = "0.4.9"
        self.assertTrue(G.same(G.rules(released), G.rules(d)))
        self.assertFalse(G.same(D.dumps(released), D.dumps(d)))
        rules = G.rules(d)
        self.assertFalse(G.same(rules.replace("> 0.05", "> 0.5"), rules))
        board = json.loads(G.dashboard(d))
        board["panels"].pop()
        self.assertFalse(G.same(json.dumps(board), G.dashboard(d)))


if __name__ == "__main__":
    unittest.main()
