"""Serve v0.3.1's SQLite showcase on each backend and enforce its checks.json.

Fortis tests cover ordinary loopback requests. This operator harness adds concurrent
clients, a real process restart on the same file, and a path made unavailable while
serving. Every wait has a deadline; only processes started here are stopped.
"""
from __future__ import annotations

import concurrent.futures
from contextlib import closing
import json
import os
import sqlite3
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import hostcmd  # noqa: E402  (a served program's own process group on Windows, for its stop; X-1232)
import service_check as service

ROOT = HERE.parent.parent
SERVICE = ROOT / 'examples/showcase/v0.3.1-persistent-orders'
BACKENDS = service.BACKENDS


def spec_problems(spec):
    errors = []
    if spec['burst'] < 2 or spec['burstQuantity'] < 1:
        errors.append('a burst must send at least two non-empty orders')
    if spec['refusedQuantity'] <= spec['stock'] - spec['firstQuantity']:
        errors.append('the refused order must exceed the remaining stock')
    if spec['remainingStock'] != spec['stock'] - spec['firstQuantity'] - spec['burst'] * spec['burstQuantity']:
        errors.append('remainingStock does not account for every order')
    if spec['remainingStock'] < 0 or spec['orderCount'] != 1 + spec['burst']:
        errors.append('invalid final stock or order count')
    return errors


def snapshot_problems(got, expected):
    return [f'{key}: expected {value}, got {got.get(key)}' for key, value in expected.items() if got.get(key) != value]


def burst_problems(rows, count):
    if len(rows) != count or any(status != 201 or not isinstance(body, dict) or type(body.get('id')) is not int
                                 for status, body in rows):
        return [f'burst: expected {count} created orders, got {rows}']
    if len({body['id'] for _, body in rows}) != count:
        return ['burst: duplicate order IDs']
    return []


class PersistentServed(service.Served):
    """Reuse the HTTP harness's bounded lifecycle, retaining an externally owned data root."""
    def __init__(self, cmd, variables, root):
        self.tmp = tempfile.TemporaryDirectory(prefix='fortis-data-service-logs-')
        self.port = service.free_port()
        self.out_path = os.path.join(self.tmp.name, 'stdout.txt')
        self.err_path = os.path.join(self.tmp.name, 'stderr.txt')
        self.out_file, self.err_file = open(self.out_path, 'w', encoding='utf-8', newline=''), open(self.err_path, 'w', encoding='utf-8', newline='')
        self.proc = subprocess.Popen(cmd, cwd=ROOT, stdout=self.out_file, stderr=self.err_file,
                                     env=service.environment(self.port, variables, str(root)), **hostcmd.served())
        self.code, self.took = None, 0.0


def started(cmd, variables, root):
    for attempt in range(service.ATTEMPTS):
        running = PersistentServed(cmd, variables, root)
        try:
            if running.wait_bound():
                return running
            raise RuntimeError(f'startup failed or timed out; alive={running.proc.poll() is None}; '
                               f'output bytes={sum(len(s) for s in running.output())}; {running.output()[1][-1000:]}')
        except service.PortTaken:
            running.close()
            if attempt + 1 == service.ATTEMPTS:
                raise RuntimeError('all startup ports were taken')
        except BaseException:
            running.close()
            raise


def command(backend):
    if backend == 'interpreter':
        return [sys.executable, '-I', str(service.FORTIS), 'run', str(SERVICE), '--format', 'json']
    if backend == 'vm':
        return [str(service.FORTISC), 'vm', str(SERVICE)]
    exe = ROOT / 'build/showcase' / hostcmd.executable('persistent-orders')  # by the host's executable name: Windows runs no name without .exe (D-2218)
    exe.parent.mkdir(parents=True, exist_ok=True)
    exe.unlink(missing_ok=True)
    built = subprocess.run([str(service.FORTISC), 'build', '--format', 'json', '--out', str(exe), str(SERVICE)],
                           cwd=ROOT, capture_output=True, text=True, timeout=1200, encoding='utf-8')
    if built.returncode or not exe.is_file():
        raise RuntimeError(f'native build exit {built.returncode}: {(built.stdout + built.stderr)[-1200:]}')
    return [str(exe)]


