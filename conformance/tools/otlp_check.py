#!/usr/bin/env python3
"""Loopback OTLP/HTTP JSON reference collector for v0.5 R1-R4.

Performance workload (declared before measurements, X-149): three warmup then 20
sequential requests, HTTP/1.1 connection per request, one SQLite read, one loopback
HTTP client call, one observed activation, local Python upstream. Report median
and mean wall-clock microseconds per successful request for each backend, endpoint
unset versus always_on. Source SHA256 and runtime/platform accompany the result.
Every subprocess, server loop and wait has a deadline. No external service is used.

With more than one job (`--jobs N`, else the gate's FORTIS_JOBS, else every core) each mode of the interpreter and
the VM runs at once against a collector of its own, its program naming that collector's port; the native program,
whose port is built in, runs its modes one after another against the main collector, beside them. Ports are
normalised in the compared spans, and the report keeps its order.
"""
from __future__ import annotations

import argparse
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)
import parallel  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / 'tests/cases/telemetry/otlp.ft'
MAIL_CORPUS = ROOT / 'tests/cases/telemetry/mail.ft'
FORTISC = ROOT / 'compiler/target/release/fortisc'


def toolchain_version() -> str:
    """compiler/Cargo.toml's workspace version: `fortis --version`, and the resource's `telemetry.sdk.version`."""
    import tomllib
    with open(ROOT / 'compiler' / 'Cargo.toml', 'rb') as f:
        return tomllib.load(f)['workspace']['package']['version']
INCOMING_TRACE = '1234567890abcdef1234567890abcdef'
INCOMING_PARENT = '1234567890abcdef'
TRACEPARENT = f'00-{INCOMING_TRACE}-{INCOMING_PARENT}-01'
BOUNDARY_TRACE, HTTP10_TRACE = '5' * 32, '4' * 32
CANARIES = ('OTLP_PRIVATE_SQL_PARAMETER', 'OTLP_PRIVATE_PATH', 'OTLP_PRIVATE_QUERY',
            'OTLP_PRIVATE_HEADER', 'OTLP_PRIVATE_COOKIE', 'OTLP_PRIVATE_CAPTURE',
            'OTLP_PRIVATE_SECRET', 'OTLP_PRIVATE_INBOUND', 'OTLP_PRIVATE_ORPHAN')
# what the `mail` mode's messages hold, none of which may reach the export (Platform 4.7, 6.6; X-1419)
MAIL_CANARIES = ('OTLP_PRIVATE_RCPT', 'OTLP_PRIVATE_CC', 'OTLP_PRIVATE_SENDER', 'OTLP_PRIVATE_SUBJECT', 'OTLP_PRIVATE_BODY', 'refused@')
MAIL_ATTRIBUTES = {'server.address', 'server.port', 'fortis.mail.recipients', 'fortis.mail.message_id', 'error.type'}
MODES = ('weave', 'names', 'mail', 'off', 'on', 'policy', 'always_off', 'ratio_zero', 'down', 'slow', 'bad_protocol', 'permit-all', 'partial', 'endpoint_query', 'bad_utf8_header', 'bad_utf8_endpoint', 'bad_utf8_sampler')


def privacy_problems(raw):
    return [f'export contains forbidden marker {marker}' for marker in CANARIES if marker.encode() in raw]


def span_problems(spans, policy=False):
    errors = []
    for span in spans:
        for key, size in (('traceId', 32), ('spanId', 16)):
            value = span.get(key)
            if not isinstance(value, str) or not re.fullmatch('[0-9a-f]{' + str(size) + '}', value) or set(value) == {'0'}:
                errors.append(f'invalid {key}')
        for key in ('startTimeUnixNano', 'endTimeUnixNano'):
            value = span.get(key)
            if not isinstance(value, str) or not value.isdecimal():
                errors.append(f'invalid {key}')
        if type(span.get('kind')) is not int:
            errors.append('kind must be an integer enum')
        if 'startTimeUnixNano' in span and 'endTimeUnixNano' in span:
            try:
                if int(span['endTimeUnixNano']) < int(span['startTimeUnixNano']):
                    errors.append('span ends before it starts')
            except (TypeError, ValueError):
                pass
    by_id = {span.get('spanId'): span for span in spans}
    for span in spans:
        parent = by_id.get(span.get('parentSpanId'))
        if parent is not None and span.get('traceId') != parent.get('traceId'):
            errors.append('parent and child have different trace IDs')
        allowed = ({'http.request.method', 'http.route', 'http.response.status_code', 'url.scheme',
                    'network.protocol.version', 'error.type'} if span.get('kind') == 2 else
                   MAIL_ATTRIBUTES if span.get('kind') == 3 and span.get('name') == 'mail send' else
                   {'fortis.schema', 'error.type'} if span.get('kind') == 1 else
                   {'db.system.name', 'db.operation.name', 'db.collection.name'} if any(
                       a.get('key') == 'db.system.name' for a in span.get('attributes', [])) else
                   {'http.request.method', 'server.address', 'server.port', 'url.scheme', 'http.response.status_code', 'error.type'})
        attrs = {a['key']:a['value'] for a in span.get('attributes', [])}
        if 'db.system.name' in attrs and span.get('name','').endswith(' '): errors.append('tableless span has trailing space')
        if attrs.get('db.collection.name') == {'stringValue':''}: errors.append('tableless span has collection attribute')
        for attr in span.get('attributes', []):
            if attr.get('key') not in allowed and not (policy and attr.get('key', '').startswith('observation.')):
                errors.append('unpermitted attribute: ' + str(attr.get('key')))
    return errors


