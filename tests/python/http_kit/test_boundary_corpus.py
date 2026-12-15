"""The release check's item 7 (Platform 4.2; v0.3 R5; PLAT-08-04; X-945): the corpus of malformed requests in
tests/cases/http/boundary.json, and the upload corpus in tests/cases/http/uploads.json (X-1408), sent over real loopback
sockets. compiler/crates/fortisc/tests/http_backends.rs sends
the same rows to the VM, the interpreter and native code.

A row with a `program` is served by `fortis run` as tests/python/http_kit/test_backends.py serves one (its `run` call
gets a free port; `served`, `environment` and `backends` as there). A row with `settings` is the host's alone: the
interpreter's server (`interpreter/server.py`) with a fake backend's routes (`GET /hello`, `POST /echo`) and the
settings' timeouts, in milliseconds, for the slow clients the defaults would take 30 seconds to refuse; the Rust host's
test (`fortis-runtime/tests/server.rs`) runs these rows too.

Each connection of a row is opened in turn and sends its `send` parts: text (each character one byte), `{"repeat":
text, "times": n}`, `{"pause": ms}`, or `{"shutdown": true}`, which ends the client's side. It then reads the responses
its expectation lists (skipping interim 1xx ones): the status, the headers named (lower case; null for one absent)
and the body, in which a fresh request ID reads `<generated>`; and, when `closed`, that the server then closes the
connection. A connection with `hold` waits, open, while the next one is served, then sends its `then` parts. A row
with `tls` is served over HTTPS (its `served` and `replace` texts load the test identity of tests/fixtures/tls), and
every connection of it is TLS, trusting the test authority, before any part is sent. The access records, `[request, method, route, status, failure]`, are the row's `access`, in order, and a served program
exits 0 on SIGTERM afterwards, so it was still serving."""
import json
import os
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from support import ROOT, read_cases, table_tests
import hostcmd   # how a served program is asked to stop on this host (X-1232)
from http_kit.test_backends import ATTEMPTS, PORT_UNAVAILABLE, PortTaken, free_port, listening
from interpreter import dispatch as d
from interpreter import server
from interpreter.metrics import Registry

