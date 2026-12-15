"""Bounded, best-effort OTLP/HTTP JSON tracing (Platform 6.6, v0.5 R1/R2).

Only instrumentation supplies attributes. Observation attributes must come from the
telemetry adapter's permitted record. Export never runs on a request's thread.
"""
from __future__ import annotations

from collections import deque
from contextlib import contextmanager
from dataclasses import dataclass, field
import json
import math
import os
import re
import secrets
import threading
import time
from urllib.parse import unquote, urlsplit, urlunsplit

from interpreter import metrics

BAD_TELEMETRY = 'runtime.bad_telemetry'
LOCAL = threading.local()
_processor = None
_PROCESSOR_LOCK = threading.Lock()
_SAMPLERS = ('always_on', 'always_off', 'traceidratio', 'parentbased_always_on',
             'parentbased_always_off', 'parentbased_traceidratio')


class BadTelemetry(Exception):
    def __init__(self):
        super().__init__(BAD_TELEMETRY)


def tracestate(value):
    if not value or len(value) > 512: return ''
    members = [member for member in value.split(',') if member.strip(' \t')]
    keys = set()
    for member in members:
        key, sep, val = member.strip(' \t').partition('=')
        simple = r'[a-z][a-z0-9_*/-]{0,255}'
        multi = r'[a-z0-9][a-z0-9_*/-]{0,240}@[a-z][a-z0-9_*/-]{0,13}'
        if not sep or re.fullmatch(f'(?:{simple}|{multi})',key) is None or key in keys:
            return ''
        if not 1 <= len(val) <= 256 or any(not (' ' <= c <= '~') or c in ',=' for c in val):
            return ''
        keys.add(key)
    return ','.join(members[:32])


@dataclass(frozen=True)
class Context:
    trace: str
    span: str
    sampled: bool
    state: str = ''

    @staticmethod
    def parse(value, state=''):
        if not re.fullmatch(r'00-[0-9a-f]{32}-[0-9a-f]{16}-[0-9a-f]{2}', value):
            return None
        _, trace, span, flags = value.split('-')
        if int(trace,16) == 0 or int(span,16) == 0:
            return None
        return Context(trace,span,bool(int(flags,16)&1),tracestate(state))

    def headers(self):
        out = [('traceparent',f'00-{self.trace}-{self.span}-{"01" if self.sampled else "00"}')]
        if self.state:
            out.append(('tracestate',self.state))
        return out


