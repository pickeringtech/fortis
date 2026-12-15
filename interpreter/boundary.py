"""The HTTP boundary's limits (Platform 2.3, 4.2; v0.3 R5, the release check's item 7; PLAT-08-04; X-945), the peer
of `fortis-runtime/src/boundary.rs`: how much of a request the host reads before it answers, and how long it waits.
The interpreter's server (`interpreter/server.py`) judges each request's head with `read`, as the Tokio host does in
front of hyper; the case table `tests/cases/http/heads.json` drives both.

- **The head.** A request line of at most `LINE` bytes, else a 414 problem `http.uri_too_long`; at most `FIELDS`
  header fields of at most `LINE` bytes each, and at most `HEAD` bytes in all, else a 431 problem
  `http.headers_too_large`. Every line ends in CRLF. The request line is `method SP target SP version`: the method a
  token, the target in origin form (or absolute form, `http://host/path`, whose path and query are the target), of the
  characters a URI's path and query hold unencoded, and the version `HTTP/1.1` or `HTTP/1.0`. A field is a token, a
  colon and a value of visible ASCII, spaces and tabs. Anything else, a folded line included, is a 400 problem
  `http.bad_request`. Empty lines before the request line are ignored (RFC 9112 2.2).
- **The body.** Its length is the one `Content-Length` field, at most `BODY` bytes, else a 413 problem
  `http.too_large`; a second `Content-Length`, or one that is not digits, is a 400 problem. A request with
  `Transfer-Encoding` is refused, 411 `http.length_required`, so no request is framed two ways.
- **Time.** A connection waits `IDLE_TIMEOUT_S` for a request's first byte and is then closed without an answer; the
  head must arrive within `HEAD_TIMEOUT_S` of its first byte and the body within `BODY_TIMEOUT_S` of the head, else a
  408 problem `http.timeout`; a response that makes no progress for `WRITE_TIMEOUT_S` closes the connection.

`read` is monotone: once it decides a prefix of the bytes, more bytes never change the decision, so a host may ask it
after any read from the socket. Every refusal closes the connection."""
from __future__ import annotations

from dataclasses import dataclass, field as dc_field
from typing import List, Optional, Tuple

from interpreter import dispatch as d
from interpreter import jsonwire

LINE = 8 * 1024
FIELDS = 100
HEAD = 64 * 1024
BODY = 1 << 20
HEAD_TIMEOUT_S = 30.0
BODY_TIMEOUT_S = 30.0
IDLE_TIMEOUT_S = 60.0
WRITE_TIMEOUT_S = 30.0
LINGER_S = 2.0
# upload routes (Platform 4.2, Uploads; X-1408): the default body limit, the least memory the host holds for their
# bodies at once, and the bytes that earn a body one more second
UPLOAD_BODY = 8 * 1024 * 1024
UPLOAD_MEMORY = 64 * 1024 * 1024
UPLOAD_PACE = 64 * 1024

BAD_REQUEST = "http.bad_request"
URI_TOO_LONG = "http.uri_too_long"
HEADERS_TOO_LARGE = "http.headers_too_large"
LENGTH_REQUIRED = "http.length_required"
TOO_LARGE = "http.too_large"
BAD_BODY = "http.bad_body"
TIMEOUT = "http.timeout"

NO_METHOD = "-"

