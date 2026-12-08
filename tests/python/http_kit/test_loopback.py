"""v0.3 R13 (MM-Q9, X-932): a test's `Network` serves and connects on loopback only, and a running server's client
sends real HTTP requests to it. conformance/programs/r13_loopback_server.ft is run through the interpreter's test
runner; the client's transport (interpreter/http_client.py) is checked against a server of its own."""
import contextlib
import http.server
import io
import json
import os
import socket
import subprocess
import sys
import threading
import unittest

from support import ROOT
from interpreter import http_client, intrinsics, numeric
from interpreter.eval import Interpreter
from interpreter.test_capabilities import Supplied, TestCapability
from interpreter.values import Capability, Failure, Instance, ListVal

FIXTURE = os.path.join(str(ROOT), "conformance", "programs", "r13_loopback_server.ft")


class Echo(http.server.BaseHTTPRequestHandler):
    """Answers every request with what it received: the method, the path, the headers it was sent and the body."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = json.dumps({"method": self.command, "path": self.path, "headers": dict(self.headers.items()),
                           "body": self.rfile.read(n).decode("utf-8") if n else ""}).encode("utf-8")
        self.send_response(203)
        self.send_header("Content-Type", "application/json")
        self.send_header("X-Echo", "1")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_OPTIONS = _any


class Transport(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Echo)
        cls.port = cls.httpd.server_address[1]
        cls.thread = threading.Thread(target=cls.httpd.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()
        cls.httpd.server_close()

    def test_r13_a_request_carries_its_method_path_headers_and_body(self):
        status, headers, body = http_client.exchange(self.port, "PATCH", "/a/b?c=1", [("X-One", "1")], '{"k":"ü"}')
        got = json.loads(body)
        self.assertEqual((status, got["method"], got["path"], got["body"]), (203, "PATCH", "/a/b?c=1", '{"k":"ü"}'))
        self.assertEqual(got["headers"]["X-One"], "1")
        self.assertEqual(got["headers"]["Content-Length"], str(len('{"k":"ü"}'.encode("utf-8"))))
        self.assertEqual(http_client.header(headers, "x-echo"), "1")
        self.assertIsNone(http_client.header(headers, "x-missing"))

    def test_r13_a_get_without_a_body_sends_no_length(self):
        _, _, body = http_client.exchange(self.port, "GET", "/", [], "")
        self.assertNotIn("Content-Length", json.loads(body)["headers"])

    def test_r13_a_malformed_request_is_refused_before_sending(self):
        for method, path, headers in (("GE T", "/", []), ("", "/", []), ("GET", "relative", []), ("GET", "/a b", []),
                                      ("GET", "/a\x00", []), ("GET", "/", [("Bad Name", "v")]), ("GET", "/", [("X", "a\r\nb")])):
            with self.assertRaises(http_client.Refused) as r:
                http_client.exchange(self.port, method, path, headers, "")
            self.assertEqual(r.exception.code, http_client.BAD_REQUEST, (method, path, headers))
        self.assertTrue(http_client.valid("OPTIONS", "/x", [("X-Tab", "a\tb")]))

    def test_r13_a_server_that_cannot_be_reached_is_unreachable(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            free = s.getsockname()[1]
        with self.assertRaises(http_client.Refused) as r:
            http_client.exchange(free, "GET", "/", [], "")
        self.assertEqual(r.exception.code, http_client.UNREACHABLE)


class Capability_(unittest.TestCase):
    def test_r13_a_tests_network_is_limited_to_loopback(self):
        with Supplied([("network", "Network")], 42) as supplied:
            network = supplied.values["network"]
            self.assertEqual((network.kind, network.state), ("network", {"loopback": True}))
            self.assertEqual(intrinsics.listen_address(network), "127.0.0.1")
            self.assertEqual(supplied.evidence("pass"), {"capabilities": ["Network"], "seed": "42"})
        self.assertEqual(intrinsics.listen_address(Capability("network")), "127.0.0.1")   # loopback unless named (X-950)


class Program(unittest.TestCase):
    def test_r13_the_fixtures_tests_pass_on_the_interpreter(self):
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", FIXTURE],
                           cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        results = {r["test"]: r["status"] for r in records if r.get("kind") == "test-result"}
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertEqual(len(results), 5, results)
        self.assertEqual(set(results.values()), {"pass"}, results)

    def test_r13_start_on_a_tests_network_binds_loopback_and_destroying_it_stops_and_frees_the_state(self):
        it = Interpreter(open(FIXTURE, encoding="utf-8").read(), FIXTURE)
        state = self.state(it)
        network = TestCapability("network", state={"loopback": True})
        rv = intrinsics.runtime_start(it, [network, None, 0, None, None, state, numeric.Dur.make(2_000_000_000)])
        self.assertEqual(rv.running.server.httpd.server_address[0], "127.0.0.1")
        client = intrinsics.running_client(it, rv, [])
        self.assertEqual(client.port, rv.running.port())
        with contextlib.redirect_stderr(io.StringIO()):         # the access record
            placed = intrinsics.METHODS["Client", "post"](it, client, ["/orders", '{"quantity":3}'])
        self.assertIsInstance(placed, Instance)
        self.assertEqual((placed.fields["status"], intrinsics.response_text(it, placed, [])), (201, "1"))
        self.assertIsInstance(placed.fields["headers"], ListVal)
        it.destroy(rv)
        self.assertTrue(state.destroyed)
        self.assertIsNone(rv.state)
        refused = intrinsics.METHODS["Client", "get"](it, client, ["/health"])
        self.assertIsInstance(refused, Failure)
        self.assertEqual(refused.code, "network.unreachable")

    @staticmethod
    def state(it):
        """`OrderBook.create(100)`, evaluated by the interpreter."""
        cls = it.classes["OrderBook"]
        head, body = cls.methods["create"][:2]
        return it.call(head, body, [(None, 100)], None, None)


if __name__ == "__main__":
    unittest.main()