def normalize(spans, ports=()):
    """Map IDs to first-seen ordinals; preserve parent graph and all nontiming fields."""
    ids, traces = {}, {}
    for span in spans:
        traces.setdefault(span['traceId'], len(traces) + 1)
        ids.setdefault(span['spanId'], len(ids) + 1)
    for span in spans:
        if span.get('parentSpanId'):
            ids.setdefault(span['parentSpanId'], len(ids) + 1)
    out = []
    for span in spans:
        item = {k: v for k, v in span.items() if k not in ('startTimeUnixNano', 'endTimeUnixNano')}
        item['traceId'], item['spanId'] = traces[span['traceId']], ids[span['spanId']]
        if item.get('parentSpanId'):
            item['parentSpanId'] = ids[item['parentSpanId']]
        attrs = []
        for attr in item.get('attributes', []):
            attr = dict(attr)
            if attr['key'] == 'server.port' and int(next(iter(attr['value'].values()))) in ports:
                attr['value'] = {'intValue': 'LOOPBACK_PORT'}
            attrs.append(attr)
        item['attributes'] = sorted(attrs, key=lambda x: x['key'])
        out.append(item)
    return out


def request(port, target, headers=None):
    start = time.perf_counter_ns()
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
    try:
        conn.request('GET', target, headers=headers or {})
        response = conn.getresponse()
        body = response.read().decode()
        return response.status, body, (time.perf_counter_ns() - start) / 1000
    finally:
        conn.close()


def raw_request(port, target, version, headers):
    """Keep duplicate fields and protocol spelling intact; the response read has a socket deadline."""
    import socket
    with socket.create_connection(('127.0.0.1', port), timeout=3) as sock:
        lines = [f'GET {target} HTTP/{version}', 'Host: 127.0.0.1', 'Connection: close']
        lines += [f'{key}: {value}' for key, value in headers]
        sock.sendall(('\r\n'.join(lines) + '\r\n\r\n').encode('ascii'))
        sock.shutdown(socket.SHUT_WR)
        response = http.client.HTTPResponse(sock)
        try:
            response.begin()
            return response.status, response.read().decode()
        finally:
            response.close()


class Relay:
    """A loopback SMTP relay for the `mail` mode: it takes every message, and refuses for good any recipient whose
    address starts `refused@`. Each session has a deadline, and the relay stops serving after ten minutes."""

    def __init__(self):
        import socket
        self.sock = socket.socket()
        self.sock.bind(('127.0.0.1', 0))
        self.sock.listen(8)
        self.sock.settimeout(0.1)
        self.port = self.sock.getsockname()[1]
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def serve(self):
        import socket
        deadline = time.monotonic() + 600
        while not self.stop.is_set() and time.monotonic() < deadline:
            try:
                conn, _ = self.sock.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(target=self.session, args=(conn,), daemon=True).start()

    @staticmethod
    def session(conn):
        conn.settimeout(10)
        lines = conn.makefile('rb')

        def say(text):
            conn.sendall(text.encode('ascii') + b'\r\n')
        try:
            say('220 relay.test ESMTP')
            while True:
                line = lines.readline(1024)
                if not line:
                    return
                verb = line.split(b' ', 1)[0].split(b':', 1)[0].strip().upper()
                if verb == b'EHLO':
                    say('250 relay.test')
                elif verb in (b'MAIL', b'RSET'):
                    say('250 2.1.0 ok')
                elif verb == b'RCPT':
                    say('550 5.1.1 no such user' if b'<refused@' in line else '250 2.1.5 ok')
                elif verb == b'DATA':
                    say('354 go ahead')
                    while line and line != b'.\r\n':
                        line = lines.readline(1100)
                    say('250 2.0.0 queued')
                elif verb == b'QUIT':
                    say('221 2.0.0 bye')
                    return
                else:
                    say('502 5.5.2 not here')
        except OSError:
            pass
        finally:
            conn.close()

    def close(self):
        self.stop.set()
        self.thread.join(timeout=2)
        self.sock.close()


