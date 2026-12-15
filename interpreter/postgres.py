"""PostgreSQL for `fortis.data` (Platform 5.2's PostgreSQL subsection; X-1407): a client of the frontend/backend
protocol 3.0 on the standard library alone (`socket`, `ssl`, `hashlib`, `hmac`, `secrets`), and the connections a
`Database` holds. It is fortis-runtime's `data/postgres.rs` in Python: the tables of tests/cases/data
(`postgres_url.json`, `postgres_errors.json`, `postgres_values.json`, `postgres_split.json`, `migration_files.json`,
`postgres_wire.json`) hold both clients to one behaviour, byte for byte where a failure's message or what the client
sends is concerned.

It speaks `SSLRequest`, the startup message, SCRAM-SHA-256, a cleartext password over TLS and `trust`;
`ParameterStatus` and `BackendKeyData`; the extended query protocol with text parameters and text results; the
simple query protocol for transaction control; `ErrorResponse` and `NoticeResponse`; `CancelRequest` and
`Terminate`. No binary format, no `COPY`, no notification and no pipelining beyond one round trip per statement.

No server message text is passed on, since it can quote values and name users: a failure's kind and message come
from its SQLSTATE alone (`classify`). No part of the URL reaches a failure, a log, a trace or a display; a host the
`Network` does not reach is named in `network.not_allowed`, as the HTTP client names it."""
from __future__ import annotations

import base64
import binascii
import hashlib
import hmac
import math
import re
import secrets
import socket
import ssl
import struct
import threading
import time
from decimal import Decimal
from typing import List, Optional, Tuple

from . import connect as connecting, egress
from .codec import float_text, json_string

# The TCP connection, the TLS handshake and authentication, together (Platform 5.2; P-D10).
CONNECT_TIMEOUT = 10.0
# The wait for a free connection when `poolSize` are in use (P-D10).
POOL_WAIT = 5.0
# The wait for the server's answer to a cancel request at a request's deadline, after which the connection closes.
CANCEL_WAIT = 1.0
# The cleanup's limit, as SQLite's busy timeout gives it.
BUSY_TIMEOUT = 5.0
MAX_MESSAGE = 1 << 30
# The longest frontend message PostgreSQL reads, its length word included (its PQ_LARGE_MESSAGE_LIMIT), and the most
# parameters a statement binds, which the protocol counts in 16 bits: past either a statement is refused before
# anything is sent, never cut short (deep review P1-5).
MAX_SENT = (1 << 30) - 2
MAX_PARAMETERS = 65535
OLDEST_SERVER = 14
# The iteration counts a SCRAM server first may name: RFC 7677's least, and a most whose derivation stays well inside
# CONNECT_TIMEOUT, so a server cannot hold a core for minutes (deep review P0-2).
LEAST_ITERATIONS = 4096
MOST_ITERATIONS = 600_000
# An idle connection is closed after IDLE_CLOSE, and checked with a `Sync` round trip after IDLE_CHECK (1.4.6).
IDLE_CLOSE = 60.0
IDLE_CHECK = 10.0

PROTOCOL = 196608
SSL_REQUEST = 80877103
CANCEL_REQUEST = 80877102

# The fixed messages, which fortis-runtime's client spells alike.
UNAVAILABLE = "database unavailable"
BUSY = "database is busy"
DEADLINE = "request deadline passed"
NO_TLS = "the server does not offer TLS"
OLD_SERVER = "PostgreSQL 14 or later is needed"
ABORTED = "transaction aborted by PostgreSQL"
NO_CONNECTION = "no free connection"
LONG_NAME = "name longer than PostgreSQL's 63 bytes"
BAD_MESSAGE = "invalid PostgreSQL message"
BAD_CERTIFICATES = "the certificates are not valid PEM certificates"
UNTRUSTED = "the server's certificate is not trusted"
TLS_FAILED = "the TLS handshake failed"
NO_PASSWORD = "the URL has no password"
CLEARTEXT_WITHOUT_TLS = "a cleartext password needs TLS"
MD5 = "MD5 authentication is not supported"
CHANNEL_BINDING = "SCRAM with channel binding is not supported"
GSSAPI = "GSSAPI authentication is not supported"
SSPI = "SSPI authentication is not supported"
KERBEROS = "Kerberos authentication is not supported"
OTHER_AUTHENTICATION = "the server's authentication method is not supported"
SCRAM_FAILED = "the server failed SCRAM authentication"
NUL_TEXT = "invalid String value for PostgreSQL"
TOO_LARGE = "statement too large for PostgreSQL"
TOO_MANY_PARAMETERS = "a PostgreSQL statement binds at most 65535 parameters"

URL_SCHEME = "the URL is not a PostgreSQL URL"
URL_USER = "the URL has no user"
URL_HOST = "the URL's host is not valid"
URL_HOSTS = "the URL names several hosts"
URL_PORT = "the URL's port is not valid"
URL_INVALID = "the URL is not valid"
URL_SSLMODE = "sslmode must be verify-full or disable"
URL_PARAMETER = "the URL has a parameter that is not supported"


def _error(kind, detail, column=""):
    from .data import DataError
    return DataError(kind, detail, column)


def unavailable(detail):
    return _error("Unavailable", detail)


def busy(detail):
    return _error("Busy", detail)


def bad(column, detail):
    return _error("BadRow", detail, column)


# ---- the URL (Platform 5.2; P-D3) ----------------------------------------------------------------------------------

class Target:
    """What a URL names: who connects, to which server and database, and whether over TLS. Its display never shows
    any part of the URL (Platform 10.1)."""

    def __init__(self, user, password, host, port, database, tls):
        self.user, self.password, self.host, self.port, self.database, self.tls = user, password, host, port, database, tls

    def __repr__(self):
        return "Target(..)"


def _percent_decode(text: str) -> str:
    out = bytearray()
    raw = text.encode("utf-8")
    i = 0
    while i < len(raw):
        if raw[i] == 0x25:                       # %
            hexa = raw[i + 1:i + 3]
            if len(hexa) != 2 or any(c not in b"0123456789abcdefABCDEF" for c in hexa):
                raise unavailable(URL_INVALID)
            out.append(int(hexa, 16))
            i += 3
        else:
            out.append(raw[i])
            i += 1
    try:
        decoded = out.decode("utf-8")
    except UnicodeDecodeError:
        raise unavailable(URL_INVALID) from None
    if "\0" in decoded:
        raise unavailable(URL_INVALID)
    return decoded


def _port(text: str) -> int:
    if text and all("0" <= c <= "9" for c in text):
        n = int(text)
        if 0 < n <= 65535:
            return n
    raise unavailable(URL_PORT)


