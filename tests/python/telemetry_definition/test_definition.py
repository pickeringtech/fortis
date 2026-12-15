"""The telemetry definition's derivation (telemetry/definition.py; Platform 6.8; PROG-PRD-66; X-1412): the rows of
tests/cases/telemetry/definition.json, each a program and facts of its definition (routes, statuses, codes, counted
labels, listening, log statements, spans, a program that runs and ends, a single file); every example service's
definition valid against reference/schemas/telemetry.schema.json, byte-identical when derived twice; and the drift
function the live view shares (`unlisted`, `missing`)."""
import json
import os
import tempfile
import unittest

from support import ROOT, table_tests
import diagnostics
from telemetry import definition as D
from telemetry import exposition as X

SCHEMA = json.loads((ROOT / "reference" / "schemas" / "telemetry.schema.json").read_text(encoding="utf-8"))
EXAMPLES = ["examples/showcase/v0.3.0-orders-service", "examples/showcase/v0.3.1-persistent-orders", "examples/showcase/v0.4.0-shop",
            "examples/showcase/v0.5.0-shop", "examples/showcase/v0.7.0-quotes", "docker/example", "reference/templates/web",
            "examples/apps/ledger", "tests/fixtures/telemetry/jobs-service"]


def subset(got, want):
    return {k: got.get(k) for k in want} if isinstance(want, dict) and isinstance(got, dict) else got


def fact(d, selector):
    parts = selector.split(".")
    head = parts[0]
    if head == "metrics":
        fam = next(f for f in d["metrics"] if f["name"] == parts[1])
        if parts[2] == "buckets":
            return fam["buckets"]
        lab = next(lab for lab in fam["labels"] if lab["name"] == parts[2])
        return {k: v for k, v in lab.items() if k != "name"}
    if head == "counter":
        return next(f for f in d["metrics"] if f["name"] == parts[1])
    if head == "spans" and len(parts) > 2:
        span = next(s for s in d["traces"]["spans"] if s["kind"] == parts[1])
        return next(a for a in span["attributes"] if a["key"] == ".".join(parts[2:]))
    if selector == "spans":
        return [[s["kind"], s["name"]] for s in d["traces"]["spans"]]
    if selector == "service.routes":
        return [[r["method"], r["route"], r["handler"], r["status"]] for r in d["service"]["routes"]]
    if selector == "service.listens":
        return d["service"]["listens"]
    if selector == "service.files":
        return d["service"]["files"]
    if head == "collect":
        return next(c for c in d["collect"] if c["signal"] == parts[1])
    if selector == "resource":
        return [r["key"] for r in d["traces"]["resource"]]
    if selector == "records":
        return [r["kind"] for r in d["records"]]
    if selector == "statements":
        log = next((r for r in d["records"] if r["kind"] == "log"), {"statements": []})
        return [[s["function"], s["level"], s["message"], s["fields"], s["request"]] for s in log["statements"]]
    if selector == "families":
        return [[f["name"], f["type"], f["present"]] for f in d["metrics"]]
    if selector == "exit":
        return [e["status"] for e in d["exit"]]
    if selector == "endpoints.metrics":
        return d["endpoints"]["metrics"]
    if selector == "endpoints.ready.checks":
        return d["endpoints"]["ready"]["checks"]
    return d[selector]


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as root:
        for rel, text in data["files"].items():
            path = os.path.join(root, *rel.split("/"))
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(text)
        target = root if "project.yaml" in data["files"] else os.path.join(root, next(iter(data["files"])))
        d = D.derive(target, "1.1.0")
    test.assertEqual(diagnostics.schema_errors(d, SCHEMA), [])
    for selector, want in expect.items():
        with test.subTest(fact=selector):
            test.assertEqual(subset(fact(d, selector), want), want)


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/definition.json", check)


class Examples(unittest.TestCase):
    def test_every_example_derives_a_valid_definition_and_the_same_bytes_twice(self):
        for example in EXAMPLES:
            with self.subTest(example=example):
                d = D.derive(str(ROOT / example), "1.1.0")
                self.assertEqual(diagnostics.schema_errors(d, SCHEMA), [])
                self.assertEqual(D.dumps(d), D.dumps(D.derive(str(ROOT / example), "1.1.0")))
                self.assertTrue(D.text(d).endswith("\n"))

    def test_the_keys_come_in_the_schemas_order(self):
        d = D.derive(str(ROOT / "reference" / "templates" / "web"), "1.1.0")
        self.assertEqual(list(d), SCHEMA["$defs"]["definition"]["required"])


