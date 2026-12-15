"""The interpreter's HTTP client on Python's standard library (`fortis.http.client`; Platform 4.6, 8.3; v0.3 R6, R13;
X-932, X-940).

One request is one HTTP/1.1 exchange, over TLS for `https`, and the call waits for the whole response. The VM and
native code keep a connection for later requests to the same origin (fortis-runtime's pool.rs; Platform 4.6.1,
X-1420); the interpreter writes the same request bytes, with no `Connection` header unless the client keeps no idle
connection (`withIdleTimeout` zero or less: `Connection: close`), and closes each connection after its response, so it
agrees with them in results, not in reuse. fortis-runtime's client.rs is the same algorithm for the VM and native
code: both write the same bytes and read a response by the same rules, which tests/cases/http/client.json checks in
both languages against one scripted server (tests/python/http_kit/scripted_server.py).

The order of checks, so that every backend names the same failure:
1. the request as written: a method that is an HTTP token, a target of visible ASCII that is an absolute `http` or
   `https` URL without user information (or a path starting with `/` on a client with a base), headers whose names
   are tokens and whose values are visible ASCII, spaces and tabs, none of them one the client writes itself
   (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`): otherwise `http.bad_request`, before anything is
   sent; a response's header values are read as ISO-8859-1, byte for character;
2. the host, before any lookup, for a redirect's host too: one outside the list of a `Network` narrowed by
   `allowHosts` is `network.not_allowed` (egress.py, X-1359); a test's `Network` reaches loopback only (`localhost`,
   names ending in `.localhost`, 127.0.0.0/8, `::1`), so any other host is `network.unreachable`;
3. the exchange, within one deadline for the whole call, redirects included (`http.timeout` when it passes): a
   connection (connect.py: the lookup on a helper thread within the deadline, the `Network`'s rules on the addresses,
   `network.not_allowed` when they leave none, and happy eyeballs; `network.unreachable` when no address answers or
   the host has none; X-1420), TLS for `https` with the certificate verified for the
   host against the system's authorities and the client's own (`http.untrusted_certificate`; any other failure to
   agree a secure connection is `http.tls`), the request, then the response: a status line and at most 100 header
   lines within 64 KiB (`http.bad_response` otherwise), interim 1xx responses skipped, and a body by
   `Content-Length`, chunked, or to the end of the connection, of at most the client's limit (`http.too_large`); a
   connection that is reset, or whose TLS fails (a record that does not authenticate, an alert), is
   `http.bad_response` wherever it happens, and so is a body read to the end of a TLS connection that ends without
   the server's `close_notify`, which an attacker could have cut short (D-3130);
4. a redirect (301, 302, 303, 307 or 308 with a `Location`) is followed while the client's limit allows, which with
   a limit of 0 means never (the redirect is the response) and past a positive one is `http.too_many_redirects`;
   303, and 301 or 302 after a POST, continue as GET without a body; an `https` request redirected to `http` is
   `http.insecure_redirect`; a redirect to another origin drops `Authorization`, `Cookie` and
   `Proxy-Authorization`;
5. the final body is UTF-8 text (`http.bad_body` otherwise)."""
from __future__ import annotations

import ipaddress
import re
import socket
import ssl
import time
from dataclasses import dataclass, field, replace
from typing import List, Optional, Tuple

from interpreter import connect, egress

BAD_REQUEST = "http.bad_request"
UNREACHABLE = "network.unreachable"
TIMEOUT = "http.timeout"
UNTRUSTED = "http.untrusted_certificate"
TLS = "http.tls"
TOO_LARGE = "http.too_large"
TOO_MANY_REDIRECTS = "http.too_many_redirects"
INSECURE_REDIRECT = "http.insecure_redirect"
BAD_RESPONSE = "http.bad_response"
BAD_BODY = "http.bad_body"
BAD_CERTIFICATE = "http.bad_certificate"

