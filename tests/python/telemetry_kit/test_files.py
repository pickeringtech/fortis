"""The query check's files (telemetry/querycheck.py; Platform 6.8; PLAT-06-14, PLAT-06-15; X-1412): where a query stands
in a dashboard, a rules file, a Prometheus configuration and a promtool test file; what it reads through a dashboard's
variables and datasources; recording rules; generated files compared with the generator; and the files it cannot
read. Each file is written to a temporary folder and checked against the shop's definition."""
import json
import os
import tempfile
import unittest

from support import ROOT
import diagnostics
from telemetry import generate as G
from telemetry import jsonpos
from telemetry import querycheck as Q

KIT = ROOT / "tests" / "cases" / "telemetry" / "kit"
SHOP = json.loads((KIT / "shop" / "shop.telemetry.json").read_text(encoding="utf-8"))
PROM = {"type": "prometheus", "uid": "p"}


def dashboard(targets, variables=(), **more):
    doc = {"title": "t", "templating": {"list": list(variables)},
           "panels": [{"id": 1, "type": "timeseries", "title": "P", "datasource": PROM, "targets": targets}]}
    doc.update(more)
    return json.dumps(doc, indent=2)


class Files(unittest.TestCase):
    def check(self, files, paths=None, foreign=None):
        with tempfile.TemporaryDirectory() as root:
            for name, text in files.items():
                path = os.path.join(root, name)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8", newline="") as f:
                    f.write(text)
            records, summary = Q.check(SHOP, [os.path.join(root, p) for p in (paths or sorted(files))], foreign,
                                       shown=lambda p: os.path.relpath(p, root).replace(os.sep, "/"))
        for r in records:
            self.assertEqual(diagnostics.validate(r), [], r)
        return records, summary

    def codes(self, records):
        return [(r["code"], r["file"], r["line"], r["column"], r["fields"].get("location")) for r in records]

    # -- dashboards ---------------------------------------------------------------------------------------------

    def test_a_dashboard_query_is_located_by_its_pointer_line_and_column(self):
        records, summary = self.check({"d.json": dashboard([{"refId": "A", "expr": "nope_total"}])})
        self.assertEqual(self.codes(records), [("E-TEL-008", "d.json", 18, 20, "/panels/0/targets/0/expr")])
        self.assertEqual((summary.files, summary.queries), (1, 1))

    def test_a_collapsed_rows_panels_and_the_old_rows_are_read(self):
        doc = {"templating": {"list": []}, "panels": [{"type": "row", "id": 1, "collapsed": True, "panels": [
            {"id": 2, "type": "stat", "datasource": PROM, "targets": [{"refId": "A", "expr": "nope_a_total"}]}]}],
               "rows": [{"panels": [{"id": 3, "datasource": PROM, "targets": [{"refId": "A", "expr": "nope_b_total"}]}]}]}
        records, _ = self.check({"d.json": json.dumps(doc)})
        self.assertEqual([r["fields"]["location"] for r in records], ["/panels/0/panels/0/targets/0/expr", "/rows/0/panels/0/targets/0/expr"])

    def test_a_target_on_another_datasource_is_counted_not_read(self):
        targets = [{"refId": "A", "datasource": {"type": "loki", "uid": "l"}, "expr": '{job="shop"} |= "error"'},
                   {"refId": "B", "datasource": {"type": "tempo", "uid": "t"}, "query": "{}"},
                   {"refId": "C", "expr": "service_ready"}]
        records, summary = self.check({"d.json": dashboard(targets)})
        self.assertEqual((records, summary.queries, summary.not_checked), ([], 1, 2))

    def test_a_datasource_variable_and_an_import_input_say_which_plugin(self):
        variables = [{"name": "logs", "type": "datasource", "query": "loki"}, {"name": "prom", "type": "datasource", "query": "prometheus"}]
        targets = [{"refId": "A", "datasource": {"uid": "${logs}"}, "expr": "sum(count_over_time({app=\"x\"}[5m]))"},
                   {"refId": "B", "datasource": {"uid": "$prom"}, "expr": "nope_total"}]
        records, summary = self.check({"d.json": dashboard(targets, variables)})
        self.assertEqual(([r["code"] for r in records], summary.not_checked), (["E-TEL-008"], 1))
        exported = json.loads(dashboard([{"refId": "A", "datasource": "${DS_LOKI}", "expr": "{a=\"b\"} |= \"x\""}]))
        exported["__inputs"] = [{"name": "DS_LOKI", "type": "datasource", "pluginId": "loki"}]
        records, summary = self.check({"d.json": json.dumps(exported)})
        self.assertEqual((records, summary.not_checked), ([], 1))

    def test_a_dashboard_inside_an_export_is_read(self):
        records, _ = self.check({"d.json": json.dumps({"dashboard": json.loads(dashboard([{"refId": "A", "expr": "nope_total"}])), "meta": {}})})
        self.assertEqual([r["fields"]["location"] for r in records], ["/dashboard/panels/0/targets/0/expr"])

    def test_a_custom_variables_every_option_is_checked(self):
        variables = [{"name": "route", "type": "custom", "query": "/login,/orders, /nope", "multi": True},
                     {"name": "status", "type": "custom", "options": [{"text": "500", "value": "500"}, {"text": "599", "value": "599"}]},
                     {"name": "kind", "type": "constant", "query": "POST"}]
        targets = [{"refId": "A", "expr": 'http_requests_total{route=~"$route"}'},
                   {"refId": "B", "expr": 'http_requests_total{status="${status}"}'},
                   {"refId": "C", "expr": 'http_requests_total{method="$kind"}'}]
        records, _ = self.check({"d.json": dashboard(targets, variables)})
        self.assertEqual([(r["code"], r["fields"]["value"], r["fields"]["variable"]) for r in records],
                         [("E-TEL-010", "/nope", "route"), ("E-TEL-010", "599", "status")])

    def test_query_variables_and_annotations_are_read(self):
        variables = [{"name": "job", "type": "query", "datasource": PROM, "query": "label_values(up, job)"},
                     {"name": "route", "type": "query", "datasource": PROM, "query": {"query": "label_values(http_requests_total, path)", "refId": "x"}},
                     {"name": "old", "type": "query", "datasource": PROM, "definition": "label_values(nope_total, x)"}]
        annotations = {"list": [{"name": "restarts", "datasource": PROM, "enable": True, "iconColor": "red", "expr": "changes(process_start_time_seconds[5m]) > 0"},
                                {"name": "deploys", "datasource": PROM, "enable": True, "iconColor": "red", "expr": "deploys_total"}]}
        records, _ = self.check({"d.json": dashboard([], variables, annotations=annotations)})
        self.assertEqual([(r["code"], r["fields"]["location"]) for r in records],
                         [("E-TEL-009", "/templating/list/1/query/query"), ("E-TEL-008", "/templating/list/2/definition"),
                          ("E-TEL-008", "/annotations/list/1/expr")])

    # -- rules, configurations and promtool files ---------------------------------------------------------------

    def test_a_rule_is_located_by_its_path_and_the_line_its_expression_starts(self):
        rules = "groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: |\n          sum(nope_total) > 0\n      - alert: B\n        expr: up{route=\"/\"} == 0\n"
        records, _ = self.check({"r.yml": rules})
        self.assertEqual(self.codes(records), [("E-TEL-008", "r.yml", 6, 11, "groups[0].rules[0].expr"),
                                               ("E-TEL-009", "r.yml", 8, 15, "groups[0].rules[1].expr")])
        self.assertEqual([r["fields"]["projection"] for r in records], ["A", "B"])

    def test_a_recording_rules_name_and_labels_are_known_to_every_file_of_the_run(self):
        recording = "groups:\n  - name: r\n    rules:\n      - record: route:requests:rate5m\n        expr: sum by (route) (rate(http_requests_total[5m]))\n        labels:\n          team: web\n"
        alerts = ("groups:\n  - name: a\n    rules:\n      - alert: Busy\n        expr: route:requests:rate5m{route=\"/orders\", team=\"web\"} > 100\n"
                  "      - alert: Wrong\n        expr: route:requests:rate5m{status=\"500\"} > 0\n")
        records, _ = self.check({"a.yml": alerts, "r.yml": recording})
        self.assertEqual([(r["code"], r["fields"]["label"], r["fields"]["candidates"]) for r in records], [("E-TEL-009", "status", ["route", "team"])])

    def test_a_configuration_leads_to_its_rules_files_once(self):
        config = "global:\n  scrape_interval: 15s\nrule_files:\n  - rules/*.yml\n  - rules/b.yml\nscrape_configs:\n  - job_name: Shop\n    static_configs: [{targets: [\"127.0.0.1:8080\"]}]\n"
        bad = "groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: nope_total > 0\n"
        records, summary = self.check({"prometheus.yml": config, "rules/a.yml": bad, "rules/b.yml": bad}, paths=["prometheus.yml", "rules"])
        self.assertEqual(sorted(r["file"] for r in records), ["rules/a.yml", "rules/b.yml"])
        self.assertEqual(summary.files, 3)

    def test_a_promtool_file_reads_its_series_and_expressions(self):
        tests = ("rule_files: []\nevaluation_interval: 1m\ntests:\n  - interval: 1m\n    input_series:\n"
                 "      - series: 'http_requests_total{route=\"/orders/1\", status=\"200\"}'\n        values: '0+1x5'\n"
                 "    promql_expr_test:\n      - expr: sum(nope_total)\n        eval_time: 1m\n        exp_samples: []\n")
        records, _ = self.check({"t.yml": tests})
        self.assertEqual([(r["code"], r["fields"]["location"]) for r in records],
                         [("E-TEL-010", "tests[0].input_series[0].series"), ("E-TEL-008", "tests[0].promql_expr_test[0].expr")])

    def test_a_collector_configuration_has_no_queries(self):
        records, summary = self.check({"collector.yml": "receivers:\n  otlp: {}\nservice:\n  pipelines: {}\n"})
        self.assertEqual((records, summary.files, summary.queries), ([], 1, 0))

    def test_foreign_names_are_admitted(self):
        rules = "groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: node_load1{job=\"x\"} > 4\n"
        self.assertEqual(len(self.check({"r.yml": rules})[0]), 1)
        self.assertEqual(self.check({"r.yml": rules}, foreign="node_.*")[0], [])

    # -- generated files ----------------------------------------------------------------------------------------

    def test_the_generated_files_pass_and_a_changed_one_is_stale_whatever_its_queries(self):
        files = dict(G.files(SHOP))
        self.assertEqual(self.check(files)[0], [])
        files["shop.rules.yml"] = files["shop.rules.yml"].replace("up{job=", "nope{job=")
        records, _ = self.check(files)
        self.assertEqual([(r["code"], r["file"], r["fields"]["correction"]) for r in records], [("E-TEL-012", "shop.rules.yml", "fortis metrics --out .")])

    def test_a_copy_without_the_header_is_checked_as_written(self):
        rules = G.rules(SHOP).split("\n", 1)[1].replace("up{job=", "nope{job=")
        self.assertEqual([r["code"] for r in self.check({"mine.rules.yml": rules})[0]], ["E-TEL-008"])

    def test_another_programs_definition_is_stale(self):
        other = json.loads((KIT / "orders" / "orders.telemetry.json").read_text(encoding="utf-8"))
        records, _ = self.check({"x.telemetry.json": json.dumps(other)})
        self.assertEqual([r["code"] for r in records], ["E-TEL-012"])

    # -- what it cannot read ------------------------------------------------------------------------------------

    def test_files_it_cannot_read(self):
        cases = {"broken.json": ("{\n  \"panels\": [\n}", 3), "list.json": ("[1, 2]", 1), "anchor.yml": ("groups: &g\n  - x\n", 1),
                 "other.yml": ("apiVersion: v1\nkind: ConfigMap\n", 1), "norules.yml": ("groups:\n  - name: g\n    rules:\n      - alert: A\n", 4)}
        for name, (text, line) in cases.items():
            with self.subTest(file=name):
                records, _ = self.check({name: text})
                self.assertEqual([(r["code"], r["line"]) for r in records], [("E-TEL-011", line)])
        records, _ = self.check({}, paths=["missing.yml"])
        self.assertEqual([(r["code"], r["message"]) for r in records], [("E-TEL-011", "no such file")])


class Positions(unittest.TestCase):
    def test_every_value_has_its_line_and_column(self):
        text = '{\n  "a": [1, {"b": "x\\"y"}],\n  "c/d": {"e~f": null}\n}\n'
        pos = jsonpos.positions(text)
        self.assertEqual(pos["/a/0"], (2, 9))
        self.assertEqual(pos["/a/1/b"], (2, 19))
        self.assertEqual(pos["/c~1d/e~0f"], (3, 18))
        self.assertEqual(pos[""], (1, 1))


if __name__ == "__main__":
    unittest.main()
