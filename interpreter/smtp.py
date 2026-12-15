"""The mail kit's SMTP session (`fortis.mail`; Platform 4.7; X-1419): one message, one session, on Python's sockets and
`ssl`. fortis-runtime's mail.rs is the same algorithm for the VM and native code: tests/cases/mail/smtp.json runs every
rule below in both languages against one scripted server (tests/python/mail_kit/scripted_smtp.py), the commands sent
byte for byte and the failure with its payload.

1. Connecting is the client's (http_client.py): the host is checked against the `Network`'s rules before any lookup
   (`network.not_allowed`; a test's `Network` reaches loopback only, `network.unreachable`), then looked up and
   connected to. With `Tls` the TLS handshake follows at once: TLS 1.2 or 1.3, the certificate verified for the host
   against the system's authorities and the mailer's own; one that does not verify is `mail.untrusted_certificate`,
   any other failure to agree a secure connection `mail.insecure`.
2. A reply is lines `NNN-text` ending with `NNN text` (or `NNN` alone), each ending CR LF and at most 512 bytes with it,
   at most 100 lines, every line with the same code, 200 to 599; anything else, a connection that ends before the
   reply does included, is `mail.bad_reply`. Only the code and the enhanced status of the last line (`5.1.1`, RFC
   3463) are kept, never the server's text.
3. The greeting is 220, then `EHLO` with the mailer's `hello`; a 5xx is `mail.rejected` and a 4xx `mail.deferred`
   with `stage` `greeting` or `hello`, and any other code `mail.bad_reply`.
4. `StartTls`: the `EHLO` reply must list `STARTTLS`, or the session ends with `QUIT` and `mail.insecure` before
   anything else is sent; then `STARTTLS`, whose reply must be 220 (else `QUIT` and `mail.insecure`) and must be all
   the server sent (else
   `mail.bad_reply`: bytes before the handshake would be read as if they came after it), the handshake, and `EHLO`
   again, whose reply alone is believed.
5. A login (only ever over TLS, since `Plain` with a login is refused when the mailer is made): `AUTH PLAIN` when the
   server lists `PLAIN`, else `AUTH LOGIN` when it lists `LOGIN`, each answered 235; neither listed is
   `mail.login_failed` with `reply` 0, and any other answer `mail.login_failed` with its code.
6. When the server announced `SIZE n` with n above 0 and the message is longer, `mail.too_large` with `limit` n. Then
   `MAIL FROM:<sender>` (with ` SIZE=bytes` when the server announced `SIZE`) and `RCPT TO:<address>` for each
   recipient in order, each answered 250 (or 251 for a recipient). The first refusal ends the transaction: after a
   recipient's, `RSET` is sent, so nothing reaches anyone; `stage` is `sender` or `recipient`.
7. `DATA`, 354, the message with every line that starts with `.` given one more (RFC 5321 4.5.2), then `.`; 250 is
   success, and a refusal of either has `stage` `data`.
8. `QUIT` after success and after every refusal the server sent, its reply waited for at most one second.

Every read and write is within one deadline for the whole session, the mailer's timeout or the request's remaining
deadline when that is sooner (`mail.timeout`)."""
from __future__ import annotations

import base64
import re
import socket
import ssl
import time
from typing import List, Optional, Tuple

from interpreter import http_client
from interpreter.mail import Refused, Written

REJECTED = "mail.rejected"
DEFERRED = "mail.deferred"
LOGIN_FAILED = "mail.login_failed"
INSECURE = "mail.insecure"
UNTRUSTED = "mail.untrusted_certificate"
TIMEOUT = "mail.timeout"
BAD_REPLY = "mail.bad_reply"
TOO_LARGE = "mail.too_large"

MAX_REPLY_LINE = 512
MAX_REPLY_LINES = 100
QUIT_WAIT = 1.0
STATUS = re.compile(r"[245]\.[0-9]{1,3}\.[0-9]{1,3}")


class _Late(Exception):
    """The session's deadline passed."""


class _Bad(Exception):
    """The server sent what is not an SMTP reply."""


