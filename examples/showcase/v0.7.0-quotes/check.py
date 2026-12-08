"""Two scripted loopback upstreams and the real quotes entry, bounded on every backend."""
import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import docset_check as docset
import hostcmd   # how this host starts the toolchain and bounds a child (D-1789, D-1794)
import service_check as service

PACKAGE = Path(__file__).resolve().parent


def upstreams(directory):
    """A separate, time-limited process owns both listeners and a two-request rendezvous."""
    barrier = threading.Barrier(2, timeout=1.5)
    class Quote(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            status, body = 200, self.server.quote
            if self.path == '/overlap':
                try:
                    barrier.wait()
                except threading.BrokenBarrierError:
                    status, body = 500, 'requests did not overlap'
            elif self.path == '/slow' and self.server.quote == 'south 19':
                time.sleep(4)
            try:
                self.send_response(status)
                self.end_headers()
                self.wfile.write(body.encode())
            except (BrokenPipeError, ConnectionResetError):
                pass
        def log_message(self, *args):
            pass
    servers, threads = [], []
    try:
        for quote in ('north 17', 'south 19'):
            server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Quote)
            server.quote = quote
            servers.append(server)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            threads.append(thread)
        ports = Path(directory, 'ports.tmp')
        ports.write_text(json.dumps([s.server_port for s in servers]), encoding='utf-8', newline='')
        ports.replace(Path(directory, 'ports.json'))
        deadline = time.monotonic() + 60
        while not Path(directory, 'stop').exists() and time.monotonic() < deadline:
            time.sleep(.05)
        if not Path(directory, 'stop').exists():
            raise RuntimeError('upstream deadline passed')
    finally:
        for server in servers:
            server.shutdown()
            server.server_close()
        for thread in threads:
            thread.join(2)
            if thread.is_alive():
                raise RuntimeError('upstream listener did not stop')


def judge(backend, require_overlap=None):
    """Compare a deterministic HTTP transcript. Natively the two upstream calls must overlap physically, since
    blocking work runs on the pool's threads (D-1526); the interpreter and the VM run it logically, one call after
    the other, so they are held to the overlap only on request, which they fail."""
    if require_overlap is None:
        require_overlap = backend == 'native'

    work = ROOT / 'build/showcase/quotes'
    work.mkdir(parents=True, exist_ok=True)
    if backend == 'interpreter':
        command = [*hostcmd.command(docset.FORTIS), 'run', str(PACKAGE)]
    elif backend == 'vm':
        command = [*hostcmd.command(docset.FORTISC), 'vm', str(PACKAGE), '--stdout']
    else:
        executable = str(work / hostcmd.executable('quotes'))  # by the host's executable name: Windows runs no name without .exe (D-2218)
        with (work / 'build.log').open('w', encoding='utf-8', newline='') as log:
            built = subprocess.run([*hostcmd.deadline('20m'), *hostcmd.command(docset.FORTIS), 'build', str(PACKAGE), '--out', executable],
                                   stdout=log, stderr=subprocess.STDOUT, timeout=1210)
        if built.returncode:
            raise RuntimeError(f'native build exit={built.returncode}: {(work / "build.log").read_text(encoding='utf-8')[-2000:]}')
        command = [executable]
    with tempfile.TemporaryDirectory(prefix='fortis-quotes-') as directory, (work / f'{backend}-upstreams.log').open('w', encoding='utf-8', newline='') as log:
        upstream = subprocess.Popen([*hostcmd.deadline('--foreground', '--kill-after=3s', '70s'), sys.executable,
                                     '-I', str(PACKAGE / 'check.py'), '--upstreams', directory], stdout=log, stderr=log)
        hostcmd.watch(upstream, 73)                       # Windows: Python's deadline in place of `timeout`'s
        served = None
        try:
            ports_file = Path(directory, 'ports.json')
            deadline = time.monotonic() + 10
            while not ports_file.exists() and upstream.poll() is None and time.monotonic() < deadline:
                time.sleep(.05)
            if not ports_file.exists():
                raise RuntimeError(f'upstream startup failed/timed out: alive={upstream.poll() is None}; log={log.tell()} bytes; tail={(work / f'{backend}-upstreams.log').read_text(encoding='utf-8')[-800:]}')
            north, south = json.loads(ports_file.read_text(encoding='utf-8'))
            served, bound = service.started([*hostcmd.deadline('--foreground', '--kill-after=3s', '60s'), *command],
                {'APP__NORTH': f'http://127.0.0.1:{north}', 'APP__SOUTH': f'http://127.0.0.1:{south}', 'OTEL_SDK_DISABLED': 'true'})
            hostcmd.watch(served.proc, 63)                # Windows: Python's deadline in place of `timeout`'s
            if not bound:
                out, err = served.output()
                raise RuntimeError(f'quotes startup failed/timed out: alive={served.proc.poll() is None}; bytes={len(out + err)}; tail={(out + err)[-800:]}')
            lines = []
            for kind in ('fast', 'slow', 'fast'):
                response = service.Exchange('GET', '/quotes/' + ('overlap' if require_overlap and kind == 'fast' else kind)).send(served.port)
                value = response.json()
                # Request IDs vary; pin the timeout's public code, and every successful body field.
                body = value.get('code') if response.status == 503 and isinstance(value, dict) else json.dumps(value, sort_keys=True, separators=(',', ':'))
                lines.append(f'{kind}: {response.status} {body}')
                count = service.Exchange('GET', '/requests').send(served.port)
                lines.append(f'requests: {count.status} {count.text}')
            actual = '\n'.join(lines) + '\n'
            expected = (PACKAGE / 'quotes.stdout').read_text(encoding='utf-8')
            if actual != expected:
                raise AssertionError(f'HTTP transcript differs:\n{actual}')
            if served.stop(10) != 0:
                raise RuntimeError(f'quotes shutdown exit={served.code}')
            out, err = served.output()
            (work / f'{backend}.log').write_text(out + err, encoding='utf-8', newline='')
            if out:
                raise AssertionError(f'unexpected service stdout: {out!r}')
            print(actual, end='')
        finally:
            if served is not None:
                served.stop(10)
                out, err = served.output()
                (work / f'{backend}.log').write_text(out + err, encoding='utf-8', newline='')
                served.close()
            Path(directory, 'stop').touch()
            try:
                code = upstream.wait(timeout=8)
            except subprocess.TimeoutExpired:
                upstream.terminate()
                upstream.wait(timeout=5)
                raise RuntimeError(f'upstream shutdown timed out; log={log.tell()} bytes; tail={(work / f'{backend}-upstreams.log').read_text(encoding='utf-8')[-800:]}')
            if code:
                raise RuntimeError(f'upstream exit={code}; log={log.tell()} bytes; tail={(work / f'{backend}-upstreams.log').read_text(encoding='utf-8')[-800:]}')


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    parser = argparse.ArgumentParser()
    parser.add_argument('--backend', choices=service.BACKENDS, default='interpreter')
    parser.add_argument('--upstreams')
    parser.add_argument('--require-overlap', action='store_true',
                        help='require the two calls to overlap: always natively (D-1526); the interpreter and the VM fail it')
    args = parser.parse_args()
    if args.upstreams:
        upstreams(args.upstreams)
    else:
        judge(args.backend, args.require_overlap or None)
