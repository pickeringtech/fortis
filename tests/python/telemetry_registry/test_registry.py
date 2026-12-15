"""v0.3 R10, R11, R12 (X-908, X-909): the metric registry's exposition and the request log and access records, over
the tables fortis-runtime shares (tests/cases/telemetry/metrics.json, records.json)."""
import unittest
from support import forall, table_tests
from interpreter import metrics, records


def check_metrics(test, data, expect):
    test.assertEqual(metrics.run(data["events"]), expect["text"])


def check_records(test, data, expect):
    args = {k: v for k, v in data.items() if k not in ("record", "connection")}
    # a run's record and a run's log record (Platform 5.5; X-1410)
    makers = {"access": records.access, "job": records.job, "job_log": records.job_log}
    rec = makers.get(data["record"], records.request_log)(**args)
    if "connection" in data:
        # a served request's connection, as interpreter/server.py adds it before the record is written (X-1295)
        c = data["connection"]
        rec.update(client=c["client"], scheme='https' if c["secure"] else 'http')
        if c["timed_out"]: rec['timeout'] = True
    test.assertEqual(records.lines(rec), (expect["json"], expect["text"]))


class Exposition(unittest.TestCase):
    @forall(lambda rng: rng.randrange(0, 10**12))
    def test_seconds_round_trip_exactly(self, ns):
        from decimal import Decimal
        self.assertEqual(Decimal(metrics.seconds(ns)) * 10**9, ns)

    @forall(lambda rng: [rng.randrange(0, 2 * 10**10) for _ in range(rng.randrange(1, 20))])
    def test_buckets_are_cumulative(self, durations):
        r = metrics.Registry()
        for d in durations:
            r.request_finished("GET", "/a", 200, d)
        counts = r.durations[("GET", "/a")]
        self.assertEqual(counts[:-2], sorted(counts[:-2]))
        self.assertEqual(counts[-2], len(durations))


    def test_reset_empties_the_registry_as_a_test_activation_starts_it(self):
        r = metrics.Registry()
        r.count("OrderPlaced", [("large", "true")])
        r.request_started("/a")
        r.request_finished("GET", "/a", 404, 5, "x.missing")
        r.reset()
        self.assertEqual(r.exposition(), metrics.run([]))


class Histograms(unittest.TestCase):
    def test_host_cap_keeps_first_64_and_known_hosts(self):
        r = metrics.Registry()
        for i in range(66):
            r.record_client("GET", f"host{i}", "200", 1)
        r.record_client("GET", "host0", "200", 1)
        text = r.exposition()
        self.assertIn('server_address="host0",status="200"} 2', text)
        self.assertIn('server_address="other",status="200"} 2', text)
        self.assertNotIn('server_address="host64"', text)
        self.assertEqual(text.count('http_client_request_duration_seconds_count{'), 65)

    def test_reset_removes_histograms_tracing_and_host_cap(self):
        r = metrics.Registry()
        r.record_db("select", "orders", 100)
        for i in range(64):
            r.record_client("GET", f"host{i}", "error", 100)
        r.set_tracing(True)
        r.spans_dropped(3)
        r.reset()
        self.assertEqual(r.exposition(), metrics.run([]))
        r.record_client("GET", "fresh", "200", 1)
        self.assertIn('server_address="fresh"', r.exposition())

    def test_drops_visible_only_while_tracing_enabled(self):
        r = metrics.Registry()
        r.spans_dropped(3)
        self.assertNotIn("telemetry_spans_dropped", r.exposition())
        r.set_tracing(True)
        self.assertIn("telemetry_spans_dropped_total 3", r.exposition())
        r.set_tracing(False)
        self.assertNotIn("telemetry_spans_dropped", r.exposition())


class Records(unittest.TestCase):
    pass


table_tests(Exposition, "telemetry/metrics.json", check_metrics)
table_tests(Records, "telemetry/records.json", check_records)

table_tests(Histograms, "telemetry/histograms.json", check_metrics)