TCHAR = frozenset(b"!#$%&'*+-.^_`|~0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ")
PATH = frozenset([0x21, 0x22] + list(range(0x24, 0x3C)) + [0x3D] + list(range(0x40, 0x60)) + list(range(0x61, 0x7F)))
QUERY = frozenset([0x21] + list(range(0x24, 0x3C)) + [0x3D] + list(range(0x3F, 0x7F)))
VALUE = frozenset([0x09] + list(range(0x20, 0x7F)))
HOST = frozenset(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-")


@dataclass(frozen=True)
class Limits:
    line: int = LINE
    fields: int = FIELDS
    head: int = HEAD
    body: int = BODY


@dataclass
class Head:
    method: str
    target: str
    http10: bool
    headers: List[Tuple[str, str]]
    length: int
    close: bool
    expect_continue: bool


@dataclass
class Refusal:
    status: int
    code: str
    method: str = NO_METHOD
    target: Optional[str] = None
    headers: Optional[List[Tuple[str, str]]] = None


MORE = ("more",)


def _with(status: int, code: str, line) -> Tuple:
    r = Refusal(status, code)
    if line is not None:
        r.method, r.target = line[0], line[1]
    return ("refused", r)


def _origin_form(t: bytes) -> bool:
    if not t.startswith(b"/"):
        return False
    q = t.find(b"?")
    if q < 0:
        return all(b in PATH for b in t)
    return all(b in PATH for b in t[:q]) and all(b in QUERY for b in t[q + 1:])


def _target(t: bytes) -> Optional[str]:
    if _origin_form(t):
        return t.decode("ascii")
    lower = t.lower()
    if lower.startswith(b"http://"):
        rest = t[7:]
    elif lower.startswith(b"https://"):
        rest = t[8:]
    else:
        return None
    end = rest.find(b"/")
    authority, path = (rest, b"") if end < 0 else (rest[:end], rest[end:])
    host, _, port = authority.partition(b":")
    if not host or not all(b in HOST for b in host):
        return None
    if b":" in authority and not (1 <= len(port) <= 5 and port.isdigit()):
        return None
    if not path:
        return "/"
    return path.decode("ascii") if _origin_form(path) else None


def _request_line(line: bytes):
    parts = line.split(b" ")
    if len(parts) != 3 or not parts[0] or not all(b in TCHAR for b in parts[0]):
        return None
    if parts[2] == b"HTTP/1.1":
        http10 = False
    elif parts[2] == b"HTTP/1.0":
        http10 = True
    else:
        return None
    t = _target(parts[1])
    if t is None:
        return None
    return parts[0].decode("ascii"), t, http10


def _field(line: bytes) -> Optional[Tuple[str, str]]:
    colon = line.find(b":")
    if colon < 0:
        return None
    name, value = line[:colon], line[colon + 1:].strip(b" \t")
    if not name or not all(b in TCHAR for b in name) or not all(b in VALUE for b in value):
        return None
    return name.decode("ascii"), value.decode("ascii")


def _tokens(headers, name: str) -> List[str]:
    out = []
    for k, v in headers:
        if k.lower() == name:
            out += [t.strip().lower() for t in v.split(",") if t.strip()]
    return out


def _finish(method: str, target: str, http10: bool, headers, consumed: int, limits: Limits):
    def refuse(status, code):
        return ("refused", Refusal(status, code, method, target, headers))
    if any(k.lower() == "transfer-encoding" for k, _ in headers):
        return refuse(411, LENGTH_REQUIRED)
    lengths = [v for k, v in headers if k.lower() == "content-length"]
    if not lengths:
        length = 0
    elif len(lengths) == 1 and lengths[0] and all(c in "0123456789" for c in lengths[0]):
        digits = lengths[0].lstrip("0")
        if not digits:
            length = 0
        elif len(digits) <= 9 and int(digits) <= limits.body:
            length = int(digits)
        else:
            return refuse(413, TOO_LARGE)
    else:
        return refuse(400, BAD_REQUEST)
    connection = _tokens(headers, "connection")
    close = "close" in connection or (http10 and "keep-alive" not in connection)
    expect = any(k.lower() == "expect" and v.lower() == "100-continue" for k, v in headers)
    return ("head", Head(method, target, http10, headers, length, close, expect), consumed)


def read(buf: bytes, limits: Limits = Limits()):
    """Judge the bytes buffered for the next request: ("more",), ("head", Head, bytes taken) or ("refused",
    Refusal). Each line is judged in order: its length, then the head's length so far, then (for a field) the number
    of fields, then its syntax; a line not yet whole is judged by its length and the head's alone, so the decision
    never depends on how the bytes arrived."""
    at = 0
    while buf.startswith(b"\r\n", at):
        at += 2
    line = None
    fields: List[Tuple[str, str]] = []

    def too_long():
        return ("refused", Refusal(414, URI_TOO_LONG)) if line is None else _with(431, HEADERS_TOO_LARGE, line)

    while True:
        n = buf.find(b"\n", at)
        if n < 0:
            if len(buf) - at > limits.line + 1:
                return too_long()
            if len(buf) > limits.head:
                return _with(431, HEADERS_TOO_LARGE, line)
            return MORE
        raw = buf[at:n]
        if len(raw) > limits.line + 1:
            return too_long()
        end = n + 1
        if end > limits.head:
            return _with(431, HEADERS_TOO_LARGE, line)
        if line is not None and raw != b"\r" and len(fields) == limits.fields:
            return _with(431, HEADERS_TOO_LARGE, line)
        if not raw.endswith(b"\r") or b"\r" in raw[:-1]:
            return _with(400, BAD_REQUEST, line)
        content = raw[:-1]
        at = end
        if line is None:
            line = _request_line(content)
            if line is None:
                return ("refused", Refusal(400, BAD_REQUEST))
        elif not content:
            return _finish(line[0], line[1], line[2], fields, end, limits)
        else:
            f = _field(content)
            if f is None:
                return _with(400, BAD_REQUEST, line)
            fields.append(f)


def empty_lines(buf: bytes) -> int:
    """How many bytes at the front of `buf` are empty lines before a request line, which a host discards as they come
    (RFC 9112 2.2): they neither start a request nor count towards its head."""
    at = 0
    while buf.startswith(b"\r\n", at):
        at += 2
    return at


def worth_reading(buf: bytes, added: int, limits: Limits = Limits()) -> bool:
    """Whether a host should ask `read` again after `added` new bytes arrived at the end of `buf`: when a line has
    ended, or the line not yet whole or the head has outgrown its bound."""
    if b"\n" in buf[len(buf) - added:] or len(buf) > limits.head:
        return True
    tail = buf[max(0, len(buf) - (limits.line + 2)):]
    return len(tail) > limits.line + 1 and b"\n" not in tail


def answer(r: Refusal, request_id: str) -> d.Response:
    """The problem that answers a refusal, with `Connection: close`."""
    return d.Response(r.status, [("Content-Type", d.PROBLEM), ("X-Request-Id", request_id), ("Connection", "close")],
                      jsonwire.problem(r.status, r.code, request_id))


def bodyless(status: int) -> bool:
    """Statuses for which the host sends neither a body nor Content-Length (D-1295)."""
    return 100 <= status < 200 or status in (204, 304)


def wire(r: d.Response, http10: bool = False) -> bytes:
    """A response as the bytes the host writes: the status line, the headers, `Content-Length` and the body. Its version
    is the request's once the head is read, as hyper writes it for fortis-runtime's host (D-1164)."""
    suppressed = bodyless(r.status)
    body = b'' if suppressed else r.body.encode("utf-8")
    head = f"{'HTTP/1.0' if http10 else 'HTTP/1.1'} {r.status} {jsonwire.TITLES.get(r.status, 'Error')}\r\n"
    head += "".join(f"{k}: {v}\r\n" for k, v in r.headers if not suppressed or k.lower() != 'content-length')
    if not suppressed:
        head += f"Content-Length: {len(body)}\r\n"
    head += "\r\n"
    return head.encode("ascii") + body