class _Conn:
    """A session's connection: plain, or TLS over it; reads replies within the deadline."""

    def __init__(self, sock, deadline: http_client._Deadline):
        self.sock, self.deadline, self.buf = sock, deadline, b""

    def _timeout(self):
        try:
            self.sock.settimeout(self.deadline.left())
        except socket.timeout:
            raise _Late()

    def send(self, data: bytes):
        self._timeout()
        try:
            self.sock.sendall(data)
        except socket.timeout:
            raise _Late()
        except OSError:
            raise _Bad()

    def command(self, line: str):
        self.send(line.encode("ascii") + b"\r\n")

    def _line(self) -> bytes:
        while True:
            end = self.buf.find(b"\n")
            if end >= 0:
                line, self.buf = self.buf[:end + 1], self.buf[end + 1:]
                if len(line) > MAX_REPLY_LINE or not line.endswith(b"\r\n"):
                    raise _Bad()
                return line[:-2]
            if len(self.buf) > MAX_REPLY_LINE:
                raise _Bad()
            self._timeout()
            try:
                chunk = self.sock.recv(4096)
            except socket.timeout:
                raise _Late()
            except (OSError, ssl.SSLError):
                raise _Bad()
            if not chunk:
                raise _Bad()
            self.buf += chunk

    def reply(self) -> Tuple[int, str, List[str]]:
        """(the code, the enhanced status of its last line or "", the text of every line)."""
        lines: List[str] = []
        code = None
        while True:
            raw = self._line()
            if len(lines) == MAX_REPLY_LINES:
                raise _Bad()
            try:
                text = raw.decode("ascii")
            except UnicodeDecodeError:
                raise _Bad()
            if len(text) < 3 or not text[:3].isdigit() or not 200 <= int(text[:3]) <= 599 or len(text) > 3 and text[3] not in "- ":
                raise _Bad()
            if code is not None and int(text[:3]) != code:
                raise _Bad()
            code = int(text[:3])
            lines.append(text[4:])
            if len(text) == 3 or text[3] == " ":
                break
        first = lines[-1].split(" ", 1)[0]
        return code, first if STATUS.fullmatch(first) else "", lines


def _refusal(stage: str, code: int, status: str) -> Refused:
    if 500 <= code <= 599:
        return Refused(REJECTED, stage=stage, reply=code, status=status)
    if 400 <= code <= 499:
        return Refused(DEFERRED, stage=stage, reply=code, status=status)
    raise _Bad()


def _quit(c: _Conn):
    """`QUIT`, its reply waited for at most a second; what happens to it changes nothing."""
    try:
        c.command("QUIT")
        c.deadline = http_client._Deadline(int(min(QUIT_WAIT, max(c.deadline.at - time.monotonic(), 0.001)) * 1e9))
        c.reply()
    except (_Late, _Bad, Refused, socket.timeout, OSError, ssl.SSLError):
        pass


def _extensions(lines: List[str]) -> dict:
    """The keywords an `EHLO` reply lists after its first line, in upper case, with their parameters: a keyword listed
    twice keeps its first line's, except `AUTH`, whose mechanisms are every `AUTH` line's, in order, as smtp.rs reads
    them (D-2906)."""
    out = {}
    for line in lines[1:]:
        words = [w for w in re.split(r"[\t\n\x0b\x0c\r ]", line) if w]     # Rust's ASCII whitespace, not \x1c to \x1f
        if words:
            key, params = words[0].upper(), [w.upper() for w in words[1:]]
            if key == "AUTH" and key in out:
                out[key] = out[key] + params
            elif key not in out:
                out[key] = params
    return out


def _url(s) -> http_client.Url:
    """The server as the client names a host: in lower case, an IPv6 address without its brackets."""
    host = s.host[1:-1] if s.host.startswith("[") and s.host.endswith("]") else s.host
    return http_client.Url(scheme="smtp", host=host.lower(), port=s.port, target="/")


def _tls(sock, s, deadline):
    """TLS over `sock`, the certificate verified for the server's host, as the client verifies one."""
    url = _url(s)
    try:
        return http_client._tls(sock, url, http_client.Settings(trust=s.trust), deadline)
    except http_client.Refused as r:
        raise Refused(UNTRUSTED if r.code == http_client.UNTRUSTED else INSECURE)


def dot_stuffed(data: str) -> bytes:
    """The message as DATA sends it: every line that starts with `.` given one more, then the `.` line."""
    lines = data.split("\r\n")
    if lines and lines[-1] == "":
        lines.pop()
    return "".join(("." + l if l.startswith(".") else l) + "\r\n" for l in lines).encode("ascii") + b".\r\n"


