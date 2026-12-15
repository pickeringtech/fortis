"""The live view's figures and screen (telemetry/live.py; Platform 6.8; PROG-PRD-67; X-1412): each row of
tests/cases/telemetry/live.json gives a definition, the scrapes with the times they arrived, the view's context and a
width, and holds the snapshot record and the screen to their bytes; the quantile rows hold the estimate to
Prometheus's. Every snapshot is valid against reference/schemas/telemetry.schema.json."""
import json
import unittest
from fractions import Fraction

from support import ROOT, read_cases, table_tests
import diagnostics
from telemetry import exposition as X
from telemetry import live as L

CASES = ROOT / "tests" / "cases" / "telemetry"
SCHEMA = json.loads((ROOT / "reference" / "schemas" / "telemetry.schema.json").read_text(encoding="utf-8"))


def definition(name):
    return None if name is None else json.loads((CASES / "live" / "definitions" / f"{name}.json").read_text(encoding="utf-8"))


def snapshot_of(data):
    readings = [L.reading(s["text"], s["at"], s["wall"]) for s in data["scrapes"]]
    d = definition(data["definition"])
    if readings:
        return L.snapshot(d, readings, data["context"])
    return L.down(d, data["context"], data["wall"], data["context"]["reason"])


def check(test, data, expect):
    if "quantile" in data:
        buckets = [(None if b == "+Inf" else Fraction(b), Fraction(c)) for b, c in data["buckets"]]
        test.assertEqual(L._duration(L.quantile(Fraction(data["quantile"]), buckets)), expect["value"])
        return
    snap = snapshot_of(data)
    test.assertEqual(json.loads(L.line(snap)), expect["snapshot"])
    test.assertEqual(diagnostics.schema_errors(snap, SCHEMA), [])
    screen = L.render(snap, data["width"], data["colour"])
    test.assertEqual(screen, (CASES / expect["screen"]).read_text(encoding="utf-8"))
    for line in screen.split("\n"):
        test.assertLessEqual(L._visible(line), data["width"], line)


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/live.json", check)


class Line(unittest.TestCase):
    def test_a_snapshot_is_one_compact_line_with_its_keys_sorted(self):
        row = next(r for r in read_cases("telemetry/live.json") if r["name"] == "the_shop_at_100_columns")
        line = L.line(snapshot_of(row["input"]))
        self.assertNotIn("\n", line)
        self.assertEqual(line, json.dumps(json.loads(line), sort_keys=True, separators=(",", ":"), ensure_ascii=False))


class Arithmetic(unittest.TestCase):
    def test_rounding_is_half_to_even_and_drops_trailing_zeros(self):
        self.assertEqual(L.decimal(Fraction(5, 2), 0), "2")
        self.assertEqual(L.decimal(Fraction(7, 2), 0), "4")
        self.assertEqual(L.decimal(Fraction(1, 3), 3), "0.333")
        self.assertEqual(L.decimal(Fraction(1, 2), 3), "0.5")
        self.assertEqual(L.decimal(Fraction(0), 6), "0")
        self.assertEqual(L.decimal(Fraction(-1, 8), 2), "-0.12")
        self.assertEqual(L.decimal(Fraction(10004, 1000), 3), "10.004")

    def test_a_rate_divides_by_the_time_measured_without_extrapolating(self):
        older = L.reading('http_requests_total{method="GET",route="/",status="200"} 10\n', 0, 0)
        newer = L.reading('http_requests_total{method="GET",route="/",status="200"} 13\n', 3 * L.SECOND + 1, 0)
        snap = L.snapshot(None, [older, newer], {"url": "http://h/metrics", "window": 10})
        self.assertEqual(snap["routes"][0]["now"]["per_second"], "1")            # 3 / 3.000000001, to three places
        self.assertEqual(snap["window"], {"seconds": "3", "scrapes": 2})

    def test_the_screen_writes_rates_shares_and_durations_as_a_person_reads_them(self):
        self.assertEqual([L._per_second(t) for t in ("0", "0.04", "0.05", "0.06", "1.25", "1234.5")],
                         ["0", "<0.1/s", "<0.1/s", "0.1/s", "1.2/s", "1,234.5/s"])
        self.assertEqual([L._percent(t) for t in ("0", "0.019", "0.02", "1")], ["0%", "1.9%", "2.0%", "100%"])
        self.assertEqual([L._seconds(t) for t in ("0.0002", "0.00004", "0.003", "0.0175", "0.425", "1.4", ">10")],
                         ["0.2 ms", "<0.1 ms", "3 ms", "18 ms", "425 ms", "1.4 s", "> 10 s"])


