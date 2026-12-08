"""The v1.0 performance apparatus (benchmarks/v1_quiet.py, benchmarks/crud/crud_bench.py): its decision rule, its
contract checks, its replay of the load plan and its checks of every unit, its machine counters, its builds, its
calibration, its admissibility, its attempts and its discovery of the baselines' runtimes. Nothing here measures,
builds or starts a server."""
import contextlib
import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import unittest
from unittest import mock

from support import ROOT


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


crud = load("crud_bench", "benchmarks/crud/crud_bench.py")
quiet = load("v1_quiet", "benchmarks/v1_quiet.py")
RID = "0123456789abcdef0123456789abcdef"


class Verdicts(unittest.TestCase):
    def test_a_latency_ratio_is_judged_against_its_upper_bound(self):
        self.assertEqual(crud.verdict(1.2, (1.1, 1.4), 1.5, "at most"), "met")
        self.assertEqual(crud.verdict(1.4, (1.3, 1.6), 1.5, "at most"), "inconclusive (interval straddles 1.5)")
        self.assertEqual(crud.verdict(1.6, (1.4, 1.8), 1.5, "at most"), "not met")
        self.assertEqual(crud.verdict(1.5, (1.5, 1.5), 1.5, "at most"), "met")

    def test_a_throughput_ratio_is_judged_against_its_lower_bound(self):
        self.assertEqual(crud.verdict(0.95, (0.92, 0.97), 0.90, "at least"), "met")
        self.assertEqual(crud.verdict(0.93, (0.88, 0.97), 0.90, "at least"), "inconclusive (interval straddles 0.9)")
        self.assertEqual(crud.verdict(0.85, (0.80, 0.95), 0.90, "at least"), "not met")

    def test_the_interval_resamples_whole_rounds_and_is_repeatable(self):
        pairs = [(1.0 + i / 100, 1.0) for i in range(15)]
        lo, hi = crud.ratio_ci(pairs)
        self.assertEqual((lo, hi), crud.ratio_ci(pairs))
        self.assertLessEqual(lo, 1.07)
        self.assertGreaterEqual(hi, 1.07)
        self.assertEqual(crud.ratio_ci([(2.0, 1.0)] * 5), (2.0, 2.0))

    def test_the_interval_takes_the_nearest_ranks_at_both_ends(self):
        # ranks 50 and 1950 of 2,000 (the review found the low end at rank 51)
        self.assertEqual(crud.nearest_ranks(list(range(2000))), (49, 1949))
        self.assertEqual(crud.nearest_ranks(list(range(100))), (2, 97))
        self.assertEqual(crud.nearest_ranks([7]), (7, 7))

    def test_every_planned_round_must_be_complete(self):
        c = crud.compare([1.0] * 15, [1.0] * 15, 1.5, "at most")
        self.assertEqual((c["rounds"], c["ratio"], c["verdict"]), (15, 1.0, "met"))
        # one good pair and fourteen missing rounds judge nothing (the review's case): the figures stay as diagnostics
        c = crud.compare([1.0] + [None] * 14, [1.0] * 15, 1.5, "at most")
        self.assertEqual(c["verdict"], "not run")
        self.assertIn("1 of 15", c["why"])
        self.assertEqual(c["ratio"], 1.0)
        self.assertEqual(crud.compare([2.0, 2.0], [1.0, 1.0], 1.5, "at most", planned=3)["verdict"], "not run")
        self.assertEqual(crud.compare([], [], 1.5, "at most", planned=15)["verdict"], "not run")
        self.assertEqual(crud.compare([1.0], [0.0], 1.5, "at most")["verdict"], "not run")

    def test_a_reading_keeps_misses_or_straddles_its_budget(self):
        self.assertEqual(crud.position(1.05, (1.02, 1.08), 1.10, "at most"), "keeps")
        self.assertEqual(crud.position(1.12, (1.11, 1.15), 1.10, "at most"), "misses")
        self.assertEqual(crud.position(1.08, (1.05, 1.12), 1.10, "at most"), "straddles")
        self.assertEqual(crud.position(1.12, (1.08, 1.15), 1.10, "at most"), "straddles")
        self.assertEqual(crud.position(0.95, (0.92, 0.97), 0.90, "at least"), "keeps")
        self.assertEqual(crud.position(0.85, (0.80, 0.88), 0.90, "at least"), "misses")

    def test_a_latency_figure_is_judged_end_to_end_and_the_adjusted_reading_only_withholds(self):
        # X-1270, after the fourth reviews: the end-to-end reading is judged; the floor and PHP's registry cost are
        # diagnostics, and where the adjusted reading disagrees, or either interval crosses the budget, the verdict is
        # inconclusive
        keeps, misses = (1.05, (1.02, 1.08)), (1.20, (1.15, 1.25))
        self.assertEqual(crud.readings_verdict(keeps, keeps, 1.10, "at most"), "met")
        self.assertEqual(crud.readings_verdict(misses, misses, 1.10, "at most"), "not met")
        self.assertIn("different sides", crud.readings_verdict(keeps, misses, 1.10, "at most"))
        self.assertIn("different sides", crud.readings_verdict(misses, keeps, 1.10, "at most"))
        # an over-budget estimate whose interval reaches back inside is no longer "not met", under either reading
        self.assertIn("straddles", crud.readings_verdict((1.12, (1.08, 1.15)), misses, 1.10, "at most"))
        self.assertIn("straddles", crud.readings_verdict(misses, (1.12, (1.08, 1.15)), 1.10, "at most"))
        self.assertIn("straddles", crud.readings_verdict(keeps, (1.08, (1.05, 1.12)), 1.10, "at most"))
        self.assertIn("cannot be formed", crud.readings_verdict(keeps, None, 1.10, "at most"))

    def test_codexs_case_the_floor_no_longer_makes_a_verdict(self):
        # Codex's fourth review (B2): Fortis 128, Rust 120 and a floor of 50 in fifteen identical rounds gave "not met"
        # on 78 / 70 while the end-to-end ratio was 1.0667; the subtraction alone now decides nothing
        c = crud.compare([128.0] * 15, [120.0] * 15, 1.10, "at most", floor=[50.0] * 15)
        self.assertEqual((c["reading"], c["ratio"], c["subject_median"], c["baseline_median"]), ("end to end", 1.0667, 128.0, 120.0))
        self.assertEqual((c["adjusted"]["ratio"], c["adjusted"]["floor_median"]), (1.1143, 50.0))
        self.assertTrue(c["verdict"].startswith("inconclusive"), c["verdict"])
        # both readings inside: met; both beyond: not met (a floor only moves a ratio away from 1, so it cannot hide a miss)
        self.assertEqual(crud.compare([104.0] * 15, [100.0] * 15, 1.10, "at most", floor=[50.0] * 15)["verdict"], "met")
        self.assertEqual(crud.compare([130.0] * 15, [100.0] * 15, 1.10, "at most", floor=[50.0] * 15)["verdict"], "not met")
        # a round without the floor's figure leaves the comparison not run
        c = crud.compare([160.0] * 15, [150.0] * 15, 1.10, "at most", floor=[50.0] * 14 + [None])
        self.assertEqual(c["verdict"], "not run")
        self.assertIn("the floor", c["why"])
        # a figure at or under the floor: the end-to-end reading stands, the adjusted one cannot be formed, nothing is met
        c = crud.compare([160.0] * 15, [50.0] * 15, 1.10, "at most", floor=[50.0] * 15)
        self.assertEqual((c["ratio"], "ratio" in c["adjusted"]), (3.2, False))
        self.assertIn("cannot be formed", c["verdict"])

    def test_codexs_case_phps_registry_cost_no_longer_makes_a_verdict(self):
        # Codex's fourth review (B1): the whole of PHP's two metric updates is not the registry's extra cost, so it
        # is taken from PHP's figures only in the adjusted reading, which can only withhold a verdict
        c = crud.compare([300.0] * 15, [250.0] * 15, 1.5, "at most", floor=[50.0] * 15, less=20.0)
        self.assertEqual((c["ratio"], c["baseline_median"]), (1.2, 250.0))
        self.assertEqual((c["adjusted"]["ratio"], c["adjusted"]["baseline_median"], c["adjusted"]["baseline_less"]), (1.3889, 180.0, 20.0))
        self.assertEqual(c["verdict"], "met")
        c = crud.compare([300.0] * 15, [220.0] * 15, 1.5, "at most", floor=[50.0] * 15, less=40.0)
        self.assertEqual((c["ratio"], c["adjusted"]["ratio"]), (1.3636, 1.9231))
        self.assertIn("different sides", c["verdict"])
        # a throughput figure has one reading, and keeps its rule
        self.assertEqual(crud.compare([850.0] * 15, [1000.0] * 15, 0.90, "at least")["verdict"], "not met")
        self.assertNotIn("adjusted", crud.compare([950.0] * 15, [1000.0] * 15, 0.90, "at least"))

    def test_a_smoke_run_or_a_calibration_judges_nothing(self):
        self.assertEqual(crud.compare([1.0], [1.0], 1.5, "at most", label="smoke run: not judged")["verdict"], "smoke run: not judged")
        self.assertEqual(crud.compare([None], [1.0], 1.5, "at most", label="smoke run: not judged")["verdict"], "not run")

    def test_a_criterion_is_met_only_when_every_figure_is(self):
        self.assertEqual(crud.combined(["met", "met", "met", "met"]), "met")
        self.assertEqual(crud.combined(["met", "inconclusive (interval straddles 0.9)"]), "inconclusive")
        self.assertEqual(crud.combined(["inconclusive (interval straddles 1.1)", "not met"]), "not met")
        self.assertEqual(crud.combined(["met", "not run"]), "not run")
        self.assertEqual(crud.combined([]), "not run")
        self.assertEqual(crud.combined(["smoke run: not judged"], "smoke run: not judged"), "smoke run: not judged")

    def test_nfr10_judges_latency_and_throughput_and_nfr08_reads_and_writes(self):
        self.assertEqual({(p, f) for p, f, _, _ in crud.CRITERIA["nfr10"]["judged"]},
                         {("latency", "p50"), ("latency", "read_p50"), ("latency", "create_p50"), ("throughput", "rps")})
        self.assertEqual({f for _, f, _, _ in crud.CRITERIA["nfr08"]["judged"]}, {"p50", "read_p50", "create_p50"})
        for spec in crud.CRITERIA.values():
            # fixed counts, never a time window
            self.assertTrue(all(len(p) == 5 and isinstance(p[4], int) and p[4] > 0 for p in spec["phases"] + spec["smoke"]["phases"]))

    def test_the_start_budget_uses_the_nearest_rank_p95(self):
        self.assertEqual(quiet.p95([float(i) for i in range(1, 21)]), 19.0)
        self.assertEqual(quiet.p95([3.0]), 3.0)
        self.assertIsNone(quiet.p95([]))

    def test_a_figure_comes_from_a_complete_unit_only(self):
        res = {"latency_ns": {"p50": 7}, "by_kind": {"read": {"p50": 5}, "create": {"p50": 9}}, "throughput_rps": 3.0}
        self.assertEqual([crud.figure_of(res, f) for f in ("p50", "read_p50", "create_p50", "rps")], [7, 5, 9, 3.0])
        self.assertIsNone(crud.figure_of(dict(res, error="the server exited 1"), "p50"))
        self.assertIsNone(crud.figure_of(None, "p50"))


def answer(x, rid=RID, **changes):
    """The answer the contract's exchange `x` asks for, with `changes` applied."""
    headers = {"x-request-id": rid, "content-type": "application/problem+json" if x["failure"] else "application/json"}
    if x["status"] == 401:
        headers["www-authenticate"] = "Bearer"
    if "allow" in x:
        headers["allow"] = x["allow"]
    got = {"method": x["method"], "path": x["path"], "status": x["status"], "headers": headers,
           "body": x["answer"].replace("{rid}", rid), "utf8": True}
    got.update(changes)
    return got


def records_for(exchanges, ids):
    """The records a correct service writes for `exchanges` answered with `ids`, after its readiness request."""
    out = [{"duration": "0.001", "kind": "access", "method": "GET", "request": "f" * 32, "route": "/items",
            "rule": "PLAT-04-06", "status": 200, "client": "127.0.0.1", "scheme": "http"}]
    for x, rid in zip(exchanges, ids):
        if "reason" in x:
            out.append({"fields": {"reason": x["reason"]}, "function": "host", "kind": "log", "level": "warn",
                        "message": "authentication refused", "request": rid, "route": x["route"], "rule": "LANG-13-04"})
        if "bad_row" in x:
            out.append({"code": "refinement.out_of_range", "kind": "runtime-failure", "payload": {"detail": x["bad_row"]},
                        "rule": "LANG-10-06"})
        r = {"duration": "0.00021891", "kind": "access", "method": x["method"], "request": rid, "route": x["route"],
             "rule": "PLAT-04-06", "status": x["status"], "client": "127.0.0.1", "scheme": "http"}
        if x["failure"]:
            r["failure"] = x["failure"]
        out.append(r)
    return out