class Receiver:
    def __init__(self):
        self.batches, self.raw, self.outbound, self.errors, self.timings = [], [], [], [], []
        self.mode, self.metrics, self.port = 'off', '', None
        self.relay = None                    # the `mail` mode's SMTP relay, started when that mode first needs it
        self.lock = threading.Lock()
        self.stop = threading.Event()
        receiver = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def answer(self, text='ok'):
                data = text.encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                try:
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def do_POST(self):
                raw = self.rfile.read(int(self.headers.get('Content-Length', '0')))
                with receiver.lock:
                    receiver.raw.append(raw)
                    if self.path != ('/v1/traces?x=y' if receiver.mode == 'endpoint_query' else '/v1/traces') or self.headers.get('Content-Type') != 'application/json':
                        receiver.errors.append('wrong collector path or Content-Type')
                    if self.headers.get('x-private') != 'OTLP_PRIVATE_SECRET':
                        receiver.errors.append('configured OTLP header missing')
                    try:
                        receiver.batches.append(json.loads(raw))
                    except ValueError:
                        receiver.errors.append('export is not JSON')
                if receiver.mode == 'slow':
                    receiver.stop.wait(1)
                self.answer('{"partialSuccess":{"rejectedSpans":"1","errorMessage":"OTLP_COLLECTOR_PRIVATE"}}' if receiver.mode == 'partial' else '{}')

            def do_GET(self):
                if self.path.startswith('/drive?'):
                    receiver.port = int(parse_qs(urlsplit(self.path).query)['port'][0])
                    try:
                        receiver.drive()
                        self.answer('driven')
                    except Exception as exc:
                        receiver.errors.append(f'drive failed: {type(exc).__name__}: {exc}')
                        self.answer('drive failed')
                else:
                    with receiver.lock:
                        receiver.outbound.append(dict((k.lower(), v) for k, v in self.headers.items()))
                    self.answer('7')

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.server.daemon_threads = True
        self.server.timeout = 0.1
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def serve(self):
        deadline = time.monotonic() + 600
        while not self.stop.is_set() and time.monotonic() < deadline:
            self.server.handle_request()

    def close(self):
        self.stop.set()
        self.thread.join(timeout=2)
        self.server.server_close()
        if self.relay is not None:
            self.relay.close()

    def relay_port(self):
        if self.relay is None:
            self.relay = Relay()
        return self.relay.port

    def drive(self):
        for i in range(23):
            headers = {'X-Private': 'OTLP_PRIVATE_INBOUND', 'Cookie': 'OTLP_PRIVATE_COOKIE'}
            if i == 0:
                headers.update(traceparent=TRACEPARENT, tracestate='vendor=opaque', baggage='private=OTLP_PRIVATE_HEADER')
            elif i == 1:
                headers['traceparent'] = '00-' + '0' * 32 + '-' + INCOMING_PARENT + '-01'
                headers['tracestate'] = 'private=OTLP_PRIVATE_ORPHAN'
            if i == 0:
                begun = time.perf_counter_ns()
                status, _ = raw_request(self.port, '/work/OTLP_PRIVATE_PATH', '1.1', [*headers.items(), ('tracestate','second=value')])
                elapsed = (time.perf_counter_ns()-begun)/1000
            else:
                status, _, elapsed = request(self.port, '/work/OTLP_PRIVATE_PATH', headers)
            if status != 200:
                raise RuntimeError(f'work returned {status}')
            if i >= 3:
                self.timings.append(elapsed)
        status, _, _ = request(self.port, '/failure')
        if status != 500:
            self.errors.append(f'failure status {status}, expected 500')
        status, _ = raw_request(self.port, '/work/OTLP_PRIVATE_PATH', '1.1', [
            ('Content-Length', '1073741824'), ('X-Request-Id', 'otlp-boundary'),
            ('traceparent', f'00-{BOUNDARY_TRACE}-{INCOMING_PARENT}-01'), ('tracestate', 'boundary=opaque')])
        if status != 413:
            self.errors.append(f'early boundary status {status}, expected 413')
        status, _ = raw_request(self.port, '/health', '1.0', [
            ('X-Request-Id', 'otlp-http10'), ('traceparent', f'00-{HTTP10_TRACE}-{INCOMING_PARENT}-01')])
        if status != 200:
            self.errors.append(f'HTTP/1.0 status {status}, expected 200')
        status, _ = raw_request(self.port, '/health', '1.1', [
            ('X-Request-Id', 'otlp-duplicate'), ('traceparent', TRACEPARENT), ('traceparent', TRACEPARENT),
            ('tracestate', 'private=OTLP_PRIVATE_ORPHAN')])
        if status != 200:
            self.errors.append(f'duplicate traceparent request status {status}, expected 200')
        if self.mode in ('slow', 'down', 'partial'):
            self.stop.wait(5.4)
        _, self.metrics, _ = request(self.port, '/metrics')

    def spans(self):
        return [span for batch in self.batches for resource in batch.get('resourceSpans', [])
                for scope in resource.get('scopeSpans', []) for span in scope.get('spans', [])]


def run_command(command, env, log, seconds=90):
    Path(log).parent.mkdir(parents=True, exist_ok=True)
    with open(log, 'w', encoding='utf-8', newline='') as output:
        try:
            result = subprocess.run([*hostcmd.deadline(str(seconds) + 's'), *command], cwd=ROOT,
                                    env=env, stdout=output, stderr=subprocess.STDOUT, timeout=seconds + 5)
        except subprocess.TimeoutExpired:
            if hostcmd.timeout_tool() is not None:
                raise
            # no `timeout` wrapper on this host (Windows; macOS without coreutils, D-2211): Python's deadline, reported as
            # `timeout` reports its own
            return 124, Path(log).read_text(errors='replace', encoding='utf-8')
    return result.returncode, Path(log).read_text(errors='replace', encoding='utf-8')