LOOPBACK = "127.0.0.1"
JSON = "application/json"
TOKEN = re.compile(r"[!#$%&'*+\-.^_`|~0-9A-Za-z]+")       # RFC 9110 5.6.2
# Platform 8.3's defaults (X-940): the whole exchange, a body, redirects followed
DEFAULT_TIMEOUT_NS = 30 * 10**9
DEFAULT_MAX_BODY = 8 * 1024 * 1024
DEFAULT_MAX_REDIRECTS = 5
# the connections a client keeps (Platform 4.6.1; X-1420): at most this many open to an origin, idle for at most this long
DEFAULT_MAX_CONNECTIONS = 64
DEFAULT_IDLE_TIMEOUT_NS = 30 * 10**9
MAX_HEAD = 64 * 1024          # a response's status line and header lines, in bytes
MAX_HEADERS = 100             # a response's header lines
REDIRECTS = (301, 302, 303, 307, 308)
OWN_HEADERS = ("host", "content-length", "transfer-encoding", "connection")
CREDENTIAL_HEADERS = ("authorization", "cookie", "proxy-authorization")
HOST = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?")


class Refused(Exception):
    def __init__(self, code: str, **payload):
        super().__init__(code)
        self.code, self.payload = code, payload


@dataclass(frozen=True)
class Settings:
    """A client: where a path goes (`base`, a running server's client), whether its `Network` reaches loopback only,
    its limits, the authorities it trusts beside the system's (PEM text), the hosts its `Network` was narrowed to
    (`allowHosts`; None for one that was not), and the connections it keeps (X-1420)."""
    base: Optional[str] = None
    loopback: bool = False
    timeout_ns: int = DEFAULT_TIMEOUT_NS
    max_body: int = DEFAULT_MAX_BODY
    max_redirects: int = DEFAULT_MAX_REDIRECTS
    trust: Tuple[str, ...] = field(default_factory=tuple)
    hosts: egress.Hosts = None
    max_connections: int = DEFAULT_MAX_CONNECTIONS
    idle_timeout_ns: int = DEFAULT_IDLE_TIMEOUT_NS


@dataclass(frozen=True)
class Url:
    scheme: str               # "http" or "https"
    host: str                 # a name in lower case, an IPv4 address, or an IPv6 address without brackets
    port: int
    target: str               # the path and query, starting with `/`

    def origin(self) -> Tuple[str, str, int]:
        return (self.scheme, self.host, self.port)

    def authority(self) -> str:
        """The `Host` header's value: the host, bracketed when IPv6, with the port unless it is the scheme's own."""
        h = f"[{self.host}]" if ":" in self.host else self.host
        return h if self.port == (443 if self.scheme == "https" else 80) else f"{h}:{self.port}"

    def text(self) -> str:
        return f"{self.scheme}://{self.authority()}{self.target}"


def _plain(c: str) -> bool:
    """A visible ASCII character: what a request target may hold (RFC 9112 3.2)."""
    return "!" <= c <= "~"


def _host(text: str) -> Optional[str]:
    """The host of an authority, or None: a bracketed IPv6 address, an IPv4 address or a DNS name (RFC 3986 3.2.2,
    without percent-encoding or user information)."""
    if text.startswith("[") and text.endswith("]"):
        if "%" in text:                                  # a zone is no part of a URL's host (Python's parser takes one)
            return None
        try:
            a = ipaddress.IPv6Address(text[1:-1])
            # an IPv4-mapped address ends in its IPv4 form, as fortis-runtime writes it; Python does so only from 3.13
            return str(a) if a.ipv4_mapped is None else f"::ffff:{a.ipv4_mapped}"
        except ValueError:
            return None
    if HOST.fullmatch(text) is None or ".." in text:
        return None
    return text.lower()


def failure_origin(text, base=None):
    """Read only an authority for diagnostics, even when a private path is invalid."""
    try:
        match = re.match(r'(?i)(https?)://([^/?#]*)', text)
        if match:
            url = _parse_url(match[1] + '://' + match[2].rsplit('@', 1)[-1])
        elif base is not None and text.startswith('/'):
            url = base
        else:
            return ''
        host = f'[{url.host}]' if ':' in url.host else url.host
        return f'{url.scheme}://{host}:{url.port}'
    except Refused:
        return ''


def parse_url(text: str, base: Optional[Url] = None) -> Url:
    try: return _parse_url(text, base)
    except Refused: raise Refused(BAD_REQUEST, target=failure_origin(text, base)) from None