def parse_url(text: str) -> Target:
    """`postgres://` or `postgresql://`, then `user[:password]@`, a host (a name, an IPv4 address or a bracketed IPv6
    address), an optional `:port` (5432), an optional `/database` (the user's name), and an optional query of
    `sslmode=verify-full` (the default) or `sslmode=disable`. User, password and database are percent-decoded; the
    userinfo ends at the first `@` before any `/`, as libpq reads it. Every refusal is a fixed message that names a
    parameter's key at most, never a value."""
    if text.startswith("postgresql://"):
        rest = text[len("postgresql://"):]
    elif text.startswith("postgres://"):
        rest = text[len("postgres://"):]
    else:
        raise unavailable(URL_SCHEME)
    at = next((i for i, c in enumerate(rest) if c in "@/"), None)
    if at is None or rest[at] != "@":
        raise unavailable(URL_USER)
    userinfo, rest = rest[:at], rest[at + 1:]
    if ":" in userinfo:
        u, p = userinfo.split(":", 1)
        user, password = _percent_decode(u), _percent_decode(p)
    else:
        user, password = _percent_decode(userinfo), None
    if not user:
        raise unavailable(URL_USER)
    if "#" in rest:
        raise unavailable(URL_INVALID)
    end = next((i for i, c in enumerate(rest) if c in "/?"), len(rest))
    hostport, rest = rest[:end], rest[end:]
    if "," in hostport:
        raise unavailable(URL_HOSTS)
    if hostport.startswith("["):
        inner = hostport[1:]
        close = inner.find("]")
        if close < 0:
            raise unavailable(URL_HOST)
        after = inner[close + 1:]
        if after.startswith(":"):
            port = after[1:]
        elif not after:
            port = None
        else:
            raise unavailable(URL_HOST)
        if ":" not in inner[:close]:
            raise unavailable(URL_HOST)
        host = inner[:close]
    elif ":" in hostport:
        host, port = hostport.split(":", 1)
    else:
        host, port = hostport, None
    if not host or egress.read(host) is None or "%" in host:
        raise unavailable(URL_HOST)
    port = 5432 if port is None else _port(port)
    path, query = (rest.split("?", 1) + [None])[:2] if "?" in rest else (rest, None)
    if path.startswith("/"):
        database = _percent_decode(path[1:])
    elif not path:
        database = ""
    else:
        raise unavailable(URL_INVALID)
    database = database or user
    tls = True
    for pair in (query or "").split("&"):
        if not pair:
            continue
        key, _, value = pair.partition("=")
        key = _percent_decode(key)
        if key != "sslmode":
            named = bool(key) and len(key) <= 63 and all("a" <= c <= "z" or c == "_" for c in key)
            raise unavailable(f"the URL's parameter {key} is not supported" if named else URL_PARAMETER)
        mode = _percent_decode(value)
        if mode == "verify-full":
            tls = True
        elif mode == "disable":
            tls = False
        else:
            raise unavailable(URL_SSLMODE)
    return Target(user, password, host, port, database, tls)


# ---- failures (Platform 5.2; P-D9) ---------------------------------------------------------------------------------

def classify(sqlstate: str) -> Tuple[str, str]:
    """The kit's failure for a SQLSTATE: its kind and fixed message (tests/cases/data/postgres_errors.json)."""
    if sqlstate in ("23505", "23P01"):
        return "Conflict", "UNIQUE constraint failed"
    if sqlstate == "23503":
        return "Conflict", "FOREIGN KEY constraint failed"
    if sqlstate == "23502":
        return "BadRow", "NOT NULL constraint failed"
    if sqlstate == "23514":
        return "BadRow", "CHECK constraint failed"
    if sqlstate in ("40001", "40P01", "55P03", "57014", "53300"):
        return "Busy", BUSY
    if len(sqlstate.encode("utf-8")) == 5 and sqlstate.startswith("22"):
        return "BadRow", "value does not fit its column"
    return "Unavailable", UNAVAILABLE


def _deadline_passed() -> bool:
    from . import request_limits as rl
    return rl.remaining_ns() == 0


def server_error(sqlstate: str):
    """An `ErrorResponse`'s failure. At or after the request's deadline every failure is `Busy`, as on SQLite."""
    if _deadline_passed():
        return busy(DEADLINE)
    kind, message = classify(sqlstate)
    return _error(kind, message)


# ---- values (Platform 5.2's PostgreSQL column; P-D7) ---------------------------------------------------------------

def hint_oid(hint: str) -> int:
    """The type a hint binds as: `int8`, `float8`, `bool`, `text`, or none (the server infers it)."""
    return {"Int": 20, "Float": 701, "Bool": 16, "String": 25}.get(hint.rstrip("?"), 0)


def _exponent(f: float) -> str:
    """`f` as Rust's `{:e}` writes it: the shortest digits that read back as `f`, one before the point, then `e` and the
    exponent without a sign for a positive one or padding (`1.5e0`, `1e-7`, `1.2345678901234568e17`)."""
    sign, digits, exp = Decimal(repr(abs(f))).normalize().as_tuple()
    text = "".join(map(str, digits))
    mantissa = text[0] + ("." + text[1:] if len(text) > 1 else "")
    return ("-" if f < 0 else "") + mantissa + "e" + str(exp + len(digits) - 1)


def param_text(text: str, hint: str) -> Optional[str]:
    """A canonical JSON value text as a parameter's text, or None for null: the SQLite binding's rules decide what is
    accepted, so both engines refuse alike; then a Bool binds as `true` or `false`, negative zero as zero, an infinity
    as PostgreSQL spells it, and a String holding U+0000, which PostgreSQL text cannot hold, is refused before it is
    sent."""
    from .data import DataError, bind
    try:
        value = bind(text, hint, "")
    except DataError as e:
        if e.detail == "NaN is not a SQLite value":
            raise bad("", "NaN is not a PostgreSQL value") from None
        if e.detail == "integer outside SQLite Int64 range":
            raise bad("", "integer outside PostgreSQL Int64 range") from None
        raise
    if value is None:
        return None
    if type(value) is bool:
        return "true" if value else "false"
    if type(value) is int:
        return str(value)
    if type(value) is float:
        if value == 0.0:
            return "0"
        if math.isinf(value):
            return "Infinity" if value > 0 else "-Infinity"
        return _exponent(value)
    if "\0" in value:
        raise bad("", NUL_TEXT)
    return value


INTEGER_OIDS = (20, 21, 23)
FLOAT_OIDS = (700, 701, 1700)
TEXT_OIDS = (25, 1043, 1042, 19, 705, 0)
_FLOAT = re.compile(r"[0-9+\-.eE]+")
_INT = re.compile(r"[+-]?[0-9]+")


def _float(text: str) -> Optional[float]:
    """A floating column's text: a number, `Infinity` or `-Infinity`; NaN is no value."""
    if text == "Infinity":
        return math.inf
    if text == "-Infinity":
        return -math.inf
    if _FLOAT.fullmatch(text) is None:
        return None
    try:
        value = float(text)
    except ValueError:
        return None
    return None if math.isnan(value) else value


def _int(text: str, err):
    if _INT.fullmatch(text) is None:
        raise err()
    value = int(text)
    if not -(1 << 63) <= value < (1 << 63):
        raise err()
    return value