class Restarts(unittest.TestCase):
    TEXT = 'http_requests_total{method="GET",route="/",status="200"} %d\n'

    def test_the_start_time_decides_when_the_service_serves_it(self):
        a = L.reading(self.TEXT % 5 + "process_start_time_seconds 100.5\n", 0, 0)
        same = L.reading(self.TEXT % 7 + "process_start_time_seconds 100.5\n", 1, 0)
        other = L.reading(self.TEXT % 9 + "process_start_time_seconds 104.25\n", 2, 0)
        self.assertFalse(L.restarted(a, same))
        self.assertTrue(L.restarted(a, other))

    def test_without_it_a_counter_that_falls_or_goes_is_a_restart(self):
        a = L.reading(self.TEXT % 5, 0, 0)
        self.assertFalse(L.restarted(a, L.reading(self.TEXT % 6, 1, 0)))
        self.assertTrue(L.restarted(a, L.reading(self.TEXT % 4, 1, 0)))
        self.assertTrue(L.restarted(a, L.reading('http_requests_total{method="GET",route="/a",status="200"} 9\n', 1, 0)))

    def test_a_gauge_that_falls_is_no_restart(self):
        a = L.reading(self.TEXT % 5 + 'http_requests_in_flight{route="/"} 3\n', 0, 0)
        self.assertFalse(L.restarted(a, L.reading(self.TEXT % 5 + 'http_requests_in_flight{route="/"} 0\n', 1, 0)))


class Screen(unittest.TestCase):
    def test_no_line_is_wider_than_the_screen_at_any_width(self):
        for row in read_cases("telemetry/live.json"):
            if "scrapes" not in row["input"]:
                continue
            snap = snapshot_of(row["input"])
            for width in range(20, 131, 7):
                for colour in (False, True):
                    for line in L.render(snap, width, colour).split("\n"):
                        self.assertLessEqual(L._visible(line), width, (row["name"], width, line))

    def test_without_colour_there_is_no_escape(self):
        for row in read_cases("telemetry/live.json"):
            if "scrapes" in row["input"]:
                self.assertNotIn("\x1b", L.render(snapshot_of(row["input"]), 100, False), row["name"])

    def test_a_histogram_series_of_the_drift_is_one_line(self):
        keys = ['h_bucket{route="/a",le="0.1"}', 'h_bucket{route="/a",le="+Inf"}', 'h_sum{route="/a"}', 'h_count{route="/a"}',
                'c_total{route="/a"}', 'g_bucket{le="1"}', "g_sum", "g_count"]
        self.assertEqual(L._series(keys), ['h_bucket{route="/a", …}', 'c_total{route="/a"}', "g_bucket{…}"])

    def test_the_reader_is_the_truth_checks(self):
        self.assertIs(L.X, X)


class OnceProblems(unittest.TestCase):
    """What the truth check asserts of the view's `--once` snapshot of a served example: counts equal to a later scrape."""
    TEXT = ('# TYPE http_requests_total counter\n'
            'http_requests_total{method="GET",route="/",status="200"} %d\n'
            'http_requests_total{method="GET",route="/metrics",status="200"} %d\n'
            '# TYPE http_request_duration_seconds histogram\n'
            'http_request_duration_seconds_bucket{method="GET",route="/",le="0.005"} %d\n'
            'http_request_duration_seconds_bucket{method="GET",route="/",le="+Inf"} %d\n'
            'http_request_duration_seconds_sum{method="GET",route="/"} 0.004\n'
            'http_request_duration_seconds_count{method="GET",route="/"} %d\n'
            '# TYPE http_request_failures_total counter\n'
            'http_request_failures_total{route="/",code="data.busy"} %d\n'
            "# TYPE service_ready gauge\nservice_ready 1\n")

    def snap(self, n, failures=0):
        s = L.snapshot(None, [L.reading(self.TEXT % (n, 1, n, n, n, failures), 0, 0)], {"url": "http://h/metrics", "window": None})
        s["drift"] = {"checked": True, "unlisted": [], "missing": []}
        return s

    def test_a_snapshot_that_matches_the_later_scrape(self):
        # the later scrape has the view's own read on /metrics, which the routes leave out
        self.assertEqual(L.once_problems(self.snap(3, 1), self.TEXT % (3, 2, 3, 3, 3, 1)), [])

    def test_a_count_that_differs(self):
        got = L.once_problems(self.snap(3), self.TEXT % (4, 2, 4, 4, 4, 0))
        self.assertEqual(len(got), 1)
        self.assertTrue(got[0].startswith("requests and server errors by method and route"), got)

    def test_a_failure_count_that_differs_and_drift(self):
        s = self.snap(3)
        s["drift"]["unlisted"] = ['x_total{a="b"}']
        got = L.once_problems(s, self.TEXT % (3, 2, 3, 3, 3, 1))
        self.assertEqual([g.split(":")[0] for g in got], ["drift", "failures"])

    def test_nothing_read_and_quantiles_out_of_order(self):
        self.assertEqual(L.once_problems({"up": False, "reason": "nothing answers"}, ""), ["the view read nothing: nothing answers"])
        s = self.snap(3)
        s["routes"][0]["since_start"].update(p50=">10", p95="0.004")
        self.assertEqual(L.once_problems(s, self.TEXT % (3, 2, 3, 3, 3, 0)), ["GET /: p50 >10 above p95 0.004"])

    def test_the_exercise_s_requests_are_their_sum(self):
        self.assertEqual(L.once_problems(self.snap(3), self.TEXT % (3, 2, 3, 3, 3, 0), sent=4),
                         ["the view counts 3 requests; the exercise sent 4"])


if __name__ == "__main__":
    unittest.main()
