"""Platform 2.3 (v0.3 R1, R3; X-886, X-899): the interpreter's HTTP host over real loopback sockets. A fake backend
answers `/hello` at once, `/slow/{ms}` after sleeping and `/held` when the test releases it, so the lifecycle's cases
are driven by synchronisation, not by how long a test waits (D-1029; the same cases as
`fortis-runtime/tests/server.rs`); conformance/programs/http_dispatch_ok.ft is served through `start` and the
program's own values; and a program's `main` serving through `run` stops on SIGTERM with exit 0."""
import contextlib
import http.client
import io
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import types
import unittest
from unittest import mock

from support import ROOT, table_tests
import hostcmd   # how a served program is asked to stop on this host (X-1232)
from interpreter import dispatch as d
from interpreter import intrinsics, numeric
from interpreter import boundary, server
from interpreter.eval import Interpreter
from interpreter.metrics import Registry
from interpreter.values import Capability

PROGRAM = os.path.join(str(ROOT), "conformance", "programs", "http_dispatch_ok.ft")


class Fake:
    """A backend: the dispatcher over five routes, with handlers that answer at once, after sleeping, or when the test
    releases them. `entered` is set when a slow or held handler has begun, so a test knows a request is admitted and in
    flight by synchronisation, never by how long it waited (D-1029)."""

    def __init__(self):
        self.routes = [d.Route("GET", "/hello", [("literal", "hello")]),
                       d.Route("GET", "/slow/{ms}", [("literal", "slow"), ("param", ("ms", {"int": [0, 60000]}))],
                               params=[d.Param("ms", "path", "int", False, False, False)]),
                       d.Route("POST", "/echo", [("literal", "echo")]),
                       d.Route("GET", "/ready", [("literal", "ready")], "ready"),
                       d.Route("GET", "/held", [("literal", "held")])]
        self.metrics = Registry()
        self.phase = "starting"
        self.records = []
        self.entered = threading.Event()
        self.release = threading.Event()

    def set_phase(self, phase):
        self.phase = phase

    def dispatch(self, method, target, body, headers, rid):
        host = d.Host(self.routes, self.metrics, self.phase, False)
        out = d.dispatch(host, d.Request(method, target, list(headers), body), None, rid, self)
        self.record(out.record)
        return out.response

    def record(self, rec):
        self.records.append(rec)

    def decode(self, ri, pi, text, lenient):
        return int(text)

    def granted(self, ri, who):
        return False

    def call(self, ri, args, rid, template):
        if ri == 1:
            self.entered.set()
            time.sleep(args[0] / 1000)
            return d.Body(None, '"slept"')
        if ri == 4:
            self.entered.set()
            if not self.release.wait(60):
                raise AssertionError("the test never released the held request")
            return d.Body(None, '"released"')
        return d.Body(None, '"hi"')

    def ready(self):
        return True

    def now_ns(self):
        return 0