GENERATED = "<generated>"
FRESH = re.compile(r"[0-9a-f]{32}")
INTERPRETER = [sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run"]


def send_parts(sock, parts):
    for p in parts:
        if isinstance(p, str):
            sock.sendall(p.encode("latin-1"))
        elif "repeat" in p:
            sock.sendall(p["repeat"].encode("latin-1") * p["times"])
        elif "pause" in p:
            time.sleep(p["pause"] / 1000)
        elif p.get("shutdown"):
            sock.shutdown(socket.SHUT_WR)


class Reader:
    """The responses on one connection, read by their `Content-Length`."""

    def __init__(self, sock):
        self.sock, self.buf, self.eof = sock, b"", False

    def more(self) -> bool:
        try:
            data = self.sock.recv(65536)
        except socket.timeout:
            return False
        except OSError:
            data = b""
        self.eof = self.eof or not data
        self.buf += data
        return bool(data)

    def response(self):
        while b"\r\n\r\n" not in self.buf:
            if not self.more():
                return None
        head, self.buf = self.buf.split(b"\r\n\r\n", 1)
        lines = head.decode("latin-1").split("\r\n")
        status = int(lines[0].split(" ")[1])
        headers = {}
        for line in lines[1:]:
            k, _, v = line.partition(":")
            headers.setdefault(k.strip().lower(), v.strip())
        if 100 <= status < 200:
            return self.response()
        n = int(headers.get("content-length", "0"))
        while len(self.buf) < n:
            if not self.more():
                break
        body, self.buf = self.buf[:n], self.buf[n:]
        return {"status": status, "headers": headers, "body": body.decode("utf-8", "replace")}

    def closed(self) -> bool:
        """Whether the server closes the connection with nothing more to read (waiting at most five seconds)."""
        self.sock.settimeout(5)
        if not self.buf and not self.eof:
            self.more()
        return self.eof and not self.buf


def observe(want_headers, r):
    """A response in the table's form: the headers the expectation names, a fresh request ID as `<generated>`."""
    rid = r["headers"].get("x-request-id")
    body = r["body"]
    if rid and FRESH.fullmatch(rid):
        body = body.replace(rid, GENERATED)
    out = {"status": r["status"], "headers": {k: r["headers"].get(k) for k in want_headers}, "body": body}
    if out["headers"].get("x-request-id") and FRESH.fullmatch(out["headers"]["x-request-id"]):
        out["headers"]["x-request-id"] = GENERATED
    return out


HEADERS = ("content-type", "x-request-id", "allow", "www-authenticate")


def converse(port, connections, expected=None, tls=False):
    """Run the row's connections in turn: {name: {"responses": [...], "closed": bool}}."""
    seen, held = {}, None

    def finish(c, sock):
        reader, got = Reader(sock), []
        if expected is None:                # observing: every response that comes within three seconds
            sock.settimeout(3)
            while (r := reader.response()) is not None:
                got.append(observe(HEADERS, r))
            closed = reader.eof and not reader.buf
        else:
            want = expected[c["name"]]
            while len(got) < len(want["responses"]) and (r := reader.response()) is not None:
                got.append(observe(HEADERS, r))
            closed = reader.closed() if want["closed"] else False
        seen[c["name"]] = {"responses": got, "closed": closed}
        sock.close()

    for c in connections:
        sock = socket.create_connection(("127.0.0.1", port), timeout=20)
        if tls:
            ctx = ssl.create_default_context(cafile=os.path.join(str(ROOT), "tests", "fixtures", "tls", "authority.pem"))
            sock = ctx.wrap_socket(sock, server_hostname="127.0.0.1")
        send_parts(sock, c["send"])
        if c.get("hold"):
            held = (c, sock)
            continue
        finish(c, sock)
        if held is not None:
            hc, hs = held
            held = None
            send_parts(hs, hc.get("then", []))
            finish(hc, hs)
    return seen


def access_of(records):
    out = []
    for r in records:
        if r.get("kind") == "access":
            rid = GENERATED if FRESH.fullmatch(r["request"]) else r["request"]
            out.append([rid, r["method"], r["route"], r["status"], r.get("failure")])
    return out


def served(case_input, port):
    """Start the row's program with `fortis run` on `port` and wait until it holds the listener itself (D-1041)."""
    with open(os.path.join(str(ROOT), case_input["program"]), encoding="utf-8") as f:
        src = f.read()
    run = case_input["run"]
    if run not in src:
        raise AssertionError(f"`{run}` is not in {case_input['program']}")
    text = case_input.get("served")
    src = src.replace(run, text.replace("{port}", str(port)) if text else run.replace("(network, ", f"(network, port: {port}, ", 1))
    for old, new in case_input.get("replace", []):
        if old not in src:
            raise AssertionError(f"`{old}` is not in {case_input['program']}")
        src = src.replace(old, new.replace("{port}", str(port)))
    env = dict(os.environ, **case_input.get("environment", {}))
    with tempfile.TemporaryDirectory() as tmp:
        prog = os.path.join(tmp, os.path.basename(case_input["program"]))
        with open(prog, "w", encoding="utf-8", newline="") as f:
            f.write(src)
        p = subprocess.Popen(INTERPRETER + [prog], cwd=str(ROOT), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8', env=env,
                             **hostcmd.served())
        try:
            deadline = time.monotonic() + 90
            while True:
                try:
                    # the program's own listener, where the system can say whose a listener is; else any
                    if listening(p.pid, port) is False:
                        raise OSError("not listening yet")
                    socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                    break
                except OSError:
                    if p.poll() is not None:
                        early = p.communicate()
                        if PORT_UNAVAILABLE in early[0] + early[1]:
                            raise PortTaken()
                        raise AssertionError(f"the program ended before it served: {early}")
                    if time.monotonic() > deadline:
                        raise AssertionError("the program never bound its port")
                    time.sleep(0.05)
            return port, p
        except BaseException:
            if p.poll() is None:
                p.kill()
                p.communicate()
            raise


def run_program(case_input, expected=None):
    """`run_once` on a fresh port, again when the program could not bind the one it was given (D-1041)."""
    for _ in range(ATTEMPTS):
        try:
            return run_once(case_input, expected, free_port())
        except PortTaken:
            continue
    raise AssertionError(f"the program could not bind any of {ATTEMPTS} free ports")


def run_once(case_input, expected, port):
    """Serve the row's program on `port`, run its connections, stop it with SIGTERM."""
    port, p = served(case_input, port)
    try:
        seen = converse(port, case_input["connections"], expected, case_input.get("tls", False))
        hostcmd.shutdown(p)
        out, err = p.communicate(timeout=60)
    finally:
        if p.poll() is None:
            p.kill()
            p.communicate()
    if PORT_UNAVAILABLE in out + err:      # another process held the port: what answered was not the program
        raise PortTaken()
    records = []
    for line in err.splitlines():
        if line.startswith("{"):
            try:
                records.append(json.loads(line))
            except ValueError:
                pass
    return {"connections": seen, "access": access_of(records), "exit": p.returncode}


class Fake:
    """The host's own rows: two routes, `GET /hello` and `POST /echo`, answered at once."""

    def __init__(self):
        self.routes = [d.Route("GET", "/hello", [("literal", "hello")]), d.Route("POST", "/echo", [("literal", "echo")])]
        self.metrics = Registry()
        self.phase = "starting"
        self.records = []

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
        return text

    def granted(self, ri, who):
        return False

    def call(self, ri, args, rid, template):
        return d.Body(None, '"hi"')

    def ready(self):
        return True

    def now_ns(self):
        return 0


def run_host(case_input, expected=None):
    s = case_input["settings"]
    t = server.Timeouts(idle=s["idleMs"] / 1000, head=s["headMs"] / 1000, body=s["bodyMs"] / 1000, write=s["writeMs"] / 1000)
    fake = Fake()
    running = server.start(fake, 0, 2.0, address="127.0.0.1", workers=2, capacity=8, timeouts=t)
    try:
        seen = converse(running.port(), case_input["connections"], expected)
    finally:
        running.stop()
    return {"connections": seen, "access": access_of(fake.records)}


def check(test, data, expect):
    if "backends" in data and "interpreter" not in data["backends"]:
        test.skipTest("the row is for other backends")
    got = run_host(data, expect["connections"]) if "settings" in data else run_program(data, expect["connections"])
    for c in data["connections"]:
        name = c["name"]
        test.assertEqual(got["connections"][name], expect["connections"][name], name)
    test.assertEqual(got["access"], expect["access"])
    if "exit" in expect:
        test.assertEqual(got["exit"], expect["exit"])


class Corpus(unittest.TestCase):
    pass


table_tests(Corpus, "http/boundary.json", check)
table_tests(Corpus, "http/uploads.json", check)       # uploads (Platform 4.2; X-1408)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--observe":
        row = next(r for r in read_cases("http/boundary.json") + read_cases("http/uploads.json") if r["name"] == sys.argv[2])
        data = row["input"]
        print(json.dumps(run_host(data) if "settings" in data else run_program(data), indent=1))
    else:
        unittest.main()