def weave_problems(spans):
    """X-1074: one span owns the full weave; hooks nest within it, and only escaping failure is ERROR."""
    errors = []
    outcomes = {"AfterFailure": 2, "BeforeFailure": 2, "BeforeMapped": 0, "MappedBody": 0,
                "NoAspects": 0, "OuterMaps": 0, "RefailingHandler": 2, "SuccessfulHooks": 0, "UnmappedBody": 2}
    expected = {f"main.{prefix}{case}": (status, case.startswith("Before"))
                for prefix in ("function", "State.method") for case, status in outcomes.items()}
    owners = [s for s in spans if s.get("name") in expected]
    if sorted(s['name'] for s in owners) != sorted(expected): errors.append("missing or duplicate outer activation span")
    by_id = {s.get('spanId'): s for s in owners}
    children = {}
    for span in spans:
        name = span.get('name', '')
        if name in expected:
            status, empty = expected[name]
            attrs = {a['key']: a['value'] for a in span.get('attributes', [])}
            if span.get('status', {}).get('code') != status: errors.append(f"{name}: wrong outer status")
            if status == 2 and attrs.get('error.type') != {'stringValue': 'failure'}: errors.append(f"{name}: missing failure class")
            if status == 0 and 'error.type' in attrs: errors.append(f"{name}: mapped failure marked as error")
            fields = {k: v for k, v in attrs.items() if k.startswith('observation.')}
            if fields != ({} if empty else {'observation.value': {'stringValue': '42'}}): errors.append(f"{name}: wrong captured fields")
        elif name in ('main.beforeProbe', 'main.afterProbe', 'main.failureProbe'):
            parent = by_id.get(span.get('parentSpanId'))
            if parent is None:
                errors.append(f"{name}: hook outside outer activation")
                continue
            children.setdefault(parent['name'], []).append(name)
            if not (int(parent['startTimeUnixNano']) <= int(span['startTimeUnixNano']) <=
                    int(span['endTimeUnixNano']) <= int(parent['endTimeUnixNano'])):
                errors.append(f"{name}: hook outside outer duration")
        else: errors.append(f"unexpected weave span {name}")
    counts = {"AfterFailure": 1, "BeforeFailure": 1, "BeforeMapped": 2, "MappedBody": 1,
              "NoAspects": 0, "OuterMaps": 2, "RefailingHandler": 1, "SuccessfulHooks": 2, "UnmappedBody": 1}
    for prefix in ("function", "State.method"):
        for case, count in counts.items():
            name = f"main.{prefix}{case}"
            if len(children.get(name, [])) != count: errors.append(f"{name}: hook span count differs")
    return errors


def mail_problems(spans, relay, code, output):
    """X-1419 (Platform 6.6): a request's send is one CLIENT span `mail send`, child of the request's span; main's has
    no parent; the relay's refusal of main's recipient sets status ERROR and `error.type` `mail.rejected`; each names
    the relay's address and port, its recipients' count and its message ID, and nothing else."""
    errors = []
    if code or 'driven' not in output or 'mail.rejected' not in output:
        errors.append(f'mail program exit {code}; last output: {output[-1500:]}')
    by_id = {s.get('spanId'): s for s in spans}
    sends = [s for s in spans if s.get('name') == 'mail send']
    failed = [s for s in sends if s.get('status', {}).get('code') == 2]
    sent = [s for s in sends if s.get('status', {}).get('code', 0) != 2]
    if len(failed) != 1 or len(sent) != 1:
        return errors + [f'{len(sent)} sent and {len(failed)} refused mail send spans, not one of each']
    attrs = {}
    for name, span, recipients in (('sent', sent[0], '2'), ('refused', failed[0], '1')):
        a = attrs[name] = {x['key']: x['value'] for x in span.get('attributes', [])}
        if span.get('kind') != 3:
            errors.append(f'the {name} mail send span is not CLIENT')
        if a.get('server.address') != {'stringValue': '127.0.0.1'} or a.get('server.port') != {'intValue': str(relay)}:
            errors.append(f"the {name} mail send span does not name the relay's address and port")
        if a.get('fortis.mail.recipients') != {'intValue': recipients}:
            errors.append(f'the {name} mail send span does not count {recipients} recipients')
        if not re.fullmatch(r'[0-9a-f]{32}@shop\.example', a.get('fortis.mail.message_id', {}).get('stringValue', '')):
            errors.append(f'the {name} mail send span lacks its message ID')
    parent = by_id.get(sent[0].get('parentSpanId'), {})
    if parent.get('kind') != 2 or parent.get('name') != 'GET /send' or parent.get('traceId') != sent[0].get('traceId'):
        errors.append("the request's mail send span is not the request span's child")
    if failed[0].get('parentSpanId'):
        errors.append("main's mail send span has a parent")
    if 'error.type' in attrs['sent'] or attrs['refused'].get('error.type') != {'stringValue': 'mail.rejected'}:
        errors.append('only the refused send is ERROR, with error.type mail.rejected')
    return errors


def mail_normalized(spans):
    """The `mail` mode's spans, in a fixed order and with their ports and message IDs blanked, for comparing the
    backends: every port is a loopback listener's, and a server mailer's message IDs are random."""
    def status(span):
        return span.get('status', {}).get('code', 0)
    ordered = sorted(spans, key=lambda span: (span.get('name', ''), span.get('kind', 0), status(span)))
    ports = {int(next(iter(a['value'].values()))) for span in spans for a in span.get('attributes', []) if a.get('key') == 'server.port'}
    out = normalize(ordered, ports)
    for item in out:
        item['attributes'] = [dict(a, value={'stringValue': 'MESSAGE_ID'}) if a['key'] == 'fortis.mail.message_id' else a
                              for a in item['attributes']]
    return out