def send(port, method, target, body=None, headers=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    c.request(method, target, body=body, headers=headers or {})
    r = c.getresponse()
    out = (r.status, {k.lower(): v for k, v in r.getheaders()}, r.read().decode("utf-8", "replace"))
    c.close()
    return out


def started(workers=2, capacity=8, deadline=1.0, **kw):
    fake = Fake()
    running = server.start(fake, 0, deadline, address="127.0.0.1", workers=workers, capacity=capacity, **kw)
    return running, fake


class BodyScheduling(unittest.TestCase):
    def test_body_wait_releases_the_program_evaluator(self):
        from types import SimpleNamespace
        from interpreter import sessions
        fake=Fake()
        fake.host=d.Host(fake.routes,fake.metrics,'serving',False)
        fake.it=SimpleNamespace(metrics=fake.metrics,emit=fake.record)
        def prepare(req,rid):
            sessions.LOCAL.request=None
            return None
        fake.prepare=prepare
        running=server.start(server.ProgramBackend(fake),0,1.0)
        sockets=[]
        try:
            for _ in range(2):
                sock=socket.create_connection(('127.0.0.1',running.port()),timeout=1)
                sockets.append(sock)
                sock.sendall(b'POST /echo HTTP/1.1\r\nHost: test\r\nContent-Length: 7\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n')
                self.assertIn(b'100 Continue',sock.recv(128))
            with socket.create_connection(('127.0.0.1',running.port()),timeout=1) as sock:
                sock.sendall(b'GET /hello HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n')
                response=http.client.HTTPResponse(sock);response.begin()
                self.assertEqual(response.status,200)
        finally:
            for sock in sockets: sock.close()
            running.stop()


    def test_a_body_read_on_a_socket_the_deadline_closed_is_a_bad_body(self):
        # D-1312: a deadline's 503 closes the socket while the worker still reads the body
        from types import SimpleNamespace
        a,b=socket.socketpair()
        b.close();a.close()
        reader=SimpleNamespace(timeouts=SimpleNamespace(body=1.0))
        self.assertEqual(server.Server.read_body(reader,a,bytearray(b'partial'),100),(None,boundary.BAD_BODY))


class Host(unittest.TestCase):
    def test_response_headers_must_be_ascii(self):
        from unittest.mock import Mock
        host = Mock()
        for value in ('/café', '/東京'):
            with self.subTest(value=value), self.assertRaisesRegex(AssertionError, 'ASCII'):
                server.Server.write(host, Mock(), d.Response(303, [('Location', value)], ''), 'GET', False)
        server.Server.write(host, Mock(), d.Response(303, [('Location', '/caf%C3%A9')], ''), 'GET', False)
        self.assertIn(b'Location: /caf%C3%A9', host.send.call_args.args[1])


    def test_a_request_is_answered_through_the_dispatcher_on_a_port_the_system_chose(self):
        running, fake = started()
        try:
            self.assertNotEqual(running.port(), 0)
            status, headers, body = send(running.port(), "GET", "/hello")
            self.assertEqual((status, body), (200, '"hi"'))
            self.assertEqual(headers["content-type"], "application/json")
            self.assertEqual(len(headers["x-request-id"]), 32)
            status, _, body = send(running.port(), "GET", "/nothing")
            self.assertEqual(status, 404)
            self.assertEqual(json.loads(body)["code"], "http.not_found")
        finally:
            self.assertEqual(running.stop(), [])
        access = [r for r in fake.records if r["kind"] == "access"]
        self.assertEqual([(r["route"], r["status"]) for r in access], [("/hello", 200), ("unmatched", 404)])

    def test_an_accepted_connection_sends_at_once(self):
        # D-1856: Nagle's algorithm is off on every connection the host accepts, as fortis-runtime's host has it
        seen, real = [], server.nodelay

        def spy(sock):
            real(sock)
            seen.append(sock.getsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY))
        with mock.patch.object(server, "nodelay", spy):
            running, _ = started()
            try:
                self.assertEqual(send(running.port(), "GET", "/hello")[0], 200)
            finally:
                self.assertEqual(running.stop(), [])
        self.assertTrue(seen and all(seen), seen)

    def test_a_burst_of_connections_opened_at_once_is_answered(self):
        # D-1059: every connection of a burst is accepted and answered, none reset by a short listen backlog; the
        # backlog holds at least the smallest pool's queue (four workers, sixteen requests each)
        self.assertGreaterEqual(server._TCPServer.request_queue_size, 4 * 16)
        running, _ = started(workers=4, capacity=256)
        try:
            port = running.port()
            socks = [socket.create_connection(("127.0.0.1", port), timeout=20) for _ in range(48)]
            for s in socks:
                s.sendall(b"GET /hello HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            answers = []
            for s in socks:
                with s:
                    reply = b""
                    while chunk := s.recv(65536):
                        reply += chunk
                    answers.append(reply.split(b"\r\n", 1)[0])
            self.assertEqual(answers, [b"HTTP/1.1 200 OK"] * 48)
        finally:
            running.stop()

    def test_past_its_connection_cap_a_connection_is_closed_unanswered(self):
        # X-961, D-1163: the host holds at most `max_connections` open, each on a thread of its own; one more is
        # closed as soon as it is accepted, and once one closes a new connection is served
        running, fake = started(max_connections=3)
        try:
            port = running.port()
            held = [socket.create_connection(("127.0.0.1", port), timeout=20) for _ in range(3)]
            time.sleep(0.3)
            extra = socket.create_connection(("127.0.0.1", port), timeout=5)
            with extra:
                extra.sendall(b"GET /hello HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
                try:
                    reply = extra.recv(65536)
                except ConnectionResetError:
                    reply = b""
            self.assertEqual(reply, b"", "past the cap, no answer")
            held.pop().close()
            deadline = time.monotonic() + 10
            status = None
            while status is None and time.monotonic() < deadline:
                try:
                    status = send(port, "GET", "/hello")[0]
                except (ConnectionError, http.client.HTTPException):
                    time.sleep(0.05)
            self.assertEqual(status, 200, "served once a connection closes")
            for h in held:
                h.close()
        finally:
            running.stop()
        self.assertEqual([r["route"] for r in fake.records if r["kind"] == "access"], ["/hello"], "the refused one is unrecorded")

    def test_an_http10_request_is_answered_in_http10(self):
        # D-1164: the status line carries the request's version, as hyper writes it for fortis-runtime's host
        running, _ = started()
        try:
            for version in (b"HTTP/1.0", b"HTTP/1.1"):
                with socket.create_connection(("127.0.0.1", running.port()), timeout=20) as s:
                    s.sendall(b"GET /hello " + version + b"\r\nHost: t\r\nConnection: close\r\n\r\n")
                    reply = b""
                    while chunk := s.recv(65536):
                        reply += chunk
                self.assertTrue(reply.startswith(version + b" 200 "), reply[:40])
        finally:
            running.stop()

    def test_the_request_id_a_client_sends_is_kept(self):
        running, _ = started()
        try:
            _, headers, _ = send(running.port(), "GET", "/hello", headers={"X-Request-Id": "abc-123"})
            self.assertEqual(headers["x-request-id"], "abc-123")
        finally:
            running.stop()

    def test_ready_answers_while_serving(self):
        running, _ = started()
        try:
            self.assertEqual(send(running.port(), "GET", "/ready")[::2], (200, '"ready"'))
        finally:
            running.stop()

    def test_a_stop_ends_intake_and_waits_for_the_request_in_flight(self):
        running, fake = started(deadline=5.0)
        port = running.port()
        got = {}
        t = threading.Thread(target=lambda: got.setdefault("r", send(port, "GET", "/held")))
        t.start()
        self.assertTrue(fake.entered.wait(30), "the request never reached its handler")
        # the stop waits for the request in flight, which the test releases only once the stop has begun
        threading.Timer(0.2, fake.release.set).start()
        self.assertEqual(running.stop(), [])
        self.assertTrue(fake.release.is_set())
        t.join(30)
        self.assertEqual(got["r"][::2], (200, '"released"'))
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", port), timeout=0.5)
        self.assertEqual(fake.phase, "stopping")

    def test_at_the_deadline_a_request_still_running_is_reported_once(self):
        running, fake = started(deadline=0.15)
        port = running.port()
        t = threading.Thread(target=lambda: send(port, "GET", "/held", headers={"X-Request-Id": "late-1"}), daemon=True)
        t.start()
        self.assertTrue(fake.entered.wait(30), "the request never reached its handler")
        try:
            self.assertEqual(running.stop(), [("late-1", "/held")])
        finally:
            fake.release.set()
        reports = [r for r in fake.records if r.get("message") == "request still running at the shutdown deadline"]
        self.assertEqual([(r["request"], r["route"], r["level"]) for r in reports], [("late-1", "/held", "error")])

    def test_past_the_pool_and_its_queue_a_request_is_overloaded(self):
        # one place in all: a request held in its handler fills it, so the next is refused, whatever the machine's
        # load; the held request is released only after that (D-1029)
        running, fake = started(workers=1, capacity=1, deadline=3.0)
        port = running.port()
        got = {}
        try:
            t = threading.Thread(target=lambda: got.setdefault("r", send(port, "GET", "/held")))
            t.start()
            self.assertTrue(fake.entered.wait(30), "the request never reached its handler")
            status, headers, body = send(port, "GET", "/hello")
            self.assertEqual(status, 503)
            self.assertEqual(headers["content-type"], "application/problem+json")
            self.assertEqual(json.loads(body)["code"], "http.overloaded")
            fake.release.set()
            t.join(30)
            self.assertEqual(got["r"][0], 200)
            # the held request's answer is written before its place is given back: wait for the place, not for a
            # time, before the next request (D-1147)
            host = running.server
            with host.lock:
                self.assertTrue(host.lock.wait_for(lambda: host.lifecycle.in_flight() == 0, timeout=30))
            self.assertEqual(send(port, "GET", "/hello")[0], 200)
        finally:
            fake.release.set()
            running.stop()

    def test_a_body_past_the_limit_is_413_and_one_not_utf8_is_400(self):
        running, _ = started(limits=boundary.Limits(body=8))
        try:
            status, _, body = send(running.port(), "POST", "/echo", body="0123456789")
            self.assertEqual((status, json.loads(body)["code"]), (413, "http.too_large"))
            status, _, body = send(running.port(), "POST", "/echo", body=b"\xff\xfe")
            self.assertEqual((status, json.loads(body)["code"]), (400, "http.bad_body"))
        finally:
            running.stop()

    def test_a_request_whose_body_is_still_arriving_at_a_stop_is_in_flight_and_answered(self):
        # the release check's item 2 at the host: the head and half the body, then the stop, then the rest (R3)
        running, fake = started(deadline=5.0)
        with socket.create_connection(("127.0.0.1", running.port()), timeout=20) as c:
            c.sendall(b"POST /echo HTTP/1.1\r\nHost: t\r\nX-Request-Id: held-1\r\nConnection: close\r\n"
                      b"Content-Length: 2\r\n\r\n{")
            time.sleep(0.2)
            got = {}
            stopping = threading.Thread(target=lambda: got.setdefault("stopped", running.stop()))
            stopping.start()
            time.sleep(0.3)
            self.assertTrue(stopping.is_alive(), "the stop waits for the request in flight")
            c.sendall(b"}")
            out = b""
            while chunk := c.recv(65536):
                out += chunk
        stopping.join(10)
        self.assertTrue(out.startswith(b"HTTP/1.1 200"), out)
        self.assertEqual(got["stopped"], [])
        self.assertIn(("held-1", 200), [(r["request"], r["status"]) for r in fake.records if r.get("kind") == "access"])


class Program(unittest.TestCase):
    def test_start_serves_the_programs_values_until_the_running_server_is_destroyed(self):
        it = Interpreter(open(PROGRAM, encoding="utf-8").read(), PROGRAM)
        it.json_out = True
        head, body = it.funcs["testBook"]
        state = it.call(head, body, [(None, True)], None, None)
        rv = intrinsics.runtime_start(it, [Capability("network"), None, 0, None, None, state, numeric.Dur.make(2_000_000_000)])
        port = rv.running.port()
        self.assertEqual(intrinsics.running_port(it, rv, []), port)
        with contextlib.redirect_stderr(io.StringIO()):         # the access records: it.reports holds them too
            self.serve_the_store(it, rv, port)
        self.assertEqual([r["status"] for r in it.reports if r["kind"] == "access"], [200, 200, 404, 200, 200, 401])
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", port), timeout=0.5)

    def serve_the_store(self, it, rv, port):
        # this test is the program: it waits outside the interpreter while its requests are answered (D-1126)
        try:
            with server.outside():
                self.assertEqual(send(port, "GET", "/orders?page=2")[::2], (200, '"page 2 by id"'))
                self.assertEqual(send(port, "GET", "/prices/tea")[::2], (200, "250"))
                self.assertEqual(send(port, "GET", "/prices/coffee")[0], 404)
                self.assertEqual(send(port, "POST", "/notes", body='{"text":"hi","extra":1}')[::2], (200, '"hi"'))
                self.assertEqual(send(port, "GET", "/ready")[::2], (200, '"ready"'))
                # no authenticator was given, so an endpoint with `auth:` has no caller
                self.assertEqual(send(port, "GET", "/orders/1")[0], 401)
        finally:
            it.destroy(rv)

    def test_a_port_in_use_is_a_startup_failure(self):
        it = Interpreter(open(PROGRAM, encoding="utf-8").read(), PROGRAM)
        head, body = it.funcs["testBook"]
        state = it.call(head, body, [(None, True)], None, None)
        # Another socket listens on the address the host binds (loopback, `listen_address`'s default). Only Linux also
        # refuses a specific address while another socket listens on the wildcard: BSD's (macOS's) rules let the more
        # specific socket bind, so the wildcard holds the port only there (D-2210).
        holders = ("127.0.0.1", "0.0.0.0") if sys.platform.startswith("linux") else ("127.0.0.1",)
        for holder in holders:
            with self.subTest(holder=holder), socket.socket() as taken:
                taken.bind((holder, 0))
                taken.listen()
                out = self.serve_within(it, [None, None, taken.getsockname()[1], None, None, state, numeric.Dur.make(10**9)])
                self.assertEqual(out.code, "runtime.port_unavailable")

    def serve_within(self, it, args, seconds=30):
        """`serve` on a thread of its own, under a deadline: a host that bound the port after all serves until it is
        stopped, so at the deadline it is stopped and the test fails, never waiting for ever (D-2210)."""
        made, out = [], {}
        bind = server.Server.bind

        def recorded(s):
            made.append(s)
            return bind(s)
        with mock.patch.object(server.Server, "bind", recorded):
            t = threading.Thread(target=lambda: out.setdefault("served", intrinsics.runtime_serve(it, args)), daemon=True)
            t.start()
            t.join(seconds)
            if t.is_alive():
                for s in made:
                    s.stopping.set()
                t.join(seconds)
                self.fail(f"the host served on port {args[2]}, which another socket holds")
        return out["served"]


class Run(unittest.TestCase):
    def test_sigterm_stops_run_with_exit_0(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        src = open(PROGRAM, encoding="utf-8").read().replace("Store.run(network, state: testBook(true)) or fail",
                                                            f"Store.run(network, port: {port}, state: testBook(true)) or fail")
        with tempfile.TemporaryDirectory() as tmp:
            prog = os.path.join(tmp, "store.ft")
            with open(prog, "w", encoding="utf-8", newline="") as f:
                f.write(src)
            p = subprocess.Popen([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run", prog], cwd=str(ROOT),
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8', **hostcmd.served())
            try:
                deadline = time.monotonic() + 60
                while True:
                    try:
                        socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                        break
                    except OSError:
                        self.assertIsNone(p.poll(), "the program ended before it served")
                        self.assertLess(time.monotonic(), deadline, "the program never bound its port")
                        time.sleep(0.05)
                self.assertEqual(send(port, "GET", "/release")[::2], (200, '"1.4.0"'))
                hostcmd.shutdown(p)
                out, err = p.communicate(timeout=30)
            finally:
                if p.poll() is None:
                    p.kill()
                    p.communicate()
        self.assertEqual(p.returncode, 0, err)
        self.assertIn('"route":"/release"', err)


def bodyless(test, data, expect):
    fake = Fake()
    fake.routes = [d.Route(data['method'], '/hello', [('literal', 'hello')], status=data['status'])]
    running = server.start(fake, 0, 1.0, address='127.0.0.1')
    try:
        with socket.create_connection(('127.0.0.1', running.port()), timeout=10) as sock:
            sock.sendall(f"{data['method']} /hello HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n".encode())
            parts = []
            while chunk := sock.recv(4096):
                parts.append(chunk)
        head, body = b''.join(parts).decode().split('\r\n\r\n', 1)
        lines = head.split('\r\n')
        headers = dict((k.lower(), v) for k, v in (line.split(': ', 1) for line in lines[1:]))
        headers.pop('date', None)
        headers.pop('x-request-id', None)
        test.assertEqual({'status': int(lines[0].split()[1]), 'headers': headers, 'body': body}, expect)
    finally:
        running.stop()


class ShutdownRequest(unittest.TestCase):
    """Platform 2.3, X-1232: `serve` stops on SIGTERM and SIGINT, and where the platform has SIGBREAK (Windows) on it
    too: the console Ctrl-Break a harness or service manager sends a program in its own process group there, since
    another process's SIGTERM is a hard kill on Windows."""

    def test_the_signals_are_sigterm_and_sigint_and_sigbreak_where_the_platform_has_it(self):
        with mock.patch.object(server, "signal", types.SimpleNamespace(SIGTERM=15, SIGINT=2)):
            self.assertEqual(server.shutdown_signals(), (15, 2))
        with mock.patch.object(server, "signal", types.SimpleNamespace(SIGTERM=15, SIGINT=2, SIGBREAK=21)):
            self.assertEqual(server.shutdown_signals(), (15, 2, 21))
        self.assertEqual(server.shutdown_signals()[:2], (signal.SIGTERM, signal.SIGINT))
        self.assertEqual(len(server.shutdown_signals()), 3 if hasattr(signal, "SIGBREAK") else 2)

    def test_serve_stops_on_each_request_and_restores_the_previous_handlers(self):
        class Fake:
            def __init__(self, *args, **kw):
                self.stopping = threading.Event()

            def bind(self):
                pass

            def stop(self):
                return []

        for request in (15, 2, 21):
            installed, restored = {}, {}

            def handle(sig, handler):
                if sig in installed:                    # serve puts the previous handler back
                    restored[sig] = handler
                    return None
                installed[sig] = handler
                if sig == request:
                    handler(sig, None)                  # the request arrives once serve listens for it
                return f"previous {sig}"

            host = types.SimpleNamespace(SIGTERM=15, SIGINT=2, SIGBREAK=21, signal=handle)
            with self.subTest(request=request), mock.patch.object(server, "signal", host), \
                    mock.patch.object(server, "Server", Fake):
                self.assertEqual(server.serve(None, 0, 1.0), [])
                self.assertEqual(sorted(installed), [2, 15, 21])
                self.assertEqual(restored, {sig: f"previous {sig}" for sig in (2, 15, 21)})

    @unittest.skipUnless(os.name == "posix", "a process's signal to itself")
    def test_d2276_a_request_to_stop_as_the_port_is_bound_is_graceful(self):
        # the port accepts connections from bind on: a signal that came before the handlers were set ended the process
        outer, steps = [], []

        class Bound:
            def __init__(self, *args, **kw):
                self.stopping = threading.Event()

            def bind(self):
                steps.append("bind")
                os.kill(os.getpid(), signal.SIGTERM)
                if refused:
                    raise OSError("the port is taken")

            def stop(self):
                steps.append("stop")
                return []

        def ended(*_):
            outer.append("ended")
            raise AssertionError("the signal went past the server, to what ends the program")
        before = signal.signal(signal.SIGTERM, ended)
        try:
            mine = signal.getsignal(signal.SIGTERM)
            for refused, want in ((False, ["bind", "stop"]), (True, ["bind"])):
                steps.clear()
                with self.subTest(refused=refused), mock.patch.object(server, "Server", Bound):
                    if refused:
                        with self.assertRaises(OSError):
                            server.serve(None, 0, 1.0)
                    else:
                        self.assertEqual(server.serve(None, 0, 1.0), [])
                    self.assertEqual((steps, outer), (want, []))
                    self.assertIs(signal.getsignal(signal.SIGTERM), mine)      # and the program's own handling is back
        finally:
            signal.signal(signal.SIGTERM, before)


class Bodyless(unittest.TestCase):
    pass


table_tests(Bodyless, 'http/bodyless.json', bodyless)


if __name__ == "__main__":
    unittest.main()


def deadline_record(test, data, expect):
    from types import SimpleNamespace
    from interpreter import sessions, request_limits
    fake = Fake()
    fake.routes[1].limits = request_limits.Limits(timeout_ns=data['timeout_ns'])
    fake.host = d.Host(fake.routes, fake.metrics, 'serving', False)
    fake.it = SimpleNamespace(metrics=fake.metrics, emit=fake.record)
    def prepare(req, rid):
        sessions.LOCAL.request = None
        return None
    fake.prepare = prepare
    running = server.start(server.ProgramBackend(fake), 0, 2.0)
    try:
        test.assertEqual(send(running.port(), 'GET', data['target'])[0], expect['status'])
    finally:
        running.stop()
    warnings = [r for r in fake.records if r.get('message') == 'handler finished after request deadline']
    test.assertEqual(len(warnings), expect['warnings'], fake.records)
    access = [r for r in fake.records if r.get('kind') == 'access']
    test.assertTrue(access[0]['timeout'])
    test.assertEqual(fake.entered.is_set(), bool(expect['warnings']))


class DeadlineRecords(unittest.TestCase):
    pass


table_tests(DeadlineRecords, 'http/deadline_records.json', deadline_record)