def cell_text(value: Optional[bytes], oid: int, hint: str, name: str) -> str:
    """A result cell, by its column's type and the hint, as canonical JSON value text, by SQLite's rules: an integer
    column for `Int` (and `Float`, and `Bool` when 0 or 1), a floating column for `Float`, a boolean for `Bool`, a text
    column for `String`; without a hint, what the column's type is. Anything else is `invalid PostgreSQL storage value
    for TYPE`."""
    kind = hint.rstrip("?")

    def err():
        return bad(name, "invalid PostgreSQL storage value for " + hint)
    if value is None:
        if not hint or hint.endswith("?"):
            return "null"
        raise err()
    try:
        text = value.decode("utf-8")
    except UnicodeDecodeError:
        raise err() from None
    integer, floating, textual = oid in INTEGER_OIDS, oid in FLOAT_OIDS, oid in TEXT_OIDS
    if kind == "Int" and integer:
        return str(_int(text, err))
    if kind == "Bool" and oid == 16 and text in ("t", "f"):
        return "true" if text == "t" else "false"
    if kind == "Bool" and integer:
        n = _int(text, err)
        if n in (0, 1):
            return "true" if n else "false"
        raise err()
    if kind == "Float" and integer:
        return float_text(float(_int(text, err)))
    if kind == "Float" and floating:
        f = _float(text)
        if f is None:
            raise err()
        return float_text(f)
    if kind == "String" and textual:
        return json_string(text)
    if kind == "":
        if integer:
            return str(_int(text, err))
        if oid == 16:
            return "true" if text == "t" else "false"
        if floating:
            f = _float(text)
            if f is None:
                raise err()
            return float_text(f)
        return json_string(text)
    raise err()


# ---- TLS -----------------------------------------------------------------------------------------------------------

def check_certificates(pem: str) -> None:
    if "-----BEGIN CERTIFICATE-----" not in pem:
        raise unavailable(BAD_CERTIFICATES)
    try:
        ssl.create_default_context().load_verify_locations(cadata=pem)
    except (ssl.SSLError, ValueError):
        raise unavailable(BAD_CERTIFICATES) from None


def tls_context(certificates: Optional[str]) -> ssl.SSLContext:
    """The authorities a connection trusts: the system's, or the PEM text `certificates:` gives instead; TLS 1.2 or
    1.3, the host name verified against the certificate's subjectAltName, as rustls verifies it."""
    if certificates is None:
        ctx = ssl.create_default_context()
    else:
        check_certificates(certificates)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.load_verify_locations(cadata=certificates)
    ctx.check_hostname = True
    ctx.verify_mode = ssl.CERT_REQUIRED
    ctx.hostname_checks_common_name = False
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    return ctx


# ---- messages ------------------------------------------------------------------------------------------------------

def message(kind: Optional[bytes], body: bytes) -> bytes:
    """A frontend message: its type byte (none for the startup family) and its body."""
    return (kind or b"") + struct.pack("!i", len(body) + 4) + body


def cstring(s: str) -> bytes:
    return s.encode("utf-8") + b"\0"


def startup(target: Target) -> bytes:
    """The startup message: protocol 3.0, the user and database, and the session's fixed settings (Platform 5.2)."""
    body = struct.pack("!i", PROTOCOL)
    for k, v in (("user", target.user), ("database", target.database), ("client_encoding", "UTF8"),
                 ("application_name", "fortis"), ("DateStyle", "ISO"), ("TimeZone", "UTC"), ("extra_float_digits", "3")):
        body += cstring(k) + cstring(v)
    return message(None, body + b"\0")


def _carrying(kind: bytes, body: bytes, most: int) -> bytes:
    """A frontend message that carries a statement or its parameters, or `TOO_LARGE` when it is longer than `most`."""
    if len(body) + 4 > most:
        raise unavailable(TOO_LARGE)
    return message(kind, body)


def extended(sql: str, oids, params, most: int = MAX_SENT) -> bytes:
    """`Parse`, `Bind`, `Describe` (portal), `Execute` of one statement with text parameters, without `Sync`; refused
    with `TOO_MANY_PARAMETERS` past MAX_PARAMETERS, and with `TOO_LARGE` when a message is longer than MAX_SENT."""
    if len(oids) > MAX_PARAMETERS or len(params) > MAX_PARAMETERS:
        raise unavailable(TOO_MANY_PARAMETERS)
    parse = b"\0" + cstring(sql) + struct.pack("!H", len(oids)) + b"".join(struct.pack("!I", o) for o in oids)
    bind = [b"\0\0\0\0", struct.pack("!H", len(params))]
    for p in params:
        if p is None:
            bind.append(struct.pack("!i", -1))
        else:
            raw = p.encode("utf-8")
            if len(raw) > most:
                raise unavailable(TOO_LARGE)
            bind += [struct.pack("!i", len(raw)), raw]
    bind.append(struct.pack("!h", 0))
    return (_carrying(b"P", parse, most) + _carrying(b"B", b"".join(bind), most) + message(b"D", b"P\0")
            + message(b"E", b"\0\0\0\0\0"))


def sync() -> bytes:
    return message(b"S", b"")


def simple(sql: str) -> bytes:
    return _carrying(b"Q", cstring(sql), MAX_SENT)


class _Bad(Exception):
    pass


class Fields:
    """A backend message's fields read from its body, with every read checked."""

    def __init__(self, body: bytes):
        self.body = body

    def take(self, n: int) -> bytes:
        if len(self.body) < n:
            raise _Bad()
        out, self.body = self.body[:n], self.body[n:]
        return out

    def i16(self) -> int:
        return struct.unpack("!h", self.take(2))[0]

    def i32(self) -> int:
        return struct.unpack("!i", self.take(4))[0]

    def cstr(self) -> str:
        end = self.body.find(b"\0")
        if end < 0:
            raise _Bad()
        try:
            s = self.body[:end].decode("utf-8")
        except UnicodeDecodeError:
            raise _Bad() from None
        self.body = self.body[end + 1:]
        return s

    def done(self) -> None:
        if self.body:
            raise _Bad()


def sqlstate(body: bytes) -> str:
    """An `ErrorResponse`'s SQLSTATE, the only field the client reads. Raises `_Bad`."""
    f = Fields(body)
    code = None
    while True:
        kind = f.take(1)[0]
        if kind == 0:
            break
        value = f.cstr()
        if kind == ord("C"):
            code = value
    f.done()
    if code is None:
        raise _Bad()
    return code


# ---- base64 and SCRAM-SHA-256 (RFC 5802, RFC 7677) -----------------------------------------------------------------

def b64(raw: bytes) -> str:
    return base64.b64encode(raw).decode("ascii")


def unb64(text: str) -> Optional[bytes]:
    """Canonical base64, or None."""
    if len(text) % 4 or not text.isascii():
        return None
    try:
        raw = base64.b64decode(text, validate=True)
    except (binascii.Error, ValueError):
        return None
    return raw if b64(raw) == text else None