class Contract(unittest.TestCase):
    def by(self, status, path=None):
        return next(x for x in crud.CONTRACT if x["status"] == status and (path is None or x["path"] == path))

    def test_strings_are_written_as_every_implementation_writes_them(self):
        self.assertEqual(crud.encode('a"b\\c/dé\n\u0001\U0001F600'), '"a\\"b\\\\c/dé\\n\\u0001\U0001F600"')
        self.assertEqual(crud.item(3, "tea", 5), '{"id":3,"name":"tea","stock":5}')
        self.assertEqual(crud.problem(422, "codec.invalid", "item"),
                         '{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"codec.invalid","requestId":"{rid}","parameter":"item"}')

    def test_the_contract_fixes_every_answer_and_record(self):
        for x in crud.CONTRACT:
            self.assertIn(x["method"], ("GET", "POST", "PUT", "DELETE", "PATCH"))
            self.assertEqual(x["failure"] is None, x["status"] in (200, 201), x)
            self.assertEqual("{rid}" in x["answer"], x["failure"] is not None, x)
            self.assertTrue(x["body"] is None or x["body"].isascii())
            self.assertIn(x["route"], ("/items", "/items/{id}", "unmatched"))
        statuses = {x["status"] for x in crud.CONTRACT}
        self.assertEqual(statuses, {200, 201, 401, 404, 405, 422, 500})
        self.assertEqual({x["reason"] for x in crud.CONTRACT if x["status"] == 401}, {"auth.missing", "auth.unknown_key"})
        self.assertEqual({x["allow"] for x in crud.CONTRACT if x["status"] == 405}, {"GET, POST", "DELETE, GET, PUT"})
        self.assertEqual(sorted({x["bad_row"] for x in crud.CONTRACT if "bad_row" in x}), sorted(d for *_, d in crud.BAD_ROWS))
        self.assertEqual(crud.CONTRACT[0]["answer"], '{"count":%d}' % (crud.ITEMS + len(crud.BAD_ROWS)))

    def test_an_answer_is_compared_byte_for_byte(self):
        x = self.by(200, "/items/1004")
        self.assertEqual(crud.check_answer(x, answer(x)), [])
        # the same JSON spelt differently is a difference: spacing, field order, a float for an integer
        for body in (x["answer"].replace(",", ", "), '{"name":"tea","id":1004,"stock":5}', x["answer"].replace(":5}", ":5.0}")):
            self.assertEqual(len(crud.check_answer(x, answer(x, body=body))), 1, body)
        self.assertEqual(len(crud.check_answer(x, answer(x, status=201))), 1)
        self.assertEqual(len(crud.check_answer(x, answer(x, headers={"x-request-id": "nope", "content-type": "application/json"}))), 1)

    def test_problems_carry_the_request_id_and_their_headers(self):
        x = self.by(404, "/items/1000000")
        self.assertEqual(crud.check_answer(x, answer(x)), [])
        self.assertEqual(len(crud.check_answer(x, answer(x, body=x["answer"].replace("{rid}", "a" * 32)))), 1)
        refused = self.by(401)
        good = answer(refused)
        self.assertEqual(crud.check_answer(refused, good), [])
        self.assertEqual(len(crud.check_answer(refused, dict(good, headers={k: v for k, v in good["headers"].items() if k != "www-authenticate"}))), 1)
        x = self.by(405)
        good = answer(x)
        self.assertEqual(crud.check_answer(x, good), [])
        self.assertEqual(len(crud.check_answer(x, dict(good, headers=dict(good["headers"], allow="GET")))), 1)
        self.assertEqual(len(crud.check_answer(x, dict(good, headers=dict(good["headers"], **{"content-type": "application/json"})))), 1)

    def test_records_are_correlated_with_their_answers_in_order(self):
        xs = crud.CONTRACT
        ids = [f"{i:032x}" for i in range(len(xs))]
        answers = [answer(x, rid) for x, rid in zip(xs, ids)]
        good = records_for(xs, ids)
        self.assertEqual(crud.check_records(good, xs, answers), [])
        cases = {
            "a missing access record": [r for r in good if r.get("request") != ids[3] or r["kind"] != "access"],
            "a wrong route": [dict(r, route="/items") if r.get("request") == ids[2] else r for r in good],
            "an extra field": [dict(r, trace="x") if r.get("request") == ids[0] and r["kind"] == "access" else r for r in good],
            "records out of order": good[:2] + [good[3], good[2]] + good[4:],
            "no readiness record": good[1:],
            "a missing refusal warning": [r for r in good if r["kind"] != "log"],
            "a missing runtime failure": [r for r in good if r["kind"] != "runtime-failure"][:-1] + [good[-1]],
            "a bad duration": [dict(r, duration="0.10") if r.get("request") == ids[5] and r["kind"] == "access" else r for r in good],
            "an unexpected log": good + [{"kind": "log", "level": "info", "message": "x", "fields": {}}],
        }
        for what, recs in cases.items():
            self.assertTrue(crud.check_records(recs, xs, answers), what)

    def test_the_parser_reads_every_line_and_drops_none(self):
        start = "[Wed Nov 25 22:02:39 2026] PHP 8.5.12 Development Server (http://127.0.0.1:22584) started"
        access, failure = json.dumps({"kind": "access", "request": RID}), json.dumps({"kind": "runtime-failure"})
        records, problems = crud.parse_output("php", "", "\n".join([start, access, failure, ""]))
        self.assertEqual(([r["kind"] for r in records], problems), (["access", "runtime-failure"], []))
        # Codex's third review: malformed JSON, an unknown kind and a stray line are problems, never dropped
        for line in ("{not json", json.dumps({"kind": "other"}), "[1, 2]", "PHP Warning: x", start):
            records, problems = crud.parse_output("php", "", "\n".join([start, access, line]))
            self.assertEqual(len(problems), 1, line)
            self.assertEqual([r["kind"] for r in records], ["access"])
        # PHP's start line only first, and at its pinned version
        self.assertTrue(crud.parse_output("php", "", start.replace("8.5.12", "8.5.13"))[1])
        self.assertTrue(crud.parse_output("rust", "", start)[1])
        # nothing on standard output, except the VM's report
        self.assertTrue(crud.parse_output("fortis-native", "hello\n", access)[1])
        self.assertEqual(crud.parse_output("fortis-native", "\n", access)[1], [])

    def test_the_vms_report_is_read_line_by_line(self):
        head = crud.vm_head()
        failure = {"code": "refinement.out_of_range", "kind": "runtime-failure", "payload": {"detail": "x"}, "rule": "LANG-10-06"}
        report = "\n".join([head[0], "observed: ", "trace: ", "record: kind=runtime-failure; code=refinement.out_of_range; payload=detail=x",
                            "failure-record: " + json.dumps(failure)]) + "\n"
        records, problems = crud.parse_output("fortis-vm", report, json.dumps(failure))
        self.assertEqual((len(records), problems), (1, []))
        for wrong in (report.replace("observed: ", "observed: hello"), report.replace(head[0], "=== elsewhere"),
                      report + "exit: 1\n", report.replace("failure-record: {", "failure-record: {{"), ""):
            self.assertTrue(crud.parse_output("fortis-vm", wrong, "")[1], wrong[-60:])

    def test_the_floor_writes_nothing(self):
        self.assertEqual(crud.parse_output(crud.FLOOR, "", ""), ([], []))
        self.assertTrue(crud.parse_output(crud.FLOOR, "", json.dumps({"kind": "access"}))[1])
        self.assertTrue(crud.parse_output(crud.FLOOR, "listening\n", "")[1])

    def test_metrics_compare_their_series_and_counts_not_their_timings(self):
        text = "\n".join([
            "# TYPE http_requests_total counter",
            'http_requests_total{method="GET",route="/items",status="200"} 2',
            'http_request_duration_seconds_bucket{method="GET",route="/items",le="0.005"} 2',
            'http_request_duration_seconds_bucket{method="GET",route="/items",le="+Inf"} 2',
            'http_request_duration_seconds_sum{method="GET",route="/items"} 0.0031',
            'http_requests_in_flight{route="/items"} 0', ""])
        values, shown = crud.metric_values(text)
        self.assertEqual(values['http_requests_total{method="GET",route="/items",status="200"}'], "2")
        other = text.replace("0.0031", "0.0099").replace('le="0.005"} 2', 'le="0.005"} 1')
        self.assertEqual(crud.differences(shown, crud.metric_values(other)[1]), [])
        self.assertEqual(len(crud.differences(shown, crud.metric_values(text.replace("} 2\nhttp_request_duration", "} 3\nhttp_request_duration", 1))[1])), 1)
        self.assertEqual(crud.counted(values), ({"GET /items 200": 2}, {}))

    def test_what_a_service_does_when_it_starts_is_left_out_of_the_comparison(self):
        def db(op, coll, n):
            return (f'db_client_operation_duration_seconds_bucket{{system="sqlite",operation="{op}",collection="{coll}",le="0.001"}} {n}\n'
                    f'db_client_operation_duration_seconds_bucket{{system="sqlite",operation="{op}",collection="{coll}",le="+Inf"}} {n}\n'
                    f'db_client_operation_duration_seconds_sum{{system="sqlite",operation="{op}",collection="{coll}"}} 0.001\n'
                    f'db_client_operation_duration_seconds_count{{system="sqlite",operation="{op}",collection="{coll}"}} {n}\n')
        fortis = "# TYPE db_client_operation_duration_seconds histogram\n" + db("CONNECT", "", 24) + db("CREATE", "items", 1) + db("SELECT", "", 3)
        php = "# TYPE db_client_operation_duration_seconds histogram\n" + db("CONNECT", "", 22) + db("SELECT", "", 3)
        _, a = crud.metric_values(fortis, crud.startup_of("fortis-vm"))
        _, b = crud.metric_values(php, crud.startup_of("php"))
        self.assertEqual(crud.differences(a, b), [])
        self.assertTrue(any("CONNECT" in line and line.endswith(" 22") for line in a))
        self.assertFalse(any("CREATE" in line for line in a))
        # one connection more or less per request is still a difference
        _, c = crud.metric_values(php.replace("} 22\n", "} 23\n"), crud.startup_of("php"))
        self.assertEqual(len(crud.differences(a, c)), 1)
        self.assertEqual(crud.labels_of('x{a="1",b="q\\"r"}'), {"a": "1", "b": 'q\\"r'})

    def test_the_metrics_after_the_contract_count_its_requests(self):
        requests, failures = crud.expected_requests(crud.CONTRACT)
        self.assertEqual(sum(requests.values()), len(crud.CONTRACT) + 1)
        self.assertEqual(failures["/items/{id} data.bad_row"], 5)
        lines = [f'http_requests_total{{method="{k.split()[0]}",route="{k.split()[1]}",status="{k.split()[2]}"}} {n}' for k, n in requests.items()]
        lines += [f'http_request_failures_total{{route="{k.split()[0]}",code="{k.split()[1]}"}} {n}' for k, n in failures.items()]
        text = "\n".join(lines + ['http_requests_in_flight{route="/items"} 0']) + "\n"
        self.assertEqual(crud.check_metrics(text, crud.CONTRACT), [])
        self.assertEqual(len(crud.check_metrics(text.replace('route="/items"} 0', 'route="/items"} 1'), crud.CONTRACT)), 1)
        self.assertEqual(len(crud.check_metrics("\n".join(lines[1:]) + "\n", crud.CONTRACT)), 1)
        self.assertEqual(crud.check_metrics(None, crud.CONTRACT), ["no metrics file was written when the service stopped"])


def unit_records(plan, rid=0):
    """The access records a correct service writes for a unit's plan: its readiness request's and one per request."""
    out = []
    for (method, route, status), n in crud.expected_answers(plan).items():
        for _ in range(n):
            rid += 1
            out.append({"duration": "0.0002", "kind": "access", "method": method, "request": f"{rid:032x}", "route": route,
                        "rule": "PLAT-04-06", "status": status, "client": "127.0.0.1", "scheme": "http"})
    return out


def unit_metrics(plan, startup, flying=0):
    """The exposition a correct service writes after a unit's plan."""
    lines = []
    for (m, r, st), n in crud.expected_answers(plan).items():
        lines.append(f'http_requests_total{{method="{m}",route="{r}",status="{st}"}} {n}')
    durations = {}
    for (m, r, _), n in crud.expected_answers(plan).items():
        durations[(m, r)] = durations.get((m, r), 0) + n
    for (m, r), n in durations.items():
        lines.append(f'http_request_duration_seconds_bucket{{method="{m}",route="{r}",le="+Inf"}} {n}')
        lines.append(f'http_request_duration_seconds_count{{method="{m}",route="{r}"}} {n}')
    for r in ("/items", "/items/{id}"):
        lines.append(f'http_requests_in_flight{{route="{r}"}} {flying}')
    for (op, coll), n in crud.expected_operations(plan, startup).items():
        lines.append(f'db_client_operation_duration_seconds_count{{system="sqlite",operation="{op}",collection="{coll}"}} {n}')
    return "\n".join(lines) + "\n"


def latencies(count, p50=200_000):
    """A latency summary of `count` samples, as crud-load writes one."""
    if not count:
        return dict.fromkeys(crud.LATENCY_KEYS, 0)
    return {"count": count, "min": p50 // 2, "p50": p50, "p90": p50 + 10, "p95": p50 + 20, "p99": p50 + 30, "p999": p50 + 40,
            "max": p50 * 3, "mean": p50 + 5}


def generator_report(phase, seed, plan):
    """What a correct load generator reports for a phase: the whole of crud-load's report."""
    _, connection, clients, warmup, requests = phase
    measured = clients * requests
    statuses = {s: n for s, n in (("201", plan["measured"]["create"]), ("200", measured - plan["measured"]["create"])) if n}
    return {"schema": "crud-load/v4", "seed": seed, "items": crud.ITEMS, "connection": connection, "concurrency": clients,
            "warmup_per_client": warmup, "requests_per_client": requests, "mix": crud.parse_mix(),
            "sent": clients * (warmup + requests), "measured": measured, "created": plan["all"]["create"],
            "deleted": plan["all"]["delete"], "unexpected": 0, "errors": 0, "reconnects": 0, "statuses": statuses,
            "elapsed_s": 2.0, "throughput_rps": measured / 2.0, "latency_ns": latencies(measured),
            "by_kind": {k: latencies(n) for k, n in plan["measured"].items()},
            "drift": {"first_tenth_p50": 210_000, "last_tenth_p50": 200_000},
            "generator": {"window_s": 2.0, "busiest_thread_share": 0.2, "cpu_s": 0.5, "threads_ran": 3, "threads_observed": 33,
                          "threads_lost": 0}, "examples": []}


class Units(unittest.TestCase):
    """Every unit is checked against the plan the apparatus replays itself, never against what the generator says."""

    phase = ("latency", "close", 1, 20, 100)
    seed = 20261129

    def setUp(self):
        self.plan = crud.planned(self.seed, 1, 20, 100)

    def test_the_replayed_plan_is_crud_loads(self):
        # the same counts as benchmarks/crud/load's a_plans_kinds_are_what_the_runner_expects
        plan = crud.planned(20261129, 2, 0, 1100)
        self.assertEqual(plan["all"], {"read": 1051, "count": 241, "create": 366, "update": 324, "delete": 218})
        self.assertEqual(plan["all"], plan["measured"])
        plan = crud.planned(20261129, 2, 100, 1000)
        self.assertEqual(sum(plan["measured"].values()), 2000)
        self.assertEqual(sum(plan["all"].values()), 2200)
        self.assertEqual(crud.parse_mix(), {"read": 50, "count": 10, "create": 15, "update": 15, "delete": 10})

    def test_a_correct_unit_passes_every_check(self):
        self.assertEqual(crud.generator_problems(generator_report(self.phase, self.seed, self.plan), self.phase, self.seed, self.plan), [])
        self.assertEqual(crud.record_problems(unit_records(self.plan), self.plan), [])
        for name in ("fortis-vm", "php"):
            self.assertEqual(crud.metric_problems(unit_metrics(self.plan, crud.startup_of(name)), self.plan, crud.startup_of(name)), [])

    def test_a_unit_that_reports_less_work_than_planned_fails(self):
        # the review's case: a nominal 5,500-request unit whose generator reports 100 requests
        phase = ("latency", "keep-alive", 1, 500, 5000)
        plan = crud.planned(self.seed, 1, 500, 5000)
        short = dict(generator_report(phase, self.seed, plan), sent=100, measured=100)
        self.assertTrue(crud.generator_problems(short, phase, self.seed, plan))
        fewer = generator_report(phase, self.seed, plan)
        fewer["by_kind"] = dict(fewer["by_kind"], read={"count": 1})
        self.assertTrue(crud.generator_problems(fewer, phase, self.seed, plan))
        self.assertTrue(crud.generator_problems(dict(generator_report(phase, self.seed, plan), seed=1), phase, self.seed, plan))
        self.assertTrue(crud.generator_problems(dict(generator_report(phase, self.seed, plan), reconnects=1), phase, self.seed, plan))
        # and its records and metrics then count fewer requests than the plan
        records = unit_records(crud.planned(self.seed, 1, 5, 95))
        self.assertTrue(crud.record_problems(records, self.plan))

    def test_missing_or_unrecognised_evidence_fails_a_unit(self):
        # Codex's third review: a report without its schema, or with another, judged nothing and kept its figure
        phase = ("latency", "keep-alive", 1, 500, 5000)
        plan = crud.planned(self.seed, 1, 500, 5000)
        good = generator_report(phase, self.seed, plan)
        self.assertEqual(crud.generator_problems(good, phase, self.seed, plan), [])
        short = dict(good, sent=100, measured=100)
        short.pop("schema")
        self.assertIn("schema", crud.generator_problems(short, phase, self.seed, plan)[0])
        self.assertTrue(crud.generator_problems(dict(good, schema="crud-load/v3"), phase, self.seed, plan))
        self.assertTrue(crud.generator_problems(None, phase, self.seed, plan))
        cases = {
            "no latencies": {k: v for k, v in good.items() if k != "latency_ns"},
            "a sample short": dict(good, latency_ns=dict(good["latency_ns"], count=4999)),
            "a kind's samples short": dict(good, by_kind=dict(good["by_kind"], create=latencies(plan["measured"]["create"] - 1))),
            "a kind missing": dict(good, by_kind={k: v for k, v in good["by_kind"].items() if k != "delete"}),
            "an infinite median": dict(good, latency_ns=dict(good["latency_ns"], p50=float("inf"))),
            "a float count": dict(good, latency_ns=dict(good["latency_ns"], count=5000.0)),
            "percentiles out of order": dict(good, latency_ns=dict(good["latency_ns"], p90=1)),
            "a zero median": dict(good, by_kind=dict(good["by_kind"], read=dict(good["by_kind"]["read"], min=0, p50=0))),
            "no throughput": {k: v for k, v in good.items() if k != "throughput_rps"},
            "a NaN throughput": dict(good, throughput_rps=float("nan")),
            "a throughput that is not the count over the time": dict(good, throughput_rps=good["throughput_rps"] * 2),
            "statuses that are not the plan's": dict(good, statuses={"200": 5000}),
            "no drift": {k: v for k, v in good.items() if k != "drift"},
            "no generator CPU": {k: v for k, v in good.items() if k != "generator"},
            "a generator window of zero": dict(good, generator=dict(good["generator"], window_s=0.0)),
            "a boolean for a count": dict(good, errors=False),
            "a missing parameter": {k: v for k, v in good.items() if k != "seed"},
        }
        # Codex's fourth review (B4): a thread reading that failed became zero CPU, a zero share and no threads, and
        # passed; the generator now says why its reading is invalid, and the runner requires coverage
        g = good["generator"]
        cases.update({
            "an invalid thread reading": dict(good, generator={"window_s": 2.0, "invalid": "thread 9's schedstat: gone"}),
            "zero generator CPU": dict(good, generator=dict(g, cpu_s=0.0)),
            "a zero busiest-thread share": dict(good, generator=dict(g, busiest_thread_share=0.0)),
            "no thread ran": dict(good, generator=dict(g, threads_ran=0)),
            "no thread observed": dict(good, generator=dict(g, threads_observed=0)),
            "more threads ran than were observed": dict(good, generator=dict(g, threads_ran=40)),
            "a thread lost in the window": dict(good, generator=dict(g, threads_lost=1)),
            "no thread coverage": dict(good, generator={k: v for k, v in g.items() if k != "threads_observed"}),
            "a float thread count": dict(good, generator=dict(g, threads_ran=3.0)),
        })
        for what, res in cases.items():
            self.assertTrue(crud.generator_problems(res, phase, self.seed, plan), what)
        # and a figure is kept only when it is positive and finite
        self.assertIsNone(crud.figure_of({"latency_ns": {"p50": float("nan")}}, "p50"))
        self.assertIsNone(crud.figure_of({"by_kind": {}}, "read_p50"))
        self.assertIsNone(crud.figure_of({"throughput_rps": 0.0}, "rps"))

    def test_the_generators_share_comes_from_its_own_measured_window(self):
        res = {"generator": {"window_s": 2.0, "cpu_s": 4.0, "busiest_thread_share": 0.3}}
        self.assertEqual(crud.generator_share(res, list(range(16))), (0.125, 0.3))
        self.assertEqual(crud.generator_share({}, list(range(16))), (None, None))
        self.assertEqual(crud.generator_share({"generator": {"window_s": 0.0, "cpu_s": 1.0, "busiest_thread_share": 0.1}}, [1]), (None, 0.1))

    def test_records_must_be_complete_and_alone(self):
        good = unit_records(self.plan)
        cases = {
            "records of only a kind and a status": [{"kind": "access", "status": r["status"]} for r in good],
            "a failure field": [dict(good[0], failure="x")] + good[1:],
            "a repeated request ID": [good[0], dict(good[1], request=good[0]["request"])] + good[2:],
            "a log record": good + [{"kind": "log", "level": "warn", "message": "x"}],
            "a runtime failure": good + [{"kind": "runtime-failure", "code": "x"}],
            "a wrong route": good[:-1] + [dict(good[-1], route="/items")],
        }
        for what, recs in cases.items():
            self.assertTrue(crud.record_problems(recs, self.plan), what)

    def test_metrics_must_hold_every_family_and_count(self):
        startup = crud.startup_of("rust")
        good = unit_metrics(self.plan, startup)
        total = sum(crud.expected_answers(self.plan).values())
        cases = {
            "one aggregate counter": f'http_requests_total{{method="GET",route="/items",status="200"}} {total}\n',
            "a request in flight": unit_metrics(self.plan, startup, flying=1),
            "no database histogram": "\n".join(l for l in good.splitlines() if not l.startswith("db_client")) + "\n",
            "no duration histogram": "\n".join(l for l in good.splitlines() if "duration" not in l) + "\n",
            "the startup left out": unit_metrics(self.plan, {}),
            "a failure": good + 'http_request_failures_total{route="/items",code="x"} 1\n',
        }
        for what, text in cases.items():
            self.assertTrue(crud.metric_problems(text, self.plan, startup), what)
        self.assertEqual(crud.metric_problems(None, self.plan, startup), ["no metrics file was written when the service stopped"])

    def test_each_request_kind_makes_the_services_database_operations(self):
        plan = {"all": {"read": 2, "count": 0, "create": 1, "update": 1, "delete": 1}}
        ops = crud.expected_operations(plan, crud.SERVICE_STARTUP)
        self.assertEqual(ops[("CONNECT", "")], 2 + 5 + 1)
        self.assertEqual((ops[("SELECT", "items")], ops[("SELECT", "")], ops[("CREATE", "items")]), (4, 1, 1))
        self.assertEqual(crud.expected_operations(plan, crud.startup_of("php"))[("CONNECT", "")], 6)
        self.assertNotIn(("CREATE", "items"), crud.expected_operations(plan, {}))


