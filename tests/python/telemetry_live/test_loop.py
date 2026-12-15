"""The live view's refresh loop on a fake clock (telemetry/scrape.py's `watch`; PROG-PRD-67; X-1412): the clock
moves only when a read or a sleep says so, and each read answers from a list, so the schedule, the window, the waiting
text, recovery, restarts and the redefinition they trigger are checked in milliseconds, never sleeping. `judge` tells
a Fortis service's /metrics from anything else that answers."""
import unittest

from support import ROOT  # noqa: F401  (puts the repository on the path)
from telemetry import live as L
from telemetry import scrape as S

SECOND = L.SECOND
URL = "http://127.0.0.1:8080/metrics"


def exposition(requests: int, start="100.5", ready=1, extra=""):
    out = ["# HELP http_requests_total Requests answered, by method, route template and status.",
           "# TYPE http_requests_total counter",
           f'http_requests_total{{method="GET",route="/",status="200"}} {requests}']
    if ready is not None:
        out += ["# TYPE service_ready gauge", f"service_ready {ready}"]
    if start is not None:
        out += ["# TYPE process_start_time_seconds gauge", f"process_start_time_seconds {start}"]
    return "\n".join(out) + "\n" + extra


class Clock:
    def __init__(self):
        self.ns = 0
        self.sleeps = []

    def __call__(self):
        return self.ns

    def wall(self):
        return 1796818000 * SECOND + self.ns

    def sleep(self, ns):
        assert ns > 0, ns
        self.sleeps.append(ns)
        self.ns += ns


class Service:
    """Reads that answer from a list, each taking `cost` seconds of the fake clock: an exposition text, an Answer, or
    None for a refused connection."""

    def __init__(self, clock, answers, cost=0.1):
        self.clock, self.answers, self.cost = clock, list(answers), cost
        self.reads = []

    def __call__(self, url, seconds):
        self.reads.append(self.clock.ns)
        answer = self.answers.pop(0)
        cost = self.cost
        if isinstance(answer, tuple):
            answer, cost = answer
        self.clock.ns += int(cost * SECOND)
        if answer is None:
            return S.Answer(error="connection refused")
        if isinstance(answer, S.Answer):
            return answer
        return S.Answer(200, answer)


def run(answers, rounds=None, interval=2, window=10, once=False, rederive=None, cost=0.1, definition=None):
    clock = Clock()
    service = Service(clock, answers, cost)
    seen = []
    view = S.View(URL, definition, {"port_from": "initialiser", "notes": ["port 8080: the configuration's initialiser"]},
                  interval=interval, window=window, deadline=interval, once=once, rederive=rederive)
    last = S.watch(view, service, clock, clock.wall, clock.sleep, seen.append, rounds if rounds is not None else len(answers))
    return last, seen, service, clock


class Schedule(unittest.TestCase):
    def test_one_read_each_interval_measured_from_the_first(self):
        _, seen, service, clock = run([exposition(n) for n in range(5)])
        self.assertEqual(service.reads, [0, 2 * SECOND, 4 * SECOND, 6 * SECOND, 8 * SECOND])
        self.assertEqual(clock.sleeps, [int(1.9 * SECOND)] * 4)
        self.assertEqual(len(seen), 5)

    def test_a_slow_read_skips_the_ticks_it_overran_and_says_so(self):
        answers = [exposition(1), (exposition(2), 5), exposition(3)]
        _, seen, service, _ = run(answers)
        self.assertEqual(service.reads, [0, 2 * SECOND, 8 * SECOND])
        self.assertIn("slow: the last read of /metrics took longer than 2 s", seen[1]["notes"])
        self.assertNotIn("slow: the last read of /metrics took longer than 2 s", seen[2]["notes"])

    def test_a_read_past_its_deadline_keeps_the_last_figures_and_says_so(self):
        late = S.Answer(error="no answer within 2 s", late=True)
        _, seen, _, _ = run([exposition(1), (late, 2), exposition(3)])
        self.assertTrue(seen[1]["up"])
        self.assertEqual(seen[1]["routes"], seen[0]["routes"])
        self.assertIn("slow: the last read of /metrics took longer than 2 s", seen[1]["notes"])

    def test_the_window_reaches_back_its_seconds_and_no_further(self):
        _, seen, _, _ = run([exposition(n) for n in range(9)])
        self.assertIsNone(seen[0]["window"])
        self.assertEqual(seen[1]["window"], {"seconds": "2", "scrapes": 2})
        self.assertEqual(seen[5]["window"], {"seconds": "10", "scrapes": 6})
        self.assertEqual(seen[8]["window"], {"seconds": "10", "scrapes": 6})
        self.assertEqual(seen[8]["routes"][0]["now"], {"per_second": "0.5", "requests": 5, "server_error_share": "0"})

    def test_rates_never_go_negative(self):
        _, seen, _, _ = run([exposition(n * 3) for n in range(7)])
        for s in seen[1:]:
            self.assertGreaterEqual(float(s["routes"][0]["now"]["per_second"]), 0)