class Scram:
    """One SCRAM-SHA-256 exchange from the client's side, without channel binding (`n,,`). PostgreSQL takes the user
    from the startup message, so the client sends an empty name, as libpq does; the RFC's vector names its user. The
    password is used as its UTF-8 bytes (no SASLprep), as fortis-runtime's client uses it."""

    def __init__(self, user: str, password: str, nonce: str):
        self.password = password.encode("utf-8")
        self.nonce = nonce
        self.first_bare = f"n={user},r={nonce}"
        self.server_signature = None

    @staticmethod
    def new_nonce() -> str:
        """18 random bytes as base64: 24 printable characters with no comma."""
        return b64(secrets.token_bytes(18))

    def client_first(self) -> str:
        return "n,," + self.first_bare

    def client_final(self, server_first: str) -> str:
        """The client's final message for the server's first, or a failure for a server first that does not continue
        this client's nonce, or names no salt, or no iteration count from LEAST_ITERATIONS to MOST_ITERATIONS."""
        parts = server_first.split(",")
        get = lambda i, p: parts[i][len(p):] if i < len(parts) and parts[i].startswith(p) else None
        nonce, salt_text, count = get(0, "r="), get(1, "s="), get(2, "i=")
        salt = unb64(salt_text) if salt_text is not None else None
        # as Rust's u32 parse reads it: an optional `+`, then digits, any number of them leading zeros
        digits = re.fullmatch(r"\+?0*([0-9]+)", count) if count is not None else None
        iterations = int(digits[1]) if digits is not None and len(digits[1]) <= 10 else None
        if nonce is None or salt is None or iterations is None or not LEAST_ITERATIONS <= iterations <= MOST_ITERATIONS:
            raise unavailable(SCRAM_FAILED)
        if not nonce.startswith(self.nonce) or len(nonce) == len(self.nonce) or "," in nonce or not salt:
            raise unavailable(SCRAM_FAILED)
        salted = hashlib.pbkdf2_hmac("sha256", self.password, salt, iterations, 32)
        client_key = hmac.new(salted, b"Client Key", hashlib.sha256).digest()
        stored_key = hashlib.sha256(client_key).digest()
        without_proof = f"c=biws,r={nonce}"
        auth = f"{self.first_bare},{server_first},{without_proof}".encode("utf-8")
        signature = hmac.new(stored_key, auth, hashlib.sha256).digest()
        proof = bytes(a ^ b for a, b in zip(client_key, signature))
        server_key = hmac.new(salted, b"Server Key", hashlib.sha256).digest()
        self.server_signature = hmac.new(server_key, auth, hashlib.sha256).digest()
        return f"{without_proof},p={b64(proof)}"

    def verify(self, server_final: str) -> bool:
        """Whether the server's final message proves it holds the password's verifier."""
        given = unb64(server_final[2:]) if server_final.startswith("v=") else None
        return given is not None and self.server_signature is not None and hmac.compare_digest(given, self.server_signature)


# ---- a connection ----------------------------------------------------------------------------------------------------

class Answer:
    """What a statement gave back: its rows' column labels and type OIDs, its rows, and the count its command tag
    gives; every command tag in order (a statement under a savepoint has three)."""

    def __init__(self):
        self.columns: Optional[List[Tuple[str, int]]] = None
        self.rows: List[List[Optional[bytes]]] = []
        self.affected = 0
        self.tag = ""
        self.tags: List[str] = []


def affected(tag: str) -> int:
    last = tag.rsplit(" ", 1)[-1]
    if " " in tag and re.fullmatch(r"\+?[0-9]+", last) and int(last) < 1 << 64:
        return int(last)
    return 0


class Until:
    """When a wait ends: an instant (monotonic seconds), and whether it is the request's deadline (a `Busy` failure)
    or the client's own limit (the failure the caller names)."""

    def __init__(self, at: Optional[float], request: bool):
        self.at, self.request = at, request

    @staticmethod
    def for_request() -> "Until":
        from . import request_limits as rl
        deadline = getattr(rl.LOCAL, "deadline", None)
        return Until(None if deadline is None else deadline / 1e9, True)

    @staticmethod
    def within(limit: float) -> "Until":
        own = time.monotonic() + limit
        request = Until.for_request()
        if request.at is not None and request.at <= own:
            return request
        return Until(own, False)

    def left(self) -> Optional[float]:
        return None if self.at is None else max(0.0, self.at - time.monotonic())

    def passed(self) -> bool:
        left = self.left()
        return left is not None and left <= 0

    def failure(self, own: str):
        return busy(DEADLINE) if self.request else unavailable(own)


class Stop(Exception):
    """How a read or write ended early: late (a deadline) or lost (the connection)."""

    def __init__(self, late: bool):
        super().__init__("late" if late else "lost")
        self.late = late


class Malformed(Exception):
    pass


def _timeouts(sock, until: Until) -> None:
    left = until.left()
    if left is not None and left <= 0:
        raise Stop(True)
    sock.settimeout(left)


def _start_tls(sock, context: ssl.SSLContext, host: str, until: Until):
    left = until.left()
    if left is not None and left <= 0:
        sock.close()
        raise until.failure(UNAVAILABLE)
    sock.settimeout(left)
    try:
        return context.wrap_socket(sock, server_hostname=egress.tls_name(host))   # D-3134
    except ssl.SSLCertVerificationError:
        sock.close()
        raise unavailable(UNTRUSTED) from None
    except socket.timeout:
        sock.close()
        raise until.failure(UNAVAILABLE) from None
    except (ssl.SSLError, OSError, ValueError):
        sock.close()
        raise unavailable(TLS_FAILED) from None