class Builds(unittest.TestCase):
    """Every measured binary is built before measuring, under a declared environment, and the reference is compiled as
    `fortisc build` compiles a program, against the builds the native service links."""

    def test_the_reference_gets_fortisc_builds_flags(self):
        text = (ROOT / "compiler/crates/fortisc/src/build.rs").read_text(encoding="utf-8")
        body = text[text.index("pub fn rustc_args"):text.index("a.extend(remap_flags(root));")]
        flags = re.findall(r'"-C"\.into\(\),\s*"([^"]+)"\.into\(\)', body)
        self.assertEqual(flags, crud.PROGRAM_FLAGS[1::2])
        argv = crud.reference_argv({c: f"/d/lib{c}-1.rlib" for c in crud.LINKED_CRATES}, "/o/x")
        self.assertEqual(argv[:6], ["rustc", "--crate-name", "crud_reference", "--edition=2021", "--crate-type", "bin"])
        self.assertIn("dependency=/d", argv)
        self.assertEqual([a for a in argv if a.startswith(("tokio=", "hyper=", "rusqlite=", "ring="))],
                         ["tokio=/d/libtokio-1.rlib", "hyper=/d/libhyper-1.rlib", "rusqlite=/d/librusqlite-1.rlib", "ring=/d/libring-1.rlib"])
        joined = " ".join(argv)
        self.assertIn(" ".join(crud.PROGRAM_FLAGS), joined)

    def test_builds_inherit_nothing(self):
        with mock.patch.dict(os.environ, {"RUSTFLAGS": "-C target-cpu=native", "CARGO_ENCODED_RUSTFLAGS": "x",
                                          "CFLAGS": "-O0", "LIBSQLITE3_FLAGS": "-DSQLITE_DEFAULT_SYNCHRONOUS=0",
                                          "SQLITE_MAX_COLUMN": "1"}):
            env = crud.build_env(CARGO_TARGET_DIR="/t")
            steps = quiet.step_env(FORTIS_PARSER_TIMING="1")
        for e in (env, steps):
            self.assertFalse({"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CFLAGS", "LIBSQLITE3_FLAGS", "SQLITE_MAX_COLUMN"} & set(e))
        self.assertEqual(env["CARGO_TARGET_DIR"], "/t")
        self.assertEqual(steps["FORTIS_PARSER_TIMING"], "1")
        with mock.patch.dict(os.environ, {"HOME": "/h"}):
            self.assertEqual(crud.shown_env({"HOME": "/h/x", "PATH": "/bin"}), {"HOME": "~/x", "PATH": "/bin"})

    def test_the_linked_builds_are_exactly_one_each(self):
        line = lambda name, path: json.dumps({"reason": "compiler-artifact", "target": {"name": name, "kind": ["lib"]},  # noqa: E731
                                             "filenames": [path, path.replace(".rlib", ".rmeta")]})
        lines = [line(c, f"/t/lib{c}-a.rlib") for c in crud.LINKED_CRATES] + ["not json", json.dumps({"reason": "build-finished"})]
        rlibs, why = crud.artifact_rlibs(lines)
        self.assertIsNone(why)
        self.assertEqual(rlibs["libsqlite3_sys"], "/t/liblibsqlite3_sys-a.rlib")
        rlibs, why = crud.artifact_rlibs(lines + [line("tokio", "/t/libtokio-b.rlib")])
        self.assertIsNone(rlibs)
        self.assertIn("tokio has 2 builds", why)
        with tempfile.TemporaryDirectory() as d:
            for c in crud.LINKED_CRATES:
                Path(d, f"lib{c}-1.rlib").write_text("", encoding="utf-8", newline="")
            Path(d, "libtokio_util-1.rlib").write_text("", encoding="utf-8", newline="")
            rlibs, why = crud.native_dependencies(d)
            self.assertIsNone(why)
            self.assertEqual(set(rlibs), set(crud.LINKED_CRATES))
            Path(d, "libring-2.rlib").write_text("", encoding="utf-8", newline="")
            self.assertIn("2 builds of ring", crud.native_dependencies(d)[1])

    def test_tools_that_changed_since_they_were_built_are_refused(self):
        with tempfile.TemporaryDirectory() as d:
            tools = {}
            for name in crud.MEASURED:
                path = Path(d) / name
                path.write_text(name, encoding="utf-8", newline="")
                tools[name] = {"path": str(path), "sha256": crud.sha256_file(path)}
            manifest = Path(d) / "tools.json"
            manifest.write_text(json.dumps(tools), encoding="utf-8", newline="")
            self.assertEqual(crud.load_tools(str(manifest)), (tools, None))
            (Path(d) / "rust").write_text("another", encoding="utf-8", newline="")
            self.assertEqual(crud.changed_tools(tools), ["rust"])
            self.assertIn("rust", crud.load_tools(str(manifest))[1])
            manifest.write_text(json.dumps(dict(tools, error="cargo test failed")), encoding="utf-8", newline="")
            self.assertIn("did not build", crud.load_tools(str(manifest))[1])


MACHINE = {"other_cpus_max": 0.2, "other_cpus_server_set_max": 0.1, "other_cpus_load_set_max": 0.1, "idle_io_bytes_per_s_max": 4096,
           "unit_foreign_io_bytes_per_s_max": 0, "unit_excess_io_bytes_per_s_max": 0, "unit_over_bound_io_bytes_per_s_max": 0,
           "storage_unjudged": 0, "unsettled_units": 0, "invalid_observations": 0}
PLAN = {"all": {"read": 5, "count": 1, "create": 2, "update": 1, "delete": 1}, "measured": {}}   # four planned writes


def own(written, read=0):
    """The apparatus's own traffic over a unit's window (`own_traffic`): `written` bytes its processes were charged."""
    return {"processes": [], "read_bytes": read, "written_bytes": written, "write_bytes": written, "cancelled_write_bytes": 0}


ALL = "all"
WORK_DISK = {"disk": "nvme1n1", "partition": "nvme1n1p1", "model": "WD_BLACK SN850X 8000GB", "firmware": "638211WD",
             "bytes": 8001563222016, "mounts": ["/home"], "swaps": []}