def _parse_url(text: str, base: Optional[Url] = None) -> Url:
    """An absolute `http` or `https` URL, or with `base` a reference resolved against it (RFC 3986 5.2, without dot
    segments removed): `//host/...`, `/path`, `?query` or a relative path. A fragment is dropped. Raises `Refused`
    (`http.bad_request`) for anything else."""
    bad = Refused(BAD_REQUEST, target="")
    if not text or not all(_plain(c) for c in text):
        raise bad
    text = text.split("#", 1)[0]
    m = re.match(r"([A-Za-z][A-Za-z0-9+.-]*):", text)
    if m is None and base is None:
        raise bad
    if m is not None:
        scheme, rest = m.group(1).lower(), text[m.end():]
        if scheme not in ("http", "https") or not rest.startswith("//"):
            raise bad
    else:
        scheme, rest = base.scheme, text
    if rest.startswith("//"):
        rest = rest[2:]
        cut = min([i for i in (rest.find("/"), rest.find("?")) if i >= 0], default=len(rest))
        authority, rest = rest[:cut], rest[cut:]
        if "@" in authority:
            raise bad
        port = 443 if scheme == "https" else 80
        hm = re.fullmatch(r"(\[[^\]]*\]|[^:]*)(?::([0-9]{1,5}))?", authority)
        if hm is None:
            raise bad
        host = _host(hm.group(1))
        if host is None:
            raise bad
        if hm.group(2) is not None:
            port = int(hm.group(2))
            if not 1 <= port <= 65535:
                raise bad
        target = rest if rest.startswith("/") else "/" + rest
        return Url(scheme, host, port, target)
    if rest.startswith("/"):
        return replace(base, target=rest)
    if rest.startswith("?") or rest == "":
        return replace(base, target=base.target.split("?", 1)[0] + rest)
    directory = base.target.split("?", 1)[0].rsplit("/", 1)[0]
    return replace(base, target=f"{directory}/{rest}")


def valid(method: str, path: str, headers: List[Tuple[str, str]] = ()) -> bool:
    """A method that is an HTTP token, a path that starts with `/` and holds no space or control character, and
    headers whose names are tokens and whose values hold no control character but a tab (RFC 9110 5.5)."""
    return (TOKEN.fullmatch(method) is not None and path.startswith("/") and all(_plain(c) for c in path)
            and valid_headers(headers))


def valid_headers(headers) -> bool:
    """Names that are tokens, and values of visible ASCII, spaces and tabs (RFC 9110 5.5, without obs-text)."""
    return all(TOKEN.fullmatch(k) is not None and all(" " <= c <= "~" or c == "\t" for c in v) for k, v in headers)


def header(headers: List[Tuple[str, str]], name: str) -> Optional[str]:
    """The value of the first header named `name`, compared without regard to ASCII case."""
    want = name.lower()
    return next((v for k, v in headers if k.lower() == want), None)


def loopback_host(host: str) -> bool:
    """`localhost` or a name ending in `.localhost` (X-1420), in any case and with or without the dot that may end a
    name, as connect.py's `localhost` reads one; 127.0.0.0/8 or `::1`. An IPv4-mapped IPv6 address is the IPv4 address
    it maps, whatever this Python's `ipaddress` makes of it, as in fortis-runtime's `loopback_host` (D-1166;
    tests/cases/http/loopback_hosts.json)."""
    name = host.lower()
    name = name[:-1] if name.endswith(".") else name
    if name == "localhost" or (name.endswith(".localhost") and HOST.fullmatch(name) is not None and ".." not in name):
        return True
    try:
        a = ipaddress.ip_address(host)
    except ValueError:
        return False
    if a.version == 6 and a.ipv4_mapped is not None:
        a = a.ipv4_mapped
    return a.is_loopback


def request_bytes(method: str, url: Url, headers, body: bytes, keep: bool = True) -> bytes:
    """The request as sent: the request line, `Host`, the caller's headers in order, `Content-Length` when there is a
    body or the method is not GET, HEAD or DELETE, and `Connection: close` when the client keeps no idle connection
    (`keep` false; Platform 4.6.1, X-1420)."""
    head = f"{method} {url.target} HTTP/1.1\r\nHost: {url.authority()}\r\n"
    for k, v in headers:
        head += f"{k}: {v}\r\n"
    if body or method not in ("GET", "HEAD", "DELETE"):
        head += f"Content-Length: {len(body)}\r\n"
    if not keep:
        head += "Connection: close\r\n"
    return (head + "\r\n").encode("latin-1") + body


