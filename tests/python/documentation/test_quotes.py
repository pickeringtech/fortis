"""Failure checks for the quotes showcase harness; the showcase runs the real backends."""
import support

import importlib.util
import io
import json
from pathlib import Path
import tempfile
import threading
import unittest
from contextlib import redirect_stdout
from unittest.mock import MagicMock, patch

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('quotes_check', ROOT / 'examples/showcase/v0.7.0-quotes/check.py')
quotes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(quotes)


class Upstreams(unittest.TestCase):
    def test_listeners_are_loopback_and_closed_and_overlap_is_required_only_by_probe(self):
        handlers, servers = [], []
        def server(address, handler):
            self.assertEqual(address, ('127.0.0.1', 0))
            handlers.append(handler)
            result = MagicMock(server_port=30001 + len(servers))
            servers.append(result)
            return result
        barrier = MagicMock()
        with tempfile.TemporaryDirectory() as directory, patch.object(quotes.http.server, 'ThreadingHTTPServer', side_effect=server), \
                patch.object(quotes.threading, 'Thread') as thread, patch.object(quotes.threading, 'Barrier', return_value=barrier):
            thread.return_value.is_alive.return_value = False
            Path(directory, 'stop').touch()
            quotes.upstreams(directory)
            self.assertEqual(json.loads(Path(directory, 'ports.json').read_text(encoding='utf-8')), [30001, 30002])
            for s in servers:
                s.shutdown.assert_called_once()
                s.server_close.assert_called_once()
            for path, broken, expected in (('/fast', False, b'north 17'), ('/overlap', False, b'north 17'),
                                            ('/overlap', True, b'requests did not overlap'), ('/slow', False, b'south 19')):
                h = handlers[0].__new__(handlers[0])
                h.path, h.server = path, servers[path == '/slow']
                h.send_response, h.end_headers, h.wfile = MagicMock(), MagicMock(), io.BytesIO()
                barrier.wait.side_effect = threading.BrokenBarrierError if broken else None
                with patch.object(quotes.time, 'sleep') as sleep:
                    h.do_GET()
                self.assertEqual(h.wfile.getvalue(), expected)
                h.send_response.assert_called_once_with(500 if broken else 200)
                self.assertEqual(sleep.called, path == '/slow')
            self.assertEqual(barrier.wait.call_count, 2)


class Transcript(unittest.TestCase):
    def test_each_backend_checks_transcript_exit_and_cleanup(self):
        expected = (quotes.PACKAGE / 'quotes.stdout').read_text(encoding='utf-8')
        for backend in quotes.service.BACKENDS:
            for fault in ('none', 'response', 'stdout', 'shutdown', 'upstream', 'build'):
                if fault == 'build' and backend != 'native':
                    continue
                served = MagicMock(port=30003, code=1 if fault == 'shutdown' else 0)
                served.stop.return_value = served.code
                served.output.return_value = ('unexpected' if fault == 'stdout' else '', '')
                process = MagicMock()
                process.wait.return_value = 1 if fault == 'upstream' else 0
                def popen(command, **kwargs):
                    Path(command[-1], 'ports.json').write_text('[30001,30002]', encoding='utf-8', newline='')
                    return process
                count = 0
                def exchange(method, path):
                    nonlocal count
                    response = MagicMock()
                    response.send.return_value = response
                    response.status = 200
                    if path == '/requests':
                        response.text = str(count)
                    else:
                        count += 1
                        if path.endswith('/slow'):
                            response.status = 503
                            response.json.return_value = {'code': 'http.timeout'}
                        else:
                            response.json.return_value = {'north': 'wrong' if fault == 'response' else 'north 17', 'south': 'south 19'}
                    return response
                with self.subTest(backend=backend, fault=fault), tempfile.TemporaryDirectory() as work, \
                        patch.object(quotes, 'ROOT', Path(work)), patch.object(quotes.subprocess, 'Popen', side_effect=popen), \
                        patch.object(quotes.subprocess, 'run', return_value=MagicMock(returncode=1 if fault == 'build' else 0)), \
                        patch.object(quotes.service, 'started', return_value=(served, True)), \
                        patch.object(quotes.service, 'Exchange', side_effect=exchange), redirect_stdout(io.StringIO()) as output:
                    if fault == 'none':
                        quotes.judge(backend)
                        self.assertEqual(output.getvalue(), expected)
                    else:
                        with self.assertRaises((RuntimeError, AssertionError)):
                            quotes.judge(backend)
                    if fault != 'build':
                        served.close.assert_called_once()
                        process.wait.assert_called_once()


class Overlap(unittest.TestCase):
    def test_native_requires_overlap_by_default_and_the_logical_backends_on_request(self):
        """D-1526: natively the fast requests go to the upstreams' rendezvous; elsewhere only when asked."""
        for backend, flag, overlap in (('native', None, True), ('vm', None, False), ('interpreter', None, False),
                                       ('vm', True, True), ('native', False, False)):
            paths = []
            served = MagicMock(port=30003, code=0)
            served.stop.return_value = 0
            served.output.return_value = ('', '')
            process = MagicMock()
            process.wait.return_value = 0
            def popen(command, **kwargs):
                Path(command[-1], 'ports.json').write_text('[30001,30002]', encoding='utf-8', newline='')
                return process
            def exchange(method, path):
                paths.append(path)
                response = MagicMock()
                response.send.return_value = response
                response.status = 200
                response.text = str(sum(p != '/requests' for p in paths))
                if path.endswith('/slow'):
                    response.status = 503
                    response.json.return_value = {'code': 'http.timeout'}
                else:
                    response.json.return_value = {'north': 'north 17', 'south': 'south 19'}
                return response
            with self.subTest(backend=backend, flag=flag), tempfile.TemporaryDirectory() as work, \
                    patch.object(quotes, 'ROOT', Path(work)), patch.object(quotes.subprocess, 'Popen', side_effect=popen), \
                    patch.object(quotes.subprocess, 'run', return_value=MagicMock(returncode=0)), \
                    patch.object(quotes.service, 'started', return_value=(served, True)), \
                    patch.object(quotes.service, 'Exchange', side_effect=exchange), redirect_stdout(io.StringIO()):
                quotes.judge(backend, flag)
            fast = [p for p in paths if p.startswith('/quotes/') and not p.endswith('/slow')]
            self.assertEqual(fast, ['/quotes/overlap' if overlap else '/quotes/fast'] * 2)