@dataclass(repr=False)
class Config:
    endpoint: str
    headers: list = field(repr=False)
    timeout: float
    service: str
    sampler: str
    ratio: float
    version: str = None              # the package's `version:`, the resource's `service.version` (X-1412)

    @staticmethod
    def read(service, env=None):
        env = os.environ if env is None else env
        for key in ('OTEL_SDK_DISABLED', 'OTEL_EXPORTER_OTLP_TRACES_PROTOCOL', 'OTEL_EXPORTER_OTLP_PROTOCOL',
                    'OTEL_EXPORTER_OTLP_TRACES_ENDPOINT', 'OTEL_EXPORTER_OTLP_ENDPOINT', 'OTEL_EXPORTER_OTLP_TRACES_HEADERS',
                    'OTEL_EXPORTER_OTLP_HEADERS', 'OTEL_EXPORTER_OTLP_TIMEOUT', 'OTEL_TRACES_SAMPLER',
                    'OTEL_TRACES_SAMPLER_ARG', 'OTEL_SERVICE_NAME'):
            try: env.get(key, '').encode('utf-8')
            except UnicodeError: raise BadTelemetry() from None
        if env.get('OTEL_SDK_DISABLED','').lower() == 'true':
            return None
        protocol = env.get('OTEL_EXPORTER_OTLP_TRACES_PROTOCOL') or env.get('OTEL_EXPORTER_OTLP_PROTOCOL') or 'http/json'
        if protocol != 'http/json':
            raise BadTelemetry()
        endpoint = env.get('OTEL_EXPORTER_OTLP_TRACES_ENDPOINT')
        if not endpoint:
            base = env.get('OTEL_EXPORTER_OTLP_ENDPOINT')
            if not base:
                return None
            try:
                parts = urlsplit(base)
                endpoint = urlunsplit(parts._replace(path=parts.path.rstrip('/') + '/v1/traces'))
            except ValueError: raise BadTelemetry() from None
        from interpreter.http_client import parse_url, valid_headers
        def number(value):
            # Rust's f64 parser accepts ASCII decimal syntax, without Python's underscores or whitespace.
            if re.fullmatch(r'[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?', value) is None:
                raise ValueError()
            return float(value)
        try:
            parse_url(endpoint)
            raw = env.get('OTEL_EXPORTER_OTLP_TRACES_HEADERS') or env.get('OTEL_EXPORTER_OTLP_HEADERS','')
            headers = []
            for pair in raw.split(',') if raw else []:
                key, sep, value = pair.partition('=')
                if not sep or re.search(r"%(?![0-9a-fA-F]{2})",value): raise ValueError()
                headers.append((key.strip(),unquote(value.strip())))
            if not valid_headers(headers) or any(k.lower() in ('host','content-length','transfer-encoding','connection','content-type') for k,_ in headers): raise ValueError()
            nanos = number(env.get('OTEL_EXPORTER_OTLP_TIMEOUT') or '10000') * 1_000_000
            if not math.isfinite(nanos) or nanos < 1 or nanos >= (1 << 63): raise ValueError()
            timeout = int(nanos) / 1_000_000_000
            sampler = env.get('OTEL_TRACES_SAMPLER') or 'parentbased_always_on'
            if sampler not in _SAMPLERS: raise ValueError()
            ratio = number(env.get('OTEL_TRACES_SAMPLER_ARG') or '1') if sampler.endswith('traceidratio') else 1.0
            if not math.isfinite(ratio) or not 0 <= ratio <= 1: raise ValueError()
        except Exception:
            # Neither a URL, a header name nor a header value is diagnostic material.
            raise BadTelemetry() from None
        return Config(endpoint,headers,timeout,env.get('OTEL_SERVICE_NAME') or service,sampler,ratio)

    def sample(self, trace, parent):
        if self.sampler.startswith('parentbased_') and parent is not None:
            return parent.sampled
        base = self.sampler.removeprefix('parentbased_')
        if base == 'always_on': return True
        if base == 'always_off': return False
        # The same unsigned low 63 bits and threshold on both runtimes.
        return (int(trace[-16:],16) & ((1<<63)-1)) < int(self.ratio * (1<<63))


def any_value(value):
    return {'intValue':str(value)} if type(value) is int else {'stringValue':str(value)}


def attributes(values):
    return [{'key':k,'value':any_value(v)} for k,v in values.items()]


def rejected_spans(body, count):
    def invalid_constant(_):
        raise ValueError('not JSON')
    try:
        # Keep integer tokens as text: converting a collector's unbounded count is unnecessary.
        value = json.loads(body, parse_int=str, parse_constant=invalid_constant)['partialSuccess']['rejectedSpans']
        if type(value) is not str or re.fullmatch(r'[0-9]+', value) is None:
            return 0
        digits = value.lstrip('0') or '0'
        return count if len(digits) > len(str(count)) else min(count, int(digits))
    except (ValueError, TypeError, KeyError, RecursionError): return 0


