"""v0.3 R5, R10, R11, R20 (X-920 to X-922): the interpreter answers requests with a program's values, through the
dispatcher, without a socket (conformance/programs/http_dispatch_ok.ft). The server loop arrives with the host (R1)."""
import contextlib
import io
import json
import os
import unittest

from support import ROOT
from interpreter.eval import Interpreter
from interpreter.executor import DefectSignal
from interpreter.http_host import ProgramHost
from interpreter.values import FortisError

PROGRAM = os.path.join(str(ROOT), "conformance", "programs", "http_dispatch_ok.ft")


def call(it, fname, *args):
    head, body = it.funcs[fname]
    return it.call(head, body, [(None, a) for a in args], None, None)


class ProgramHostTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        src = open(PROGRAM, encoding="utf-8").read()
        cls.it = Interpreter(src, PROGRAM)
        cls.it.json_out = True

    def host(self, ready=True, authenticator=True):
        return ProgramHost(self.it, call(self.it, "testBook", ready), authenticator)

    def test_the_route_table_follows_the_head(self):
        h = self.host()
        self.assertEqual([(r.method, r.template) for r in h.routes], [
            ("GET", "/orders/{id}"), ("POST", "/orders"), ("GET", "/orders"), ("POST", "/notes"), ("GET", "/prices/{item}"),
            ("GET", "/release"), ("GET", "/health"), ("GET", "/ready"), ("GET", "/metrics")])
        places = [(p.name, p.place) for p in h.routes[1].params]
        self.assertEqual(places, [("who", "who"), ("request", "context"), ("quantity", "body")])
        self.assertTrue(h.routes[3].params[0].whole and h.routes[3].params[0].lenient)

    def test_a_path_parameter_and_the_caller(self):
        out = self.host().dispatch("GET", "/orders/3", identity=call(self.it, "reader"), fresh_id="r-1")
        self.assertEqual((out.response.status, out.response.body), (200, "31"))
        self.assertIn(("X-Request-Id", "r-1"), out.response.headers)

    def test_a_declared_failure_takes_its_status(self):
        out = self.host().dispatch("GET", "/orders/9", identity=call(self.it, "reader"), fresh_id="r-2")
        self.assertEqual(out.response.status, 404)
        self.assertEqual(json.loads(out.response.body)["code"], "orders.no_such_order")
        self.assertNotIn("9", json.loads(out.response.body)["requestId"])

    def test_authorisation(self):
        h = self.host()
        self.assertEqual(h.dispatch("POST", "/orders", '{"quantity":2}', fresh_id="r").response.status, 401)
        self.assertEqual(h.dispatch("POST", "/orders", '{"quantity":2}', identity=call(self.it, "reader")).response.status, 403)
        placed = h.dispatch("POST", "/orders", '{"quantity":2}', identity=call(self.it, "writer"))
        self.assertEqual((placed.response.status, placed.response.body), (201, "2"))
        self.assertEqual(self.host(authenticator=False).dispatch("GET", "/orders/1", identity=call(self.it, "reader")).response.status, 401)

    def test_the_request_log_carries_the_request(self):
        before = len(self.it.reports)
        self.host().dispatch("POST", "/orders", '{"quantity":3}', headers=[("X-Request-Id", "abc")], identity=call(self.it, "writer"))
        logs = [r for r in self.it.reports[before:] if r["kind"] == "log"]
        self.assertEqual(len(logs), 1)
        self.assertEqual((logs[0]["request"], logs[0]["route"], logs[0]["fields"]), ("abc", "/orders", {"quantity": "3"}))
        access = [r for r in self.it.reports[before:] if r["kind"] == "access"]
        self.assertEqual((access[0]["request"], access[0]["status"]), ("abc", 201))

    def test_a_body_that_does_not_decode_is_422(self):
        h = self.host()
        for body, code in (('{"quantity":0}', "refinement.out_of_range"), ('{"quantity":"2"}', "codec.invalid"), ('{"quantity":2,"x":1}', "codec.unknown_field")):
            out = h.dispatch("POST", "/orders", body, identity=call(self.it, "writer"))
            self.assertEqual(out.response.status, 422, body)
            self.assertEqual(json.loads(out.response.body)["code"], code, body)
        out = h.dispatch("POST", "/orders", '{"quantity":99}', identity=call(self.it, "writer"))
        self.assertEqual((out.response.status, json.loads(out.response.body)["code"]), (422, "orders.too_many"))

    def test_query_parameters(self):
        h = self.host()
        self.assertEqual(h.dispatch("GET", "/orders?page=2&sort=name").response.body, '"page 2 by name"')
        self.assertEqual(h.dispatch("GET", "/orders").response.body, '"page 1 by id"')
        self.assertEqual(h.dispatch("GET", "/orders?page=0").response.status, 422)

    def test_a_lenient_whole_body(self):
        out = self.host().dispatch("POST", "/notes", '{"text":"hello","colour":"red"}')
        self.assertEqual((out.response.status, out.response.body), (200, '"hello"'))

    def test_an_envelope(self):
        h = self.host()
        self.assertEqual((h.dispatch("GET", "/prices/tea").response.status, h.dispatch("GET", "/prices/tea").response.body), (200, "250"))
        missing = h.dispatch("GET", "/prices/cake")
        self.assertEqual((missing.response.status, missing.response.body), (404, ""))

    def test_operations(self):
        self.assertEqual(self.host().dispatch("GET", "/health").response.body, '"ok"')
        self.assertEqual(self.host().dispatch("GET", "/ready").response.status, 200)
        self.assertEqual(self.host(ready=False).dispatch("GET", "/ready").response.status, 503)
        h = self.host()
        h.dispatch("GET", "/release")
        metrics = h.dispatch("GET", "/metrics")
        self.assertIn('http_requests_total{method="GET",route="/release",status="200"}', metrics.response.body)
        self.assertEqual(h.dispatch("GET", "/release").response.body, '"1.4.0"')

    def test_not_found_and_method(self):
        h = self.host()
        self.assertEqual(h.dispatch("GET", "/nothing").response.status, 404)
        self.assertEqual(h.dispatch("DELETE", "/orders").response.status, 405)

    def test_a_handler_that_stops_is_answered_500_and_the_host_goes_on(self):
        # D-1039 (LR 10.8): a defect ends the request's task, not the program, on the interpreter as on the VM
        src = open(os.path.join(str(ROOT), "conformance", "programs", "http_defect_served.ft"), encoding="utf-8").read()
        it = Interpreter(src, "http_defect_served.ft")
        it.json_out = True
        h = ProgramHost(it, call(it, "fresh"))
        with contextlib.redirect_stderr(io.StringIO()) as err:
            broken = h.dispatch("GET", "/broken", fresh_id="r-1")
        self.assertEqual(broken.response.status, 500)
        self.assertEqual(json.loads(broken.response.body)["code"], "runtime.defect")
        self.assertNotIn("contract_violation", broken.response.body)
        self.assertIn("http: a handler stopped (defect: contract_violation)", err.getvalue())
        self.assertEqual(h.dispatch("GET", "/level").response.body, "7")
        # D-1127: a result that does not encode is a handler that stopped, not an error out of the host
        from unittest import mock
        from interpreter import http_host
        with mock.patch.object(http_host.jsonwire, "to_json", side_effect=FortisError("BoundMember is not Encodable")):
            with contextlib.redirect_stderr(io.StringIO()) as err:
                unencodable = h.dispatch("GET", "/level", fresh_id="r-2")
        self.assertEqual(unencodable.response.status, 500)
        self.assertEqual(json.loads(unencodable.response.body)["code"], "runtime.defect")
        self.assertIn("http: a handler stopped (dynamic: BoundMember is not Encodable)", err.getvalue())
        self.assertEqual(h.dispatch("GET", "/level").response.body, "7")
        for stop, why in ((DefectSignal("out_of_memory"), "defect: out_of_memory"), (RecursionError(), "defect: stack_exhaustion"), (FortisError("x"), "dynamic: x")):
            with contextlib.redirect_stderr(io.StringIO()) as err:
                self.assertEqual(ProgramHost.halted(stop), "runtime.defect")
            self.assertIn(why, err.getvalue())