def external_row_problems(backend):
    """The reader must name the refined column of a row written outside Fortis."""
    target = str(SERVICE / 'evidence/external-row.ft')
    for checker in ([sys.executable, '-I', str(service.FORTIS), 'check', '--format', 'json', target],
                    [str(service.FORTISC), 'check', '--format', 'json', target]):
        checked = subprocess.run(checker, cwd=ROOT, capture_output=True, text=True, timeout=180, encoding='utf-8')
        if checked.returncode:
            return [f'external row checker exit {checked.returncode}: {checked.stdout[-1200:]}']
    if backend == 'interpreter':
        cmd = [sys.executable, '-I', str(service.FORTIS), 'run', target, '--format', 'json']
    elif backend == 'vm':
        cmd = [str(service.FORTISC), 'vm', '--stdout', target]
    else:
        exe = ROOT / 'build/showcase' / hostcmd.executable('external-row')  # by the host's executable name: Windows runs no name without .exe (D-2218)
        exe.parent.mkdir(parents=True, exist_ok=True)
        exe.unlink(missing_ok=True)
        built = subprocess.run([str(service.FORTISC), 'build', '--out', str(exe), target],
                               cwd=ROOT, capture_output=True, text=True, timeout=1200, encoding='utf-8')
        if built.returncode or not exe.is_file():
            return [f'external row build exit {built.returncode}: {(built.stdout + built.stderr)[-1200:]}']
        cmd = [str(exe)]
    with tempfile.TemporaryDirectory(prefix='fortis-external-row-') as root:
        # closed before the run and the directory's removal: an open connection holds the file (WinError 32; D-2216)
        with closing(sqlite3.connect(Path(root) / 'external.db')) as db, db:
            db.execute('CREATE TABLE items(id INTEGER PRIMARY KEY, stock INTEGER NOT NULL) STRICT')
            db.execute('INSERT INTO items VALUES (1, -1)')
        result = subprocess.run(cmd, cwd=ROOT, env=service.environment(0, {}, root),
                                capture_output=True, text=True, timeout=180, encoding='utf-8')
    if result.returncode or result.stdout != 'stock\n':
        return [f'external row: exit {result.returncode}, expected column stock; '
                f'stdout={result.stdout!r}; stderr={result.stderr[-1200:]}']
    return []


