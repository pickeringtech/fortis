"""A request stays in flight until its handler and its socket response have both finished."""
import threading
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from support import ROOT
from interpreter import dispatch as d, server, tracing
from interpreter.metrics import Registry
from interpreter.request_limits import Limits
from http_kit.test_server import send


class ResponseLifecycle(unittest.TestCase):
    def test_shutdown_keeps_the_slot_until_the_response_is_written(self):
        routes = [d.Route('GET', '/hello', [('literal', 'hello')])]
        metrics = Registry()
        records = []
        ph = SimpleNamespace(routes=routes, host=d.Host(routes, metrics, 'ready', False),
                             it=SimpleNamespace(metrics=metrics, emit=records.append), prepare=lambda *_: None)
        host = server.Server(server.ProgramBackend(ph), deadline_s=2)
        entered, release = threading.Event(), threading.Event()
        original = host.write
        replies = []

        def held_write(*args):
            entered.set()
            if not release.wait(5):
                raise AssertionError('response writer was not released')
            original(*args)

        answer = SimpleNamespace(response=d.Response(200, [], 'okay'), failure=None)
        with patch.object(d, 'dispatch', return_value=answer), patch.object(host, 'write', side_effect=held_write):
            host.bind()
            request = threading.Thread(target=lambda: replies.append(send(host.port, 'GET', '/hello')), daemon=True)
            request.start()
            try:
                self.assertTrue(entered.wait(5), 'response writer never started')
                with host.lock:
                    self.assertEqual(host.lifecycle.in_flight(), 1, 'handler completion released an unwritten response')
            finally:
                release.set()
                self.assertEqual(host.stop(), [])
                request.join(5)
                self.assertFalse(request.is_alive(), 'request did not finish')
        self.assertEqual(replies[0][::2], (200, 'okay'))
        self.assertEqual(len([r for r in records if r['kind'] == 'access']), 1)

    def test_a_timeout_keeps_the_slot_until_the_handler_finishes(self):
        routes = [d.Route('GET', '/hello', [('literal', 'hello')], limits=Limits(timeout_ns=1_000_000_000))]
        metrics = Registry()
        records = []
        ph = SimpleNamespace(routes=routes, host=d.Host(routes, metrics, 'ready', False),
                             it=SimpleNamespace(metrics=metrics, emit=records.append), prepare=lambda *_: None)
        host = server.Server(server.ProgramBackend(ph), deadline_s=2)
        entered, release = threading.Event(), threading.Event()

        spans, handler_traces = [], []
        span_finished = threading.Event()
        def submit(span):
            spans.append(span)
            span_finished.set()
        processor = SimpleNamespace(accepting=True, config=SimpleNamespace(sample=lambda *_: True), submit=submit)

        def held_handler(*args):
            args[1].handler_started = True  # the dispatcher double has entered its handler
            handler_traces.append(tracing.current_trace())
            entered.set()
            if not release.wait(5):
                raise AssertionError('handler was not released')
            return SimpleNamespace(response=d.Response(200, [], 'late'), failure=None)

        with patch.object(d, 'dispatch', side_effect=held_handler), patch.object(tracing, '_processor', processor), patch.object(tracing, 'flush'):
            host.bind()
            try:
                response = send(host.port, 'GET', '/hello')
                self.assertTrue(entered.is_set())
                self.assertEqual(response[0], 503)
                self.assertTrue(span_finished.wait(5), 'response span waited for the held handler')
                self.assertEqual(len(spans), 1)
                self.assertEqual(handler_traces, [spans[0]['traceId']])
                attrs={a['key']:a['value'] for a in spans[0]['attributes']}
                self.assertEqual(attrs['http.response.status_code'], {'intValue':'503'})
                self.assertEqual(attrs['error.type'], {'stringValue':'http.timeout'})
                with host.lock:
                    self.assertEqual(host.lifecycle.in_flight(), 1, 'timeout released a running handler')
            finally:
                release.set()
                self.assertEqual(host.stop(), [])
        self.assertEqual(host.lifecycle.in_flight(), 0)
        late=[r for r in records if r.get('level') == 'warn']
        self.assertEqual(len(late), 1)
        self.assertEqual(late[0]['trace'], spans[0]['traceId'])