class Names(unittest.TestCase):
    """A route's name as the head's module sees it (D-1111): a member of a module imported whole is that module's
    declaration, by its program key."""

    SCOPE = {"Shelf": "Shelf", "s.Shelf": "Shelf@shop.shelf", "s.extras": "extras", "s.about": "about"}

    def test_an_aliased_method_is_its_types_program_key_and_the_method(self):
        self.assertEqual(ProgramHost._resolved(["s", "Shelf", "item"], self.SCOPE), ["Shelf@shop.shelf", "item"])

    def test_an_aliased_function_or_group_is_its_program_key(self):
        self.assertEqual(ProgramHost._resolved(["s", "extras"], self.SCOPE), ["extras"])
        self.assertEqual(ProgramHost._resolved(["s", "about"], self.SCOPE), ["about"])

    def test_a_plain_name_is_the_one_the_module_sees(self):
        self.assertEqual(ProgramHost._resolved(["Shelf", "item"], self.SCOPE), ["Shelf", "item"])

    def test_a_name_the_scope_does_not_hold_is_kept(self):
        self.assertEqual(ProgramHost._resolved(["operations"], self.SCOPE), ["operations"])
        self.assertEqual(ProgramHost._resolved(["release"], {}), ["release"])


if __name__ == "__main__":
    unittest.main()