class _Deadline:
    def __init__(self, ns: int):
        self.at = time.monotonic() + ns / 1e9

    def left(self) -> float:
        left = self.at - time.monotonic()
        if left <= 0:
            raise socket.timeout()
        return left


class _Reader:
    """Reads a response from a socket within the deadline."""

    def __init__(self, sock, deadline: _Deadline):
        self.sock, self.deadline, self.buf, self.eof = sock, deadline, b"", False

    def more(self) -> bool:
        if self.eof:
            return False
        self.sock.settimeout(self.deadline.left())
        try:
            chunk = self.sock.recv(65536)
        except socket.timeout:
            raise
        except OSError:
            # a reset, a TLS record or alert that fails, or a TLS connection that ends without the server's
            # `close_notify` (`ssl.SSLEOFError`): never the end of a body, which could be cut short (D-3130)
            raise _Bad()
        if not chunk:
            self.eof = True
            return False
        self.buf += chunk
        return True

    def line(self, limit: int) -> bytes:
        """One line without its CRLF (a bare LF also ends it), within `limit` bytes."""
        while True:
            i = self.buf.find(b"\n")
            if i >= 0:
                out, self.buf = self.buf[:i], self.buf[i + 1:]
                if len(out) > limit:
                    raise _Bad()
                return out[:-1] if out.endswith(b"\r") else out
            if len(self.buf) > limit or not self.more():
                raise _Bad()

    def exactly(self, n: int) -> bytes:
        while len(self.buf) < n:
            if not self.more():
                raise _Bad()
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def rest(self, limit: int, too_large) -> bytes:
        while self.more():
            if len(self.buf) > limit:
                raise too_large
        if len(self.buf) > limit:
            raise too_large
        out, self.buf = self.buf, b""
        return out


class _Bad(Exception):
    """A response that is not HTTP/1.1 within the client's limits."""


def _head(r: _Reader):
    """The status and headers of the final (non-1xx) response."""
    while True:
        used = 0
        line = r.line(MAX_HEAD)
        used += len(line) + 2
        m = re.fullmatch(rb"HTTP/1\.[01] ([0-9]{3})(?: [^\r\n]*)?", line)
        if m is None:
            raise _Bad()
        status = int(m.group(1))
        if not 100 <= status <= 599:
            raise _Bad()
        headers = []
        while True:
            line = r.line(MAX_HEAD - used)
            used += len(line) + 2
            if used > MAX_HEAD:
                raise _Bad()
            if line == b"":
                break
            if len(headers) == MAX_HEADERS or b":" not in line:
                raise _Bad()
            k, v = line.split(b":", 1)
            if TOKEN.fullmatch(k.decode("latin-1")) is None:
                raise _Bad()
            headers.append((k.decode("latin-1"), v.strip(b" \t").decode("latin-1")))
        if status >= 200:
            return status, headers


def _body(r: _Reader, method: str, status: int, headers, limit: int, host: str) -> bytes:
    too_large = Refused(TOO_LARGE, limit=str(limit))
    if method == "HEAD" or status in (204, 304):
        return b""
    te = [h for k, h in headers if k.lower() == "transfer-encoding"]
    lengths = {v for k, v in headers if k.lower() == "content-length"}
    if te:
        if len(te) != 1 or te[0].lower() != "chunked" or lengths:
            raise _Bad()
        out = b""
        while True:
            size_text = r.line(1024).split(b";", 1)[0].strip()
            if not re.fullmatch(rb"[0-9A-Fa-f]{1,16}", size_text):
                raise _Bad()
            size = int(size_text, 16)
            if size == 0:
                while r.line(MAX_HEAD) != b"":    # trailers, ignored
                    pass
                return out
            if len(out) + size > limit:
                raise too_large
            out += r.exactly(size)
            if r.exactly(2) != b"\r\n":
                raise _Bad()
    if lengths:
        if len(lengths) != 1 or not re.fullmatch(r"[0-9]{1,18}", next(iter(lengths))):
            raise _Bad()
        n = int(next(iter(lengths)))
        if n > limit:
            raise too_large
        return r.exactly(n)
    return r.rest(limit, too_large)


