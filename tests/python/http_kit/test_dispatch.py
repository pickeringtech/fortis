"""Platform 4.1, 4.2, 4.5 (v0.3 R5, R10, R11, R20; X-920 to X-922): the request dispatcher on request/response rows,
with a backend whose handlers the row describes; `fortis-runtime/tests/dispatch.rs` reads the same table."""
import unittest
from support import table_tests
from interpreter import dispatch as d
from interpreter import jsonwire
from interpreter.metrics import Registry


def route(r):
    segs = [("literal", s[1]) if s[0] == "literal" else ("param", (s[1], s[2])) for s in r["segments"]]
    params = [d.Param(p["name"], p["place"], p["scalar"], p["optional"], p["whole"], p["lenient"]) for p in r["params"]]
    return d.Route(r["method"], r["template"], segs, r["kind"], params, r["status"], [tuple(x) for x in r["responses"]],
                   [tuple(x) for x in r["failures"]], r["auth"], scopes=list(r.get("scopes", [])))


class Mock:
    """Decoding returns the JSON text (or the row's failure); `echo` answers an object of the arguments."""

    def __init__(self, data, routes):
        self.data, self.routes, self.lenient = data, routes, []

    def page(self, ri):
        return self.data.get("page", False)

    def page_endpoint(self, ri):
        return self.page(ri)

    def form(self, ri, pi):
        return self.data.get("form", False) and self.routes[ri].params[pi].place == "body"

    def body_limit(self, ri):
        return self.data.get("body_limit")

    def decode(self, ri, pi, text, lenient):
        self.lenient.append(lenient)
        code = self.data["decode_fail"].get(f"{ri}.{pi}")
        if code is not None:
            raise jsonwire.Invalid(code, "refused")
        return text

    def granted(self, ri, who):
        return who in self.data["granted"]

    def call(self, ri, args, rid, template):
        h = self.data["handlers"][str(ri)]
        if isinstance(h, dict) and "fail" in h:
            # `coerced`: the failure is that parameter's coercion's, which the handler never saw (LR 8.5)
            raise d.HandlerFailed(h["fail"], h.get("coerced"))
        if isinstance(h, dict) and h.get("empty"):
            return d.Body(None, None)
        if isinstance(h, dict):
            return d.Body(h.get("variant"), h["json"], h.get("html", False), h.get("location"))
        parts = []
        for p, a in zip(self.routes[ri].params, args):
            if isinstance(a, d.Context):
                v = f'"<context {rid} {template}>"'
            elif isinstance(a, d.Who):
                v = f'"{a.identity}"'
            elif isinstance(a, d.Absent):
                v = "null"
            else:
                v = a
            parts.append(f'"{p.name}":{v}')
        if h == "echo_lenient":
            parts.append('"lenient":[' + ",".join("true" if x else "false" for x in self.lenient) + "]")
        return d.Body(None, "{" + ",".join(parts) + "}")

    def ready(self):
        return self.data["ready"]

    def now_ns(self):
        return 0


def check(test, data, expect):
    routes = [route(r) for r in data["routes"]]
    registry = Registry()
    registry.started_ns = data.get("started_ns", 0)       # the process's start, which a served `/metrics` ends with (X-1412)
    host = d.Host(routes, registry, data["phase"], data["authenticator"])
    q = data["request"]
    # what the host's authentication step found besides the caller: the credential's scopes, and whether an issuer's
    # key set could not be had (X-1417; http/scopes.json)
    req = d.Request(q["method"], q["target"], [tuple(h) for h in q["headers"]], q["body"],
                    scopes=list(data.get("credential_scopes", [])), unavailable=data.get("unavailable", False))
    out = d.dispatch(host, req, data["identity"], data["fresh_id"], Mock(data, routes))
    test.assertEqual(out.response.status, expect["status"])
    test.assertEqual([list(h) for h in out.response.headers], expect["headers"])
    test.assertEqual(out.response.body, expect["body"])
    test.assertEqual(out.failure, expect["failure"])
    test.assertEqual(out.route, expect["route"] or d.UNMATCHED)
    test.assertIn(f'"status":{expect["status"]}', out.access[0])
    if "log" in expect:
        got = None if out.log is None else {k: out.log[k] for k in ("level", "message", "fields", "request", "route") if k in out.log}
        test.assertEqual(got, expect["log"])


class Dispatch(unittest.TestCase):
    pass


table_tests(Dispatch, "http/dispatch.json", check)
table_tests(Dispatch, "forms/responses.json", check)
table_tests(Dispatch, "http/page_binding.json", check)
table_tests(Dispatch, "http/runtime_review.json", check)
table_tests(Dispatch, "http/scopes.json", check)


class Helpers(unittest.TestCase):
    def test_normalise(self):
        self.assertEqual(d.normalise("/"), [])
        self.assertEqual(d.normalise("/a/b%20c"), ["a", "b c"])
        for bad in ("a", "/a/", "//", "/./x", "/a/%2F", "/%E9"):
            self.assertIsNone(d.normalise(bad), bad)

    def test_request_ids(self):
        self.assertEqual(d.request_id([("X-Request-Id", "~!")], "f"), "~!")
        self.assertEqual(d.request_id([("X-Request-Id", "")], "f"), "f")
        self.assertEqual(d.request_id([("X-Request-Id", "é")], "f"), "f")

    def test_unmatched_requests_are_counted_by_label(self):
        reg = Registry()
        host = d.Host([], reg, "serving", False)
        out = d.dispatch(host, d.Request("GET", "/x"), None, "r", Mock({"handlers": {}, "decode_fail": {}, "granted": [], "ready": True}, []))
        self.assertEqual(out.response.status, 404)
        self.assertIn('http_requests_total{method="GET",route="unmatched",status="404"} 1', reg.exposition())


if __name__ == "__main__":
    unittest.main()