class Conn:
    """One connection to the server: its socket, what a cancel request needs, and the transaction status its last
    `ReadyForQuery` gave (`I` idle, `T` in a transaction, `E` in a failed one). A connection whose stream failed is
    broken and is never used again."""

    def __init__(self, sock, address, tls):
        self.sock, self.address, self.tls = sock, address, tls
        self.buffer = bytearray()
        self.at = 0
        self.key = (0, 0)
        self.status = ord("I")
        self.broken = False
        self.cancelled = False
        self.idle_since = time.monotonic()

    def __repr__(self):
        return "Conn(..)"

    def send(self, data: bytes, until: Until) -> None:
        try:
            _timeouts(self.sock, until)
            self.sock.sendall(data)
        except Stop:
            self.broken = True
            raise
        except socket.timeout:
            self.broken = True
            raise Stop(True) from None
        except (OSError, ValueError):
            self.broken = True
            raise Stop(False) from None

    def fill(self, until: Until) -> None:
        # what was read is dropped before reading more, so a long result keeps one partial message, not all of it
        if self.at > 0:
            del self.buffer[:self.at]
            self.at = 0
        _timeouts(self.sock, until)
        try:
            chunk = self.sock.recv(16 * 1024)
        except socket.timeout:
            raise Stop(True) from None
        except (OSError, ValueError):
            self.broken = True
            raise Stop(False) from None
        if not chunk:
            self.broken = True
            raise Stop(False)
        self.buffer += chunk

    def receive(self, until: Until) -> Tuple[int, bytes]:
        """The next backend message: its type and body. A length below four or above MAX_MESSAGE breaks the
        connection (Malformed)."""
        while True:
            have = len(self.buffer) - self.at
            if have >= 5:
                length = struct.unpack_from("!i", self.buffer, self.at + 1)[0]
                if length < 4 or length > MAX_MESSAGE:
                    self.broken = True
                    raise Malformed()
                total = length + 1
                if have >= total:
                    kind = self.buffer[self.at]
                    body = bytes(self.buffer[self.at + 5:self.at + total])
                    self.at += total
                    return kind, body
            self.fill(until)

    def answer(self, until: Until):
        """Reads messages until `ReadyForQuery`, collecting the statement's answer and the first `ErrorResponse`'s
        SQLSTATE. Notices, parameter statuses and notifications are read and discarded."""
        answer, error = Answer(), None
        while True:
            kind, body = self.receive(until)
            f = Fields(body)
            try:
                if kind in b"123nI":
                    f.done()
                elif kind in b"NSA":
                    pass
                elif kind == ord("T"):
                    n = f.i16()
                    if n < 0:
                        raise _Bad()
                    columns = []
                    for _ in range(n):
                        name = f.cstr()
                        f.take(6)
                        oid = f.i32() & 0xFFFFFFFF
                        f.take(6)
                        if f.i16() != 0:
                            raise _Bad()
                        columns.append((name, oid))
                    f.done()
                    answer.columns = columns
                elif kind == ord("D"):
                    n = f.i16()
                    if answer.columns is None or len(answer.columns) != n:
                        raise _Bad()
                    row = []
                    for _ in range(n):
                        size = f.i32()
                        if size == -1:
                            row.append(None)
                        elif size < 0:
                            raise _Bad()
                        else:
                            row.append(f.take(size))
                    f.done()
                    answer.rows.append(row)
                elif kind == ord("C"):
                    tag = f.cstr()
                    f.done()
                    answer.affected = affected(tag)
                    answer.tag = tag
                    answer.tags.append(tag)
                elif kind == ord("E"):
                    code = sqlstate(body)
                    if error is None:
                        error = code
                elif kind == ord("Z"):
                    status = f.take(1)[0]
                    f.done()
                    if status not in b"ITE":
                        raise _Bad()
                    self.status = status
                else:
                    raise _Bad()
            except _Bad:
                self.broken = True
                raise Malformed() from None
            if kind == ord("Z"):
                return answer, error

    def exchange(self, data: bytes):
        return self.exchange_until(data, Until.for_request())

    def exchange_until(self, data: bytes, until: Until):
        """Sends `data` (ending in `Sync` or a simple query) and reads the answer. At the request's deadline the client
        cancels the statement and waits up to CANCEL_WAIT for the server, then closes the connection if it has not
        answered; at the client's own limit (a cleanup's) the connection closes, without a cancel."""
        if self.broken:
            raise unavailable(UNAVAILABLE)
        try:
            self.send(data, until)
        except Stop as stop:
            if stop.late:
                self.broken = True
                raise until.failure(UNAVAILABLE) from None
            raise unavailable(UNAVAILABLE) from None
        try:
            return self.answer(until)
        except Stop as stop:
            if not stop.late:
                raise unavailable(UNAVAILABLE) from None
            if not until.request:
                self.broken = True
                raise unavailable(UNAVAILABLE) from None
            self.cancelled = True
            self.cancel()
            try:
                self.answer(Until(time.monotonic() + CANCEL_WAIT, False))
            except (Stop, Malformed):
                self.broken = True
            raise busy(DEADLINE) from None
        except Malformed:
            raise unavailable(BAD_MESSAGE) from None

    def cancel(self) -> None:
        """Asks the server, over a connection of its own to the same address, to cancel what this one runs: over TLS
        when this connection is, after an `SSLRequest` as PostgreSQL asks. A failure to ask is ignored: the connection
        closes if the server does not answer."""
        until = Until(time.monotonic() + CANCEL_WAIT, False)
        request = message(None, struct.pack("!iii", CANCEL_REQUEST, *self.key))
        try:
            sock = socket.socket(self.address[0], socket.SOCK_STREAM)
        except OSError:
            return
        try:
            sock.settimeout(CANCEL_WAIT)
            sock.connect(self.address[1])
            if self.tls is not None:
                context, host = self.tls
                sock.sendall(message(None, struct.pack("!i", SSL_REQUEST)))
                if sock.recv(1) != b"S":
                    return
                sock = _start_tls(sock, context, host, until)
            _timeouts(sock, until)
            sock.sendall(request)
            sock.recv(1)
        except (OSError, ValueError, Stop, Exception):
            pass
        finally:
            try:
                sock.close()
            except OSError:
                pass

    def alive(self) -> bool:
        """Whether the connection answers a `Sync` with `ReadyForQuery` idle, within five seconds."""
        try:
            _, error = self.exchange_until(sync(), Until(time.monotonic() + BUSY_TIMEOUT, False))
        except Exception:
            return False
        return error is None and self.status == ord("I")

    def terminate(self) -> None:
        """`Terminate`, written once without waiting, then the socket closes."""
        if not self.broken:
            try:
                self.send(message(b"X", b""), Until(time.monotonic() + 0.5, False))
            except Stop:
                pass
            self.broken = True
        try:
            self.sock.close()
        except OSError:
            pass


# The phases of authentication (`Config.authenticate`) and the authentication requests that start a method.
_START, _CLEARTEXT, _SASL, _CONTINUED, _PROVEN, _AUTHENTICATED = range(6)
_METHODS = (2, 3, 5, 7, 8, 9, 10)