def _check_host(url: Url, settings: Settings) -> None:
    """Refuses a host the client's `Network` does not reach. `url.host` is what the connection is made to, and this is
    where every connection starts, a redirect's too, so nothing is looked up or connected to before it."""
    if not egress.permits(settings.hosts, url.host):
        raise Refused(egress.NOT_ALLOWED, host=url.authority())
    if settings.loopback and not loopback_host(url.host):
        raise Refused(UNREACHABLE, host=url.authority())


def _connect(url: Url, settings: Settings, deadline: _Deadline):
    """A connection to the URL's host within the deadline and the `Network`'s rules (connect.py, X-1420)."""
    _check_host(url, settings)
    try:
        return connect.connect(url.host, url.port, deadline.at, settings.hosts, settings.loopback)
    except connect.Late:
        raise socket.timeout()
    except connect.NotAllowed:
        raise Refused(egress.NOT_ALLOWED, host=url.authority())
    except connect.Unreachable:
        raise Refused(UNREACHABLE, host=url.authority())


def _tls(sock, url: Url, settings: Settings, deadline: _Deadline):
    ctx = ssl.create_default_context()
    ctx.hostname_checks_common_name = False         # a certificate names its hosts in its subjectAltName, as rustls reads them (D-2349)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    for pem in settings.trust:
        ctx.load_verify_locations(cadata=pem)
    sock.settimeout(deadline.left())
    try:
        # a TLS connection that ends without its `close_notify` is an error, not an end (D-3130)
        return ctx.wrap_socket(sock, server_hostname=egress.tls_name(url.host), suppress_ragged_eofs=False)
    except ssl.SSLCertVerificationError:
        sock.close()
        raise Refused(UNTRUSTED, host=url.authority())
    except socket.timeout:
        sock.close()
        raise
    except (ssl.SSLError, OSError):
        sock.close()
        raise Refused(TLS, host=url.authority())


def check_trust(pem: str) -> str:
    """PEM text holding at least one certificate, each of which parses; raises `Refused` (`http.bad_certificate`)."""
    if "-----BEGIN CERTIFICATE-----" not in pem:
        raise Refused(BAD_CERTIFICATE)
    try:
        ssl.create_default_context().load_verify_locations(cadata=pem)
    except (ssl.SSLError, ValueError):
        raise Refused(BAD_CERTIFICATE)
    return pem


def _exchange_once(settings: Settings, method: str, url: Url, headers, body: bytes, deadline: _Deadline):
    from interpreter import tracing, metrics
    if tracing.suppressed():
        return _exchange_untraced(settings, method, url, headers, body, deadline)
    started = time.monotonic_ns()
    named = method if method in metrics.METHODS else '_OTHER'
    span = tracing.start(named, 3, {'http.request.method': named, 'server.address': url.host,
        'server.port': url.port, 'url.scheme': url.scheme})
    if span is not None:
        headers = [(k,v) for k,v in headers if k.lower() not in ('traceparent','tracestate','baggage')] + span.headers()
    status = 'error'
    try:
        result = _exchange_untraced(settings, method, url, headers, body, deadline)
        status = str(result[0])
        if span is not None: span.attrs['http.response.status_code'] = result[0]
        return result
    finally:
        metrics.REGISTRY.record_client(method, url.host, status, time.monotonic_ns()-started)
        tracing.finish(span)


def _exchange_untraced(settings: Settings, method: str, url: Url, headers, body: bytes, deadline: _Deadline):
    """One exchange on a connection of its own, closed after the response: the interpreter keeps no connection, and
    counts each as opened and then closed (Platform 6.6's connection figures; X-1420). The tracing exporter's
    requests (suppressed) are not counted and write `Connection: close`, as before."""
    from interpreter import metrics, tracing
    counted = not tracing.suppressed()
    keep = counted and settings.idle_timeout_ns > 0
    sock = _connect(url, settings, deadline)
    if counted:
        metrics.REGISTRY.connection(url.host, "opened")
    try:
        if url.scheme == "https":
            sock = _tls(sock, url, settings, deadline)
        sock.settimeout(deadline.left())
        try:
            sock.sendall(request_bytes(method, url, headers, body, keep))
        except socket.timeout:
            raise
        except OSError:
            raise Refused(UNREACHABLE, host=url.authority())
        r = _Reader(sock, deadline)
        try:
            status, got = _head(r)
            data = _body(r, method, status, got, settings.max_body, url.authority())
        except _Bad:
            raise Refused(BAD_RESPONSE, host=url.authority())
        except (ConnectionError, ssl.SSLError):
            raise Refused(BAD_RESPONSE, host=url.authority())
        return status, got, data
    finally:
        sock.close()
        if counted:
            metrics.REGISTRY.connection(url.host, "closed")


