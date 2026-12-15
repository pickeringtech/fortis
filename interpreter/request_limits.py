"""Request ceilings, token buckets and trusted peers (Platform 4.1; X-1041 to X-1043)."""
from collections import OrderedDict
from contextlib import contextmanager
from dataclasses import dataclass
import ipaddress
import threading
import time

LOCAL = threading.local()

@dataclass(frozen=True)
class Rate:
    requests: int
    per_ns: int

@dataclass(frozen=True)
class Limits:
    body_bytes: int | None = None
    timeout_ns: int | None = None
    rate: Rate | None = None
    file_bytes: int | None = None      # an upload form's largest file (Platform 4.2, Uploads; X-1408)

    def valid(self):
        return (self.timeout_ns is None or self.timeout_ns > 0) and (self.rate is None or self.rate.requests > 0 and self.rate.per_ns > 0)

class Buckets:
    def __init__(self, capacity=10000):
        self.capacity = capacity
        self.keys = OrderedDict()
        self.lock = threading.Lock()

    def take(self, key, rates, now):
        """Test both ceilings atomically; a refusal spends no tokens. Time is monotonic nanoseconds."""
        with self.lock:
            old = self.keys.pop(key, None)
            values = []
            retry = 0
            for i, rate in enumerate(rates):
                tokens, then = old[i] if old is not None else (rate.requests * rate.per_ns, now)
                tokens = min(rate.requests * rate.per_ns, tokens + max(0, now - then) * rate.requests)
                if tokens < rate.per_ns:
                    retry = max(retry, (rate.per_ns - tokens + rate.requests * 1000000000 - 1) // (rate.requests * 1000000000))
                values.append((tokens, now))
            self.keys[key] = [(n if retry else n-r.per_ns, t) for (n,t),r in zip(values,rates)]
            if len(self.keys) > self.capacity: self.keys.popitem(last=False)
            return retry


def proxies(values):
    blocks = []
    for value in values:
        address, prefix = value.split('/')
        if '%' in address or not prefix.isascii() or not prefix.isdigit(): raise ValueError('expected CIDR')
        blocks.append(ipaddress.ip_network((ipaddress.ip_address(address), int(prefix)), strict=False))
    return blocks


def canonical(address):
    return address.ipv4_mapped or address if isinstance(address, ipaddress.IPv6Address) else address


def address_text(address):
    return str(canonical(address))


def forwarded(peer, secure, headers, blocks):
    def parsed(text):
        if '%' in text: raise ValueError('scoped address is not a forwarded IP')
        try: return canonical(ipaddress.ip_address(text))
        except ValueError:
            host, sep, port = text.rpartition(':')
            if not sep or not port.isascii() or not port.isdigit() or int(port) > 65535:
                raise ValueError('invalid forwarded address')
            if host.startswith('[') and host.endswith(']'):
                return canonical(ipaddress.IPv6Address(host[1:-1]))
            return ipaddress.IPv4Address(host)
    address = canonical(ipaddress.ip_address(peer.split('%', 1)[0]))
    trusted = lambda a: any(a.version == b.version and a in b for b in blocks)
    if not trusted(address): return address_text(address), secure, False
    xff = [v for k,v in headers if k.lower() == 'x-forwarded-for']
    malformed = False
    for value in reversed(','.join(xff).split(',')) if xff else []:
        try: hop = parsed(value.strip())
        except ValueError:
            malformed = True
            break
        if not trusted(hop):
            address = hop
            break
    proto = [v for k,v in headers if k.lower() == 'x-forwarded-proto']
    if len(proto) == 1 and proto[0] in ('http', 'https'): secure = proto[0] == 'https'
    return address_text(address), secure, malformed


def address_key(address):
    try:
        a = canonical(ipaddress.ip_address(address))
        return str(ipaddress.ip_network(f'{a}/64', strict=False)) if a.version == 6 else str(a)
    except ValueError:
        return address


def remaining_ns():
    deadline = getattr(LOCAL, 'deadline', None)
    return None if deadline is None else max(0, deadline-time.monotonic_ns())


@contextmanager
def activate(deadline):
    old = getattr(LOCAL, 'deadline', None)
    LOCAL.deadline = deadline
    try: yield
    finally: LOCAL.deadline = old


def effective(route, server):
    def smaller(a,b): return b if a is None else a if b is None else min(a,b)
    return Limits(smaller(route.body_bytes, server.body_bytes), smaller(route.timeout_ns, server.timeout_ns), None, smaller(route.file_bytes, server.file_bytes)), [r for r in (route.rate, server.rate) if r is not None]


def from_value(value):
    from interpreter.values import Instance
    fields = value.fields if isinstance(value, Instance) else value if isinstance(value, dict) else {}
    rate = fields.get('rate')
    rf = rate.fields if isinstance(rate, Instance) else rate if isinstance(rate, dict) else {}
    timeout = fields.get('timeout')
    return Limits(fields.get('bodyBytes'), timeout.ns if timeout is not None else None,
                  Rate(rf['requests'], rf['per'].ns) if rf else None, fields.get('fileBytes'))