def judge(backend, mode, command, receiver, root, log):
    receiver.mode = mode
    receiver.batches, receiver.raw, receiver.outbound, receiver.errors, receiver.timings = [], [], [], [], []
    receiver.metrics = ''
    env = {k: v for k, v in os.environ.items() if not k.startswith(('OTEL_', 'FORTIS_TELEMETRY', 'FORTIS_METRICS_FILE'))}
    env.update(FORTIS_DEV_ROOT=str(root), OTEL_SERVICE_NAME='otlp-reference',
               OTEL_EXPORTER_OTLP_HEADERS='x-private=OTLP_PRIVATE_SECRET', OTEL_EXPORTER_OTLP_TIMEOUT='100')
    if mode != 'off':
        port = receiver.server.server_port
        if mode == 'down':
            # Bound but not listening: connection refusal, with no port-reuse race.
            import socket
            closed = socket.socket()
            closed.bind(('127.0.0.1', 0))
            port = closed.getsockname()[1]
        env['OTEL_EXPORTER_OTLP_ENDPOINT'] = f'http://127.0.0.1:{port}'
    env['OTEL_TRACES_SAMPLER'] = 'always_off' if mode == 'always_off' else 'traceidratio' if mode == 'ratio_zero' else 'always_on'
    if mode == 'ratio_zero':
        env['OTEL_TRACES_SAMPLER_ARG'] = '0'
    if mode == 'policy':
        policy = Path(root) / 'policy.txt'
        policy.write_text('fortis-telemetry-policy 1\nchannel ' + str(Path(root) / 'records.jsonl') +
                          '\nkey reference ' + '01' * 32 + '\nproducer ' + '02' * 16 +
                          '\nfield Work 1 hidden redact String\nfield Work 1 hashed hash String\nfield Work 1 visible permit String\n', encoding='utf-8', newline='')
        env['FORTIS_TELEMETRY'] = str(policy)
    if mode == 'weave':
        policy = Path(root) / 'policy.txt'
        policy.write_text('fortis-telemetry-policy 1\nchannel ' + str(Path(root) / 'records.jsonl') +
                          '\nkey reference ' + '01' * 32 + '\nproducer ' + '02' * 16 +
                          '\nfield Seen 1 value permit Int\n', encoding='utf-8', newline='')
        env['FORTIS_TELEMETRY'] = str(policy)
    if mode == 'permit-all': env['FORTIS_TELEMETRY'] = 'permit-all'
    if mode == 'endpoint_query': env['OTEL_EXPORTER_OTLP_ENDPOINT'] += '?x=y'
    if mode.startswith('bad_utf8_'):
        key = {'header':'OTEL_EXPORTER_OTLP_HEADERS', 'endpoint':'OTEL_EXPORTER_OTLP_ENDPOINT', 'sampler':'OTEL_TRACES_SAMPLER'}[mode.removeprefix('bad_utf8_')]
        env[key] += '\udc80'
    if mode == 'bad_protocol':
        env['OTEL_EXPORTER_OTLP_PROTOCOL'] = 'grpc'
    try:
        code, output = run_command(command, env, log)
    finally:
        if mode == 'down':
            closed.close()
    errors = list(receiver.errors)
    if mode == 'bad_protocol' or mode.startswith('bad_utf8_'):
        if code == 0 or 'runtime.bad_telemetry' not in output:
            errors.append(f'unsupported protocol did not fail with runtime.bad_telemetry (exit {code})')
        failures=[]
        for line in output.splitlines():
            try: record=json.loads(line)
            except ValueError: continue
            if record.get('code')=='runtime.bad_telemetry': failures.append(record)
        if failures and failures[0].get('origin',{}).get('function') != 'main': errors.append('startup failure origin is not main')
        return {'errors': errors}
    if code or 'driven' not in output:
        errors.append(f'program exit {code}; last output: {output[-1500:]}')
    spans = receiver.spans()
    for batch in receiver.batches:
        for resource in batch.get('resourceSpans', []):
            values = {a['key']: a['value'] for a in resource.get('resource', {}).get('attributes', [])}
            if values.get('service.name') != {'stringValue': 'otlp-reference'} or values.get('telemetry.sdk.name') != {'stringValue': 'fortis'}:
                errors.append('resource lacks service.name or telemetry.sdk.name')
            for key in ('service.instance.id', 'telemetry.sdk.version'):
                if not values.get(key, {}).get('stringValue'):
                    errors.append('resource lacks ' + key)
            # the toolchain's version, and the package's for a package's program, none for a single file (X-1412)
            if values.get('telemetry.sdk.version') != {'stringValue': toolchain_version()}:
                errors.append(f"telemetry.sdk.version is {values.get('telemetry.sdk.version')!r}, not the toolchain's {toolchain_version()}")
            version = {'stringValue': '0.1.0'} if mode == 'names' else None
            if values.get('service.version') != version:
                errors.append(f"service.version is {values.get('service.version')!r}, not {version!r}")
    if mode == 'weave':
        errors += weave_problems(spans) + span_problems(spans, policy=True)
        return {'errors': errors, 'normalized': normalize(spans)}
    if mode == 'mail':
        errors += mail_problems(spans, receiver.relay_port(), code, output) + span_problems(spans)
        raw = b''.join(receiver.raw)
        errors += [f'export contains a message\'s {marker}' for marker in MAIL_CANARIES if marker.encode() in raw]
        return {'errors': errors, 'normalized': mail_normalized(spans)}
    if mode == 'names':
        names = sorted(s.get('name') for s in spans if s.get('kind') == 1)
        expected = ['trace.names.app.First.visit', 'trace.names.app.Second.visit', 'trace.names.other.visit']
        if names != expected: errors.append(f'qualified INTERNAL names differ: {names!r}')
        errors += span_problems(spans)
        return {'errors': errors, 'normalized': normalize(spans)}
    if receiver.metrics:
        for family in ('db_client_operation_duration_seconds', 'http_client_request_duration_seconds'):
            if f'# TYPE {family} histogram' not in receiver.metrics or f'{family}_count{{' not in receiver.metrics:
                errors.append('operations did not record ' + family)
        if receiver.metrics.find('# TYPE db_client_operation_duration_seconds') > receiver.metrics.find('# TYPE http_client_request_duration_seconds'):
            errors.append('client histogram family precedes database family')
    else:
        errors.append('metrics response missing')
    errors += span_problems(spans, mode == 'policy')
    errors += privacy_problems(b''.join(receiver.raw))
    if 'OTLP_PRIVATE_SECRET' in output:
        errors.append('OTLP secret header leaked to runtime output')
    if mode in ('on', 'policy', 'permit-all', 'partial', 'endpoint_query'):
        if not spans:
            errors.append('collector received no spans')
        parents = [s for s in spans if s.get('traceId') == INCOMING_TRACE and s.get('parentSpanId') == INCOMING_PARENT]
        if len(parents) != 1:
            errors.append('accepted inbound traceparent did not produce exactly one child')
        names = {s.get('name') for s in spans}
        if 'GET /work/{name}' not in names or 'GET /failure' not in names:
            errors.append('server span names omit the route template')
        failed = [s for s in spans if s.get('name') == 'GET /failure']
        if not failed or failed[0].get('status', {}).get('code') != 2 or not any(
                a.get('key') == 'error.type' and a.get('value') == {'stringValue': 'probe.refused'}
                for a in failed[0].get('attributes', [])):
            errors.append('5xx span lacks ERROR status and failure code')
        records = []
        for line in output.splitlines():
            try:
                records.append(json.loads(line))
            except ValueError:
                pass
        for trace_id, status, protocol in ((BOUNDARY_TRACE, 413, '1.1'), (HTTP10_TRACE, 200, '1.0')):
            matched = [s for s in spans if s['traceId'] == trace_id and s.get('kind') == 2]
            if len(matched) != 1:
                errors.append('boundary or HTTP/1.0 request lacks its inherited server span')
            else:
                attrs = {a['key']: a['value'] for a in matched[0].get('attributes', [])}
                if attrs.get('network.protocol.version') != {'stringValue': protocol} or attrs.get('http.response.status_code') != {'intValue': str(status)}:
                    errors.append('boundary or HTTP/1.0 span attributes differ')
                if matched[0].get('parentSpanId') != INCOMING_PARENT:
                    errors.append('boundary or HTTP/1.0 span lost its parent')
        boundary_record = next((r for r in records if r.get('kind') == 'access' and r.get('request') == 'otlp-boundary'), {})
        if boundary_record.get('trace') != BOUNDARY_TRACE or boundary_record.get('status') != 413:
            errors.append('early boundary access record lacks trace correlation')
        duplicate_record = next((r for r in records if r.get('kind') == 'access' and r.get('request') == 'otlp-duplicate'), {})
        duplicate_span = next((s for s in spans if s['traceId'] == duplicate_record.get('trace')), {})
        if not duplicate_span or duplicate_span['traceId'] == INCOMING_TRACE or duplicate_span.get('parentSpanId') or duplicate_span.get('traceState'):
            errors.append('duplicate traceparent did not start a new root without tracestate')
        for record in records:
            if record.get('kind') in ('access', 'log') and record.get('request') and not record.get('trace'):
                errors.append('request record lacks trace correlation')
        if mode == 'policy':
            import hmac
            hashed = 'h1:reference:' + hmac.new(bytes.fromhex('01' * 32),
                b'fortis.telemetry.hash.v1\0String\0OTLP_PRIVATE_CAPTURE', hashlib.sha256).hexdigest()[:32]
            expected = {'observation.hidden': {'stringValue': '[redacted]'},
                        'observation.hashed': {'stringValue': hashed}, 'observation.visible': {'stringValue': 'allowed'}}
            observed = [s for s in spans if s.get('kind') == 1]
            if not observed or any({a['key']: a['value'] for a in s.get('attributes', []) if a['key'].startswith('observation.')} != expected for s in observed):
                errors.append('observed fields differ from canonical policy transformations')
        if not any(s.get('kind') == 1 for s in spans):
            errors.append('observed activation has no internal span')
        if not any(a.get('key') == 'db.system.name' for s in spans for a in s.get('attributes', [])):
            errors.append('data operation has no client span')
        by_id = {s['spanId']: s for s in spans}
        span_ids = set(by_id)
        for headers in receiver.outbound:
            parts = headers.get('traceparent', '').split('-')
            if len(parts) != 4 or parts[2] not in span_ids:
                errors.append('outbound traceparent does not identify its exported client span')
            else:
                client_span = by_id[parts[2]]
                parent = by_id.get(client_span.get('parentSpanId'), {})
                if client_span.get('kind') != 3 or parent.get('name') != 'GET /work/{name}' or client_span['traceId'] != parts[1]:
                    errors.append('outbound client span is not a child of its request span')
            if 'baggage' in headers:
                errors.append('client propagated baggage')
        for span in spans:
            if span.get('kind') == 1 or any(a['key'] == 'db.system.name' for a in span.get('attributes', [])):
                parent, seen = by_id.get(span.get('parentSpanId'), {}), set()
                # a readiness check's connection is a child of its REACHABLE span: the request span is above them
                while parent.get('kind') == 3 and parent.get('parentSpanId') in by_id and parent['spanId'] not in seen:
                    seen.add(parent['spanId'])
                    parent = by_id[parent['parentSpanId']]
                # a scrape evaluates the readiness checks for service_ready, which reach the database (X-1412)
                if parent.get('name') not in ('GET /work/{name}', 'GET /metrics'):
                    errors.append('database or observed span is not a child of its request span')
        if not receiver.outbound or receiver.outbound[0].get('tracestate') != 'vendor=opaque,second=value':
            errors.append('accepted tracestate was not carried unchanged')
    elif mode in ('off', 'always_off', 'ratio_zero') and spans:
        errors.append(f'{mode} exported spans')
    if mode == 'off':
        if any('traceparent' in h for h in receiver.outbound):
            errors.append('tracing off sent traceparent')
        if any('"trace"' in line for line in output.splitlines()):
            errors.append('tracing off added a trace key')
        if 'telemetry_spans_dropped_total' in receiver.metrics:
            errors.append('tracing off exposed dropped counter')
    if 'OTLP_COLLECTOR_PRIVATE' in output: errors.append('collector message leaked')
    if mode == 'partial':
        matched = re.search(r'^telemetry_spans_dropped_total (\d+)$', receiver.metrics, re.M)
        if not matched or int(matched[1]) != 1: errors.append('partial rejection was not counted exactly once')
    if mode in ('down', 'slow'):
        matched = re.search(r'^telemetry_spans_dropped_total (\d+)$', receiver.metrics, re.M)
        if not matched or int(matched[1]) == 0:
            errors.append('failed export did not count dropped spans')
        if receiver.timings and max(receiver.timings) > 2_000_000:
            errors.append('collector failure delayed a request more than two seconds')
    return {'errors': errors, 'span_count': len(spans), 'normalized': normalize(spans, (receiver.server.server_port, receiver.port)),
            'mean_us': statistics.mean(receiver.timings) if receiver.timings else None,
            'median_us': statistics.median(receiver.timings) if receiver.timings else None}