class Waiting(unittest.TestCase):
    def test_nothing_answers_then_the_service_starts(self):
        _, seen, service, _ = run([None, None, exposition(0), exposition(4)])
        self.assertEqual([s["up"] for s in seen], [False, False, True, True])
        self.assertEqual(seen[0]["reason"], f"nothing answers at {URL} (connection refused)")
        self.assertEqual(seen[0]["interval"], 2)
        self.assertIn("Waiting; this view starts when it answers.", L.render(seen[0], 100))
        self.assertFalse(seen[2]["restarted"])
        self.assertEqual(seen[3]["window"]["scrapes"], 2)
        self.assertEqual(len(service.reads), 4)

    def test_once_makes_one_attempt(self):
        last, seen, service, _ = run([None, exposition(1)], rounds=1, once=True, window=None)
        self.assertEqual((len(seen), len(service.reads), S.outcome(last)), (1, 1, 1))
        self.assertNotIn("Waiting", L.render(last, 100))

    def test_once_with_a_window_reads_twice_the_window_apart(self):
        last, seen, service, clock = run([exposition(10), exposition(30)], rounds=2, interval=10, window=10, once=True)
        self.assertEqual(service.reads, [0, 10 * SECOND])
        self.assertEqual(last["window"], {"seconds": "10", "scrapes": 2})
        self.assertEqual(last["routes"][0]["now"]["per_second"], "2")
        self.assertIsNone(last["interval"])
        self.assertEqual(S.outcome(last), 0)

    def test_once_with_a_window_stops_when_the_first_read_finds_nothing(self):
        last, seen, service, _ = run([None, exposition(1)], rounds=2, interval=10, window=10, once=True)
        self.assertEqual((len(service.reads), last["up"], S.outcome(last)), (1, False, 1))


class Restarting(unittest.TestCase):
    def test_a_new_start_time_drops_the_older_readings_and_derives_again(self):
        derived = []

        def rederive():
            derived.append(1)
            return None if len(derived) > 1 else {"package": {"name": "p"}, "service": {"head": "H"}, "metrics": []}
        answers = [exposition(5), exposition(6), exposition(1, start="200.25"), exposition(2, start="200.25"), exposition(1, start="300")]
        _, seen, _, _ = run(answers, rederive=rederive)
        self.assertEqual([s["restarted"] for s in seen], [False, False, True, True, True])
        self.assertIsNone(seen[2]["window"])
        self.assertEqual(seen[2]["routes"][0]["since_start"]["requests"], 1)
        self.assertEqual(seen[2]["package"], "p")
        self.assertEqual(seen[3]["routes"][0]["now"]["requests"], 1)
        self.assertEqual(len(derived), 2)
        self.assertEqual(seen[4]["package"], "p")
        self.assertIn(S.STALE, seen[4]["notes"])
        self.assertTrue(seen[4]["stale"])

    def test_without_a_start_time_a_refusal_between_readings_is_a_restart(self):
        answers = [exposition(5, start=None), None, exposition(7, start=None)]
        _, seen, _, _ = run(answers)
        self.assertTrue(seen[2]["restarted"])
        self.assertIsNone(seen[2]["window"])

    def test_a_late_read_is_no_restart(self):
        late = S.Answer(error="no answer within 2 s", late=True)
        _, seen, _, _ = run([exposition(5, start=None), (late, 2), exposition(7, start=None)])
        self.assertFalse(seen[2]["restarted"])
        self.assertEqual(seen[2]["window"]["scrapes"], 2)

    def test_with_a_start_time_a_refusal_alone_is_no_restart(self):
        _, seen, _, _ = run([exposition(5), None, exposition(7)])
        self.assertFalse(seen[2]["restarted"])
        self.assertEqual(seen[2]["routes"][0]["now"]["requests"], 2)