class Config:
    """Where a `Database` connects, as `Postgres.open` fixed it, and the `Network`'s rules it connects within."""

    resolver = None                 # the connect function's seam in tests: None asks the system's resolver
    record = None                   # and its record of first answers: None is the process's

    def __init__(self, url: str, size: int, certificates: Optional[str], hosts, loopback: bool):
        """The URL read, the host checked against the `Network` (its `allowHosts` list, and loopback alone for a
        test's), before anything is looked up, connected to or sent."""
        from .http_client import loopback_host
        target = parse_url(url)
        if not egress.permits(hosts, target.host):
            raise _error("NotAllowed", egress.shown(target.host))
        if loopback and not loopback_host(target.host):
            raise _error("Unreachable", egress.shown(target.host))
        if not 1 <= size <= 64:
            raise unavailable("poolSize must be between 1 and 64")
        if target.tls:
            self.tls = tls_context(certificates)
        else:
            if certificates is not None:
                check_certificates(certificates)
            self.tls = None
        self.target, self.size, self.hosts, self.loopback = target, size, hosts, loopback

    def __repr__(self):
        return f"Config({self.size})"

    def addresses(self, until: Until):
        """The addresses of the server's host that the `Network`'s rules let a connection reach, looked up once by the
        connect function the HTTP client uses (connect.py; Platform 2.2, X-1420): a narrowed `Network` never reaches
        a listed name's link-local, metadata or unusable addresses, and the name keeps the scopes of its first answer."""
        t = self.target
        try:
            found = connecting.lookup(t.host, t.port, until.at, self.resolver)
        except connecting.Late:
            raise until.failure(UNAVAILABLE) from None
        except connecting.Unreachable:
            raise unavailable(UNAVAILABLE) from None
        try:
            return connecting.permitted(found, t.host, self.hosts, self.loopback, self.record)
        except connecting.NotAllowed:
            raise _error("NotAllowed", egress.shown(t.host)) from None
        except connecting.Unreachable:
            raise _error("Unreachable", egress.shown(t.host)) from None

    def connect(self) -> Conn:
        """A new connection, ready for statements, within CONNECT_TIMEOUT (or the request's deadline): to the
        addresses checked (`addresses`), raced as the HTTP client races them."""
        until = Until.within(CONNECT_TIMEOUT)
        t = self.target
        allowed = self.addresses(until)
        try:
            sock = connecting.race(allowed, int(until.at * 1e9))
        except (connecting.Late, connecting.Unreachable):
            raise until.failure(UNAVAILABLE) from None
        sock.setblocking(True)
        try:
            address = (sock.family, sock.getpeername())
        except OSError:
            sock.close()
            raise until.failure(UNAVAILABLE) from None
        try:
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        if self.tls is not None:
            try:
                _timeouts(sock, until)
                sock.sendall(message(None, struct.pack("!i", SSL_REQUEST)))
                answer = b""
                while not answer:
                    chunk = sock.recv(1)
                    if not chunk:
                        raise ConnectionError()
                    answer = chunk
            except (Stop, socket.timeout):
                sock.close()
                raise until.failure(UNAVAILABLE) from None
            except OSError:
                sock.close()
                raise unavailable(UNAVAILABLE) from None
            if answer == b"S":
                sock = _start_tls(sock, self.tls, t.host, until)
            elif answer == b"N":
                sock.close()
                raise unavailable(NO_TLS)
            else:
                sock.close()
                raise unavailable(BAD_MESSAGE)
        conn = Conn(sock, address, None if self.tls is None else (self.tls, t.host))
        try:
            self.authenticate(conn, until)
            _, error = conn.exchange_until(simple("SET lock_timeout = '5s'"), until)
            if error is not None:
                raise server_error(error)
            if conn.status != ord("I"):
                raise unavailable(BAD_MESSAGE)
        except BaseException:
            conn.terminate()          # as fortis-runtime drops it: `Terminate` unless the stream already failed
            raise
        return conn

    def authenticate(self, conn: Conn, until: Until) -> None:
        t = self.target
        tls = self.tls is not None

        def lost(stop: Stop):
            return until.failure(UNAVAILABLE) if stop.late else unavailable(UNAVAILABLE)

        def send(data):
            try:
                conn.send(data, until)
            except Stop as stop:
                raise lost(stop) from None

        def read():
            try:
                return conn.receive(until)
            except Stop as stop:
                raise lost(stop) from None
            except Malformed:
                raise unavailable(BAD_MESSAGE) from None
        send(startup(t))
        # Where authentication stands, so each message is taken only where the protocol puts it (deep review P0-2):
        # START, then CLEARTEXT after a cleartext password is sent, or SASL, CONTINUED and PROVEN through SCRAM, then
        # AUTHENTICATED at AuthenticationOk, which a SCRAM exchange reaches only once the server's proof is verified.
        # ParameterStatus, BackendKeyData and ReadyForQuery come only after it, and no authentication request does.
        phase = _START
        scram = None
        version_ok = False
        while True:
            kind, body = read()
            f = Fields(body)
            try:
                if kind == ord("R"):
                    code = f.i32()
                    if phase == _AUTHENTICATED or (code in _METHODS and phase != _START):
                        raise unavailable(BAD_MESSAGE)
                    if code == 0:
                        f.done()
                        if phase in (_SASL, _CONTINUED):
                            raise unavailable(SCRAM_FAILED)
                        phase = _AUTHENTICATED
                    elif code == 3:
                        f.done()
                        if not tls:
                            raise unavailable(CLEARTEXT_WITHOUT_TLS)
                        if t.password is None:
                            raise unavailable(NO_PASSWORD)
                        send(message(b"p", cstring(t.password)))
                        phase = _CLEARTEXT
                    elif code == 5:
                        raise unavailable(MD5)
                    elif code == 2:
                        raise unavailable(KERBEROS)
                    elif code in (7, 8):
                        raise unavailable(GSSAPI)
                    elif code == 9:
                        raise unavailable(SSPI)
                    elif code == 10:
                        mechanisms = []
                        while True:
                            m = f.cstr()
                            if not m:
                                break
                            mechanisms.append(m)
                        f.done()
                        if "SCRAM-SHA-256" not in mechanisms:
                            raise unavailable(CHANNEL_BINDING if "SCRAM-SHA-256-PLUS" in mechanisms else OTHER_AUTHENTICATION)
                        if t.password is None:
                            raise unavailable(NO_PASSWORD)
                        scram = Scram("", t.password, Scram.new_nonce())
                        first = scram.client_first().encode("utf-8")
                        send(message(b"p", cstring("SCRAM-SHA-256") + struct.pack("!i", len(first)) + first))
                        phase = _SASL
                    elif code == 11:
                        if phase != _SASL:
                            raise unavailable(BAD_MESSAGE)
                        try:
                            server_first = f.body.decode("utf-8")
                        except UnicodeDecodeError:
                            raise unavailable(SCRAM_FAILED) from None
                        # the derivation is bounded (MOST_ITERATIONS), and the connect deadline holds around it
                        if until.passed():
                            raise until.failure(UNAVAILABLE)
                        last = scram.client_final(server_first)
                        if until.passed():
                            raise until.failure(UNAVAILABLE)
                        send(message(b"p", last.encode("utf-8")))
                        phase = _CONTINUED
                    elif code == 12:
                        if phase != _CONTINUED:
                            raise unavailable(BAD_MESSAGE)
                        try:
                            server_final = f.body.decode("utf-8")
                        except UnicodeDecodeError:
                            raise unavailable(SCRAM_FAILED) from None
                        if not scram.verify(server_final):
                            raise unavailable(SCRAM_FAILED)
                        phase = _PROVEN
                    else:
                        raise unavailable(OTHER_AUTHENTICATION)
                elif kind == ord("S"):
                    if phase != _AUTHENTICATED:
                        raise unavailable(BAD_MESSAGE)
                    name = f.cstr()
                    value = f.cstr()
                    f.done()
                    if name == "server_version":
                        # as Rust's u32 parse reads the leading digits: any number of leading zeros
                        digits = re.match(r"0*([0-9]*)", value)
                        major = int(digits[1]) if digits[1] and len(digits[1]) <= 10 and int(digits[1]) < 1 << 32 else 0
                        if major < OLDEST_SERVER:
                            raise unavailable(OLD_SERVER)
                        version_ok = True
                elif kind == ord("K"):
                    if phase != _AUTHENTICATED:
                        raise unavailable(BAD_MESSAGE)
                    pid = f.i32()
                    secret = f.i32()
                    f.done()
                    conn.key = (pid, secret)
                elif kind == ord("N"):
                    pass
                elif kind == ord("E"):
                    raise server_error(sqlstate(body))
                elif kind == ord("Z"):
                    if phase != _AUTHENTICATED:
                        raise unavailable(BAD_MESSAGE)
                    status = f.take(1)[0]
                    f.done()
                    if status != ord("I"):
                        raise unavailable(BAD_MESSAGE)
                    if not version_ok:
                        raise unavailable(OLD_SERVER)
                    conn.status = status
                    return
                else:
                    raise unavailable(BAD_MESSAGE)
            except _Bad:
                raise unavailable(BAD_MESSAGE) from None


# ---- the connections a Database holds (P-D1, P-D10) ----------------------------------------------------------------