# a native build's deadline: a cold build of the HTTP and data runtime included (D-2188)
BUILD_SECONDS = 1200


def write_source(path, receiver):
    """The corpus program, naming `receiver`'s port as its upstream."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(CORPUS.read_text(encoding='utf-8').replace('OTLP_UPSTREAM_PORT', str(receiver.server.server_port)), encoding='utf-8', newline='')


def ordinary_command(backend, source, build):
    """How a backend runs the corpus program: the native one builds it first."""
    if backend == 'interpreter':
        return [*hostcmd.command(ROOT / 'bin/fortis'), 'run', '--format', 'json', str(source)]
    if backend == 'vm':
        return [str(FORTISC), 'vm', '--stdout', str(source)]
    executable = build / 'probe'
    # the first native build of a run compiles the HTTP and data runtime from cold, which takes minutes on
    # a two-vCPU CI runner; 120 s was enough only where it was already built (D-2188)
    code, output = run_command([str(FORTISC), 'build', '--out', str(executable), str(source)], os.environ.copy(), build / 'build.log', BUILD_SECONDS)
    if code:
        raise RuntimeError(f'native build exit {code}: {output[-1500:]}')
    return [str(executable)]


def mail_command(backend, receiver, build):
    """The `mail` mode's command: its program, naming `receiver`'s SMTP relay (natively, built)."""
    source = build / f'{backend}-mail' / 'mail.ft'
    source.parent.mkdir(parents=True, exist_ok=True)
    source.write_text(MAIL_CORPUS.read_text(encoding='utf-8').replace('relay: Int<1..65535> = 2525', f'relay: Int<1..65535> = {receiver.relay_port()}'),
                      encoding='utf-8', newline='')
    if backend == 'interpreter':
        return [*hostcmd.command(ROOT / 'bin/fortis'), 'run', '--format', 'json', str(source)]
    if backend == 'vm':
        return [str(FORTISC), 'vm', '--stdout', str(source)]
    executable = build / 'mail'
    code, output = run_command([str(FORTISC), 'build', '--out', str(executable), str(source)], os.environ.copy(), build / 'mail-build.log', BUILD_SECONDS)
    if code:
        raise RuntimeError(f'mail build exit {code}: {output[-1500:]}')
    return [str(executable)]


def mode_command(backend, mode, ordinary, build, receiver=None):
    """A mode's command: the corpus program's, or for `names`, `weave` and `mail` their own program (natively, built)."""
    if mode == 'mail':
        return mail_command(backend, receiver, build)
    if mode not in ('names', 'weave'):
        return ordinary
    names = ROOT / ('tests/cases/telemetry/names' if mode == 'names' else 'tests/cases/telemetry/weave.ft')
    if backend == 'interpreter':
        return [*hostcmd.command(ROOT / 'bin/fortis'), 'run', '--format', 'json', str(names)]
    if backend == 'vm':
        return [str(FORTISC), 'vm', '--stdout', str(names)]
    executable = build / mode
    code, output = run_command([*hostcmd.command(ROOT / 'bin/fortis'), 'build', '--out', str(executable), str(names)], os.environ.copy(), build / f'{mode}-build.log', BUILD_SECONDS)
    if code:
        raise RuntimeError(f'names build exit {code}: {output[-1500:]}')
    return [str(executable)]


def mode_line(backend, mode, row):
    return f'{backend} {mode}: ' + ('FAIL ' + '; '.join(row['errors']) if row['errors'] else 'PASS')


def run_modes(backend, modes, receiver, source, build, show=None):
    """A backend's modes, one after another, against one collector: {mode: row}. `show(line)` as each ends."""
    ordinary = ordinary_command(backend, source, build)
    rows = {}
    for mode in modes:
        command = mode_command(backend, mode, ordinary, build, receiver)
        with tempfile.TemporaryDirectory(prefix='fortis-otlp-') as root:
            rows[mode] = judge(backend, mode, command, receiver, root, build / f'{backend}-{mode}.log')
        if show:
            show(mode_line(backend, mode, rows[mode]))
    return rows