class Judging(unittest.TestCase):
    def judged(self, answer):
        return S.judge(answer, URL, 1, 2)

    def test_a_fortis_metrics_is_read(self):
        reading, why = self.judged(S.Answer(200, exposition(3)))
        self.assertIsNone(why)
        self.assertEqual((reading.at, reading.wall), (1, 2))

    def test_what_else_can_answer(self):
        cases = [
            (S.Answer(error="connection refused"), f"nothing answers at {URL} (connection refused)"),
            (S.Answer(404, "no"), f"{URL} answered 404: another service holds the port, or one built before its head listed operations"),
            (S.Answer(500, ""), f"{URL} answered 500, not a Fortis service's /metrics"),
            (S.Answer(200, "<html>\n"), f"{URL} answered text that is not the Prometheus text format (line 1: a metric name expected)"),
            (S.Answer(200, "up 1\n"), f"{URL} answered no http_requests_total: it is not a Fortis service's /metrics"),
        ]
        for answer, why in cases:
            with self.subTest(why=why):
                self.assertEqual(self.judged(answer), (None, why))

    def test_drift_makes_once_fail(self):
        snap = {"up": True, "drift": {"unlisted": ["x"], "missing": []}}
        self.assertEqual(S.outcome(snap), 1)
        self.assertEqual(S.outcome(dict(snap, drift={"unlisted": [], "missing": ["y"]})), 1)
        self.assertEqual(S.outcome(dict(snap, drift={"unlisted": [], "missing": []})), 0)


class Invocation(unittest.TestCase):
    def test_switches_and_their_values(self):
        opts, wrong = S.parse(["shop", "--once", "--window", "10", "--url=http://h:1", "--all"])
        self.assertIsNone(wrong)
        self.assertEqual((opts["folder"], opts["once"], opts["window"], opts["url"], opts["all"]), ("shop", True, 10, "http://h:1", True))
        for rest, why in ((["--window"], "--window needs a value"), (["--interval", "0"], "--interval takes a whole number of seconds, at least 1"),
                          (["--window", "x"], "--window takes a whole number of seconds, at least 1"), (["a", "b"], "one package at most"),
                          (["--window", "1", "--interval", "2"], "--window must be at least --interval"),
                          (["--grafanna"], "--grafanna is not a switch of this command")):
            with self.subTest(rest=rest):
                self.assertEqual(S.parse(rest), (None, why))

    def test_a_url_gets_metrics_when_it_has_no_path(self):
        self.assertEqual(S.metrics_url("http://10.0.0.5:9000"), "http://10.0.0.5:9000/metrics")
        self.assertEqual(S.metrics_url("10.0.0.5:9000/"), "http://10.0.0.5:9000/metrics")
        self.assertEqual(S.metrics_url("https://shop.example/internal/metrics"), "https://shop.example/internal/metrics")
        self.assertIsNone(S.metrics_url("ftp://h/metrics"))


if __name__ == "__main__":
    unittest.main()