class Pool:
    """A `Database`'s connections: at most `size` at once, idle ones included; `acquire` waits POOL_WAIT for one to be
    given back."""

    def __init__(self, config: Config):
        self.config = config
        self.lock = threading.Condition()
        self.open = 0
        self.idle: List[Conn] = []

    @staticmethod
    def start(config: Config) -> "Pool":
        """The pool, after one connection that proves the server and the credentials (P-D2), which stays in it."""
        pool = Pool(config)
        pool.release(pool.acquire())
        return pool

    def acquire(self) -> Conn:
        """An idle connection, a new one below the cap, or the next one given back within POOL_WAIT."""
        until = Until.within(POOL_WAIT)
        if until.passed():
            raise until.failure(NO_CONNECTION)
        with self.lock:
            while True:
                if self.idle:
                    conn = self.idle.pop()
                    self.lock.release()
                    try:
                        fit = self.checked(conn)
                    finally:
                        self.lock.acquire()
                    if fit is not None:
                        return fit
                    self.open = max(0, self.open - 1)
                    conn.terminate()
                    self.lock.notify()
                    continue
                if self.open < self.config.size:
                    self.open += 1
                    break
                left = until.left()
                if left is not None and left <= 0:
                    raise busy(DEADLINE) if until.request else busy(NO_CONNECTION)
                self.lock.wait(left)
        try:
            return self.config.connect()
        except BaseException:
            self.release(None)
            raise

    def checked(self, conn: Conn) -> Optional[Conn]:
        """An idle connection fit to hand out: idle under IDLE_CLOSE, and checked with a round trip after
        IDLE_CHECK."""
        idle = time.monotonic() - conn.idle_since
        if idle >= IDLE_CLOSE or (idle >= IDLE_CHECK and not conn.alive()):
            return None
        return conn

    def release(self, conn: Optional[Conn]) -> None:
        """Gives a connection back: kept idle when it is healthy and idle (no transaction open, nothing cancelled),
        else closed and its place freed. Idle connections past IDLE_CLOSE are closed on the way."""
        closing = []
        with self.lock:
            if conn is not None and not conn.broken and not conn.cancelled and conn.status == ord("I"):
                conn.idle_since = time.monotonic()
                self.idle.append(conn)
            else:
                if conn is not None:
                    closing.append(conn)
                self.open = max(0, self.open - 1)
            now = time.monotonic()
            stale = [c for c in self.idle if now - c.idle_since >= IDLE_CLOSE]
            self.idle = [c for c in self.idle if now - c.idle_since < IDLE_CLOSE]
            self.open = max(0, self.open - len(stale))
            closing += stale
            # one waiter for each connection or place this frees: the one given back, and each stale one closed
            self.lock.notify(1 + len(stale))
        for c in closing:
            c.terminate()

    def close_idle(self) -> None:
        """Closes the idle connections: the `Database` is gone."""
        with self.lock:
            closing, self.idle = self.idle, []
            self.open = max(0, self.open - len(closing))
        for c in closing:
            c.terminate()

    def open_count(self) -> int:
        with self.lock:
            return self.open


class Session:
    """One `Db`'s connection, given back to its pool when the `Db` (and any `Tx` made from it) is gone."""

    def __init__(self, pool: Pool):
        self.pool = pool
        self.conn: Optional[Conn] = pool.acquire()

    def connection(self) -> Conn:
        if self.conn is None or self.conn.broken:
            raise unavailable(UNAVAILABLE)
        return self.conn

    def in_transaction(self) -> bool:
        """Whether the connection is in a live transaction (its last status `T`)."""
        return self.conn is not None and not self.conn.broken and self.conn.status == ord("T")

    def open_transaction(self) -> bool:
        """Whether the connection is in a transaction, live or failed, that a rollback would end."""
        return self.conn is not None and not self.conn.broken and self.conn.status in b"TE"

    def run(self, sql: str, oids, params, savepoint: bool) -> Answer:
        """One statement with its parameters, run alone (`Db`), or under a savepoint in the same round trip (`Tx`), so
        a failure leaves the transaction as it was before the statement, as SQLite leaves it (P-D8). A server's
        refusal carries its SQLSTATE as the failure's `sqlstate`."""
        if "\0" in sql:
            raise unavailable("statement contains NUL")
        conn = self.connection()
        data = b""
        if savepoint:
            data += extended("SAVEPOINT fortis", [], [])
        data += extended(sql, oids, params)
        if savepoint:
            data += extended("RELEASE SAVEPOINT fortis", [], [])
        data += sync()
        try:
            answer, code = conn.exchange(data)
            if code is None:
                if savepoint:
                    # the statement's own tag, not its savepoint's
                    tag = answer.tags[1] if len(answer.tags) > 1 else ""
                    answer.affected, answer.tag = affected(tag), tag
                return answer
            failure = server_error(code)
            failure.sqlstate = code
        except Exception as e:
            from .data import DataError
            if not isinstance(e, DataError):
                raise
            failure = e
        if savepoint and not conn.broken and conn.status == ord("E"):
            # cleanup, within its own limit: the request's deadline may be what failed the statement
            try:
                _, error = conn.exchange_until(simple("ROLLBACK TO SAVEPOINT fortis; RELEASE SAVEPOINT fortis"),
                                               Until(time.monotonic() + BUSY_TIMEOUT, False))
                if error is not None or conn.status != ord("T"):
                    conn.broken = True
            except Exception:
                conn.broken = True
        raise failure

    def simple(self, sql: str) -> Answer:
        """Transaction control and other fixed statements, by the simple query protocol."""
        return self._simple(sql, Until.for_request())

    def simple_within(self, sql: str, limit: float) -> Answer:
        """A cleanup statement, within `limit` of the client's own rather than the request's deadline."""
        return self._simple(sql, Until(time.monotonic() + limit, False))

    def _simple(self, sql: str, until: Until) -> Answer:
        answer, error = self.connection().exchange_until(simple(sql), until)
        if error is not None:
            raise server_error(error)
        return answer

    def close(self) -> None:
        conn, self.conn = self.conn, None
        self.pool.release(conn)


# ---- migration files (Platform 5.3; P-D11) ---------------------------------------------------------------------------

class Refused(Exception):
    """A migration file refused before anything of it runs: the fixed message, naming the file's number."""


_WS = " \t\n\r\x0c\x0b"
_REFUSED = ("BEGIN", "START", "COMMIT", "END", "ROLLBACK", "ABORT", "SAVEPOINT", "RELEASE", "PREPARE", "SET", "RESET",
            "DISCARD", "COPY", "LISTEN", "UNLISTEN", "DEALLOCATE", "DO")
_OCTAL, _HEX = "01234567", "0123456789abcdefABCDEF"
_CONTROL = {"b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t"}


def _escaped(body: str) -> str:
    """An `E'...'` string's text as PostgreSQL reads its backslash escapes, for the kit-table check (deep review P1-5):
    `\\b`, `\\f`, `\\n`, `\\r` and `\\t`; an octal byte of one to three digits (its low eight bits); a hex byte of one or
    two digits after `\\x`; a code point of four hex digits after `\\u` or eight after `\\U`; any other character after a
    backslash as itself; and `''` as one quote. A byte of 128 or more, or a code point that is no character, reads as
    U+FFFD: it spells no ASCII name. fortis-runtime's `postgres_split::escaped` is the same."""
    out: List[str] = []
    i, n = 0, len(body)

    def run(k: int, allowed: str, most: int) -> int:
        """Where a run of at most `most` of the `allowed` digits from `k` ends."""
        end = k
        while end < n and end - k < most and body[end] in allowed:
            end += 1
        return end

    def byte(value: int) -> str:
        return chr(value) if value < 0x80 else "\ufffd"
    while i < n:
        c = body[i]
        if c == "'":
            out.append("'")
            i += 2
        elif c != "\\" or i + 1 == n:
            out.append(c)
            i += 1
        else:
            e = body[i + 1]
            width = {"u": 4, "U": 8}.get(e, 0)
            if e in _CONTROL:
                out.append(_CONTROL[e])
                i += 2
            elif e in _OCTAL:
                end = run(i + 1, _OCTAL, 3)
                out.append(byte(int(body[i + 1:end], 8) & 0xFF))
                i = end
            elif e == "x" and run(i + 2, _HEX, 2) > i + 2:
                end = run(i + 2, _HEX, 2)
                out.append(byte(int(body[i + 2:end], 16)))
                i = end
            elif width and run(i + 2, _HEX, width) == i + 2 + width:
                point = int(body[i + 2:i + 2 + width], 16)
                out.append(chr(point) if point < 0x110000 and not 0xD800 <= point <= 0xDFFF else "\ufffd")
                i += 2 + width
            else:
                out.append(e)
                i += 2
    return "".join(out)


