"""The OpenAPI check (conformance/tools/openapi_check.py; X-1409): the vendored schemas' hashes, document validity,
the host's matching of a request to an operation, the judgement of one answer, coverage, and planted faults, each
caught. The answers are a recorded transcript of the v0.3.1 showcase on the interpreter
(tests/cases/openapi/transcripts/), judged against the hand-written document of the design's shape
(tests/cases/openapi/samples/), so no service is started here."""
import copy
import json
import shutil
import tempfile
import unittest
from pathlib import Path

import support  # noqa: F401  (the repository's tools on the import path)
import openapi_check as oc

ROOT = support.ROOT
SAMPLES = ROOT / "tests" / "cases" / "openapi" / "samples"
TRANSCRIPT = ROOT / "tests" / "cases" / "openapi" / "transcripts" / "showcase.persistent.json"
URI = "urn:fortis:openapi:test"


def load(name):
    return json.loads((SAMPLES / f"{name}.json").read_text(encoding="utf-8"))


class Fixture(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.schemas = oc.registry()
        cls.make = staticmethod(oc.factory(cls.schemas, URI))
        cls.document = load("showcase.persistent")
        cls.transcript = json.loads(TRANSCRIPT.read_text(encoding="utf-8"))
        cls.schemes = cls.document["components"]["securitySchemes"]

    def judge(self, record, document=None):
        document = document or self.document
        return oc.judge(document, self.make(document), URI, record, self.schemes)

    def answer(self, method, path, status, body="", content_type=None, credential=None, headers=None, expect=None):
        h = [("X-Request-Id", "r1")] + ([("Content-Type", content_type)] if content_type else []) + list(headers or [])
        return {"method": method, "path": path, "status": status, "headers": h, "body": body,
                "credential": credential, "expect": expect}


class Vendored(Fixture):
    def test_every_vendored_file_has_its_recorded_hash(self):
        self.assertEqual(oc.vendored_problems(), [])
        self.assertEqual(len(oc.vendored_files()), 12)

    def test_a_changed_byte_is_refused(self):
        with tempfile.TemporaryDirectory() as temporary:
            copied = Path(temporary, "openapi-3.1")
            shutil.copytree(oc.VENDORED, copied)
            target = copied / "schema-2026-11-05.json"
            target.write_bytes(target.read_bytes().replace(b"3\\\\.1", b"3\\\\.2", 1))
            self.assertEqual(oc.vendored_problems(copied), ["schema-2026-11-05.json: its SHA-256 is not the one the README records"])
            with self.assertRaises(oc.CheckError):
                oc.registry(copied)
            target.unlink()
            self.assertIn("schema-2026-11-05.json: missing", oc.vendored_problems(copied))


class Documents(Fixture):
    def test_the_samples_are_valid(self):
        for path in sorted(SAMPLES.glob("*.json")):
            self.assertEqual(oc.document_problems(self.schemas, json.loads(path.read_text(encoding="utf-8"))), [], path.name)

    def test_a_dangling_reference_an_outside_one_and_another_version_are_reported(self):
        d = copy.deepcopy(self.document)
        d["components"]["schemas"]["Order"]["properties"]["id"] = {"$ref": "#/components/schemas/Gone"}
        d["components"]["schemas"]["Item"]["properties"]["name"] = {"$ref": "other.json#/A"}
        problems = oc.document_problems(self.schemas, d)
        self.assertTrue(any("names nothing" in p for p in problems))
        self.assertTrue(any("leaves the document" in p for p in problems))
        d = copy.deepcopy(self.document)
        d["openapi"] = "3.1.0"
        self.assertEqual(oc.document_problems(self.schemas, d), ['/openapi: "3.1.0" is not the pinned version 3.1.1 (PLAT-04-07)'])

    def test_the_official_schema_is_applied(self):
        d = copy.deepcopy(self.document)
        del d["paths"]["/orders"]["get"]["responses"]["200"]["description"]
        self.assertTrue(oc.document_problems(self.schemas, d))


class Matching(Fixture):
    def match(self, method, path, document=None):
        document = document or self.document
        op, matched, tied = oc.match(document, self.make(document), URI, method, path)
        return op.name if op else None, matched, tied

    def test_parameters_in_their_domains(self):
        self.assertEqual(self.match("GET", "/orders/7")[:2], ("GET /orders/{id}", True))
        self.assertEqual(self.match("GET", "/orders/0")[:2], (None, False))       # Int<1..>: the host's 404
        self.assertEqual(self.match("GET", "/orders/abc")[:2], (None, False))
        self.assertEqual(self.match("GET", "/orders/07")[:2], (None, False))      # not the decimal form
        self.assertEqual(self.match("GET", "/items/" + "t" * 40)[0], "GET /items/{name}")
        self.assertEqual(self.match("GET", "/items/" + "t" * 41)[:2], (None, False))
        self.assertEqual(self.match("GET", "/items/%E2%82%AC")[0], "GET /items/{name}")
        self.assertEqual(self.match("GET", "/orders?page=2")[0], "GET /orders")

    def test_a_badly_encoded_segment_matches_nothing(self):
        self.assertEqual(self.match("GET", "/items/%zz")[:2], (None, False))
        self.assertEqual(self.match("GET", "/items/%C3%28")[:2], (None, False))   # not UTF-8

    def test_another_method_of_a_matched_path(self):
        self.assertEqual(self.match("PUT", "/orders")[:2], (None, True))

    def test_a_literal_segment_is_preferred_and_a_tie_is_reported(self):
        d = copy.deepcopy(self.document)
        d["paths"]["/orders/count"] = {"get": copy.deepcopy(d["paths"]["/orders"]["get"])}
        self.assertEqual(self.match("GET", "/orders/count", d)[0], "GET /orders/count")
        d["paths"]["/orders/{other}"] = {"get": copy.deepcopy(d["paths"]["/orders/{id}"]["get"])}
        d["paths"]["/orders/{other}"]["get"]["parameters"][0]["name"] = "other"
        self.assertEqual(self.match("GET", "/orders/5", d)[2], ["/orders/{id}", "/orders/{other}"])
        judged = self.judge(self.answer("GET", "/orders/5", 401, "", None), d)
        self.assertTrue(any("matches 2 templates alike" in p for p in judged["problems"]))


class Judging(Fixture):
    PROBLEM = '{"type":"about:blank","title":"Not Found","status":404,"code":"orders.no_such_order","requestId":"r1"}'

    def test_the_recorded_transcript_is_described(self):
        for record in self.transcript:
            self.assertEqual(self.judge(record)["problems"], [], record["path"])

    def test_a_declared_failure(self):
        judged = self.judge(self.answer("GET", "/orders/9", 404, self.PROBLEM, "application/problem+json", "bearer"))
        self.assertEqual((judged["operation"], judged["response"], judged["code"], judged["problems"]),
                         ("GET /orders/{id}", "404", "orders.no_such_order", []))

    def test_a_code_outside_its_status_enumeration(self):
        body = self.PROBLEM.replace("orders.no_such_order", "orders.no_such_item")
        judged = self.judge(self.answer("GET", "/orders/9", 404, body, "application/problem+json", "bearer"))
        self.assertTrue(any("/code" in p for p in judged["problems"]))

    def test_a_status_neither_the_operation_nor_the_host_lists(self):
        judged = self.judge(self.answer("GET", "/orders", 418, "", None, "bearer"))
        self.assertIn("listed neither for GET /orders nor among the host's answers", judged["problems"][0])

    def test_the_host_answers_before_matching(self):
        body = '{"type":"about:blank","title":"Not Found","status":404,"code":"http.not_found","requestId":"r1"}'
        self.assertEqual(self.judge(self.answer("GET", "/nothing", 404, body, "application/problem+json"))["problems"], [])
        self.assertTrue(self.judge(self.answer("GET", "/nothing", 404, self.PROBLEM, "application/problem+json"))["problems"])
        allowed = self.answer("PUT", "/orders", 405, body.replace("404", "405").replace("http.not_found", "http.method_not_allowed")
                              .replace("Not Found", "Method Not Allowed"), "application/problem+json")
        self.assertEqual(self.judge(allowed)["problems"], ["PUT /orders -> 405: the header Allow the response lists is missing"])

    def test_media_type_body_and_headers(self):
        order = '{"id":1,"item":"tea","quantity":2,"account":42}'
        self.assertEqual(self.judge(self.answer("GET", "/orders/1", 200, order, "application/json; charset=utf-8", "bearer"))["problems"], [])
        wrong = self.judge(self.answer("GET", "/orders/1", 200, order, "text/plain", "bearer"))["problems"]
        self.assertIn("Content-Type text/plain is not among the response's application/json", wrong[0])
        shape = self.judge(self.answer("GET", "/orders/1", 200, order.replace("42", '"42"'), "application/json", "bearer"))["problems"]
        self.assertIn("/account", shape[0])
        extra = self.judge(self.answer("GET", "/orders/1", 200, order[:-1] + ',"note":1}', "application/json", "bearer"))["problems"]
        self.assertIn("'note' is not allowed", extra[0])
        broken = self.judge(self.answer("GET", "/orders/1", 200, "{", "application/json", "bearer"))["problems"]
        self.assertIn("is not JSON", broken[0])
        record = self.answer("GET", "/orders/1", 200, order, "application/json", "bearer")
        record["headers"] = [h for h in record["headers"] if h[0] != "X-Request-Id"]
        self.assertEqual(self.judge(record)["problems"], ["GET /orders/1 -> 200: the header X-Request-Id the response lists is missing"])
        unauthorised = self.answer("GET", "/orders", 401, self.PROBLEM.replace("404", "401").replace("orders.no_such_order", "http.unauthorized"),
                                   "application/problem+json")
        self.assertEqual(self.judge(unauthorised)["problems"], ["GET /orders -> 401: the header WWW-Authenticate the response lists is missing"])

    def test_an_empty_response_has_no_body(self):
        d = copy.deepcopy(self.document)
        del d["paths"]["/orders"]["get"]["responses"]["200"]["content"]
        self.assertEqual(self.judge(self.answer("GET", "/orders", 200, "", "text/html", "bearer"), d)["problems"], [])
        self.assertIn("lists no content", self.judge(self.answer("GET", "/orders", 200, "{}", "application/json", "bearer"), d)["problems"][0])

    def test_credentials_against_security(self):
        count = '{"count":1}'
        self.assertEqual(self.judge(self.answer("GET", "/orders", 200, count, "application/json", "bearer"))["problems"], [])
        unlisted = self.judge(self.answer("GET", "/orders", 200, count, "application/json", "session"))["problems"]
        self.assertTrue(any("which the operation's security does not list" in p for p in unlisted))
        self.assertTrue(any("not among the document's securitySchemes" in p for p in unlisted))
        bare = self.judge(self.answer("GET", "/orders", 200, count, "application/json"))["problems"]
        self.assertEqual(bare, ["GET /orders -> 200: served without a credential, though the operation requires one"])

    def test_a_request_body_the_service_took_must_be_admitted(self):
        order = '{"id":3,"item":"tea","quantity":2,"account":42}'
        record = self.answer("POST", "/orders", 201, order, "application/json", "bearer")
        record["request"] = {"content_type": "application/json", "body": '{"item":"tea","quantity":2}'}
        self.assertEqual(self.judge(record)["problems"], [])
        record["request"]["body"] = '{"item":"tea","quantity":2000}'
        self.assertIn("took a request body its requestBody schema refuses", self.judge(record)["problems"][0])
        refused = dict(record, status=422, body='{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"codec.invalid","requestId":"r1"}')
        refused["headers"] = [("X-Request-Id", "r1"), ("Content-Type", "application/problem+json")]
        self.assertEqual(self.judge(refused)["problems"], [])       # a body it refused may be anything

    def test_the_expected_status(self):
        judged = self.judge(self.answer("GET", "/health", 200, '"ok"', "application/json", expect=204))
        self.assertIn("the exchange expects 204", judged["problems"][0])
        self.assertEqual(self.judge(self.answer("GET", "/health", 200, '"ok"', "application/json", expect=[200, 429]))["problems"], [])

    def test_the_code_of_an_error_page(self):
        page = '<!doctype html><html><body><h1>503</h1><p>data.unavailable</p></body></html>'
        self.assertEqual(oc.failure_code({"status": 503, "headers": [("Content-Type", "text/html; charset=utf-8")], "body": page}), "data.unavailable")
        self.assertIsNone(oc.failure_code({"status": 500, "headers": [("Content-Type", "text/html")], "body": page}))
        self.assertIsNone(oc.failure_code({"status": 200, "headers": [("Content-Type", "application/json")], "body": '{"code":"x"}'}))


class Coverage(Fixture):
    UNREACHED = json.loads((ROOT / "tests/cases/openapi/exchanges/showcase.persistent.json").read_text(encoding="utf-8"))["unreached"]

    def judged(self, transcript=None):
        return [self.judge(r) for r in (transcript or self.transcript)]

    def test_the_recorded_transcript_reaches_everything_but_what_it_lists(self):
        self.assertEqual(oc.coverage_problems(self.document, self.judged(), self.UNREACHED), [])

    def test_what_is_left_out_and_what_is_listed_wrongly(self):
        without = [r for r in self.transcript if not (r["path"] == "/items/coffee")]
        problems = oc.coverage_problems(self.document, self.judged(without), self.UNREACHED)
        self.assertEqual(problems, ["not reached: GET /items/{name} 404 orders.no_such_item (a declared failure); "
                                    "add a step that reaches it, or list it under `unreached` with the reason"])
        listed = dict(self.UNREACHED, **{"POST /orders 201": "?", "GET /nowhere": "?"})
        problems = oc.coverage_problems(self.document, self.judged(), listed)
        self.assertEqual(problems, ["`unreached` lists POST /orders 201, which is reached: remove it",
                                    "`unreached` lists GET /nowhere, which the document does not have"])

    def test_each_scheme_must_authenticate(self):
        without = [r for r in self.transcript if r.get("credential") != "apiKey.X-Api-Key"]
        problems = oc.coverage_problems(self.document, self.judged(without), self.UNREACHED)
        self.assertTrue(any(p.startswith("not reached: scheme apiKey.X-Api-Key (a security scheme)") for p in problems), problems)


class Known(unittest.TestCase):
    def test_a_known_defect_must_still_show(self):
        failing = {"ok": False, "problems": ["POST /trees -> 422"], "seconds": 1}
        self.assertEqual(oc.known_result(failing, None, "vm"), failing)
        got = oc.known_result(failing, "D-1: trees", "vm")
        self.assertEqual((got["ok"], got["problems"], got["known_problems"]), (True, [], ["POST /trees -> 422"]))
        gone = oc.known_result({"ok": True, "problems": [], "seconds": 1}, "D-1: trees", "vm")
        self.assertFalse(gone["ok"])
        self.assertIn("no longer shows", gone["problems"][0])


class Faults(Fixture):
    def test_every_planted_fault_is_caught(self):
        found = oc.planted(self.document, self.make, URI, self.transcript, self.schemes)
        self.assertEqual([name for name, _ in found], ["drop 409 from POST /items", "make name of POST /items's 201 body a Boolean",
                                                       "drop the scheme apiKey.X-Api-Key", "remove orders.out_of_stock from POST /orders's 409"])
        for name, caught in found:
            self.assertIsNotNone(caught, name)

    def test_a_fault_the_transcript_cannot_see_is_reported(self):
        # with only the health route answered, no planted fault can be caught but the status one: none is planted
        found = oc.planted(self.document, self.make, URI, [r for r in self.transcript if r["path"] == "/health"], self.schemes)
        self.assertEqual([(name, caught is not None) for name, caught in found], [("drop 200 from GET /health", True)])


class Steps(unittest.TestCase):
    def test_placeholders(self):
        got = oc.expand({"a": "${file:examples/showcase/v0.3.0-orders-service/checks.json#/about}", "b": ["${cookie:c}", "${upstream:u}/x"]},
                        {"c": "v"}, {"u": "http://127.0.0.1:1"})
        self.assertTrue(got["a"].startswith("What conformance/tools/service_check.py sends"))
        self.assertEqual(got["b"], ["v", "http://127.0.0.1:1/x"])
        with self.assertRaises(oc.CheckError):
            oc.expand("${cookie:none}", {}, {})

    def test_cookie_headers_are_joined(self):
        self.assertEqual(oc.merged({"Cookie": "s=1", "Authorization": "a"}, {"cookie": "c=2", "authorization": "b"}),
                         {"Cookie": "s=1; c=2", "authorization": "b"})

    def test_actions_on_the_data_root(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            held = {}
            oc.act({"do": "sql", "path": "d.db", "statements": ["CREATE TABLE t(v)", "INSERT INTO t VALUES (1)"]}, root, held)
            oc.act({"do": "lock", "path": "d.db"}, root, held)
            self.assertIn("d.db", held)
            oc.act({"do": "unlock", "path": "d.db"}, root, held)
            oc.act({"do": "directory", "path": "d.db"}, root, held)
            self.assertTrue((root / "d.db").is_dir())
            oc.act({"do": "restore", "path": "d.db"}, root, held)
            self.assertTrue((root / "d.db").is_file())
            with self.assertRaises(oc.CheckError):
                oc.act({"do": "erase", "path": "d.db"}, root, held)

    def test_every_exchange_file_is_well_formed(self):
        for path in sorted(oc.EXCHANGES.glob("*.json")):
            spec = json.loads(path.read_text(encoding="utf-8"))
            self.assertTrue((ROOT / spec["package"] / "project.yaml").is_file(), path.name)
            for step in spec["steps"]:
                if "do" in step:
                    self.assertIn(step["do"], ("directory", "restore", "sql", "lock", "unlock"), path.name)
                else:
                    self.assertIn("status", step, f"{path.name}: {step}")
                    self.assertIn(step.get("credential", None), [None, *(spec.get("credentials") or {})], path.name)
            for key, why in (spec.get("unreached") or {}).items():
                self.assertTrue(why.strip(), f"{path.name}: {key} gives no reason")


if __name__ == "__main__":
    unittest.main()
