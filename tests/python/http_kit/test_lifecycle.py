"""Platform 2.3 (v0.3 R1, R3; X-886, X-899): the host's lifecycle on event rows: admission to the bounded pool, the
phase `/ready` reads, the shutdown deadline's report, the 503 problem and the route label.
`fortis-runtime/tests/lifecycle.rs` reads the same table. The `label` events match against one route,
`GET /orders/{id}` with `id: Int<1..>`."""
import json
import unittest

from support import table_tests
from interpreter import dispatch as d
from interpreter import lifecycle as lc
from interpreter import records

ROUTES = [d.Route("GET", "/orders/{id}", [("literal", "orders"), ("param", ("id", {"int": [1, None]}))])]


def check(test, data, expect):
    l = lc.Lifecycle(data["capacity"])
    results = []
    for e in data["events"]:
        op = e[0]
        if op == "begin":
            r = l.begin()
        elif op == "admit":
            try:
                r = l.admit(e[1], e[2])
            except lc.Refused as refused:
                r = refused.code
        elif op == "finish":
            r = l.finish(e[1])
        elif op == "stop":
            r = l.stop()
        elif op == "in_flight":
            r = l.in_flight()
        elif op == "exit":
            r = l.exit_code()
        elif op == "workers":
            r = lc.workers(e[1])
        elif op == "capacity":
            r = lc.capacity(e[1])
        elif op == "max_connections":
            r = lc.max_connections(e[1])
        elif op == "unavailable":
            resp = lc.unavailable(e[1], e[2])
            r = {"status": resp.status, "headers": [list(h) for h in resp.headers], "body": resp.body}
        elif op == "still_running":
            r = json.loads(records.lines(lc.still_running(e[1], e[2]))[0])
        elif op == "label":
            r = d.label(ROUTES, e[1], e[2])
        else:
            raise AssertionError(f"unknown event {op}")
        results.append(r)
    test.assertEqual(results, expect["results"])
    test.assertEqual(l.phase, expect["phase"])
    test.assertEqual([list(u) for u in l.unfinished()], expect["unfinished"])


class Lifecycle(unittest.TestCase):
    pass


table_tests(Lifecycle, "http/lifecycle.json", check)


if __name__ == "__main__":
    unittest.main()