def request(settings: Settings, method: str, target: str, headers: List[Tuple[str, str]], body: str):
    """One call: (status, headers in the order they came, body as text). Raises `Refused`."""
    base = parse_url(settings.base) if settings.base else None
    if TOKEN.fullmatch(method) is None:
        raise Refused(BAD_REQUEST, method=method, target=failure_origin(target, base))
    try:
        url = replace(base, target=target) if base is not None and target.startswith("/") else parse_url(target)
    except Refused:
        raise Refused(BAD_REQUEST, method=method, target=failure_origin(target, base))
    if not all(_plain(c) for c in url.target):
        raise Refused(BAD_REQUEST, method=method, target=failure_origin(target, base))
    if not valid_headers(headers) or any(k.lower() in OWN_HEADERS for k, _ in headers):
        raise Refused(BAD_REQUEST, method=method, target=failure_origin(target, base))
    data = body if isinstance(body, bytes) else body.encode("utf-8")
    from interpreter import request_limits as rl
    left = rl.remaining_ns()
    if left == 0: raise Refused(TIMEOUT, host=url.authority())
    deadline = _Deadline(settings.timeout_ns if left is None else min(settings.timeout_ns, left))
    headers = list(headers)
    followed = 0
    try:
        while True:
            status, got, raw = _exchange_once(settings, method, url, headers, data, deadline)
            location = header(got, "location")
            if status not in REDIRECTS or location is None or settings.max_redirects == 0:
                break
            if followed == settings.max_redirects:
                raise Refused(TOO_MANY_REDIRECTS, limit=str(settings.max_redirects))
            followed += 1
            try:
                nxt = parse_url(location, url)
            except Refused:
                raise Refused(BAD_RESPONSE, host=url.authority())
            if url.scheme == "https" and nxt.scheme == "http":
                raise Refused(INSECURE_REDIRECT, host=nxt.authority())
            if status == 303 or (status in (301, 302) and method == "POST"):
                if method != "HEAD":
                    method = "GET"
                data = b""
                headers = [(k, v) for k, v in headers if k.lower() != "content-type"]
            if nxt.origin() != url.origin():
                headers = [(k, v) for k, v in headers if k.lower() not in CREDENTIAL_HEADERS]
            url = nxt
    except socket.timeout:
        raise Refused(TIMEOUT, host=url.authority())
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise Refused(BAD_BODY, host=url.authority())
    return status, got, text


def post_form(settings: Settings, target: str, parts):
    """`postForm`: POST with the multipart form body of `parts`, each (name, file name or None, media type, bytes)
    (X-1408). A file's media type is a header's value, and is refused as one is, before anything is sent."""
    from interpreter import multipart
    if not valid_headers([("Content-Type", kind) for _, file_name, kind, _ in parts if file_name is not None]):
        base = parse_url(settings.base) if settings.base else None
        raise Refused(BAD_REQUEST, method="POST", target=failure_origin(target, base))
    kind, body = multipart.encode(parts)
    return request(settings, "POST", target, [("Content-Type", kind)], body)


def exchange(port: int, method: str, path: str, headers: List[Tuple[str, str]], body: str,
             host: str = LOOPBACK, timeout: float = DEFAULT_TIMEOUT_NS / 1e9) -> Tuple[int, List[Tuple[str, str]], str]:
    """One request to a running server on loopback (R13): `request` with that server as the base."""
    return request(Settings(base=f"http://{host}:{port}", loopback=True, timeout_ns=int(timeout * 1e9)),
                   method, path, headers, body)