def _ident_start(c: str) -> bool:
    return not c.isascii() or c.isalpha() or c == "_"


def _ident_part(c: str) -> bool:
    return not c.isascii() or c.isalnum() or c in "_$"


def _ascii_upper(s: str) -> str:
    return "".join(c.upper() if c.isascii() else c for c in s)


def _same(a: Optional[str], b: str) -> bool:
    return a is not None and (a == b or (a.isascii() and b.isascii() and a.lower() == b.lower()))


def refused_keyword(first: List[str]) -> Optional[str]:
    """The keyword a statement's first words make refused, as the message names it."""
    word = first[0] if first else ""
    second = first[1] if len(first) > 1 else ""
    if (word, second) == ("PREPARE", "TRANSACTION"):
        return "PREPARE TRANSACTION"
    if (word, second) in (("COMMIT", "PREPARED"), ("ROLLBACK", "PREPARED")):
        return word + " PREPARED"
    if word == "SET" and second in ("LOCAL", "CONSTRAINTS"):
        return None
    return word if word in _REFUSED else None


def split(number: int, sql: str) -> List[str]:
    """The statements of a migration file, as psql splits a script (each without the whitespace around it; a statement
    of only comments is none), or `Refused` with its fixed message, naming the file's number, when a statement controls
    the transaction, changes the session beyond the file, or copies, or when the file names a kit table outside a
    comment. fortis-runtime's `postgres_split::split` is the same lexer (tests/cases/data/postgres_split.json): `--`
    and nested `/* */` comments, `'...'` (with `''`), `E'...'` (with backslash escapes), `U&'...'`, `B'...'`, `X'...'`,
    `N'...'`, `$tag$...$tag$` and `"..."`. A `;` ends a statement outside parentheses and outside a `BEGIN ... END` or
    `CASE ... END` that is not the statement's first word (psql's rule, so that a function body of `BEGIN ATOMIC ...
    END` stays whole)."""
    def refused(why: str) -> Refused:
        return Refused(f"migration {number:04}: {why}")
    chars = sql
    n = len(chars)
    at = lambda k: chars[k] if 0 <= k < n else None
    statements: List[str] = []
    visible: List[str] = []
    start = i = 0
    parens = begins = words = 0
    first: List[str] = []
    content = False

    def finish(frm: int, to: int, content: bool, first: List[str]) -> None:
        if not content:
            return
        keyword = refused_keyword(first)
        if keyword is not None:
            raise refused(f"{keyword} is not allowed")
        statements.append(chars[frm:to].strip(_WS))

    def prefixed(k: int, p: str) -> bool:
        return all(_same(at(k + m), pc) for m, pc in enumerate(p)) and not (k > 0 and _ident_part(chars[k - 1]))
    while i < n:
        c, nxt = chars[i], at(i + 1)
        if c == "-" and nxt == "-":
            while i < n and chars[i] != "\n":
                i += 1
            visible.append(" ")
            continue
        if c == "/" and nxt == "*":
            depth = 0
            while True:
                a, b = at(i), at(i + 1)
                if a == "/" and b == "*":
                    depth += 1
                    i += 2
                elif a == "*" and b == "/":
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                elif a is not None:
                    i += 1
                else:
                    raise refused("unterminated quote or comment")
            visible.append(" ")
            continue
        if c in _WS:
            visible.append(c)
            i += 1
            continue
        if c == ";" and parens == 0 and begins == 0:
            finish(start, i, content, first)
            visible.append(";")
            i += 1
            start = i
            words, content = 0, False
            first = []
            continue
        content = True
        quote = None
        if c == "'":
            quote = (i, False)
        elif prefixed(i, "E'"):
            quote = (i + 1, True)
        elif prefixed(i, "U&'"):
            quote = (i + 2, False)
        elif prefixed(i, "B'") or prefixed(i, "X'") or prefixed(i, "N'"):
            quote = (i + 1, False)
        if quote is not None:
            j = quote[0] + 1
            while True:
                ch = at(j)
                if ch is None:
                    raise refused("unterminated quote or comment")
                if ch == "\\" and quote[1]:
                    j += 2
                elif ch == "'" and at(j + 1) == "'":
                    j += 2
                elif ch == "'":
                    j += 1
                    break
                else:
                    j += 1
            # an E'' string as PostgreSQL reads it, so an escape cannot hide a name from the check
            visible.append(chars[i:quote[0] + 1] + _escaped(chars[quote[0] + 1:j - 1]) + "'" if quote[1] else chars[i:j])
            i = j
            continue
        if c == '"' or prefixed(i, 'U&"'):
            j = (i if c == '"' else i + 2) + 1
            while True:
                ch = at(j)
                if ch is None:
                    raise refused("unterminated quote or comment")
                if ch == '"' and at(j + 1) == '"':
                    j += 2
                elif ch == '"':
                    j += 1
                    break
                else:
                    j += 1
            visible.append(chars[i:j])
            i = j
            continue
        if c == "$" and not (i > 0 and _ident_part(chars[i - 1])):
            j = i + 1
            if at(j) is not None and _ident_start(chars[j]):
                while at(j) is not None and _ident_part(chars[j]) and chars[j] != "$":
                    j += 1
            if at(j) == "$":
                tag = chars[i:j + 1]
                k = j + 1
                while True:
                    if k + len(tag) > n:
                        raise refused("unterminated quote or comment")
                    if chars[k:k + len(tag)] == tag:
                        k += len(tag)
                        break
                    k += 1
                visible.append(chars[i:k])
                i = k
                continue
        if _ident_start(c):
            j = i + 1
            while at(j) is not None and _ident_part(chars[j]):
                j += 1
            word = _ascii_upper(chars[i:j])
            words += 1
            if word in ("BEGIN", "CASE"):
                if words > 1:
                    begins += 1
            elif word == "END" and begins > 0:
                begins -= 1
            if len(first) < 2:
                first.append(word)
            visible.append(chars[i:j])
            i = j
            continue
        if c == "(":
            parens += 1
        if c == ")" and parens > 0:
            parens -= 1
        if not first and not (c.isascii() and c.isalnum()) and c != "(":
            first.append("")
        visible.append(c)
        i += 1
    finish(start, n, content, first)
    # A kit table named outside a comment, in any quoting or body, is refused; so is a Unicode escape (`U&'...'`,
    # `U&"..."`) anywhere, even in a body run later, since it can spell a name the check cannot read (deep review P1-5).
    from .data import kit_tables
    lower = "".join(visible).lower()
    if any(table in lower for table in kit_tables()):
        raise refused("names a kit table")
    if "u&'" in lower or 'u&"' in lower:
        raise refused("U& is not allowed")
    return statements