def session(s, w: Written) -> None:
    """Submits the written message to the mailer's server in one session; raises Refused."""
    from interpreter import request_limits as rl
    left = rl.remaining_ns()
    if left == 0:
        raise Refused(TIMEOUT)
    deadline = http_client._Deadline(s.timeout_ns if left is None else min(s.timeout_ns, left))
    try:
        sock = http_client._connect(_url(s), http_client.Settings(loopback=s.loopback, hosts=s.hosts), deadline)
    except socket.timeout:
        raise Refused(TIMEOUT)
    except http_client.Refused as r:
        raise Refused(r.code, **r.payload)              # the client's `network.not_allowed` and `network.unreachable`
    c = _Conn(sock, deadline)
    try:
        _run(c, s, w)
    except _Late:
        raise Refused(TIMEOUT)
    except _Bad:
        raise Refused(BAD_REPLY)
    except socket.timeout:
        raise Refused(TIMEOUT)
    finally:
        try:
            c.sock.close()
        except OSError:
            pass


def _expect(c: _Conn, stage: str, ok: Tuple[int, ...]) -> Tuple[int, List[str]]:
    code, status, lines = c.reply()
    if code in ok:
        return code, lines
    refusal = _refusal(stage, code, status)
    _quit(c)
    raise refusal


def _run(c: _Conn, s, w: Written) -> None:
    if s.security == "Tls":
        c.sock = _tls(c.sock, s, c.deadline)
    _expect(c, "greeting", (220,))
    c.command(f"EHLO {s.hello}")
    _, lines = _expect(c, "hello", (250,))
    ext = _extensions(lines)
    if s.security == "StartTls":
        if "STARTTLS" not in ext:
            _quit(c)                                      # QUIT, and nothing else, ends the session (D-2907)
            raise Refused(INSECURE)
        c.command("STARTTLS")
        code, _, _ = c.reply()
        if code != 220:
            _quit(c)
            raise Refused(INSECURE)
        if c.buf:
            raise _Bad()                                  # bytes the server sent before the handshake
        c.sock = _tls(c.sock, s, c.deadline)
        c.command(f"EHLO {s.hello}")
        _, lines = _expect(c, "hello", (250,))
        ext = _extensions(lines)                          # only what the server says inside TLS is believed
    if s.user is not None:
        if not isinstance(c.sock, ssl.SSLSocket):
            raise Refused(INSECURE)                       # never reached (`create` refuses a login with `Plain`); kept so
        _login(c, s, ext.get("AUTH", []))                 # that no later change can send a password in clear
    data = dot_stuffed(w.data)
    size = ext.get("SIZE")
    if size is not None:
        limit = int(size[0]) if size and size[0].isdigit() else 0
        if limit > 0 and len(w.data) > limit:
            _quit(c)
            raise Refused(TOO_LARGE, limit=limit)
    c.command(f"MAIL FROM:<{w.sender}>" + (f" SIZE={len(w.data)}" if size is not None else ""))
    _expect(c, "sender", (250,))
    for r in w.recipients:
        c.command(f"RCPT TO:<{r}>")
        code, status, _ = c.reply()
        if code not in (250, 251):
            refusal = _refusal("recipient", code, status)
            try:
                c.command("RSET")
                c.reply()
            except (_Late, _Bad):
                raise refusal
            _quit(c)
            raise refusal
    c.command("DATA")
    _expect(c, "data", (354,))
    c.send(data)
    _expect(c, "data", (250,))
    _quit(c)


def _login(c: _Conn, s, mechanisms: List[str]) -> None:
    def answer(ok: Tuple[int, ...]) -> int:
        code, _, _ = c.reply()
        if code not in ok:
            _quit(c)
            raise Refused(LOGIN_FAILED, reply=code)
        return code
    b64 = lambda t: base64.b64encode(t.encode("utf-8")).decode("ascii")
    if "PLAIN" in mechanisms:
        c.command("AUTH PLAIN " + b64(f"\0{s.user}\0{s.password}"))
        answer((235,))
    elif "LOGIN" in mechanisms:
        c.command("AUTH LOGIN")
        answer((334,))
        c.command(b64(s.user))
        answer((334,))
        c.command(b64(s.password))
        answer((235,))
    else:
        _quit(c)
        raise Refused(LOGIN_FAILED, reply=0)