class Processor:
    def __init__(self, config, sender=None):
        self.config = config
        self.queue = deque()
        self.condition = threading.Condition()
        self.accepting = True
        self.deadline = None
        self.dropped = 0
        self.inflight = 0
        self.inflight_counted = False
        self.hosts = 1
        self.submitted = 0
        self.completed = 0
        self.force_until = 0
        self.registry = metrics.REGISTRY
        self.sender = sender or self.send
        self.thread = threading.Thread(target=self.run,daemon=True,name='fortis-otlp')
        self.thread.start()

    def drop(self, count):
        self.dropped += count
        self.registry.spans_dropped(count)

    def submit(self, span):
        with self.condition:
            if not self.accepting or len(self.queue) >= 2048:
                self.drop(1)
                return
            self.submitted += 1
            self.queue.append(span)
            if len(self.queue) >= 512: self.condition.notify()

    def send(self, body, timeout):
        from interpreter import http_client
        with suppress():
            status, _, response = http_client.request(http_client.Settings(timeout_ns=int(timeout*1e9),max_redirects=0),
                'POST',self.config.endpoint,[*self.config.headers,('Content-Type','application/json')],body)
        if not 200 <= status < 300: raise ValueError()
        return response

    def encode(self, spans):
        from interpreter.telemetry import producer_identity
        resource = {'service.name':self.config.service}
        if self.config.version:
            resource['service.version'] = self.config.version
        resource.update({'service.instance.id':producer_identity(),'telemetry.sdk.name':'fortis','telemetry.sdk.version':sdk_version()})
        return json.dumps({'resourceSpans':[{'resource':{'attributes':attributes(resource)},
            'scopeSpans':[{'scope':{'name':'fortis'},'spans':spans}]}]},separators=(',',':'))

    def run(self):
        wake = time.monotonic()+5
        while True:
            with self.condition:
                while self.accepting and self.completed >= self.force_until and len(self.queue)<512 and time.monotonic()<wake:
                    self.condition.wait(max(0,wake-time.monotonic()))
                if not self.accepting and not self.queue: return
                if self.deadline is not None and time.monotonic() >= self.deadline:
                    self.drop(len(self.queue)); self.queue.clear(); return
                batch = [self.queue.popleft() for _ in range(min(512,len(self.queue)))]
                self.inflight = len(batch)
                self.inflight_counted = False
                timeout = self.config.timeout
                if self.deadline is not None: timeout=min(timeout,max(.001,self.deadline-time.monotonic()))
            if batch:
                try:
                    response = self.sender(self.encode(batch),timeout)
                    rejected = rejected_spans(response, len(batch))
                    with self.condition:
                        if not self.inflight_counted:
                            self.inflight_counted = True
                            self.drop(rejected)
                except Exception:
                    with self.condition:
                        if not self.inflight_counted:
                            self.inflight_counted = True
                            self.drop(len(batch))
            with self.condition:
                self.completed += self.inflight
                self.inflight=0
                self.condition.notify_all()
            wake=time.monotonic()+5

    def force_flush(self, seconds):
        """Flush the current queue without shutting down another live head's exporter."""
        deadline=time.monotonic()+max(0,seconds)
        with self.condition:
            target=self.submitted
            self.force_until=max(self.force_until,target)
            self.condition.notify_all()
            while self.completed < target and self.accepting and time.monotonic() < deadline:
                self.condition.wait(max(0,deadline-time.monotonic()))
        # On timeout the surviving host still owns the pending spans and their normal export deadline.

    def flush(self, seconds):
        deadline=time.monotonic()+max(0,seconds)
        with self.condition:
            self.accepting=False
            self.deadline=deadline
            self.condition.notify_all()
        self.thread.join(max(0,deadline-time.monotonic()))
        with self.condition:
            if self.thread.is_alive():
                self.drop(len(self.queue) + (0 if self.inflight_counted else self.inflight))
                self.queue.clear()
                self.inflight_counted = True


def sdk_version() -> str:
    """The toolchain's version, the resource's `telemetry.sdk.version` (Platform 6.6; X-1412): compiler/Cargo.toml's
    workspace version, which `fortis --version` prints and fortis-runtime's SDK_VERSION is."""
    if not _SDK_VERSION:
        import tomllib
        with open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "compiler", "Cargo.toml"), "rb") as f:
            _SDK_VERSION.append(tomllib.load(f)["workspace"]["package"]["version"])
    return _SDK_VERSION[0]