def disk(total, seconds=2.0, judged=True, output=0, charged=ALL):
    """A unit's work-disk reading: `total` bytes written over `seconds`, the server's `output` bytes, and the
    apparatus's own traffic: by default charged for all of it (the disk writing each charged byte at most twice,
    METADATA_COPIES), or `charged` bytes, or None for no attribution evidence."""
    if not judged:
        return {"judged": False}
    reading = {"judged": True, "read_bytes": 0, "written_bytes": total, "seconds": seconds, "output_bytes": output}
    if charged is not None:
        reading["own"] = own(-(-total // crud.METADATA_COPIES) if charged == ALL else charged)
    return reading


def calibration_report(criterion="nfr10", drift=1.02, thread=0.1, half_rps=990.0, smoke=False, skip=(), registry=True,
                       rounds=None):
    """A calibration's report whose units say what the arguments say, in every round, with the floor's units, PHP's
    registry cost, each unit's disk reading and the envelope frozen from them, and the machine and CPU sets a step
    records."""
    spec = crud.CRITERIA[criterion]
    names = [spec["subject"]] + spec["baselines"] + [crud.FLOOR]
    keys = [p[0] for p in spec["phases"]] + ([spec["sensitivity"] + crud.HALF] if spec.get("sensitivity") else [])
    rounds = (crud.SMOKE_CALIBRATION_ROUNDS if smoke else crud.CALIBRATION_ROUNDS) if rounds is None else rounds
    out = []
    for r in range(rounds):
        results = {}
        for n in names:
            results[n] = {}
            for k in (["latency"] if n == crud.FLOOR else keys):
                if (n, k) in skip:
                    continue
                results[n][k] = {"drift": {"first_tenth_p50": 100, "last_tenth_p50": round(100 * drift)},
                                 "throughput_rps": half_rps if k.endswith(crud.HALF) else 1000.0, "plan": PLAN,
                                 "machine": {"generator_share": 0.05, "generator_thread_share": thread, "other_cpus": 0.1,
                                             "storage": disk(4096 if n == crud.FLOOR else 4 * (40_000 + 1000 * r)),
                                             "idle": {"judged": True, "bytes_per_s": 4096}}}
        out.append({"round": r, "results": results})
    report = {"criterion": criterion, "calibration": True, "smoke": smoke, "rounds": out, "machine": dict(MACHINE),
              "cpus": {"disjoint": True, "server": quiet.MACHINE["server_cpus"], "load": quiet.MACHINE["load_cpus"]},
              "work_disk": dict(WORK_DISK),
              "disk_envelope": crud.frozen_envelope(out, MACHINE, f"this calibration's {rounds} rounds")}
    if registry and "php" in spec["baselines"]:
        report["php_registry"] = {"pair_ns": {"p50": 28000, "min": 18000, "max": 50000}}
    return report


class Calibration(unittest.TestCase):
    def test_a_calibration_shows_the_warm_up_and_the_generators_headroom(self):
        self.assertEqual(crud.calibration_reasons(calibration_report()), [])
        self.assertEqual(crud.calibration_reasons(calibration_report("nfr08")), [])
        cases = [
            (dict(drift=1.2), "first tenth"),
            (dict(thread=0.7), "busiest thread"),
            (dict(half_rps=900.0), "the generator is a limit"),
            (dict(smoke=True), "smoke"),
            (dict(skip={("rust", "throughput")}), "no unit"),
            (dict(skip={(crud.FLOOR, "latency")}), "floor latency: no unit"),
        ]
        for kwargs, why in cases:
            reasons = crud.calibration_reasons(calibration_report(**kwargs))
            self.assertTrue(any(why in r for r in reasons), (why, reasons))
        self.assertTrue(crud.calibration_reasons({"criterion": "nfr10"}))
        self.assertTrue(any("registry" in r for r in crud.calibration_reasons(calibration_report("nfr08", registry=False))))
        # against the floor the generator's own work is the figure: its busy thread judges nothing there
        busy_floor = calibration_report()
        busy_floor["rounds"][0]["results"][crud.FLOOR]["latency"]["machine"]["generator_thread_share"] = 0.7
        self.assertEqual(crud.calibration_reasons(busy_floor), [])
        busy_floor["rounds"][0]["results"][crud.FLOOR]["latency"]["drift"]["last_tenth_p50"] = 150
        self.assertTrue(any("floor latency" in r for r in crud.calibration_reasons(busy_floor)))
        failed = calibration_report()
        failed["rounds"][0]["results"]["rust"]["latency"]["error"] = "the server exited 1"
        self.assertTrue(any("exited" in r for r in crud.calibration_reasons(failed)))

    def test_a_calibration_repeats_its_rounds_and_judges_each(self):
        self.assertIn(f"1 calibration rounds, not {crud.CALIBRATION_ROUNDS}", crud.calibration_reasons(calibration_report(rounds=1)))
        late = calibration_report()
        late["rounds"][2]["results"]["fortis-native"]["latency"]["drift"]["last_tenth_p50"] = 130
        self.assertTrue(any("round 2" in r and "first tenth" in r for r in crud.calibration_reasons(late)))
        # the sensitivity check compares each round's half-set throughput with the same round's whole-set one
        limited = calibration_report()
        limited["rounds"][1]["results"]["rust"]["throughput-half"]["throughput_rps"] = 900.0
        self.assertTrue(any("round 1" in r and "the generator is a limit" in r for r in crud.calibration_reasons(limited)))

    def test_a_calibration_judges_its_disk_and_freezes_its_envelope(self):
        # B3 of Codex's fourth review: the envelope comes from the calibration's own rounds, under idle windows that
        # were verified, with each unit attributed (X-1272) and judged against its siblings and its operational
        # allowance; a burst the idle windows missed that is not the apparatus's own, or that stands out from the
        # smallest sibling, makes the calibration unfit, and one the same in every unit is refused by attribution
        # alone (Codex's sixth review: the comment said any missed burst made it unfit)
        report = calibration_report()
        self.assertTrue(report["disk_envelope"]["frozen"])
        self.assertEqual(report["disk_envelope"]["bytes_per"]["rust latency"], {"model": "per_write", "bytes_per": 42_000, "units": 3})
        self.assertEqual(report["disk_envelope"]["bytes_per"]["floor latency"], {"model": "per_second", "bytes_per": 2048, "units": 3})
        cases = [
            (dict(idle_io_bytes_per_s_max=2 << 20), "not shown idle"),
            (dict(idle_io_bytes_per_s_max=None), "not shown idle"),
            (dict(storage_unjudged=1), "could not be judged"),
            (dict(unit_excess_io_bytes_per_s_max=5 << 20), "stands out"),
            (dict(unit_excess_io_bytes_per_s_max=None), "stands out"),
            (dict(unit_over_bound_io_bytes_per_s_max=5 << 20), "operational allowance"),
            (dict(unit_over_bound_io_bytes_per_s_max=None), "operational allowance"),
            (dict(unit_foreign_io_bytes_per_s_max=5 << 20), "no process of the apparatus accounts for"),
            (dict(unit_foreign_io_bytes_per_s_max=None), "no process of the apparatus accounts for"),
        ]
        for change, why in cases:
            machine = dict(MACHINE, **change)
            reasons = crud.calibration_reasons(dict(report, machine=machine))
            self.assertTrue(any(why in r for r in reasons), (why, reasons))
            # and the calibration freezes no envelope from such a run (the fifth reviews)
            frozen = crud.frozen_envelope(report["rounds"], machine, "x")
            self.assertEqual((frozen["frozen"], frozen["bytes_per"]), (False, None), why)
            self.assertTrue(any("no disk envelope" in r for r in crud.calibration_reasons(dict(report, machine=machine, disk_envelope=frozen))))
        missing = calibration_report()
        del missing["disk_envelope"]["observed"]["floor latency"]
        self.assertTrue(any("floor latency: no disk envelope" in r for r in crud.calibration_reasons(missing)))
        self.assertTrue(any("no disk envelope" in r for r in crud.calibration_reasons(dict(missing, disk_envelope=None))))

    def test_a_judged_run_takes_the_envelope_a_fit_calibration_froze(self):
        with tempfile.TemporaryDirectory() as d:
            report = calibration_report()
            fit = Path(d, "fit.json")
            fit.write_text(json.dumps({"reasons": [], "apparatus_sha256": "a" * 64, "report": report}), encoding="utf-8", newline="")
            envelope, record = crud.calibrated_envelope(str(fit), "nfr10")
            self.assertEqual((envelope, record["sha256"]), (report["disk_envelope"]["bytes_per"], crud.sha256_file(fit)))
            unfit = Path(d, "unfit.json")
            unfit.write_text(json.dumps({"reasons": ["boost is '0'"], "report": report}), encoding="utf-8", newline="")
            smoke = Path(d, "smoke.json")
            smoke.write_text(json.dumps({"reasons": [], "report": dict(report, smoke=True)}), encoding="utf-8", newline="")
            bare = Path(d, "bare.json")
            bare.write_text(json.dumps(dict(report, calibration_reasons=[])), encoding="utf-8", newline="")
            hollow = Path(d, "hollow.json")
            hollow.write_text(json.dumps({"reasons": [], "report": dict(report, disk_envelope=dict(
                report["disk_envelope"], bytes_per={"rust latency": {"model": "per_write"}}))}), encoding="utf-8", newline="")
            # a record that says it is fit, but whose envelope was not frozen, is refused all the same
            thawed = Path(d, "thawed.json")
            thawed.write_text(json.dumps({"reasons": [], "report": dict(report, disk_envelope=dict(
                report["disk_envelope"], frozen=False, why=["a unit over its operational allowance"]))}), encoding="utf-8", newline="")
            cases = [(None, "nfr10", "no calibration"), (str(Path(d, "none.json")), "nfr10", "cannot be read"),
                     (str(fit), "nfr08", "not a calibration of nfr08"), (str(unfit), "nfr10", "not a fit"),
                     (str(smoke), "nfr10", "smoke calibration"), (str(bare), "nfr10", "not a fit"),
                     (str(hollow), "nfr10", "no whole disk envelope"), (str(thawed), "nfr10", "froze no envelope")]
            for path, criterion, why in cases:
                envelope, record = crud.calibrated_envelope(path, criterion)
                self.assertIsNone(envelope, why)
                self.assertIn(why, record["why"])
            # a smoke run, which judges nothing, may take a smoke calibration's envelope to prove the code, even one the
            # loaded machine left unfrozen (its observed figures)
            self.assertIsNotNone(crud.calibrated_envelope(str(smoke), "nfr10", smoke=True)[0])
            loaded = Path(d, "loaded.json")
            loaded.write_text(json.dumps({"reasons": ["smoke"], "report": dict(report, smoke=True, disk_envelope=dict(
                report["disk_envelope"], frozen=False, bytes_per=None))}), encoding="utf-8", newline="")
            self.assertEqual(crud.calibrated_envelope(str(loaded), "nfr10", smoke=True)[0], report["disk_envelope"]["observed"])
            self.assertIsNone(crud.calibrated_envelope(str(loaded), "nfr10")[0])


    # The fifth reviews (Codex B1, Grok B1): each calibration unit was judged against the largest of its siblings, so
    # two units with the same burst passed each other and set the envelope, and a later unit with that burst passed it.

    def recalibrated(self, report):
        """The report's machine figures and envelope, made again from its rounds as `measure` makes them."""
        idle = {"judged": True, "bytes_per_s": 4096, "settle": {"settled": True}}
        machine = crud.machine_summary(report["rounds"], idle, None, 28_672)
        keys = ("idle_io_bytes_per_s_max", "unit_foreign_io_bytes_per_s_max", "unit_excess_io_bytes_per_s_max",
                "unit_over_bound_io_bytes_per_s_max", "storage_unjudged")
        return dict(report, machine=dict(MACHINE, **{k: machine[k] for k in keys}),
                    disk_envelope=crud.frozen_envelope(report["rounds"], machine, "this calibration's 3 rounds"))

    def with_rust_latency(self, *totals, writes=None, charged=ALL):
        report = calibration_report()
        for r, total in enumerate(totals):
            unit = report["rounds"][r]["results"]["rust"]["latency"]
            unit["machine"]["storage"] = disk(total, charged=charged)
            if writes is not None:
                unit["plan"] = {"all": {"read": 5, "count": 1, "create": writes, "update": 0, "delete": 0}, "measured": {}}
        return self.recalibrated(report)

    def test_a_clean_calibration_freezes_its_envelope(self):
        report = self.recalibrated(calibration_report())
        self.assertEqual(crud.calibration_reasons(report), [])
        self.assertTrue(report["disk_envelope"]["frozen"])
        self.assertEqual(report["machine"]["unit_over_bound_io_bytes_per_s_max"], 0)

    def test_codexs_case_two_units_with_the_same_burst_make_the_calibration_unfit(self):
        # 160,000 bytes and 100 MiB, twice, beside 160,000, four planned writes, two seconds each: against the largest
        # sibling every unit passed and the envelope froze at 26,254,400 bytes a write
        report = self.with_rust_latency(160_000 + (100 << 20), 160_000 + (100 << 20), 160_000)
        self.assertGreater(report["machine"]["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertTrue(any("smallest of its calibration siblings" in r for r in crud.calibration_reasons(report)))
        self.assertEqual((report["disk_envelope"]["frozen"], report["disk_envelope"]["bytes_per"]), (False, None))
        storages = [report["rounds"][r]["results"]["rust"]["latency"]["machine"]["storage"] for r in range(3)]
        self.assertEqual([s["envelope_bytes_per"] for s in storages], [40_000, 40_000, 26_254_400])
        self.assertEqual([s["against"] for s in storages], ["the smallest sibling"] * 3)
        self.assertEqual(storages[2]["excess_bytes_per_s"], 0)

    def test_groks_case_two_bursts_in_three_units_make_the_calibration_unfit(self):
        # three planned writes: 100 MiB, 100 MiB and 1 MiB; the envelope became the burst, 34,952,533 bytes a write
        report = self.with_rust_latency(100 << 20, 100 << 20, 1 << 20, writes=3)
        self.assertGreater(report["machine"]["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertFalse(report["disk_envelope"]["frozen"])

    def test_the_same_burst_in_every_unit_shows_above_the_operational_allowance(self):
        # a burst in all three units passes the siblings' check, and no unit sets the allowance it is held to
        report = self.with_rust_latency(*[160_000 + (100 << 20)] * 3)
        self.assertEqual(report["machine"]["unit_excess_io_bytes_per_s_max"], 0)
        self.assertGreater(report["machine"]["unit_over_bound_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertTrue(any("operational allowance" in r for r in crud.calibration_reasons(report)))
        self.assertFalse(report["disk_envelope"]["frozen"])
        storage = report["rounds"][0]["results"]["rust"]["latency"]["machine"]["storage"]
        self.assertEqual(storage["bound_bytes"], 28_672 + 2 * crud.COMMIT_BYTES + 4 * crud.WRITE_BOUND)
        # under the allowance, the same in every unit, the bound and the siblings pass it (D-1868 before X-1272)...
        under = self.with_rust_latency(*[160_000 + (10 << 20)] * 3)
        self.assertEqual(crud.calibration_reasons(under), [])
        # ...and only attribution refuses it: the apparatus's processes were charged for 160,000 bytes of each unit
        under = self.with_rust_latency(*[160_000 + (10 << 20)] * 3, charged=80_000)
        self.assertGreater(under["machine"]["unit_foreign_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertTrue(any("no process of the apparatus" in r for r in crud.calibration_reasons(under)))
        self.assertFalse(under["disk_envelope"]["frozen"])

    def test_a_later_polluted_unit_is_held_to_the_frozen_envelope_and_the_bound(self):
        report = self.recalibrated(calibration_report())
        frozen = report["disk_envelope"]["bytes_per"]
        idle = {"judged": True, "bytes_per_s": 100}
        clean = [{"results": {"rust": {"latency": {"plan": PLAN, "machine": {"storage": disk(4 * 41_000), "idle": idle}}}}}]
        self.assertEqual(crud.storage_judgement(clean, idle, frozen, 28_672)["unit_excess_io_bytes_per_s_max"], 0)
        polluted = [{"results": {"rust": {"latency": {"plan": PLAN, "machine": {"storage": disk(4 * 41_000 + (100 << 20)), "idle": idle}}}}}]
        got = crud.storage_judgement(polluted, idle, frozen, 28_672)
        self.assertGreater(got["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertGreater(got["unit_over_bound_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertEqual(polluted[0]["results"]["rust"]["latency"]["machine"]["storage"]["against"], "the frozen envelope")
        # and a judged unit is never allowed past its operational allowance, whatever the envelope
        loose = {k: dict(v, bytes_per=10 * crud.WRITE_BOUND) for k, v in frozen.items()}
        self.assertGreater(crud.storage_judgement(polluted, idle, loose, 28_672)["unit_over_bound_io_bytes_per_s_max"], crud.QUIET_IO_BPS)

    def test_the_operational_allowance_is_written_out_and_comes_from_no_run(self):
        self.assertEqual(crud.COMMIT_BYTES, 40 * 16_384 * 3 + 3 * 4096)
        self.assertEqual(crud.COMMIT_WRITTEN + crud.COMMIT_READ, crud.COMMIT_BYTES)
        self.assertEqual(crud.WRITE_BOUND, 3 * crud.COMMIT_BYTES + (10 + 8) * 4096)
        self.assertEqual((crud.SETTINGS["page_size"], crud.PAGE, crud.NODE), (4096, 4096, quiet.MACHINE["btrfs_nodesize"]))
        # the floor has no database: its allowance is the copy, its output and btrfs's own commits, with the one its
        # window's closing sync makes
        self.assertEqual(crud.disk_bound(crud.FLOOR, disk(0, seconds=31.0), 100, 28_672), 28_672 + 3 * crud.COMMIT_BYTES)
        self.assertEqual(crud.disk_bound("php", disk(0, output=5000), 10, 28_672), 28_672 + 5000 + 2 * crud.COMMIT_BYTES + 10 * crud.WRITE_BOUND)
        # unknown, never zero: an unread disk, or an unread output
        self.assertIsNone(crud.disk_bound("php", {"judged": False}, 10))
        self.assertIsNone(crud.disk_bound("php", {k: v for k, v in disk(0).items() if k != "output_bytes"}, 10))
        self.assertIsNone(crud.bound_excess(disk(0), None))

    # the preregistrations are the maintainers' (benchmarks/PREREGISTRATION-*.md), which the public tree leaves out
    # (docs/delivery/tools/public_tree.py; D-2212, as D-2184)
    @unittest.skipUnless((ROOT / "benchmarks" / "PREREGISTRATION-v1.0.md").exists(), "no preregistration in this checkout")
    def test_the_preregistration_states_the_operational_allowance(self):
        text = (ROOT / "benchmarks" / "PREREGISTRATION-v1.0.md").read_text(encoding="utf-8")
        for figure in (crud.COMMIT_BYTES, crud.WRITE_BOUND):
            self.assertIn(f"{figure:,}", text)


# The apparatus measures on Linux: CPU affinity (os.sched_getaffinity) and the kernel's /proc counters exist only there.
# Its rules are tested on every host from given readings; the tests that read this host's own are Linux's (D-2211).
AFFINITY = hasattr(os, "sched_getaffinity")
PROC = os.path.exists(f"/proc/{os.getpid()}/stat") and os.path.exists("/proc/stat")


class Machine(unittest.TestCase):
    def test_cpu_lists(self):
        self.assertEqual(crud.parse_cpu_list("0,16\n"), [0, 16])
        self.assertEqual(crud.parse_cpu_list("0-3,8"), [0, 1, 2, 3, 8])

    @unittest.skipUnless(AFFINITY, "Linux's CPU affinity (os.sched_getaffinity)")
    def test_the_server_and_the_load_generator_get_disjoint_cpus(self):
        server, load_cpus = crud.cpu_halves()
        self.assertTrue(server)
        if set(server) == set(os.sched_getaffinity(0)):
            # one physical core, with its SMT siblings (a two-vCPU runner): both share it, by design (D-2180)
            self.assertEqual(load_cpus, server)
        else:
            self.assertFalse(set(server) & set(load_cpus))

    def test_halves_follow_the_core_topology(self):
        siblings = {0: "0,2\n", 1: "1,3\n", 2: "0,2\n", 3: "1,3\n", 4: "4\n"}
        def opened(path, *args, **kwargs):
            cpu = int(path.split("/cpu/cpu", 1)[1].split("/", 1)[0])
            return io.StringIO(siblings[cpu])
        for allowed, halves in (({0, 1, 2, 3}, ([0, 2], [1, 3])), ({0, 2}, ([0, 2], [0, 2])), ({0, 1, 4}, ([0], [1, 4]))):
            with mock.patch.object(crud.os, "sched_getaffinity", create=True, return_value=allowed), \
                    mock.patch("builtins.open", side_effect=opened):
                self.assertEqual(crud.cpu_halves(), halves, allowed)

    def test_cpu_counters_parse_the_kernels_files(self):
        self.assertEqual(crud.busy_seconds("cpu  100 0 50 9999 7 10 20 5 0 0"), (100 + 50 + 10 + 20 + 5) / crud.CLK_TCK)
        stat_text = "42 (php (cli) x) S 1 42 42 0 -1 4194304 1 0 0 0 300 100 0 0 20 0 1 0 1 1 1"
        self.assertEqual(crud.process_seconds(stat_text), 400 / crud.CLK_TCK)
        # a reading that is missing or malformed is unknown, never zero (Codex's fourth review)
        for line in ("cpu  100 0 50", "cpu  100 0 50 x 7 10 20 5", "cpu", ""):
            self.assertIsNone(crud.busy_seconds(line), line)
        for text in ("", "42 (php) S 1", "42 (php) S 1 42 42 0 -1 4194304 1 0 0 0 x 100", "no parenthesis"):
            self.assertIsNone(crud.process_seconds(text), text)

    @unittest.skipUnless(PROC, "Linux's /proc/PID/stat")
    def test_this_processs_own_counters_parse(self):
        mine = crud.process_seconds(Path(f"/proc/{os.getpid()}/stat").read_text(encoding="utf-8"))
        self.assertGreaterEqual(mine, 0.0)

    def test_interference_is_what_the_apparatus_did_not_use(self):
        u = crud.interference(wall=10.0, busy=30.0, own=1.0, kids=4.0, server=20.0, server_work=20.0, load_work=5.0)
        self.assertEqual((u["other_cpus"], u["generator_cpu_s"], u["invalid"]), (0.5, 4.0, []))
        # one busy process on the server's set shows there, whatever the machine's total (the review's case)
        u = crud.interference(10.0, 30.0, 1.0, 4.0, 20.0, server_work=30.0, load_work=5.5, iowait=8.0)
        self.assertEqual((u["other_cpus_server_set"], u["other_cpus_load_set"], u["iowait_cpus"]), (1.0, 0.05, 0.8))
        lines = crud.cpu_lines("cpu  1 2 3 4 5 6 7 8 9\ncpu0 100 0 50 9 8 7 6 5\ncpu1 10 0 0 0 0 0 0 0\nintr 5\n")
        # user, nice and system, and irq, softirq and steal (the third review): never idle or iowait
        self.assertEqual(crud.work_seconds(lines, [0]), (150 + 7 + 6 + 5) / crud.CLK_TCK)
        self.assertEqual(crud.work_seconds(lines, [0, 1]), (160 + 7 + 6 + 5) / crud.CLK_TCK)
        # a CPU of the set without its row, or with a malformed one, leaves the set's figure unknown, never smaller
        self.assertIsNone(crud.work_seconds(lines, [0, 1, 7]))
        self.assertIsNone(crud.work_seconds(crud.cpu_lines("cpu0 100 0 50\n"), [0]))
        self.assertIsNone(crud.work_seconds(lines, []))

    def test_a_reading_that_cannot_be_made_is_invalid_never_zero(self):
        # B4 of Codex's fourth review: with the raw reads mocked unavailable, machine-wide and per-set interference
        # came out zero and an otherwise valid step was admitted
        u = crud.interference(10.0, None, 1.0, 4.0, 20.0, server_work=None, load_work=None)
        self.assertEqual((u["other_cpus"], u["other_cpus_server_set"], u["other_cpus_load_set"]), (None, None, None))
        self.assertEqual(u["invalid"], list(crud.JUDGED_CPU))
        u = crud.interference(10.0, 30.0, 1.0, 4.0, None, server_work=25.0, load_work=5.0)
        self.assertEqual((u["other_cpus"], u["other_cpus_server_set"], u["other_cpus_load_set"]), (None, None, 0.0))
        self.assertEqual(crud.interference(0.0, 5.0, 1.0, 1.0, 1.0, 1.0, 1.0)["invalid"], list(crud.JUDGED_CPU))

        def counters(reads):
            """Counters.since() with every file read through `reads` (path -> text, missing -> unavailable)."""
            with mock.patch.object(crud, "read_text", side_effect=lambda path, default="": reads.get(path, default)), \
                    mock.patch.object(crud, "own_cpu", return_value=((1.0, 0.0), (1.0, 0.0))):
                c = crud.Counters(4242, [0, 1], [2, 3])
                return c.since()
        whole = "cpu  10 0 10 50 1 0 0 0\n" + "".join(f"cpu{i} 5 0 5 20 0 0 0 0\n" for i in range(4))
        server = "4242 (crud) S 1 4242 4242 0 -1 0 0 0 0 0 3 1 0 0 20 0 1 0 1 1 1"
        ok = counters({"/proc/stat": whole, "/proc/4242/stat": server})
        self.assertEqual(ok["invalid"], [])
        cases = {
            "/proc/stat unavailable": {"/proc/4242/stat": server},
            "the per-CPU rows missing": {"/proc/stat": "cpu  10 0 10 50 1 0 0 0\n", "/proc/4242/stat": server},
            "a row malformed": {"/proc/stat": whole.replace("cpu2 5 0 5 20", "cpu2 5 0 x 20"), "/proc/4242/stat": server},
            "a row short": {"/proc/stat": whole.replace("cpu3 5 0 5 20 0 0 0 0", "cpu3 5 0 5"), "/proc/4242/stat": server},
            "the server's stat unavailable": {"/proc/stat": whole},
        }
        for what, reads in cases.items():
            used = counters(reads)
            self.assertTrue(used["invalid"], what)
            self.assertFalse(any(used[k] == 0.0 for k in used["invalid"]), what)
        # the disk's counters and the apparatus's own, unavailable, are unknown too (the unit's storage window)
        with mock.patch.object(crud, "read_text", return_value=""), mock.patch.object(crud, "live_children", return_value=[]):
            window = crud.Window("nvme1n1")
            storage = window.close()
        self.assertFalse(storage["judged"])
        self.assertIn("could not be read", storage["own"]["why"])
        self.assertIsNone(crud.attribution("php", storage, 4)[0])
        # and a run whose unit could not read its counters has no peak, never the largest of the rest
        self.assertIsNone(crud.peak("other_cpus", [{"other_cpus": 0.1}, {"other_cpus": None}]))
        self.assertIsNone(crud.peak("other_cpus", [{"other_cpus": 0.1}, {}]))
        self.assertEqual(crud.peak("other_cpus", [{"other_cpus": 0.1}, {"other_cpus": 0.3}]), 0.3)
        self.assertIsNone(crud.peak("other_cpus", []))

    def test_storage_is_judged_on_the_disk_and_unknown_is_never_zero(self):
        # the disk's own counters: every process's and kernel thread's traffic, exited or not (Codex's third review)
        got = crud.storage_delta("nvme1n1", (1000, 5000, 10), (1000 + 512, 5000 + (2 << 20), 30), 2.0)
        self.assertEqual((got["judged"], got["read_bytes"], got["written_bytes"], got["bytes_per_s"]), (True, 512, 2 << 20, ((2 << 20) + 512) // 2))
        self.assertFalse(crud.storage_delta("nvme1n1", None, (1, 2, 3), 2.0)["judged"])
        self.assertFalse(crud.storage_delta("nvme1n1", (1000, 5000, 10), (999, 6000, 20), 2.0)["judged"])
        self.assertIsNone(crud.device_counters("no-such-disk"))
        self.assertIsNone(crud.device_counters(None))
        with mock.patch.object(crud, "read_text", return_value="1 2 3"):
            self.assertIsNone(crud.device_counters("short"))
        with mock.patch.object(crud, "read_text", return_value=" ".join(str(i) for i in range(17))):
            self.assertEqual(crud.device_counters("x"), (2 * 512, 6 * 512, 9))
        # an idle window: whatever the disk moved while the apparatus did nothing
        with mock.patch.object(crud, "device_counters", side_effect=[(0, 0, 0), (0, 3 << 20, 5)]), \
                mock.patch.object(crud.time, "sleep"):
            idle = crud.idle_window("d", 1.0)
        self.assertTrue(idle["judged"])
        self.assertGreater(idle["bytes_per_s"], crud.QUIET_IO_BPS)

    def test_a_units_traffic_beyond_its_envelope_is_someone_elses(self):
        units = [("php", "latency", disk(1000 * 40_000), 1000), ("php", "latency", disk(1000 * 42_000), 1000),
                 ("php", "latency", disk(1000 * 41_000), 1000), ("rust", "latency", disk(500 * 10_000), 500),
                 ("rust", "latency", {"judged": False}, 500), (crud.FLOOR, "latency", disk(6000, seconds=3.0), 1000)]
        envelope = crud.disk_envelope(units)
        # the largest per planned write; the floor, which writes nothing, per second (its own model)
        self.assertEqual(envelope, {"php latency": {"model": "per_write", "bytes_per": 42_000, "units": 3},
                                    "rust latency": {"model": "per_write", "bytes_per": 10_000, "units": 1},
                                    "floor latency": {"model": "per_second", "bytes_per": 2000, "units": 1}})
        self.assertEqual((crud.disk_model("php"), crud.disk_model(crud.FLOOR)), ("per_write", "per_second"))
        # within the tolerance: nobody else's
        self.assertEqual(crud.storage_excess(disk(1000 * 42_000), 1000, 41_000), 0)
        # 20 MiB more than the unit's own writes make, over two seconds
        excess = crud.storage_excess(disk(int(1000 * 41_000 * 1.25) + (20 << 20)), 1000, 41_000)
        self.assertEqual(excess, 10 << 20)
        # unknown, never zero
        self.assertIsNone(crud.storage_excess({"judged": False}, 1000, 41_000))
        self.assertIsNone(crud.storage_excess(disk(1), 1000, None))
        self.assertIsNone(crud.disk_rate("php", disk(1), 0))

    def test_a_judged_runs_disk_is_held_to_the_frozen_envelope_never_its_own(self):
        # B3 of Codex's fourth review, its two reproductions: fifteen equally polluted units, and one unit moving
        # 100 MiB in two seconds, each became their own allowance and passed
        idle = {"judged": True, "bytes_per_s": 100}

        def unit(total, seconds=2.0, judged=True):
            return {"plan": PLAN, "machine": {"storage": disk(total, seconds, judged), "idle": idle}}
        frozen = {"php latency": {"model": "per_write", "bytes_per": 40_000, "units": 3},
                  "floor latency": {"model": "per_second", "bytes_per": 2000, "units": 3}}
        polluted = [{"results": {"php": {"latency": unit(4 * 40_000 + (20 << 20))}}} for _ in range(15)]
        got = crud.storage_judgement(polluted, idle, frozen)
        self.assertGreater(got["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        self.assertEqual(got["storage_unjudged"], 0)
        self.assertEqual(polluted[0]["results"]["php"]["latency"]["machine"]["storage"]["envelope_bytes_per"], 40_000)
        one = [{"results": {"php": {"latency": unit(100 << 20)}}}]
        self.assertGreater(crud.storage_judgement(one, idle, frozen)["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        # the floor's own model: time, not writes
        floor = [{"results": {crud.FLOOR: {"latency": unit(3 * 2000, seconds=3.0)}}},
                 {"results": {crud.FLOOR: {"latency": unit(3 << 20, seconds=1.0)}}}]
        got = crud.storage_judgement(floor, idle, frozen)
        self.assertEqual([r["results"][crud.FLOOR]["latency"]["machine"]["storage"]["excess_bytes_per_s"] for r in floor],
                         [0, (3 << 20) - 2500])
        # an implementation and phase the envelope lacks, an unread disk, an unread idle window: unjudged, never a pass
        rounds = [{"results": {"rust": {"latency": unit(4000)}}}, {"results": {"php": {"latency": unit(4000, judged=False)}}},
                  {"results": {"php": {"latency": {"error": "start: no answer"}}}}]
        got = crud.storage_judgement(rounds, {"judged": False}, frozen)
        self.assertEqual((got["storage_unjudged"], got["idle_io_bytes_per_s_max"]), (3, 100))
        self.assertEqual(crud.storage_judgement(rounds[:1], idle, None)["storage_unjudged"], 1)

    def test_a_calibrations_units_are_each_judged_against_their_siblings(self):
        idle = {"judged": True, "bytes_per_s": 100}

        def unit(total):
            return {"plan": PLAN, "machine": {"storage": disk(total), "idle": idle}}
        quiet_rounds = [{"results": {"php": {"latency": unit(4 * (40_000 + 1000 * r))}}} for r in range(3)]
        got = crud.storage_judgement(quiet_rounds, idle)
        self.assertEqual((got["unit_excess_io_bytes_per_s_max"], got["storage_unjudged"]), (0, 0))
        self.assertEqual(got["disk_observed"]["php latency"]["bytes_per"], 42_000)
        # a burst in one unit that the idle windows missed stands out from its siblings: the calibration is unfit
        burst = quiet_rounds[:2] + [{"results": {"php": {"latency": unit(4 * 40_000 + (20 << 20))}}}]
        self.assertGreater(crud.storage_judgement(burst, idle)["unit_excess_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        # Codex's single unit: with no sibling it cannot be judged, so the calibration is not fit
        self.assertEqual(crud.storage_judgement([{"results": {"php": {"latency": unit(100 << 20)}}}], idle)["storage_unjudged"], 1)

    def test_the_work_disk_is_the_partitions_disk(self):
        with tempfile.TemporaryDirectory() as d:
            disk = Path(d, "devices", "nvme1n1")
            (disk / "nvme1n1p1").mkdir(parents=True)
            (disk / "nvme1n1p1" / "partition").write_text("1", encoding="utf-8", newline="")
            Path(d, "block").mkdir()
            Path(d, "block", "nvme1n1p1").symlink_to(disk / "nvme1n1p1")
            Path(d, "block", "nvme1n1").symlink_to(disk)
            with mock.patch.object(crud, "device_of", return_value="nvme1n1p1"):
                self.assertEqual(crud.disk_of("/x", str(Path(d, "block"))), "nvme1n1")
            with mock.patch.object(crud, "device_of", return_value="nvme1n1"):
                self.assertEqual(crud.disk_of("/x", str(Path(d, "block"))), "nvme1n1")
            with mock.patch.object(crud, "device_of", return_value=None):
                self.assertIsNone(crud.disk_of("/x", str(Path(d, "block"))))

    @unittest.skipUnless(AFFINITY and PROC, "Linux's CPU affinity and /proc/stat")
    def test_the_calibrations_generator_half_keeps_whole_cores(self):
        half = crud.half_set(crud.cpu_halves()[1])
        self.assertTrue(half)
        self.assertLessEqual(len(half), len(crud.cpu_halves()[1]))
        self.assertIsNotNone(quiet.cpu_counters()[1]["cpu"])

    def test_the_calibrations_counters_are_unknown_never_zero(self):
        self.assertEqual(crud.interference(10.0, 5.0, 1.0, 4.0, 20.0)["other_cpus"], 0.0)
        self.assertIsNone(crud.interference(0.0, 5.0, 1.0, 1.0, 1.0)["other_cpus"])
        tick = crud.CLK_TCK
        o = quiet.other_cpus((0.0, {"cpu": [100 * tick, 0, 0, 0, 0, 0, 0, 0]}, (5.0, 0, 0, 0)),
                             (10.0, {"cpu": [120 * tick, 0, 0, 0, 0, 0, 0, 0]}, (10.0, 0, 0, 0)))
        self.assertEqual(o["other_cpus"], 1.5)
        # the runner's own step counter: /proc/stat unreadable is unknown, never zero
        self.assertIsNone(quiet.other_cpus((0.0, {}, (5.0, 0, 0, 0)), (10.0, {"cpu": [120, 0, 0, 0, 0, 0, 0, 0]}, (10.0, 0, 0, 0)))["other_cpus"])
        self.assertIsNone(quiet.other_cpus((0.0, {"cpu": None}, (5.0, 0, 0, 0)), (10.0, {"cpu": [120, 0, 0, 0, 0, 0, 0, 0]}, (10.0, 0, 0, 0)))["other_cpus"])
        same = (0.0, {"cpu": [100, 0, 0, 0, 0, 0, 0, 0]}, (5.0, 0, 0, 0))
        self.assertIsNone(quiet.other_cpus(same, same)["other_cpus"])
        with mock.patch.object(quiet, "read", return_value=None):
            self.assertEqual(quiet.cpu_counters()[1], {})
        with mock.patch.object(quiet, "read", return_value="cpu  1 2 3\n"):
            self.assertEqual(quiet.cpu_counters()[1], {"cpu": None})

    def test_a_raw_counter_that_goes_backwards_is_invalid_never_zero(self):
        # B2 of Codex's fifth review: decreasing aggregate and per-CPU readings became valid-looking zero interference
        u = crud.interference(10, -100, 1, 4, 20, server_work=-60, load_work=-40)
        self.assertEqual((u["other_cpus"], u["other_cpus_server_set"], u["other_cpus_load_set"]), (None, None, None))
        self.assertEqual(u["invalid"], list(crud.JUDGED_CPU))
        self.assertEqual(u["regressed"], ["cpu", "the generator's set", "the server's set"])
        self.assertIsNone(crud.interference(10, 30, 1, 4, -1)["other_cpus"])
        # and Codex's step counter, other_cpus((1, 1000, 10), (11, 900, 15)): every CPU's busy time went backwards
        tick = crud.CLK_TCK
        row = lambda user, system=0: [user, 0, system, 0, 0, 0, 0, 0]  # noqa: E731
        o = quiet.other_cpus((1.0, {"cpu": row(1000 * tick)}, (10.0, 0, 0, 0)), (11.0, {"cpu": row(900 * tick)}, (15.0, 0, 0, 0)))
        self.assertEqual((o["other_cpus"], o["regressed"]), (None, ["cpu"]))
        self.assertIn("went backwards", o["invalid"])
        # one counter of a row backwards while the row's sum rises; one CPU's row backwards while the machine's rises
        o = quiet.other_cpus((1.0, {"cpu": row(1000, 50)}, (1.0, 0, 0, 0)), (11.0, {"cpu": row(1100, 40)}, (2.0, 0, 0, 0)))
        self.assertIsNone(o["other_cpus"])
        o = quiet.other_cpus((1.0, {"cpu": row(1000), "cpu0": row(500), "cpu1": row(500)}, (1.0, 0, 0, 0)),
                             (11.0, {"cpu": row(1100), "cpu0": row(620), "cpu1": row(480)}, (2.0, 0, 0, 0)))
        self.assertEqual((o["other_cpus"], o["regressed"]), (None, ["cpu1"]))
        # this process's or its children's times backwards
        o = quiet.other_cpus((1.0, {"cpu": row(1000)}, (1.0, 0, 3.0, 0)), (11.0, {"cpu": row(1100)}, (2.0, 0, 2.0, 0)))
        self.assertIsNone(o["other_cpus"])
        self.assertIn("went backwards", o["invalid"])

        def counted(before, after, usage=None):
            """Counters.since() with every file read from `before` and then from `after` (path -> text), and
            getrusage giving `usage`'s readings in turn (this process's user seconds, its children's; then again),
            or the same readings twice."""
            reads = {"now": before}
            patches = [mock.patch.object(crud, "read_text", side_effect=lambda path, default="": reads["now"].get(path, default))]
            usage = usage or [1.0, 1.0, 1.0, 1.0]
            readings = [((usage[i], 0.0), (usage[i + 1], 0.0)) for i in (0, 2)]
            patches.append(mock.patch.object(crud, "own_cpu", side_effect=readings))
            with contextlib.ExitStack() as stack:
                for p in patches:
                    stack.enter_context(p)
                c = crud.Counters(4242, [0, 1], [2, 3])
                reads["now"] = after
                return c.since()

        def stat(rows, server=(3, 1)):
            text = "".join(f"{k}{' ' if k != 'cpu' else '  '}{' '.join(str(x) for x in v)}\n" for k, v in rows.items())
            return {"/proc/stat": text, "/proc/4242/stat": f"4242 (crud) S 1 4242 4242 0 -1 0 0 0 0 0 {server[0]} {server[1]} 0 0 20 0 1 0 1 1 1"}
        before = {"cpu": [40, 0, 40, 200, 0, 0, 0, 0], **{f"cpu{i}": [10, 0, 10, 50, 0, 0, 0, 0] for i in range(4)}}
        after = {"cpu": [80, 0, 80, 300, 0, 0, 0, 0], **{f"cpu{i}": [20, 0, 20, 75, 0, 0, 0, 0] for i in range(4)}}
        ok = counted(stat(before), stat(after, (6, 2)))
        self.assertEqual((ok["invalid"], ok["regressed"]), ([], []))
        # a single affected CPU, cpu2 of the generator's set: its system time back by one tick while its user time
        # rises by one, so its row's sum does not move
        one = dict(after, cpu2=[11, 0, 9, 75, 0, 0, 0, 0])
        got = counted(stat(before), stat(one, (6, 2)))
        self.assertEqual(got["regressed"], ["cpu2"])
        self.assertEqual(got["invalid"], ["other_cpus", "other_cpus_load_set"])
        self.assertIsNotNone(got["other_cpus_server_set"])
        # the server's own counter backwards (its user ticks 3, then 2)
        got = counted(stat(before), stat(after, (2, 2)))
        self.assertEqual((got["regressed"], got["invalid"]), (["server"], ["other_cpus", "other_cpus_server_set"]))
        # the machine's row backwards, every CPU's rising
        got = counted(stat(before), stat(dict(after, cpu=[39, 0, 80, 300, 0, 0, 0, 0]), (6, 2)))
        self.assertEqual((got["regressed"], got["invalid"]), (["cpu"], ["other_cpus"]))
        # this runner's own times backwards (getrusage: self, children; then self, children)
        got = counted(stat(before), stat(after, (6, 2)), usage=[5.0, 1.0, 4.0, 1.5])
        self.assertEqual((got["regressed"], got["invalid"]), (["apparatus"], ["other_cpus", "other_cpus_load_set"]))
        for used in (got, counted(stat(before), stat(one, (6, 2)))):
            self.assertFalse(any(used[k] == 0.0 for k in used["invalid"]))

    def test_the_residual_clamp_is_separate_and_kept(self):
        # counters that rose, whose residual (a set's busy time less the processes' own) is below zero: tick sampling
        u = crud.interference(10.0, 5.0, 1.0, 4.0, 20.0, server_work=19.0, load_work=6.0)
        self.assertEqual((u["other_cpus"], u["other_cpus_server_set"], u["invalid"], u["regressed"]), (0.0, 0.0, [], []))
        self.assertEqual(u["clamped_s"], {"other_cpus": -20.0, "other_cpus_server_set": -1.0})
        rounds = [{"results": {"php": {"latency": {"plan": PLAN, "machine": dict(u, storage=disk(0), idle={"judged": True, "bytes_per_s": 0})}}}}]
        self.assertEqual(crud.machine_summary(rounds, {"judged": True, "bytes_per_s": 0})["clamped_cpus_max"], 2.0)

    PHASE, SEED = ("latency", "keep-alive", 1, 20, 100), 20261129
    FINE = crud.interference(10.0, 30.0, 1.0, 4.0, 20.0, server_work=21.0, load_work=5.5)

    def run_unit(self, used=None, storage=None):
        """crud.unit() for the floor, with the machine mocked: its CPU counters giving `used`, its storage window
        `storage` (by default, nothing moved that is not the apparatus's own)."""
        plan = crud.planned(self.SEED, 1, 20, 100)
        with tempfile.TemporaryDirectory() as d:
            server = mock.Mock(exited_early=False, db=None, dir=d, after_exit=None, out_path=os.path.join(d, "out"),
                               err_path=os.path.join(d, "err"))
            Path(server.out_path).write_text("", encoding="utf-8", newline="")
            Path(server.err_path).write_text("", encoding="utf-8", newline="")
            server.proc.pid = 4242
            server.stop.return_value = 0
            server.output.return_value = ("", "")
            server.tail.return_value = ""
            window = mock.Mock()
            window.close.return_value = disk(0) if storage is None else storage
            with mock.patch.multiple(crud, settle=lambda **kw: {"settled": True}, Window=lambda disk: window,
                                     idle_window=lambda disk: {"judged": True, "bytes_per_s": 0},
                                     started=lambda *a: (server, None),
                                     load_phase=lambda *a: generator_report(self.PHASE, self.SEED, plan)), \
                    mock.patch.object(crud, "Counters") as counters:
                counters.return_value.since.return_value = dict(self.FINE if used is None else used)
                return crud.unit({}, crud.FLOOR, [], "tpl", self.PHASE, self.SEED, ([0, 1], [2, 3]), d)

    def test_a_regressed_counter_fails_its_unit_and_its_step(self):
        fine = self.run_unit()
        self.assertNotIn("error", fine)
        self.assertEqual((fine["machine"]["storage"]["output_bytes"], fine["machine"]["storage"]["foreign_bytes_per_s"]), (0, 0))
        backwards = self.run_unit(crud.interference(10.0, 30.0, 1.0, 4.0, 20.0, server_work=None, load_work=5.5, regressed=["cpu3"]))
        self.assertIn("cpu3 went backwards", backwards["error"])
        # the step: its figure over the units is unknown, the unit is counted invalid, and it is not admissible
        rounds = [{"results": {crud.FLOOR: {"latency": dict(backwards, plan=PLAN)}, "php": {"latency": dict(fine, plan=PLAN)}}}]
        machine = crud.machine_summary(rounds, {"judged": True, "bytes_per_s": 0, "settle": {"settled": True}})
        self.assertEqual((machine["invalid_observations"], machine["other_cpus_server_set_max"]), (1, None))
        reasons = quiet.step_reasons("nfr10", {"ran": True, "before": {"load": [0.1]}, "used": {"other_cpus": 0.1},
                                               "result": {"machine": machine, "cpus": Admissibility.cpus}})
        for why in ("could not be read, or went backwards", "no record of other_cpus_server_set_max"):
            self.assertTrue(any(why in r for r in reasons), (why, reasons))

    def test_settling_counts_the_dirty_and_writeback_pages(self):
        self.assertEqual(crud.pending_kb("MemFree: 5 kB\nDirty:  2456 kB\nWriteback:   100 kB\n"), 2556)
        # Codex's fourth review: missing lines became zero, and settling passed
        for text in ("MemFree: 5 kB\n", "Dirty: 5 kB\n", "Dirty: x kB\nWriteback: 0 kB\n", "Dirty: 5\nWriteback: 0 kB\n", ""):
            self.assertIsNone(crud.pending_kb(text), text)
        with mock.patch.object(crud.subprocess, "Popen"), mock.patch.object(crud, "reap", return_value=0), \
                mock.patch.object(crud, "read_text", return_value=""):
            got = crud.settle(5)
        self.assertEqual((got["settled"], got["pending_kb"]), (False, None))
        self.assertIn("meminfo", got["why"])
        self.assertLess(got["waited_s"], 5)

    def test_settling_has_a_deadline_even_for_sync(self):
        window = object()
        with mock.patch.object(crud.subprocess, "Popen") as popen, mock.patch.object(crud, "reap", return_value=None) as reap:
            got = crud.settle(0.01, window)
        self.assertEqual((got["synced"], got["settled"]), (False, False))
        popen.return_value.kill.assert_called_once()
        # `sync` is reaped through the unit's window, even when it was stopped (X-1272)
        self.assertEqual([c.args[2:] for c in reap.call_args_list], [(window, "sync"), (window, "sync")])

    def test_the_reference_shares_fortis_runtimes_crates(self):
        rows, same = crud.shared_crates()
        self.assertTrue(same, rows)
        self.assertEqual(set(rows), set(crud.SHARED_CRATES))
        with tempfile.TemporaryDirectory() as d:
            lock = Path(d) / "Cargo.lock"
            lock.write_text('[[package]]\nname = "hyper"\nversion = "1.12.0"\n\n[[package]]\nname = "x"\nversion = "2"\n', encoding="utf-8", newline="")
            self.assertEqual(crud.lock_versions(lock), {"hyper": "1.12.0", "x": "2"})

    def test_measured_processes_get_an_environment_of_their_own(self):
        env = crud.base_env("/h")
        self.assertEqual(env["OTEL_SDK_DISABLED"], "true")
        self.assertFalse([k for k in env if k.startswith(("APP__", "FORTIS_", "PHP_", "RUBY", "GEM_"))])


def io_text(read, write, cancelled=0):
    return f"rchar: 1\nwchar: 2\nsyscr: 3\nsyscw: 4\nread_bytes: {read}\nwrite_bytes: {write}\ncancelled_write_bytes: {cancelled}\n"


class Attribution(unittest.TestCase):
    """X-1272 (Codex's sixth review: exclusive use of the work disk was a stated precondition, not evidence): the
    apparatus counts its own storage traffic, and what else the work disk moves in a unit's window, beyond the
    writeback tolerance, is someone else's and fails the unit."""

    def test_the_apparatus_counts_its_own_traffic_through_its_runner(self):
        before, after = {"read_bytes": 0, "write_bytes": 1000, "cancelled_write_bytes": 0}, \
            {"read_bytes": 4096, "write_bytes": 901_000, "cancelled_write_bytes": 4096}
        server = {"process": "rust", "read_bytes": 4096, "write_bytes": 800_000, "cancelled_write_bytes": 4096}
        got = crud.own_traffic(before, after, [server], [], [])
        self.assertEqual((got["read_bytes"], got["written_bytes"], got.get("why")), (4096, 900_000 - 4096, None))
        # unknown, never zero: each case gives a reason and no figure
        cases = [
            ((before, after, [server], None, []), "could not be listed"),
            ((before, after, [server], [77], []), "alive when the window opened"),
            ((before, after, [server], [], [78]), "alive when the window closed"),
            ((None, after, [server], [], []), "could not be read, or went backwards"),
            ((after, before, [], [], []), "could not be read, or went backwards"),
            ((before, after, [{"process": "rust"}], [], []), "rust could not be read before it was reaped"),
            ((before, after, [dict(server, write_bytes=2_000_000)], [], []), "more than the runner's rise"),
            ((before, dict(after, cancelled_write_bytes=950_000), [], [], []), "cancelled more than it dirtied"),
        ]
        for args, why in cases:
            got = crud.own_traffic(*args)
            self.assertIn(why, got.get("why", ""), why)
            self.assertNotIn("written_bytes", got, why)
        # /proc/PID/io, read strictly
        with mock.patch.object(crud, "read_text", return_value=io_text(5, 6, 7)):
            self.assertEqual(crud.proc_io(42), {"read_bytes": 5, "write_bytes": 6, "cancelled_write_bytes": 7})
        for text in ("", "read_bytes: 5\nwrite_bytes: 6\n", io_text(5, "x")):
            with mock.patch.object(crud, "read_text", return_value=text):
                self.assertIsNone(crud.proc_io(42), text)

    def test_a_process_reaped_mid_unit_still_counts_as_the_apparatuss(self):
        # the generator writes 300 MB and is reaped in the middle of the unit: the kernel folds its counters into the
        # runner's, and the window read its own before it was reaped
        reads = {"/proc/self/io": io_text(0, 10_000), "/proc/4242/io": io_text(0, 300_000_000)}
        device = iter([(0, 0, 0), (0, 600_010_000, 900)])
        with mock.patch.object(crud, "read_text", side_effect=lambda path, default="": reads.get(path, default)), \
                mock.patch.object(crud, "device_counters", side_effect=lambda disk: next(device)), \
                mock.patch.object(crud, "live_children", return_value=[]):
            window = crud.Window("nvme1n1")
            window.reaped("the load generator", 4242)
            reads["/proc/self/io"] = io_text(0, 300_020_000)       # after reaping: the generator's, and the copy
            storage = window.close()
        self.assertEqual(storage["own"]["written_bytes"], 300_010_000)
        self.assertEqual(storage["own"]["processes"][0]["process"], "the load generator")
        storage["seconds"] = 10.0
        self.assertEqual(crud.attribution("rust", storage, 100)[0], 0)
        # had its traffic not been counted as the apparatus's, the same disk would be refused
        foreign = dict(storage, own=crud.own_traffic({"read_bytes": 0, "write_bytes": 0, "cancelled_write_bytes": 0},
                                                     {"read_bytes": 0, "write_bytes": 10_000, "cancelled_write_bytes": 0}, [], [], []))
        self.assertGreater(crud.attribution("rust", foreign, 100)[0], crud.QUIET_IO_BPS)

    @unittest.skipUnless(os.path.exists("/proc/self/io"), "Linux's /proc/PID/io")
    def test_a_real_child_is_read_before_it_is_reaped(self):
        work = ROOT / "build"
        work.mkdir(exist_ok=True)
        if crud.live_children() != []:
            self.skipTest("this test process has children of its own")
        with tempfile.TemporaryDirectory(dir=work) as d:
            target = Path(d, "written")
            window = crud.Window(None)
            script = ("import os, sys\nfd = os.open(sys.argv[1], os.O_WRONLY | os.O_CREAT)\n"
                      "os.write(fd, os.urandom(1 << 18))\nos.fsync(fd)\nos.close(fd)\n")
            p = crud.subprocess.Popen([crud.sys.executable, "-I", "-c", script, str(target)])
            self.assertEqual(crud.reap(p, 60, window, "writer"), 0)
            storage = window.close()
        child = storage["own"]["processes"][0]
        self.assertEqual(child["process"], "writer")
        if "write_bytes" not in child:
            # the host would not let this process read its child's /proc/PID/io (a GitHub runner's, D-2180): the
            # counters are unknown, never zero, and the window's record says why
            self.assertIn("could not be read before it was reaped", storage["own"]["why"])
            self.skipTest("this host hides a child's /proc/PID/io from its parent")
        if child["write_bytes"] == 0:
            self.skipTest("the build directory's file system charges no writes (not a block device)")
        self.assertGreaterEqual(child["write_bytes"], 1 << 18)
        # the runner's rise holds the child it reaped
        self.assertGreaterEqual(storage["own"]["written_bytes"], child["write_bytes"] - child["cancelled_write_bytes"])
        # a process that has not exited is neither waited on for ever nor reaped
        p = crud.subprocess.Popen(["sleep", "30"])
        try:
            self.assertFalse(crud.exited(p, 0.05))
            self.assertIsNone(crud.reap(p, 0.05))
        finally:
            p.kill()
            self.assertIsNotNone(crud.reap(p, 10))

    def test_traffic_beyond_the_writeback_tolerance_is_someone_elses(self):
        # 2,000 planned writes, ten seconds: two commits (one begun, and the closing sync's), three syncs a write
        reading = disk(0, seconds=10.0, charged=100_000_000)
        tolerance = 100_000_000 + 2000 * crud.SYNCS * crud.SUPER_BYTES + 2 * crud.COMMIT_WRITTEN
        reading["written_bytes"] = 100_000_000 + tolerance
        figure, detail = crud.attribution("php", reading, 2000)
        self.assertEqual((figure, detail["tolerance_written_bytes"], detail["foreign_written_bytes"]), (0, tolerance, 0))
        reading["written_bytes"] += 30 << 20
        self.assertEqual(crud.attribution("php", reading, 2000)[0], (30 << 20) // 10)
        # reads are judged apart: the writes' tolerance never hides someone else's reads
        reading = dict(disk(0, seconds=10.0, charged=100_000_000), written_bytes=100_000_000, read_bytes=2 * crud.COMMIT_READ + (20 << 20))
        self.assertEqual(crud.attribution("php", reading, 2000)[0], (20 << 20) // 10)
        # the floor has no database, so no sync of SQLite's
        floor = dict(disk(0, seconds=10.0, charged=0), written_bytes=2 * crud.COMMIT_WRITTEN + 1000 * crud.SYNCS * crud.SUPER_BYTES)
        self.assertEqual(crud.attribution(crud.FLOOR, floor, 1000)[0], round(1000 * crud.SYNCS * crud.SUPER_BYTES / 10))
        # unknown, never zero
        for reading in ({"judged": False}, disk(0, charged=None), dict(disk(0), own={"why": "x"}), dict(disk(0), seconds=0)):
            self.assertIsNone(crud.attribution("php", reading, 10)[0])

    def test_repeated_contamination_without_attribution_evidence_is_refused(self):
        # the sixth review's request: traffic under the operational allowance, the same in every unit, passes the
        # siblings and the allowance; with no evidence of whose it was, it is not judged, and the calibration is unfit
        report = Calibration().with_rust_latency(*[160_000 + (10 << 20)] * 3, charged=None)
        self.assertEqual((report["machine"]["unit_excess_io_bytes_per_s_max"], report["machine"]["unit_over_bound_io_bytes_per_s_max"]), (0, 0))
        self.assertEqual(report["machine"]["storage_unjudged"], 3)
        reasons = crud.calibration_reasons(report)
        self.assertTrue(any("could not be judged" in r for r in reasons), reasons)
        self.assertFalse(report["disk_envelope"]["frozen"])
        # a judged step without it is not admissible
        machine = crud.machine_summary(report["rounds"], {"judged": True, "bytes_per_s": 0, "settle": {"settled": True}})
        reasons = quiet.step_reasons("nfr10", dict(Admissibility.step, result=dict(Admissibility.step["result"], machine=machine)))
        self.assertTrue(any("could not be judged" in r for r in reasons), reasons)
        no_figure = dict(MACHINE)
        del no_figure["unit_foreign_io_bytes_per_s_max"]
        reasons = quiet.step_reasons("nfr10", dict(Admissibility.step, result=dict(Admissibility.step["result"], machine=no_figure)))
        self.assertTrue(any("unit_foreign_io_bytes_per_s_max" in r for r in reasons), reasons)
        # and the unit itself fails
        unit = Machine().run_unit(storage=disk(160_000 + (10 << 20), charged=None))
        self.assertIn("could not be attributed", unit["error"])

    def codexs_case(self, charged_per_write):
        """Codex's sixth-review reproduction: the Rust latency units of three full-size rounds (the actual seeds'
        planned writes), each moving 400,000 bytes a planned write of the apparatus's own and 100 MiB more over ten
        seconds, idle windows at 4,096 bytes a second; the apparatus's processes charged `charged_per_write`."""
        report = calibration_report()
        for r in range(3):
            plan = crud.planned(crud.SEED + 1000 * r, 1, 500, 5000)
            writes = crud.planned_writes(plan)
            unit = report["rounds"][r]["results"]["rust"]["latency"]
            unit["plan"] = plan
            unit["machine"]["storage"] = disk(400_000 * writes + (100 << 20), seconds=10.0, charged=charged_per_write * writes)
        return Calibration().recalibrated(report)

    def test_codexs_case_is_refused(self):
        self.assertEqual([crud.planned_writes(crud.planned(crud.SEED + 1000 * r, 1, 500, 5000)) for r in range(3)], [2212, 2205, 2256])
        # the apparatus's 400,000 bytes a planned write are what its processes were charged written twice (metadata
        # DUP), the most the writeback tolerance allows: the 100 MiB is no process's of the apparatus
        report = self.codexs_case(200_000)
        self.assertEqual((report["machine"]["unit_excess_io_bytes_per_s_max"], report["machine"]["unit_over_bound_io_bytes_per_s_max"]), (0, 0))
        self.assertGreater(report["machine"]["unit_foreign_io_bytes_per_s_max"], crud.QUIET_IO_BPS)
        reasons = crud.calibration_reasons(report)
        self.assertTrue(any("no process of the apparatus accounts for" in r for r in reasons), reasons)
        self.assertEqual((report["disk_envelope"]["frozen"], report["disk_envelope"]["bytes_per"]), (False, None))
        storage = report["rounds"][0]["results"]["rust"]["latency"]["machine"]["storage"]
        self.assertEqual(storage["foreign_written_bytes"], (100 << 20) - 2212 * crud.SYNCS * crud.SUPER_BYTES - 2 * crud.COMMIT_WRITTEN)
        # it admits no step, and v1_quiet.py selects no calibration made of it
        reasons = quiet.step_reasons("nfr10", dict(Admissibility.step, result=dict(Admissibility.step["result"], machine=report["machine"])))
        self.assertTrue(any("no process of the apparatus accounts for" in r for r in reasons), reasons)
        with tempfile.TemporaryDirectory() as d:
            Path(d, "nfr10-20261130T010000Z.json").write_text(json.dumps(
                {"apparatus_sha256": "a" * 64, "conditions": Admissibility.cond, "step": Admissibility.quiet_step, "report": report}), encoding="utf-8", newline="")
            self.assertIsNone(quiet.fit_calibration("nfr10", "a" * 64, d)[0])
        # and a judged unit carrying it fails
        unit = Machine().run_unit(storage=dict(storage, own=own(0)))
        self.assertIn("no process of the apparatus accounts for", unit["error"])

    def test_what_attribution_cannot_see(self):
        # D-1868, narrowed by X-1272: the part of the tolerance the apparatus's own traffic does not use. The probe of
        # 26 November (a SQLite writer with one connection a write and `synchronous` FULL, on this file system) saw the
        # disk write 1.81 to 1.90 times what its process was charged, not twice; at 1.83, Codex's 100 MiB a unit hides
        charged = round(400_000 / 1.83)
        report = self.codexs_case(charged)
        self.assertEqual(report["machine"]["unit_foreign_io_bytes_per_s_max"], 0)
        self.assertEqual(crud.calibration_reasons(report), [])

    def test_the_work_disks_identity_is_recorded(self):
        with tempfile.TemporaryDirectory() as d:
            disk_dir = Path(d, "devices", "nvme1n1")
            (disk_dir / "nvme1n1p1").mkdir(parents=True)
            (disk_dir / "nvme1n1p1" / "partition").write_text("1", encoding="utf-8", newline="")
            (disk_dir / "device").mkdir()
            (disk_dir / "device" / "model").write_text("WD_BLACK SN850X 8000GB      \n", encoding="utf-8", newline="")
            (disk_dir / "device" / "firmware_rev").write_text("638211WD\n", encoding="utf-8", newline="")
            (disk_dir / "size").write_text("15628053168\n", encoding="utf-8", newline="")
            block = Path(d, "block")
            block.mkdir()
            (block / "nvme1n1p1").symlink_to(disk_dir / "nvme1n1p1")
            (block / "nvme1n1").symlink_to(disk_dir)
            (block / "nvme0n1p2").mkdir()
            files = {"/proc/mounts": "/dev/nvme1n1p1 /home btrfs rw 0 0\n/dev/nvme0n1p2 / btrfs rw 0 0\nproc /proc proc rw 0 0\n",
                     "/proc/swaps": "Filename Type Size Used Priority\n/dev/zram0 partition 1 0 100\n"}
            real = crud.read_text
            with mock.patch.object(crud, "device_of", return_value="nvme1n1p1"), \
                    mock.patch.object(crud, "read_text", side_effect=lambda path, default="": files.get(path) or real(path, default)):
                got = crud.disk_identity("/x/build/bench/crud", str(block))
        self.assertEqual(got, {"disk": "nvme1n1", "partition": "nvme1n1p1", "model": "WD_BLACK SN850X 8000GB",
                               "firmware": "638211WD", "bytes": 15628053168 * 512, "mounts": ["/home"], "swaps": []})
        # no serial number: the evidence is published
        self.assertNotIn("serial", got)
        with mock.patch.object(crud, "device_of", return_value=None):
            self.assertIsNone(crud.disk_identity("/x")["disk"])


class Baselines(unittest.TestCase):
    """A baseline's runtime is found or reported missing, at its pinned version, never installed."""

    def fake(self, directory, name, script):
        if os.name == "nt":
            # a runtime the apparatus finds is an executable it runs; the fakes are `#!` scripts, which Windows does
            # not run as programs (D-2211)
            self.skipTest("the fake runtimes are #! scripts, which POSIX runs as executables")
        path = Path(directory) / name
        path.write_text("#!/bin/sh\n" + script, encoding="utf-8", newline="")
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        return str(path)

    def test_a_missing_interpreter_is_reported(self):
        php, why = crud.find_php("/nonexistent/php")
        self.assertIsNone(php)
        self.assertIn("/nonexistent/php", why)

    def test_missing_ruby_gems_are_named_with_where_to_install_them(self):
        with tempfile.TemporaryDirectory() as d:
            ruby = self.fake(d, "ruby", 'case "$*" in *RUBY_DESCRIPTION*) printf "ruby 3.4.10 (fake)";; '
                                        '*--pins*) printf \'{"puma":"6.6.0","sqlite3":"2.6.0"}\';; *) exit 1;; esac\n')
            found, why = crud.find_ruby(ruby)
        self.assertIsNone(found)
        self.assertIn("puma:6.6.0, sqlite3:2.6.0", why)
        self.assertIn("--install-dir build/bench/ruby-gems", why)
        self.assertIn("never system-wide", why)

    def test_another_ruby_version_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            ruby = self.fake(d, "ruby", 'case "$*" in *RUBY_DESCRIPTION*) printf "ruby 3.4.100 (fake)";; '
                                        '*--pins*) printf \'{"puma":"6.6.0"}\';; *) exit 0;; esac\n')
            found, why = crud.find_ruby(ruby)
        self.assertIsNone(found)
        self.assertIn("not the pinned ruby 3.4.10", why)

    def test_a_php_without_pdo_sqlite_or_at_another_version_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            php = self.fake(d, "php", 'printf "8.5.12 Core,PDO,json,mbstring,Zend OPcache,sysvsem,sysvshm"\n')
            found, why = crud.find_php(php)
            self.assertIsNone(found)
            self.assertIn("pdo_sqlite", why)
            php = self.fake(d, "php2", 'printf "8.5.13 Core,PDO,pdo_sqlite,json,mbstring,Zend OPcache,sysvsem,sysvshm"\n')
            found, why = crud.find_php(php)
            self.assertIsNone(found)
            self.assertIn("not the pinned 8.5.12", why)

    def test_phps_registry_cost_is_read_strictly(self):
        good = {"schema": "crud-php-registry/v1", "php": "8.5.12", "iterations": 2000,
                "pair_ns": {"p50": 28434, "min": 18134, "max": 532402, "p90": 31129}}
        self.assertEqual(crud.registry_result(0, json.dumps(good), "", 2000), good)
        for code, out, err in ((1, json.dumps(good), ""), (0, json.dumps(good), "Warning: x"),
                               (0, json.dumps(dict(good, schema="x")), ""), (0, json.dumps(dict(good, iterations=200)), ""),
                               (0, json.dumps(dict(good, pair_ns={"p50": 0, "min": 0, "max": 1})), ""),
                               (0, json.dumps(dict(good, pair_ns={"p50": 5})), ""), (0, "nothing", ""), (0, "[1]", "")):
            self.assertIn("error", crud.registry_result(code, out, err, 2000), (code, out[:40], err))
        spec = crud.registry_spec()
        self.assertEqual(sum(k["share"] for k in spec), 20)
        self.assertEqual({k["kind"]: (k["method"], k["route"], k["status"]) for k in spec}, crud.ANSWERS)
        self.assertEqual([k["operations"] for k in spec if k["kind"] == "update"], [[["CONNECT", ""], ["SELECT", "items"], ["UPDATE", "items"]]])

    def test_php_runs_with_no_ini_and_every_setting_given(self):
        flags = " ".join(crud.PHP_FLAGS)
        for part in ("-n", "extension=pdo_sqlite", "extension=sysvsem", "extension=sysvshm", "opcache.enable_cli=1",
                     "opcache.jit=disable", "output_buffering=4096"):
            self.assertIn(part, flags)
        self.assertTrue({"sysvsem", "sysvshm", "Zend OPcache", "mbstring"} <= set(crud.PHP_MODULES))
        # its metrics are written after it stops, with its own PHP and flags
        after = crud.after_stop("php", ["/usr/bin/php", *crud.PHP_FLAGS, "-S", "x", "index.php"])
        self.assertEqual((after[0], after[-1].endswith("php/metrics.php")), ("/usr/bin/php", True))
        self.assertIsNone(crud.after_stop("rust", ["x"]))


class Admissibility(unittest.TestCase):
    final = {"present": True, "status": "final", "apparatus_sha256": "a" * 64}
    cond = {"cpu": "AMD RYZEN AI MAX+ 395 w/ Radeon 8060S", "logical_cpus": 32, "governors": ["performance"],
            "boost": "1", "smt": "on", "kernel": "7.2.15-4-omarchy", "arch": "x86_64",
            "work_filesystem": {"type": "btrfs", "device": "/dev/nvme1n1p1", "options": "rw,relatime,compress=zstd:3,ssd"},
            "work_attributes": "---------------------- build", "memory_total": "131072000 kB",
            "work_btrfs": {"nodesize": 16384, "metadata": ["dup"], "data": ["single"], "metadata_bytes_used": 17 << 30},
            "toolchains": {"rustc": "rustc 1.99.1 (58cf8f9c3 2026-10-13) (Arch Linux rust 1:1.99.1-1)",
                           "cargo": "cargo 1.99.1 (5f94df478 2026-08-27) (Arch Linux rust 1:1.99.1-1)", "python": "3.12.13"},
            "build": {"fortisc_built": True}}
    cpus = {"disjoint": True, "server": quiet.MACHINE["server_cpus"], "load": quiet.MACHINE["load_cpus"]}
    step = {"ran": True, "before": {"load": [0.2, 0.1, 0.1]}, "used": {"other_cpus": 0.1},
            "result": {"machine": dict(MACHINE), "cpus": cpus, "work_disk": dict(WORK_DISK)}}
    quiet_step = {"ran": True, "before": {"load": [0.2, 0.1, 0.1]}, "used": {"other_cpus": 0.1}}

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        for criterion in quiet.CRUD_STEPS:
            Path(self.dir.name, f"{criterion}-20261130T010000Z.json").write_text(json.dumps(
                {"apparatus_sha256": "a" * 64, "conditions": self.cond, "step": self.quiet_step, "report": calibration_report(criterion)}), encoding="utf-8", newline="")
        # a step's units were judged against the first fit calibration's frozen envelope
        fit = Path(self.dir.name, "nfr10-20261130T010000Z.json")
        self.step = dict(self.step, result=dict(self.step["result"], disk_envelope={
            "calibration": fit.name, "sha256": crud.sha256_file(fit), "bytes_per": calibration_report()["disk_envelope"]["bytes_per"]}))

    def tearDown(self):
        self.dir.cleanup()

    def check(self, smoke=False, prereg=None, digest="a" * 64, clean=True, cond=None, steps=None, canonical=True):
        return quiet.admissibility(smoke, prereg or self.final, digest, clean, cond or self.cond, steps or {"nfr10": self.step},
                                   canonical, self.dir.name)

    def test_only_a_quiet_clean_calibrated_run_on_the_registered_apparatus_and_machine_is_admissible(self):
        ok, reasons, per_step = self.check()
        self.assertEqual((ok, reasons, per_step), (True, [], {"nfr10": []}))
        machine = lambda **kw: dict(self.step, result=dict(self.step["result"], machine=dict(self.step["result"]["machine"], **kw)))  # noqa: E731
        cases = [
            (dict(smoke=True), "smoke"),
            (dict(canonical=False), "diagnostic"),
            (dict(prereg=dict(self.final, status="draft")), "draft"),
            (dict(prereg={"present": False, "status": None, "apparatus_sha256": None}), "not in this checkout"),
            (dict(digest="b" * 64), "digest"),
            (dict(clean=False), "working tree"),
            (dict(cond=dict(self.cond, governors=["performance", "powersave"])), "governors"),
            (dict(cond=dict(self.cond, boost="0")), "boost"),
            (dict(cond=dict(self.cond, smt="off")), "SMT"),
            (dict(cond=dict(self.cond, kernel="6.18.1")), "kernel"),
            (dict(cond=dict(self.cond, work_filesystem={"type": "tmpfs"})), "tmpfs"),
            (dict(cond=dict(self.cond, work_filesystem=dict(self.cond["work_filesystem"], options="rw,relatime"))), "compress=zstd:3"),
            (dict(cond=dict(self.cond, work_filesystem=dict(self.cond["work_filesystem"], device="/dev/sda1"))), "NVMe"),
            (dict(cond=dict(self.cond, work_attributes="---------------C------ build")), "copy-on-write"),
            # what the disk's analytical bound assumes of the file system (X-1271)
            (dict(cond=dict(self.cond, work_btrfs=dict(self.cond["work_btrfs"], nodesize=4096))), "operational allowance"),
            (dict(cond=dict(self.cond, work_btrfs=dict(self.cond["work_btrfs"], metadata=["single"]))), "operational allowance"),
            (dict(cond=dict(self.cond, work_btrfs=dict(self.cond["work_btrfs"], data=["raid1"]))), "operational allowance"),
            (dict(cond=dict(self.cond, work_btrfs=dict(self.cond["work_btrfs"], metadata_bytes_used=40 << 30))), "operational allowance"),
            (dict(cond=dict(self.cond, work_btrfs={})), "operational allowance"),
            (dict(cond=dict(self.cond, work_filesystem=dict(self.cond["work_filesystem"], options="rw,compress=zstd:3,commit=120"))),
             "operational allowance"),
            (dict(cond=dict(self.cond, cpu="Intel")), "CPU"),
            (dict(cond=dict(self.cond, logical_cpus=16)), "logical CPUs"),
            (dict(cond=dict(self.cond, memory_total="16000000 kB")), "memory"),
            (dict(cond=dict(self.cond, toolchains=dict(self.cond["toolchains"], rustc="rustc 1.100.0"))), "rustc"),
            (dict(cond=dict(self.cond, toolchains=dict(self.cond["toolchains"], cargo="cargo 1.100.0"))), "cargo"),
            (dict(cond=dict(self.cond, toolchains=dict(self.cond["toolchains"], python="3.14.0"))), "Python"),
            (dict(cond=dict(self.cond, build={"fortisc_built": False})), "fortisc was not built"),
            (dict(steps={"nfr08": dict(self.step, ran=False)}), "did not complete"),
            (dict(steps={"nfr08": dict(self.step, before={"load": [3.5]})}), "3.50 before nfr08"),
            (dict(steps={"nfr08": dict(self.step, used={"other_cpus": 2.0})}), "during nfr08"),
            (dict(steps={"nfr08": machine(other_cpus_max=1.5)}), "timed unit"),
            (dict(steps={"nfr08": machine(other_cpus_server_set_max=0.9)}), "the server's set"),
            (dict(steps={"nfr08": machine(other_cpus_load_set_max=0.9)}), "the load generator's set"),
            (dict(steps={"nfr08": machine(idle_io_bytes_per_s_max=8 << 20)}), "idle window"),
            (dict(steps={"nfr08": machine(unit_excess_io_bytes_per_s_max=8 << 20)}), "beyond a timed unit's envelope"),
            (dict(steps={"nfr08": machine(unit_over_bound_io_bytes_per_s_max=8 << 20)}), "beyond a timed unit's operational allowance"),
            (dict(steps={"nfr08": machine(unit_foreign_io_bytes_per_s_max=8 << 20)}), "no process of the apparatus accounts for"),
            (dict(steps={"nfr08": dict(self.step, result=dict(self.step["result"], work_disk={"disk": None, "why": "gone"}))}),
             "work disk's identity"),
            (dict(steps={"nfr08": machine(invalid_observations=1)}), "counters could not be read, or went backwards"),
            (dict(steps={"nfr10": dict(self.step, result=dict(self.step["result"], disk_envelope={"why": "none given"}))}),
             "first fit calibration's envelope"),
            (dict(steps={"nfr10": dict(self.step, result=dict(self.step["result"], disk_envelope=dict(
                self.step["result"]["disk_envelope"], sha256="0" * 64)))}), "first fit calibration's envelope"),
            (dict(steps={"nfr08": machine(storage_unjudged=1)}), "could not be judged"),
            (dict(steps={"nfr08": machine(unsettled_units=2)}), "dirty pages"),
            (dict(steps={"nfr08": dict(self.step, result=dict(self.step["result"], cpus=dict(self.cpus, disjoint=False)))}), "disjoint"),
            (dict(steps={"nfr08": dict(self.step, result=dict(self.step["result"], cpus=dict(self.cpus, server=[0, 1])))}), "registered"),
        ]
        for kwargs, why in cases:
            ok, reasons, _ = self.check(**kwargs)
            self.assertFalse(ok, why)
            self.assertTrue(any(why in r for r in reasons), (why, reasons))

    def test_missing_evidence_is_a_reason_never_a_pass(self):
        # Codex's third review: step_reasons("nfr10", {"ran": True}) gave none
        reasons = quiet.step_reasons("nfr10", {"ran": True})
        for why in ("no one-minute load average", "no record of other processes' CPU", "no record of other_cpus_max",
                    "idle_io_bytes_per_s_max", "unit_over_bound_io_bytes_per_s_max", "storage_unjudged", "invalid_observations",
                    "no record of its CPU sets"):
            self.assertTrue(any(why in r for r in reasons), (why, reasons))
        self.assertTrue(quiet.step_reasons("nfr01", {"ran": True}))
        self.assertEqual(quiet.step_reasons("nfr01", self.quiet_step), [])
        no_set = dict(self.step["result"]["machine"])
        no_set.pop("other_cpus_server_set_max")
        reasons = quiet.step_reasons("nfr10", dict(self.step, result=dict(self.step["result"], machine=no_set)))
        self.assertTrue(any("other_cpus_server_set_max" in r for r in reasons), reasons)
        for bad in ({"load": []}, {"load": [float("nan")]}, {"load": ["0.1"]}, {}):
            self.assertTrue(quiet.step_reasons("nfr01", dict(self.quiet_step, before=bad)), bad)
        self.assertTrue(quiet.step_reasons("nfr01", dict(self.quiet_step, used={"other_cpus": True})))

    def test_a_crud_step_needs_a_fit_calibration_made_with_this_apparatus(self):
        self.assertEqual(quiet.calibration_reasons("nfr10", "a" * 64, self.dir.name), [])
        self.assertIn("no calibration", quiet.calibration_reasons("nfr10", "b" * 64, self.dir.name)[0])
        self.assertIn("no calibration", quiet.calibration_reasons("nfr08", "a" * 64, os.path.join(self.dir.name, "none"))[0])
        Path(self.dir.name, "nfr08-20261130T020000Z.json").write_text("{}", encoding="utf-8", newline="")
        Path(self.dir.name, "nfr10-20261130T000000Z.json").write_text(json.dumps(
            {"apparatus_sha256": "c" * 64, "conditions": self.cond, "report": calibration_report(drift=1.5)}), encoding="utf-8", newline="")
        self.assertEqual(quiet.calibration_reasons("nfr10", "a" * 64, self.dir.name), [])
        reasons = quiet.calibration_reasons("nfr10", "c" * 64, self.dir.name)
        self.assertTrue(reasons and "first tenth" in reasons[0], reasons)
        Path(self.dir.name, "nfr10-20261130T030000Z.json").write_text(json.dumps(
            {"apparatus_sha256": "d" * 64, "conditions": dict(self.cond, boost="0"), "step": self.quiet_step,
             "report": calibration_report()}), encoding="utf-8", newline="")
        self.assertIn("boost", quiet.calibration_reasons("nfr10", "d" * 64, self.dir.name)[0])
        # a calibration on a busy machine is not fit either
        Path(self.dir.name, "nfr10-20261130T040000Z.json").write_text(json.dumps(
            {"apparatus_sha256": "e" * 64, "conditions": self.cond, "step": dict(self.quiet_step, before={"load": [9.0]}),
             "report": calibration_report()}), encoding="utf-8", newline="")
        self.assertIn("load average", quiet.calibration_reasons("nfr10", "e" * 64, self.dir.name)[0])

    def test_the_first_fit_calibration_freezes_the_envelope_a_step_is_judged_against(self):
        first = os.path.join(self.dir.name, "nfr10-20261130T010000Z.json")
        later = Path(self.dir.name, "nfr10-20261130T050000Z.json")
        later.write_text(json.dumps({"apparatus_sha256": "a" * 64, "conditions": self.cond, "step": self.quiet_step,
                                     "report": calibration_report(), "note": "a later fit calibration"}), encoding="utf-8", newline="")
        self.assertEqual(quiet.fit_calibration("nfr10", "a" * 64, self.dir.name), (first, []))
        # a later fit calibration never replaces the first one's envelope
        used = {"sha256": crud.sha256_file(later), "bytes_per": {"x": 1}, "calibration": later.name}
        self.assertTrue(quiet.calibration_reasons("nfr10", "a" * 64, self.dir.name, used))
        self.assertTrue(quiet.calibration_reasons("nfr10", "a" * 64, self.dir.name, {}))
        # an attempt passes the first fit one to its CRUD steps; a smoke run takes the latest smoke calibration
        ctx = {"smoke": False, "digest": "a" * 64, "calibrations": self.dir.name}
        self.assertEqual(quiet.calibration_for(ctx, "nfr10"), first)
        self.assertIsNone(quiet.calibration_for(dict(ctx, digest="b" * 64), "nfr10"))
        with tempfile.TemporaryDirectory() as smoke_dir:
            for stamp in ("20261130T010000Z", "20261130T020000Z"):
                Path(smoke_dir, f"nfr10-{stamp}.json").write_text(json.dumps({"apparatus_sha256": "a" * 64, "reasons": ["smoke"]}), encoding="utf-8", newline="")
            with mock.patch.object(quiet, "SMOKE_CALIBRATIONS", smoke_dir):
                self.assertEqual(quiet.calibration_for(dict(ctx, smoke=True), "nfr10"), os.path.join(smoke_dir, "nfr10-20261130T020000Z.json"))
                self.assertIsNone(quiet.calibration_for(dict(ctx, smoke=True), "nfr08"))
        # a CRUD step's command names the calibration
        seen = []

        def run_logged(cmd, log, timeout, env=None, cwd=None):
            seen.append(cmd)
            return 1
        with tempfile.TemporaryDirectory() as work, mock.patch.object(quiet, "run_logged", run_logged):
            quiet.crud_step("nfr10")(dict(ctx, work=work, tools="tools.json"), os.path.join(work, "log"))
        self.assertEqual(seen[0][seen[0].index("--calibration") + 1], first)

    def test_calibrate_keeps_each_calibration_with_its_digest_and_reasons(self):
        def run_logged(cmd, log, timeout, env=None, cwd=None):
            criterion, path = cmd[cmd.index("calibrate") + 1], cmd[cmd.index("--json") + 1]
            Path(path).write_text(json.dumps(calibration_report(criterion, smoke="--smoke" in cmd)), encoding="utf-8", newline="")
            return 0
        with tempfile.TemporaryDirectory() as root, \
                mock.patch.multiple(quiet, ROOT=root, CALIBRATIONS=os.path.join(root, "calibration"), run_logged=run_logged,
                                    SMOKE_CALIBRATIONS=os.path.join(root, "smoke-calibration"),
                                    build=lambda out, log: {"tools": "tools.json", "fortisc_built": True},
                                    conditions=lambda: dict(self.cond, commit="c", clean=True),
                                    settle=lambda limit: {"waited_s": 0, "load": 0.1},
                                    snapshot=lambda: {"load": [0.1, 0.1, 0.1]},
                                    # a quiet machine's counters, whatever this one is doing while the test runs
                                    cpu_counters=itertools.cycle([(0.0, {"cpu": [0] * 8}, (0.0, 0.0, 0.0, 0.0)),
                                                                  (10.0, {"cpu": [crud.CLK_TCK] + [0] * 7}, (0.5, 0.0, 0.0, 0.0))]).__next__):
            with contextlib.redirect_stdout(io.StringIO()) as shown:
                self.assertEqual(quiet.calibrate(["--calibrate"]), 0)
            self.assertIn("nfr10: calibration fit to measure", shown.getvalue())
            kept = sorted(os.listdir(os.path.join(root, "calibration")))
            self.assertEqual([k.split("-")[0] for k in kept], ["nfr08", "nfr10"])
            record = json.loads(Path(root, "calibration", kept[1]).read_text(encoding="utf-8"))
            self.assertEqual((record["reasons"], record["apparatus_sha256"]), ([], quiet.manifest()[1]))
            self.assertEqual(quiet.calibration_reasons("nfr10", quiet.manifest()[1], os.path.join(root, "calibration")), [])
            # a smoke calibration proves the code, is never fit, and is kept apart from the canonical ones
            with contextlib.redirect_stdout(io.StringIO()) as shown:
                self.assertEqual(quiet.calibrate(["--calibrate", "--smoke"]), 1)
            self.assertIn("a smoke calibration proves the code", shown.getvalue())
            self.assertEqual(len(os.listdir(os.path.join(root, "calibration"))), 2)
            self.assertEqual(len(os.listdir(os.path.join(root, "smoke-calibration"))), 2)
        # a step that is not a CRUD comparison needs none
        self.assertEqual(self.check(steps={"nfr01": self.step}, digest="a" * 64)[0], True)

    def test_a_step_is_judged_by_the_first_attempt_that_admits_it_with_this_apparatus(self):
        attempts = [(1, {"reason": "first", "apparatus_sha256": "a" * 64,
                         "steps": {"nfr08": {"admissible": False, "verdicts": ["x"]},
                                   "nfr10": {"admissible": True, "verdicts": ["first"]}}}),
                    (2, {"reason": "nfr08 broke", "apparatus_sha256": "a" * 64,
                         "steps": {"nfr08": {"admissible": True, "verdicts": ["second"]},
                                   "nfr10": {"admissible": True, "verdicts": ["later"]}}})]
        j = quiet.judgement(attempts, "a" * 64)
        self.assertEqual((j["nfr08"]["attempt"], j["nfr10"]["attempt"], j["nfr10"]["verdicts"]), (2, 1, ["first"]))
        # a revision (another digest) leaves the earlier apparatus's verdicts out (Grok's finding)
        revised = attempts + [(3, {"reason": "revised", "apparatus_sha256": "b" * 64,
                                   "steps": {"nfr10": {"admissible": True, "verdicts": ["revised"], "apparatus_sha256": "b" * 64}}})]
        self.assertEqual(quiet.judgement(revised, "b" * 64), {"nfr10": {"attempt": 3, "verdicts": ["revised"], "reason": "revised",
                                                                       "apparatus_sha256": "b" * 64}})
        self.assertEqual(quiet.judgement(revised, "c" * 64), {})

    def test_an_interrupted_attempt_keeps_the_steps_it_completed(self):
        with tempfile.TemporaryDirectory() as d:
            one, two = os.path.join(d, "attempt-01"), os.path.join(d, "attempt-02")
            os.makedirs(one)
            os.makedirs(two)
            # attempt 1 judged nfr08, then stopped during nfr09: its summary was written when nfr08 ended
            quiet.write_json(os.path.join(one, "summary.json"), {"apparatus_sha256": "a" * 64, "reason": "the first attempt",
                                                                 "steps": {"nfr08": {"admissible": True, "verdicts": ["met"]}}})
            quiet.write_json(os.path.join(two, "summary.json"), {"apparatus_sha256": "a" * 64, "reason": "attempt 1 stopped",
                                                                 "steps": {"nfr08": {"admissible": True, "verdicts": ["not met"]},
                                                                           "nfr09": {"admissible": True, "verdicts": ["met"]}}})
            quiet.refresh_judgement(d, "a" * 64)
            j = json.loads(Path(d, "judgement.json").read_text(encoding="utf-8"))
            self.assertEqual((j["steps"]["nfr08"]["attempt"], j["steps"]["nfr08"]["verdicts"], j["steps"]["nfr09"]["attempt"]),
                             (1, ["met"], 2))
            self.assertEqual(sorted(os.listdir(d)), ["attempt-01", "attempt-02", "judgement.json"])

    def test_every_attempt_has_a_directory_of_its_own(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(quiet.next_attempt(d), (1, os.path.join(d, "attempt-01")))
            os.makedirs(os.path.join(d, "attempt-01"))
            os.makedirs(os.path.join(d, "attempt-07"))
            os.makedirs(os.path.join(d, "other"))
            self.assertEqual(quiet.next_attempt(d), (8, os.path.join(d, "attempt-08")))
            self.assertEqual(quiet.next_attempt(os.path.join(d, "none"))[0], 1)

    def test_the_preregistration_header_says_draft_or_final_and_holds_the_digest(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "PREREGISTRATION.md"
            path.write_text("# x\n\nStatus: DRAFT for review\nApparatus manifest sha256: `" + "c" * 64 + "`\n", encoding="utf-8", newline="")
            self.assertEqual(quiet.preregistration(str(path)), {"present": True, "status": "draft", "apparatus_sha256": "c" * 64})
            path.write_text("Status: FINAL\n", encoding="utf-8", newline="")
            self.assertEqual(quiet.preregistration(str(path))["status"], "final")
            self.assertFalse(quiet.preregistration(str(Path(d) / "none.md"))["present"])

    def test_the_manifest_digest_follows_the_files(self):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "a.py").write_text("1", encoding="utf-8", newline="")
            (Path(d) / "b.py").write_text("2", encoding="utf-8", newline="")
            rows, digest = quiet.manifest(d, ["*.py"])
            self.assertEqual([f for f, _ in rows], ["a.py", "b.py"])
            self.assertEqual(digest, quiet.manifest(d, ["*.py"])[1])
            (Path(d) / "b.py").write_text("3", encoding="utf-8", newline="")
            self.assertNotEqual(digest, quiet.manifest(d, ["*.py"])[1])

    def test_every_apparatus_pattern_names_a_file_and_the_host_is_covered(self):
        for pattern in quiet.APPARATUS:
            self.assertTrue(list(ROOT.glob(pattern)), pattern)
        files = {f for f, _ in quiet.manifest()[0]}
        for f in ("compiler/crates/fortis-runtime/src/server.rs", "compiler/crates/fortis-runtime/src/data.rs",
                  "compiler/crates/fortis-runtime/src/records.rs", "compiler/Cargo.lock", "benchmarks/crud/php/crud.php",
                  "benchmarks/crud/ruby/server.rb", "benchmarks/crud/reference/src/metrics.rs"):
            self.assertIn(f, files)


class Steps(unittest.TestCase):
    def test_steps_are_chosen_by_name_in_run_order(self):
        self.assertEqual([s[0] for s in quiet.selected("nfr10,nfr01")], ["nfr01", "nfr10"])
        self.assertEqual(len(quiet.selected(None)), len(quiet.STEPS))
        with self.assertRaises(SystemExit):
            quiet.selected("nfr99")

    def test_the_vm_report_gives_back_the_programs_output(self):
        self.assertEqual(quiet.vm_stdout("=== a2\nobserved: one|two|fail:fs.not_found\ntrace: \n"), "one\ntwo\n")
        self.assertEqual(quiet.vm_stdout("nothing\n"), "")

    def test_a_smoke_run_never_gives_a_verdict(self):
        self.assertEqual(quiet.judged({"smoke": True}, True), "smoke run: not judged")
        self.assertEqual(quiet.judged({"smoke": False}, True), "met")
        self.assertEqual(quiet.judged({"smoke": False}, False), "not met")

    def test_the_d671_fixture_is_the_defects(self):
        import hashlib
        digest = hashlib.sha256((ROOT / quiet.D671_FIXTURE).read_bytes()).hexdigest()
        self.assertEqual(digest, quiet.D671_SHA256)

    def test_the_filesystem_record_names_its_options(self):
        fs = quiet.filesystem_of(str(ROOT / "build"))
        self.assertEqual(set(fs), {"mount", "device", "type", "options"})

    def test_the_btrfs_record_is_read_from_sysfs(self):
        # what the disk's operational allowance and writeback tolerance assume, read without root (X-1271, X-1272)
        with tempfile.TemporaryDirectory() as d:
            base = Path(d, "uuid-1")
            (base / "devices" / "nvme1n1p1").mkdir(parents=True)
            (base / "allocation" / "metadata" / "dup").mkdir(parents=True)
            (base / "allocation" / "data" / "single").mkdir(parents=True)
            (base / "nodesize").write_text("16384\n", encoding="utf-8", newline="")
            (base / "allocation" / "metadata" / "bytes_used").write_text("17260937216\n", encoding="utf-8", newline="")
            Path(d, "uuid-0", "devices", "nvme0n1p2").mkdir(parents=True)
            with mock.patch.object(quiet.CRUD, "device_of", return_value="nvme1n1p1"):
                self.assertEqual(quiet.btrfs_of("/x", d), {"uuid": "uuid-1", "nodesize": 16384, "metadata": ["dup"],
                                                           "data": ["single"], "metadata_bytes_used": 17260937216})
            with mock.patch.object(quiet.CRUD, "device_of", return_value="sda1"):
                self.assertEqual(quiet.btrfs_of("/x", d), {})


if __name__ == "__main__":
    unittest.main()