def judge(backend, spec):
    problems = spec_problems(spec)
    if problems:
        return problems
    running = None
    try:
        problems += external_row_problems(backend)
        cmd = command(backend)
        variables = {'APP__JWT_KEY': spec['jwtKey'], 'APP__API_KEY': 'data-showcase-test-key',
                     'APP__MAX_QUANTITY': '1000', 'APP__DATABASE_PATH': 'orders.db'}
        headers = {'X-Api-Key': variables['APP__API_KEY']}
        with tempfile.TemporaryDirectory(prefix='fortis-data-service-') as root:
            running = started(cmd, variables, root)

            def request(method, path, body=None, status=200):
                got = service.Exchange(method, path, None if body is None else json.dumps(body), headers).send(running.port)
                if got.status != status:
                    problems.append(f'expected {status}: {got}')
                return got

            def snapshot():
                item = request('GET', '/items/' + spec['item']).json()
                orders = request('GET', '/orders').json()
                return {'stock': item.get('stock') if isinstance(item, dict) else None,
                        'count': orders.get('count') if isinstance(orders, dict) else None}

            request('GET', '/ready')
            made = request('POST', '/items', {'name': spec['item'], 'stock': spec['stock']}, 201).json()
            if made != {'name': spec['item'], 'stock': spec['stock']}:
                problems.append(f'created item differs: {made}')
            first = request('POST', '/orders', {'item': spec['item'], 'quantity': spec['firstQuantity']}, 201).json()
            if not isinstance(first, dict) or type(first.get('id')) is not int:
                raise RuntimeError(f'no created order: {first}')
            if request('GET', f'/orders/{first["id"]}').json() != first:
                problems.append('created order did not read back')
            before = snapshot()
            problems += snapshot_problems(before, {'stock': spec['stock'] - spec['firstQuantity'], 'count': 1})
            refused = request('POST', '/orders', {'item': spec['item'], 'quantity': spec['refusedQuantity']}, 409)
            if not isinstance(refused.json(), dict) or refused.json().get('code') != 'orders.out_of_stock':
                problems.append(f'wrong refused-order problem: {refused}')
            problems += ['refused order changed data: ' + p for p in snapshot_problems(snapshot(), before)]

            def place(_):
                response = service.Exchange('POST', '/orders', json.dumps({'item': spec['item'], 'quantity': spec['burstQuantity']}), headers).send(running.port)
                return response.status, response.json()

            with concurrent.futures.ThreadPoolExecutor(max_workers=spec['burst']) as pool:
                rows = list(pool.map(place, range(spec['burst']), timeout=60))
            problems += burst_problems(rows, spec['burst'])
            if any(body.get('id') == first['id'] for status, body in rows if status == 201 and isinstance(body, dict)):
                problems.append('burst reused the first order ID')
            for status, body in rows:
                if status == 201 and isinstance(body, dict) and 'id' in body:
                    if request('GET', f'/orders/{body["id"]}').json() != body:
                        problems.append(f'burst order did not read back: {body}')
            final = {'stock': spec['remainingStock'], 'count': spec['orderCount']}
            problems += snapshot_problems(snapshot(), final)
            if running.stop() != 0:
                problems.append(f'first service did not stop cleanly: {running.code}')
            running.close()
            running = None
            running = started(cmd, variables, root)
            problems += ['restart: ' + p for p in snapshot_problems(snapshot(), final)]
            if request('GET', f'/orders/{first["id"]}').json() != first:
                problems.append('restart lost the first order')

            # A directory cannot be opened as a SQLite file; do not depend on uid or chmod.
            path = Path(root) / 'orders.db'
            saved = path.with_suffix('.saved')
            path.rename(saved)
            path.mkdir()
            try:
                request('GET', '/ready', status=503)
                unavailable = request('GET', '/orders', status=503)
                if not isinstance(unavailable.json(), dict) or unavailable.json().get('code') != 'data.unavailable':
                    problems.append(f'wrong unavailable problem: {unavailable}')
            finally:
                path.rmdir()
                saved.rename(path)
            request('GET', '/ready')
            problems += ['restored file: ' + p for p in snapshot_problems(snapshot(), final)]
            if running.stop() != 0:
                problems.append(f'restarted service did not stop cleanly: {running.code}')
    except Exception as exc:
        problems.append(f'{type(exc).__name__}: {exc}')
        if running is not None:
            problems.append(f'alive={running.proc.poll() is None}; output bytes={sum(len(s) for s in running.output())}; '
                            f'last stderr: {running.output()[1][-1500:]}')
    finally:
        if running is not None:
            running.close()
    return problems


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--backend', choices=BACKENDS)
    parser.add_argument('--json', action='store_true')
    args = parser.parse_args()
    spec = json.loads((SERVICE / 'checks.json').read_text(encoding='utf-8'))
    rows = {backend: judge(backend, spec) for backend in ((args.backend,) if args.backend else BACKENDS)}
    for backend, problems in rows.items():
        print(f'{backend}: {"FAIL" if problems else "PASS"}')
        for problem in problems:
            print('  ' + problem)
    if args.json:
        (ROOT / 'build/data-service.json').write_text(json.dumps(rows, indent=2) + '\n', encoding='utf-8', newline='')
    ok = not any(rows.values())
    print(f'data service: {"PASS" if ok else "FAIL"} ({len(rows)} backends; create, refusal, concurrent stock, restart, readiness, external bad row)')
    return 0 if ok else 1


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main())