_SDK_VERSION: list = []


def configure(service, version=None):
    """Acquire one head reference, balanced by flush on stop or failed start. `version` is the package's `version:`,
    the resource's `service.version`; a program that is a single file has none (X-1412)."""
    global _processor
    config=Config.read(service)
    if config is not None and version:
        config.version = version
    with _PROCESSOR_LOCK:
        if _processor is not None and _processor.accepting:
            _processor.hosts += 1
            return
        _processor = Processor(config) if config else None
        metrics.REGISTRY.set_tracing(config is not None)


def flush(seconds):
    """Release one head, closing the worker only after the final head stops."""
    global _processor
    with _PROCESSOR_LOCK:
        processor=_processor
        if processor is None: return
        processor.hosts=max(0,processor.hosts-1)
        last=processor.hosts == 0
        if last: _processor=None
    if last: processor.flush(seconds)
    else: processor.force_flush(seconds)


def suppressed():
    return getattr(LOCAL,'suppressed',False)


@contextmanager
def suppress():
    old=suppressed(); LOCAL.suppressed=True
    try: yield
    finally: LOCAL.suppressed=old


def capture():
    return getattr(LOCAL,'context',None)


@contextmanager
def activate(context):
    old=capture(); LOCAL.context=context
    try: yield
    finally: LOCAL.context=old


def current_trace():
    ctx=capture()
    return ctx.trace if ctx is not None else None


def random_id(size):
    # W3C IDs exclude zero even if the operating system happens to draw it.
    while True:
        value = secrets.token_hex(size)
        if int(value,16): return value


class Span:
    def __init__(self, processor, name, kind, attrs, parent):
        self.processor=processor
        trace=parent.trace if parent else random_id(16)
        self.context=Context(trace,random_id(8),processor.config.sample(trace,parent),parent.state if parent else '')
        self.parent=parent.span if parent else ''
        self.previous=capture()
        LOCAL.context=self.context
        self.name,self.kind,self.attrs=name,kind,dict(attrs)
        self.start=time.time_ns()
        self.monotonic=time.monotonic_ns()
        self.done=False
        self.status=0

    def headers(self): return self.context.headers()

    def error(self,code):
        self.status=2
        self.attrs['error.type']=code

    def finish(self, permitted=None):
        if self.done: return
        self.done=True
        LOCAL.context=self.previous
        if not self.context.sampled: return
        if permitted:
            self.attrs.update(('observation.'+k,v) for k,v in permitted.items())
        span={'traceId':self.context.trace,'spanId':self.context.span,'name':self.name,'kind':self.kind,
              'startTimeUnixNano':str(self.start),'endTimeUnixNano':str(self.start+max(0,time.monotonic_ns()-self.monotonic)),
              'attributes':attributes(self.attrs),'status':{'code':self.status}}
        if self.parent: span['parentSpanId']=self.parent
        if self.context.state: span['traceState']=self.context.state
        self.processor.submit(span)


def start(name, kind, attrs, incoming=None):
    processor=_processor
    if processor is None or not processor.accepting or suppressed(): return None
    return Span(processor,name,kind,attrs,incoming if incoming is not None else capture())


def finish(span, permitted=None):
    if span is not None: span.finish(permitted)


def server_span(method, route, secure, headers):
    parents=[v for k,v in headers if k.lower()=='traceparent']
    parent=Context.parse(parents[0],','.join(v for k,v in headers if k.lower() == 'tracestate')) if len(parents)==1 else None
    return start(f'{method if method in metrics.METHODS else "_OTHER"} {route}',2,
        {'http.request.method':method if method in metrics.METHODS else '_OTHER','http.route':route,
         'url.scheme':'https' if secure else 'http','network.protocol.version':'1.1'},parent)
