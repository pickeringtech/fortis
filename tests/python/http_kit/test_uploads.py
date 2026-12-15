"""Upload routes in the interpreter's host (Platform 4.2, Uploads; X-1408): only an upload route's body is framed past
the host's 1 MiB and kept as bytes, its own limit is checked before its body is read, the host holds at most so much
upload body at once, and an upload body has a second more for every 64 KiB it declares. The Rust host's peer test is
in fortis-runtime/tests/server.rs; tests/cases/forms/multipart.json drives the parsers."""
import json
import support  # noqa: F401  (the checkout on the path)
import socket
import threading
import time
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from interpreter import boundary as b, dispatch as d, server
from interpreter.metrics import Registry
from interpreter.request_limits import Limits

MIB = 1 << 20


def host(timeouts=server.Timeouts()):
    """A host with two upload routes, of 40 MiB and of 1 KiB, and a JSON route; every request it dispatches is
    answered 200 with the length and kind of the body it was given."""
    routes = [d.Route('POST', '/up', [('literal', 'up')], limits=Limits(body_bytes=40 * MIB), upload=True),
              d.Route('POST', '/small', [('literal', 'small')], limits=Limits(body_bytes=1024), upload=True),
              d.Route('POST', '/json', [('literal', 'json')])]
    metrics, records = Registry(), []
    ph = SimpleNamespace(routes=routes, host=d.Host(routes, metrics, 'serving', False),
                         it=SimpleNamespace(metrics=metrics, emit=records.append), prepare=lambda *_: None)
    return server.Server(server.ProgramBackend(ph), deadline_s=2, timeouts=timeouts), records


def dispatched(_host, req, *_):
    kind = 'bytes' if isinstance(req.body, bytes) else 'text'
    return SimpleNamespace(response=d.Response(200, [], json.dumps([len(req.body), kind])), failure=None)


def connect(port, path, length, body=b''):
    s = socket.create_connection(('127.0.0.1', port), timeout=20)
    s.sendall(f'POST {path} HTTP/1.1\r\nHost: t\r\nContent-Length: {length}\r\n\r\n'.encode() + body)
    return s


def answer(s):
    """The status, the failure code of a problem or the body, and whether the server then closed."""
    data = b''
    while b'\r\n\r\n' not in data:
        got = s.recv(65536)
        if not got:
            break
        data += got
    head, _, rest = data.partition(b'\r\n\r\n')
    lines = head.decode('latin-1').split('\r\n')
    length = next(int(v) for k, _, v in (l.partition(': ') for l in lines[1:]) if k.lower() == 'content-length')
    while len(rest) < length:
        rest += s.recv(65536)
    body = rest[:length].decode()
    got = json.loads(body)
    code = got.get('code') if isinstance(got, dict) else got
    return int(lines[0].split(' ')[1]), code, 'Connection: close' in lines


class Uploads(unittest.TestCase):
    def setUp(self):
        self.patch = patch.object(d, 'dispatch', side_effect=dispatched)
        self.patch.start()
        self.addCleanup(self.patch.stop)
        self.preflight = patch.object(d, 'preflight', return_value=None)
        self.preflight.start()
        self.addCleanup(self.preflight.stop)

    def serve(self, **kw):
        h, records = host(**kw)
        h.bind()
        self.addCleanup(h.stop)
        return h, records

    def test_the_head_bound_is_the_largest_upload_limit(self):
        h, _ = self.serve()
        self.assertEqual((h.head_limits.body, h.upload_memory), (40 * MIB, 80 * MIB))
        plain, _ = host()
        plain.backend.ph.routes[0].upload = plain.backend.ph.routes[1].upload = False
        self.assertEqual(server.Server(plain.backend).head_limits, b.Limits())

    def test_only_an_upload_route_reads_a_body_past_one_mib(self):
        h, records = self.serve()
        with connect(h.port, '/json', 2 * MIB) as s:
            self.assertEqual(answer(s), (413, 'http.too_large', True))
        with connect(h.port, '/up', 2 * MIB, b'\xff' * 2 * MIB) as s:
            self.assertEqual(answer(s), (200, [2 * MIB, 'bytes'], False))
        with connect(h.port, '/json', 3, b'abc') as s:
            self.assertEqual(answer(s), (200, [3, 'text'], False))
        self.assertEqual([(r['route'], r['status']) for r in records if r['kind'] == 'access'], [('/json', 413), ('/up', 200), ('/json', 200)])

    def test_an_upload_routes_own_limit_is_checked_before_its_body(self):
        h, _ = self.serve()
        with connect(h.port, '/small', 2048) as s:           # no body is sent: the answer cannot wait for one
            self.assertEqual(answer(s), (413, 'http.too_large', True))
        with connect(h.port, '/up', 40 * MIB + 1) as s:
            self.assertEqual(answer(s), (413, 'http.too_large', True))

    def test_the_host_bounds_upload_bodies_in_memory(self):
        h, _ = self.serve()
        first, second = connect(h.port, '/up', 40 * MIB), connect(h.port, '/up', 40 * MIB)
        try:
            deadline = time.monotonic() + 10
            while h.upload_held < 80 * MIB and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertEqual(h.upload_held, 80 * MIB)
            with connect(h.port, '/up', 1, b'x') as s:
                self.assertEqual(answer(s), (503, 'http.overloaded', True))
        finally:
            first.close()
        deadline = time.monotonic() + 10
        while h.upload_held > 40 * MIB and time.monotonic() < deadline:
            time.sleep(0.02)
        with connect(h.port, '/up', 1, b'x') as s:
            self.assertEqual(answer(s), (200, [1, 'bytes'], False))
        second.close()

    def test_an_upload_body_has_a_second_more_for_every_64_kib(self):
        h, _ = self.serve(timeouts=server.Timeouts(body=0.2))
        for path, at_least, at_most in (('/json', 0.15, 1.5), ('/up', 2.15, 6.0)):
            with self.subTest(path=path), connect(h.port, path, 2 * 65536) as s:
                started = time.monotonic()
                self.assertEqual(answer(s), (408, 'http.timeout', True))
                self.assertTrue(at_least <= time.monotonic() - started <= at_most, time.monotonic() - started)


if __name__ == '__main__':
    unittest.main()
