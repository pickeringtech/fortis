"""v0.3 R19, R20 (X-921, X-929): the interpreter's host asks the authenticator `run` was given for the caller of each
request to an endpoint with `auth:`, over real loopback sockets. conformance/programs/http_auth_served.ft is served
through `start` with a JWT verifier and an API key combined by `Authenticators.of`; the tokens come from the shared
table tests/cases/auth/tokens.json, checked against a clock frozen at the table's `now`. A refusal is a 401 problem
with `WWW-Authenticate: Bearer` and no reason; the reason, its code alone, is the request's log record."""
import contextlib
import http.client
import io
import json
import os
import unittest

from support import ROOT, read_cases
from interpreter import intrinsics, numeric, server
from interpreter.eval import Interpreter
from interpreter.values import Capability, Failure

PROGRAM = os.path.join(str(ROOT), "conformance", "programs", "http_auth_served.ft")
TOKENS = {r["name"]: r["input"] for r in read_cases("auth/tokens.json")}
API_KEY = "k-orders-0123456789-test"


def send(port, target, headers=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    c.request("GET", target, headers=headers or {})
    r = c.getresponse()
    out = (r.status, {k.lower(): v for k, v in r.getheaders()}, r.read().decode("utf-8", "replace"))
    c.close()
    return out


def bearer(name):
    return {"Authorization": "Bearer " + TOKENS[name]["token"]}


class Served(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.it = it = Interpreter(open(PROGRAM, encoding="utf-8").read(), PROGRAM)
        it.json_out = True
        key = TOKENS["hs256_valid"]["key"]
        head, body = it.funcs["testAuthenticator"]
        auth = it.call(head, body, [(None, intrinsics.SecretVal(key)), (None, intrinsics.SecretVal(API_KEY))], None, None)
        assert not isinstance(auth, Failure), auth
        head, body = it.funcs["testBook"]
        state = it.call(head, body, [], None, None)
        clock = Capability("clock")
        clock.state["frozen"] = intrinsics.TimestampVal(TOKENS["hs256_valid"]["now"] * 1_000_000_000)
        cls.running = intrinsics.runtime_start(it, [Capability("network"), clock, 0, None, auth, state, numeric.Dur.make(2_000_000_000)])
        cls.port = cls.running.running.port()
        cls.secrets = [key, API_KEY] + [TOKENS[n]["token"] for n in TOKENS if TOKENS[n].get("op") == "token" and TOKENS[n]["token"]]

    @classmethod
    def tearDownClass(cls):
        with contextlib.redirect_stderr(io.StringIO()):
            cls.it.destroy(cls.running)

    def ask(self, target, headers=None):
        before = len(self.it.reports)
        # this test is the program: it waits outside the interpreter while its request is answered (D-1126)
        with contextlib.redirect_stderr(io.StringIO()), server.outside():
            status, hdrs, body = send(self.port, target, headers)
        records = self.it.reports[before:]
        return status, hdrs, body, records

    def refused(self, target, headers, reason):
        status, hdrs, body, records = self.ask(target, headers)
        self.assertEqual(status, 401)
        self.assertEqual(hdrs.get("www-authenticate"), "Bearer")
        self.assertEqual(json.loads(body)["code"], "http.unauthorized")
        self.assertNotIn(reason, body)
        logs = [r for r in records if r["kind"] == "log"]
        self.assertEqual([(r["message"], r["fields"], r["route"]) for r in logs], [("authentication refused", {"reason": reason}, target)])
        self.assertEqual(logs[0]["request"], hdrs["x-request-id"])
        return records

    def test_a_public_endpoint_needs_no_credential(self):
        status, _, body, records = self.ask("/about")
        self.assertEqual((status, body), (200, '"orders 1.0"'))
        self.assertEqual([r for r in records if r["kind"] == "log"], [])

    def test_a_valid_token_is_the_caller(self):
        self.assertEqual(self.ask("/orders", bearer("hs256_valid"))[::2], (200, "2"))

    def test_the_rule_grants_by_the_callers_claims(self):
        self.assertEqual(self.ask("/admin", bearer("hs256_valid"))[0], 200)

    def test_a_valid_api_key_is_its_caller_and_the_rule_may_refuse_it(self):
        self.assertEqual(self.ask("/orders", {"X-Api-Key": API_KEY})[::2], (200, "9"))
        status, _, body, _ = self.ask("/admin", {"X-Api-Key": API_KEY})
        self.assertEqual((status, json.loads(body)["code"]), (403, "http.forbidden"))

    def test_no_credential(self):
        self.refused("/orders", None, "auth.missing")

    def test_refused_tokens_name_no_reason(self):
        for name, reason in (("hs256_expired", "auth.expired"), ("hs256_wrong_audience", "auth.audience"),
                             ("hs256_tampered_signature", "auth.signature"), ("hs256_other_key", "auth.signature"),
                             ("alg_none_unsigned_hs", "auth.algorithm"), ("rs256_valid", "auth.algorithm"),
                             ("nbf_in_future", "auth.not_yet_valid"), ("two_parts", "auth.malformed")):
            with self.subTest(name):
                self.refused("/orders", bearer(name), reason)

    def test_an_unknown_api_key(self):
        self.refused("/orders", {"X-Api-Key": API_KEY + "x"}, "auth.unknown_key")

    def test_a_header_sent_twice_matches_no_key(self):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=20)
        with contextlib.redirect_stderr(io.StringIO()), server.outside():     # as `ask` (D-1126)
            c.putrequest("GET", "/orders")
            c.putheader("X-Api-Key", API_KEY)
            c.putheader("X-Api-Key", API_KEY)
            c.endheaders()
            r = c.getresponse()
            r.read()
        c.close()
        self.assertEqual(r.status, 401)

    def test_no_secret_reaches_a_record_or_a_response(self):
        seen = []
        for name in ("hs256_valid", "hs256_expired", "rs256_valid"):
            status, hdrs, body, records = self.ask("/orders", bearer(name))
            seen.append(body + json.dumps(hdrs) + json.dumps(records))
        status, hdrs, body, records = self.ask("/orders", {"X-Api-Key": API_KEY + "x"})
        seen.append(body + json.dumps(hdrs) + json.dumps(records))
        text = "\n".join(seen)
        for s in self.secrets:
            self.assertNotIn(s, text)


if __name__ == "__main__":
    unittest.main()


class SessionRefusal(unittest.TestCase):
    def test_missing_and_malformed_callers_write_reason_only(self):
        from types import SimpleNamespace
        from unittest.mock import Mock, patch
        from interpreter import http_host, jsonwire, sessions
        host = object.__new__(http_host.ProgramHost)
        host.head = SimpleNamespace(caller=SimpleNamespace(parts=['Reader']))
        host.scope = {}
        host.it = SimpleNamespace(classes={'Reader': SimpleNamespace(field_types={})}, emit=Mock())
        for caller, reason in ((None, 'auth.missing'), ('PRIVATE_MALFORMED_SESSION', 'auth.malformed')):
            with self.subTest(reason=reason), patch.object(sessions, 'current', return_value=SimpleNamespace(caller=caller)), patch.object(jsonwire, 'from_json', side_effect=jsonwire.Invalid('codec.invalid', 'private')):
                host.it.emit.reset_mock()
                self.assertIsNone(host.authenticate([], 'request-id', '/private'))
                record = host.it.emit.call_args.args[0]
                self.assertEqual(record['fields'], {'reason': reason})
                self.assertEqual((record['level'], record['message'], record['function'], record['request'], record['route']), ('warn', 'authentication refused', 'host', 'request-id', '/private'))
                self.assertNotIn('PRIVATE_MALFORMED_SESSION', json.dumps(record))