def own_collector(backend, mode, build):
    """One mode of the interpreter or the VM against a collector of its own, the program naming that collector's
    port in a source of its own (build/otlp/BACKEND-MODE/otlp.ft): so the modes run at once. The native program has
    its port built in, so its modes run one after another against the main collector (run_modes)."""
    receiver = Receiver()
    try:
        source = build / f'{backend}-{mode}' / 'otlp.ft'
        write_source(source, receiver)
        return run_modes(backend, [mode], receiver, source, build)[mode]
    finally:
        receiver.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--backend', choices=('interpreter', 'vm', 'native'))
    parser.add_argument('--mode', choices=MODES)
    parser.add_argument('--json', action='store_true')
    parser.add_argument('--jobs', help="runs at once (default: the gate's FORTIS_JOBS, else every core)")
    args = parser.parse_args()
    jobs = parallel.jobs(['--jobs', args.jobs] if args.jobs else [])
    build = ROOT / 'build/otlp'
    build.mkdir(parents=True, exist_ok=True)
    report = {'source_sha256': hashlib.sha256(CORPUS.read_bytes()).hexdigest(), 'platform': platform.platform(),
              'python': platform.python_version(), 'workload': '3 warmup + 20 sequential; connection per request; SQLite read + loopback client + observe', 'backends': {}}
    backends = (args.backend,) if args.backend else ('interpreter', 'vm', 'native')
    modes = (args.mode,) if args.mode else MODES
    receiver = Receiver()
    started = time.monotonic()
    try:
        source = build / 'otlp.ft'
        write_source(source, receiver)
        if jobs <= 1:
            for backend in backends:
                report['backends'][backend] = run_modes(backend, modes, receiver, source, build, lambda line: print(line, flush=True))
                print_added(backend, report['backends'][backend])
        else:
            # the native modes one after another against this collector (started first: the longest), and every
            # mode of the interpreter and the VM at once, each against its own; printed in the order above
            tasks = ([lambda: run_modes('native', modes, receiver, source, build)] if 'native' in backends else []) + \
                [lambda b=b, m=m: own_collector(b, m, build) for b in backends if b != 'native' for m in modes]
            done = iter(parallel.run_all(lambda task: task(), tasks, jobs))
            native = next(done) if 'native' in backends else None
            for backend in backends:
                rows = native if backend == 'native' else {mode: next(done) for mode in modes}
                report['backends'][backend] = rows
                for mode in modes:
                    print(mode_line(backend, mode, rows[mode]), flush=True)
                print_added(backend, rows)
        comparisons = [rows['on']['normalized'] for rows in report['backends'].values() if 'on' in rows]
        if comparisons and any(item != comparisons[0] for item in comparisons[1:]):
            report['comparison_error'] = 'normalized exported spans differ between backends'
        mailed = [rows['mail']['normalized'] for rows in report['backends'].values() if 'mail' in rows and 'normalized' in rows['mail']]
        if mailed and any(item != mailed[0] for item in mailed[1:]):
            report.setdefault('comparison_error', 'normalized exported mail spans differ between backends')
    finally:
        receiver.close()
    report['elapsed_seconds'] = time.monotonic() - started
    (build / 'report.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8', newline='')
    failed = report.get('comparison_error') or any(row['errors'] for rows in report['backends'].values() for row in rows.values())
    print(f'otlp: {"FAIL" if failed else "PASS"} (loopback JSON, privacy, propagation, sampling, outage, latency)')
    return int(bool(failed))


def print_added(backend, rows):
    if 'on' in rows and 'off' in rows and rows['on'].get('mean_us') and rows['off'].get('mean_us'):
        print(f"{backend}: off {rows['off']['mean_us']:.1f} us/request; on {rows['on']['mean_us']:.1f} us/request; added {rows['on']['mean_us'] - rows['off']['mean_us']:.1f} us/request", flush=True)


if __name__ == '__main__':
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main())