GOLDEN = {"orders": "examples/showcase/v0.3.0-orders-service", "persistent-orders": "examples/showcase/v0.3.1-persistent-orders",
          "shop04": "examples/showcase/v0.4.0-shop", "shop05": "examples/showcase/v0.5.0-shop", "quotes": "examples/showcase/v0.7.0-quotes",
          "guests": "docker/example", "starter": "reference/templates/web", "ledger": "examples/apps/ledger",
          "receipts": "tests/cases/telemetry/receipts", "jobs": "tests/fixtures/telemetry/jobs-service"}


class Text(unittest.TestCase):
    def test_each_example_reads_as_its_golden_text(self):
        """tests/cases/telemetry/definitions/NAME.txt, derived under toolchain 1.1.0: a change to the derivation or to an
        example shows here first; the truth check decides whether it is right."""
        for name, example in GOLDEN.items():
            with self.subTest(example=example):
                want = (ROOT / "tests" / "cases" / "telemetry" / "definitions" / f"{name}.txt").read_text(encoding="utf-8")
                self.assertEqual(D.text(D.derive(str(ROOT / example), "1.1.0")), want)


class Drift(unittest.TestCase):
    def setUp(self):
        self.d = D.derive(str(ROOT / "reference" / "templates" / "web"), "1.1.0")
        from interpreter import metrics
        r = metrics.Registry()
        r.request_finished("GET", "/notes/{id}", 200, 1_000_000)
        self.text = r.exposition() + metrics.gauges(True, 0)

    def test_a_scrape_of_the_definitions_service_has_no_drift(self):
        e = X.read(self.text)
        self.assertEqual((D.unlisted(self.d, e), D.missing(self.d, e)), ([], []))

    def test_a_route_this_folder_does_not_have_is_unlisted(self):
        e = X.read(self.text.replace('route="/notes/{id}"', 'route="/orders"'))
        self.assertIn('http_requests_total{method="GET",route="/orders",status="200"}', D.unlisted(self.d, e))

    def test_a_gauge_absent_is_missing(self):
        e = X.read(self.text.split("# HELP service_ready")[0])
        self.assertEqual(D.missing(self.d, e), ["service_ready", "process_start_time_seconds"])

    def test_a_scrape_of_a_service_with_jobs_has_no_drift_and_its_job_families_are_always_there(self):
        """Platform 5.5, 6.8 (X-1410): the four job families, every series from the start, are what the definition says."""
        d = D.derive(str(ROOT / "tests" / "fixtures" / "telemetry" / "jobs-service"), "1.1.0")
        from interpreter import metrics
        names = ["telemetry.jobs.main.Shop.sendReceipt", "telemetry.jobs.main.Shop.tick", "telemetry.jobs.main.Shop.purge"]
        r = metrics.Registry()
        r.set_jobs(names)
        r.job_ended(names[0], "retrying", 2_000_000)
        r.job_gauges(names[0], 1, 0)
        r.request_finished("GET", "/metrics", 200, 1_000_000)
        e = X.read(r.exposition() + metrics.gauges(True, 0))
        self.assertEqual((D.unlisted(d, e), D.missing(d, e)), ([], []))
        self.assertEqual(D.missing(d, X.read(r.exposition().split("# HELP job_runs_total")[0] + metrics.gauges(True, 0))),
                         ["job_runs_total", "job_run_duration_seconds", "jobs_waiting", "jobs_running"])
        r2 = metrics.Registry()
        r2.set_jobs(names + ["telemetry.jobs.main.Shop.other"])
        self.assertIn('jobs_waiting{name="telemetry.jobs.main.Shop.other"}', D.unlisted(d, X.read(r2.exposition())))

    def test_an_open_bound_counts_distinct_values(self):
        d = {"metrics": [{"name": "c", "type": "counter", "present": "always", "labels": [{"name": "host", "open": {"bound": 2, "overflow": "other"}}]}]}
        e = X.read('# TYPE c counter\nc{host="a"} 1\nc{host="b"} 1\nc{host="c"} 1\nc{host="other"} 1\n')
        self.assertEqual(D.unlisted(d, e), ['c{host="c"}'])


if __name__ == "__main__":
    unittest.main()
