"""The interpreter's mail kit (`fortis.mail`; Platform 4.7; X-1419): addresses, the checks a message passes before
anything is sent, how a message is written, and the outbox a test reads. fortis-runtime's mail.rs is the same
algorithm for the VM and native code: tests/cases/mail/address.json and write.json hold the two to the same answers
and the same bytes.

The order of checks, so that every backend names the same failure (`mail.bad_message` with the first fault's field):
1. `recipients`: `to`, `cc` and `bcc` hold 1 to 100 addresses once duplicates are dropped (the local part compared
   exactly, the domain without regard to ASCII case);
2. header text, in this order: `subject`, `sender.name`, `replyTo.name`, `to[i].name`, `cc[i].name`, then each
   `attachments[i].name`: no control character (C0, DEL, C1, U+2028, U+2029) and at most 998 bytes of UTF-8; an
   attachment's name also 1 to 255 bytes, without `/` or `\\`;
3. `attachments[i].contentType`: `type/subtype`, both RFC 2045 tokens, nothing after them;
4. `headers[i]`: a field name of visible ASCII without `:`, none of the fifteen the kit writes itself, and a value of
   visible ASCII, spaces and tabs, the whole line at most 998 bytes;
5. the written message at most the mailer's limit (`mail.too_large` with that `limit`).

How a message is written (CR LF line ends, header lines folded at 78 characters between list items or words): `Date`,
`From`, `To` and `Cc` when they have addresses, `Reply-To` when given, `Subject`, `Message-ID`, `MIME-Version`, the
program's headers in order, then the content headers. A display name of visible ASCII and spaces without RFC 5322's
specials is written as it is, one with specials as a quoted string, and any other as RFC 2047 encoded words; a subject
of visible ASCII and spaces as it is, any other as encoded words. Bodies are quoted-printable, files base64; the
boundaries are `=_fortis_1` and `=_fortis_2`, which neither encoding can write."""
from __future__ import annotations

import base64 as _b64
import datetime
import re
import secrets
import threading
from dataclasses import dataclass, field
from typing import List, Optional, Tuple

BAD_ADDRESS = "mail.bad_address"
BAD_MESSAGE = "mail.bad_message"
BAD_SETTINGS = "mail.bad_settings"
TOO_LARGE = "mail.too_large"

DEFAULT_TIMEOUT_NS = 60 * 10**9
DEFAULT_MAX_SIZE = 10 * 1024 * 1024
MAX_RECIPIENTS = 100
LINE = 78                 # a header line folds past this many characters (RFC 5322 2.1.1)
MAX_LINE = 998            # no line is longer (RFC 5322 2.1.1)
BOUNDARIES = ("=_fortis_1", "=_fortis_2")
ATEXT = re.compile(r"[A-Za-z0-9!#$%&'*+/=?^_`{|}~-]+")
LABEL = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?")
FOLD_AT = re.compile(r"(?<=[^ ]) (?=[^ ])")                    # a single space between two words: where a header folds
TOKEN = re.compile(r"[!#$%&'*+\-.^_`{|}~0-9A-Za-z]+")       # RFC 2045 5.1's token
FIELD_NAME = re.compile(r"[!-9;-~]+")                         # RFC 5322 3.6.8's ftext
SPECIALS = set('()<>[]:;@\\,."')
OWN_HEADERS = ("date", "from", "sender", "to", "cc", "bcc", "reply-to", "subject", "message-id", "mime-version",
               "content-type", "content-transfer-encoding", "content-disposition", "return-path", "received")
ATTRIBUTE_CHAR = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$&+-.^_`|~")
DAYS = ("Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun")
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")


class Refused(Exception):
    def __init__(self, code: str, **payload):
        super().__init__(code)
        self.code, self.payload = code, payload


# ---- addresses -----------------------------------------------------------------------------------------------------

def parse_address(text: str) -> str:
    """`text` as an address, unchanged, or Refused(mail.bad_address): a dot-atom local part of at most 64 bytes, `@`,
    and one or more labels of letters, digits and `-` (not first or last), each at most 63 bytes; at most 254 bytes in
    all, ASCII only."""
    if not text or len(text) > 254 or not text.isascii() or text.count("@") != 1:
        raise Refused(BAD_ADDRESS)
    local, domain = text.split("@")
    if not 1 <= len(local) <= 64 or any(not ATEXT.fullmatch(atom) for atom in local.split(".")):
        raise Refused(BAD_ADDRESS)
    if any(len(label) > 63 or not LABEL.fullmatch(label) for label in domain.split(".")):
        raise Refused(BAD_ADDRESS)
    return text


def address_key(address: str) -> str:
    """The address as recipients are compared: the local part exactly, the domain without regard to ASCII case."""
    local, _, domain = address.rpartition("@")
    return local + "@" + domain.lower()


# ---- the message's checks ------------------------------------------------------------------------------------------

@dataclass
class Mailbox:
    address: str
    name: Optional[str] = None


@dataclass
class File:
    name: str
    content_type: str
    content: bytes


@dataclass
class Draft:
    """A message as the program built it: what `Message`'s fields hold, with the HTML fragment's text."""
    sender: Mailbox
    to: List[Mailbox]
    subject: str
    text: str
    cc: List[Mailbox] = field(default_factory=list)
    bcc: List[Mailbox] = field(default_factory=list)
    reply_to: Optional[Mailbox] = None
    html: Optional[str] = None
    attachments: List[File] = field(default_factory=list)
    headers: List[Tuple[str, str]] = field(default_factory=list)


@dataclass
class Written:
    """A message as it was handed to the transport (`Sent`), with its envelope."""
    sender: str
    recipients: List[str]
    subject: str
    text: str
    html: Optional[str]
    attachments: List[str]
    data: str
    message_id: str = ""          # without its angle brackets, for the span (Platform 6.6)


def control(c: str) -> bool:
    """A character header text must not hold: C0, DEL, C1, U+2028 and U+2029."""
    o = ord(c)
    return o < 0x20 or 0x7F <= o <= 0x9F or o in (0x2028, 0x2029)


def recipients(d: Draft) -> List[str]:
    """`to`, `cc` and `bcc`, in that order, each once."""
    out, seen = [], set()
    for m in d.to + d.cc + d.bcc:
        k = address_key(m.address)
        if k not in seen:
            seen.add(k)
            out.append(m.address)
    return out


def check(d: Draft) -> List[str]:
    """The envelope's recipients of a message that passes its checks, or Refused(mail.bad_message, field=...) naming
    the first fault (the module's order)."""
    def bad(f: str):
        raise Refused(BAD_MESSAGE, field=f)
    rcpt = recipients(d)
    if not 1 <= len(rcpt) <= MAX_RECIPIENTS:
        bad("recipients")
    texts = [("subject", d.subject)]
    texts += [("sender.name", d.sender.name)]
    texts += [("replyTo.name", d.reply_to.name)] if d.reply_to is not None else []
    texts += [(f"to[{i}].name", m.name) for i, m in enumerate(d.to)]
    texts += [(f"cc[{i}].name", m.name) for i, m in enumerate(d.cc)]
    for where, text in texts:
        if text is not None and (any(control(c) for c in text) or len(text.encode("utf-8")) > MAX_LINE):
            bad(where)
    for i, f in enumerate(d.attachments):
        n = len(f.name.encode("utf-8"))
        if not 1 <= n <= 255 or "/" in f.name or "\\" in f.name or any(control(c) for c in f.name):
            bad(f"attachments[{i}].name")
    for i, f in enumerate(d.attachments):
        kind, slash, sub = f.content_type.partition("/")
        # RFC 6838 4.2 names a type and a subtype in at most 127 characters each, so the line stays far below 998 (D-2905)
        if not slash or not TOKEN.fullmatch(kind) or not TOKEN.fullmatch(sub) or len(kind) > 127 or len(sub) > 127:
            bad(f"attachments[{i}].contentType")
    for i, (name, value) in enumerate(d.headers):
        if (not FIELD_NAME.fullmatch(name) or name.lower() in OWN_HEADERS
                or any(not (c == "\t" or " " <= c <= "~") for c in value) or len(name) + 2 + len(value) > MAX_LINE):
            bad(f"headers[{i}]")
    return rcpt


# ---- writing -------------------------------------------------------------------------------------------------------

def date(seconds: int) -> str:
    """RFC 5322's date of an instant `seconds` after the epoch, in UTC: `Thu, 01 Jan 1970 00:00:00 +0000`."""
    t = datetime.datetime(1970, 1, 1) + datetime.timedelta(seconds=seconds)
    return f"{DAYS[t.weekday()]}, {t.day:02d} {MONTHS[t.month - 1]} {t.year:04d} {t.hour:02d}:{t.minute:02d}:{t.second:02d} +0000"


def encoded_words(text: str) -> List[str]:
    """`text` as RFC 2047 encoded words (`=?UTF-8?B?...?=`), each at most 75 characters and whole characters."""
    out, chunk = [], b""
    for c in text:
        b = c.encode("utf-8")
        if len(chunk) + len(b) > 45:
            out.append(chunk)
            chunk = b""
        chunk += b
    if chunk or not out:
        out.append(chunk)
    return ["=?UTF-8?B?" + _b64.b64encode(w).decode("ascii") + "?=" for w in out]


def plain(text: str) -> bool:
    return all(" " <= c <= "~" for c in text)


def words(text: str, name: bool) -> List[str]:
    """A display name's (`name`) or a subject's pieces, which a header may fold between: the text as it is, a name with
    specials as one quoted string, or, for any other text and for a piece too long for a line of its own, encoded
    words: a header line holds one piece of at most 77 characters, or several within 78, never 998."""
    if plain(text) and "=?" not in text:
        quoted = name and bool(SPECIALS & set(text))
        # a fold goes only at a single space between two words: a run of spaces stays in its piece, whose length the
        # line's limit then bounds, so no run of spaces makes a line longer than 998 (D-2905)
        pieces = ['"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'] if quoted else FOLD_AT.split(text)
        if all(len(p) <= LINE - 1 for p in pieces):
            return pieces
    return encoded_words(text)


def mailbox(m: Mailbox) -> List[str]:
    if m.name is None or not m.name.strip(" "):
        return [m.address]
    return words(m.name, True) + ["<" + m.address + ">"]


def fold(name: str, pieces: List[Tuple[str, str]]) -> str:
    """A header line `name: ...` of pieces, each (the separator before it, the piece): folded before a piece that would
    take the line past 78 characters, never before an empty piece, so that unfolding gives the line back."""
    line, out = name + ":", []
    for i, (sep, piece) in enumerate(pieces):
        sep = " " if i == 0 else sep
        if i > 0 and piece and len(line) + len(sep) + len(piece) > LINE:
            out.append(line + sep.rstrip(" "))
            line = " " + piece
        else:
            line += sep + piece
    out.append(line)
    return "\r\n".join(out)


def addresses(name: str, ms: List[Mailbox]) -> str:
    pieces = []
    for i, m in enumerate(ms):
        for j, p in enumerate(mailbox(m)):
            pieces.append(((", " if i else " ") if j == 0 else " ", p))
    return fold(name, pieces)


def subject(text: str) -> str:
    return fold("Subject", [(" ", w) for w in words(text, False)])


def lines(text: str) -> List[str]:
    """The lines of a body: CR LF, a lone CR and a lone LF each end one; a final line end starts no line of its own."""
    out = re.split(r"\r\n|\r|\n", text)
    if len(out) > 1 and out[-1] == "":
        out.pop()
    return out


def quoted_printable(text: str) -> str:
    """`text` in quoted-printable (RFC 2045 6.7), lines of at most 76 characters, each ending CR LF."""
    out = []
    for line in lines(text):
        data = line.encode("utf-8")
        tokens = []
        for i, b in enumerate(data):
            last = i == len(data) - 1
            if 33 <= b <= 126 and b != 61 or b in (9, 32) and not last:
                tokens.append(chr(b))
            else:
                tokens.append(f"={b:02X}")
        cur = ""
        for t in tokens:
            if len(cur) + len(t) > 75:
                out.append(cur + "=")
                cur = ""
            cur += t
        out.append(cur)
    return "".join(l + "\r\n" for l in out)


def base64_lines(data: bytes) -> str:
    text = _b64.b64encode(data).decode("ascii")
    return "".join(text[i:i + 76] + "\r\n" for i in range(0, len(text), 76)) or "\r\n"


def escape(text: str) -> str:
    """Text in HTML, as the `html` binding escapes it (LR 16.1)."""
    from interpreter.web import escape as html_escape
    return html_escape(text)


def document(subject_text: str, fragment: str) -> str:
    """The HTML part's document: the subject, escaped, as its title, and the fragment as its body."""
    return ('<!DOCTYPE html><html><head><meta charset="utf-8"><title>' + escape(subject_text)
            + "</title></head><body>" + fragment + "</body></html>")


def parameter(attribute: str, value: str) -> str:
    """A MIME parameter: a quoted string when the value is visible ASCII and spaces, else RFC 2231's `attribute*`."""
    if plain(value):
        return attribute + '="' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'
    return attribute + "*=utf-8''" + "".join(chr(b) if chr(b) in ATTRIBUTE_CHAR else f"%{b:02X}" for b in value.encode("utf-8"))


def text_part() -> List[str]:
    return ["Content-Type: text/plain; charset=utf-8", "Content-Transfer-Encoding: quoted-printable"]


def html_part() -> List[str]:
    return ["Content-Type: text/html; charset=utf-8", "Content-Transfer-Encoding: quoted-printable"]


def multipart(kind: str, boundary: str, parts: List[Tuple[List[str], str]]) -> Tuple[List[str], str]:
    """A multipart entity's headers and body: each part's headers, a blank line and its body (which ends CR LF), between
    the boundary's delimiters. Each delimiter after a body starts with a CR LF of its own, which belongs to it (RFC 2046
    5.1.1), so a part's last line keeps its line end (D-2901)."""
    body = "".join("--" + boundary + "\r\n" + "".join(h + "\r\n" for h in hs) + "\r\n" + b + "\r\n" for hs, b in parts)
    return [f'Content-Type: multipart/{kind}; boundary="{boundary}"'], body + "--" + boundary + "--\r\n"


def write(d: Draft, date_text: str, message_id: str) -> Written:
    """The message as submitted, after `check`: its headers and its body, with CR LF line ends."""
    rcpt = check(d)
    head = ["Date: " + date_text, addresses("From", [d.sender])]
    if d.to:
        head.append(addresses("To", d.to))
    if d.cc:
        head.append(addresses("Cc", d.cc))
    if d.reply_to is not None:
        head.append(addresses("Reply-To", [d.reply_to]))
    head += [subject(d.subject), "Message-ID: <" + message_id + ">", "MIME-Version: 1.0"]
    head += [n + ": " + v for n, v in d.headers]
    html = document(d.subject, d.html) if d.html is not None else None
    content: Tuple[List[str], str] = (text_part(), quoted_printable(d.text))
    if html is not None:
        inner = BOUNDARIES[1] if d.attachments else BOUNDARIES[0]
        content = multipart("alternative", inner, [content, (html_part(), quoted_printable(html))])
    if d.attachments:
        files = []
        for f in d.attachments:
            hs = [fold("Content-Type", [(" ", f.content_type + ";"), (" ", parameter("name", f.name))]),
                  fold("Content-Disposition", [(" ", "attachment;"), (" ", parameter("filename", f.name))]),
                  "Content-Transfer-Encoding: base64"]
            files.append((hs, base64_lines(f.content)))
        content = multipart("mixed", BOUNDARIES[0], [content] + files)
    data = "".join(h + "\r\n" for h in head + content[0]) + "\r\n" + content[1]
    return Written(sender=d.sender.address, recipients=rcpt, subject=d.subject, text=d.text, html=html,
                   attachments=[f.name for f in d.attachments], data=data, message_id=message_id)


def message_id(number: Optional[int], sender: str) -> str:
    """`32 hexadecimal digits @ the sender's domain`: an outbox's count, or 128 random bits for a server mailer."""
    digits = f"{number:032x}" if number is not None else secrets.token_hex(16)
    return digits + "@" + sender.rpartition("@")[2]


# ---- mailers and outboxes ------------------------------------------------------------------------------------------

class Outbox:
    """What an outbox keeps, in the host: the messages its mailers wrote, and the count its message IDs come from. It is
    a handle: a copy of an `Outbox`, or of a mailer that keeps one, keeps the same outbox, as fortis-runtime's `Arc` does
    on the VM and natively (D-3074)."""
    def __init__(self):
        self.lock = threading.Lock()
        self.sent: List[Written] = []
        self.count = 0

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self


@dataclass(frozen=True)
class Settings:
    """A mailer: the server's settings (None for an outbox's mailer, which keeps `outbox`), its limits and the
    authorities it trusts beside the system's (PEM text)."""
    host: str = "outbox"
    port: int = 587
    security: str = "StartTls"
    user: Optional[str] = None
    password: Optional[str] = None
    hello: str = "localhost"
    loopback: bool = False
    hosts: Optional[frozenset] = None
    timeout_ns: int = DEFAULT_TIMEOUT_NS
    max_size: int = DEFAULT_MAX_SIZE
    trust: tuple = ()
    outbox: Optional[Outbox] = field(default=None, compare=False)


def hello_ok(name: str) -> bool:
    """A `hello` name: a domain name of labels of at most 63 bytes, or an address literal (`[192.0.2.1]`,
    `[IPv6:...]`, without a zone, which RFC 5321 4.1.3 has no place for), as fortis-runtime's `hello_ok` reads it
    (D-3075)."""
    import ipaddress
    if name.startswith("[") and name.endswith("]"):
        inner = name[1:-1]
        try:
            if inner[:5].isascii() and inner[:5].lower() == "ipv6:":
                return "%" not in inner and ipaddress.ip_address(inner[5:]).version == 6
            return ipaddress.ip_address(inner).version == 4
        except ValueError:
            return False
    return len(name.encode("utf-8")) <= 253 and all(len(l) <= 63 and LABEL.fullmatch(l) for l in name.split("."))


def host_ok(host: str) -> bool:
    """A server's host: a name or an IP address as the client reads one (egress.py), without a port or a scheme."""
    from interpreter import egress
    return egress.read(host) is not None


def create(host: str, port: int, security: str, user: Optional[str], password: Optional[str], hello: str,
           loopback: bool, hosts) -> Settings:
    """`Mailer.create`'s settings, or Refused(mail.bad_settings) naming the field: a host that is no host, a `hello`
    that is no domain name or address literal, a login with `Plain`, or a user or password holding NUL, which RFC 4616's
    `AUTH PLAIN` uses to separate them (D-2904)."""
    if not host_ok(host):
        raise Refused(BAD_SETTINGS, field="host")
    if not hello_ok(hello):
        raise Refused(BAD_SETTINGS, field="hello")
    if user is not None and security == "Plain":
        raise Refused(BAD_SETTINGS, field="login")
    if "\0" in (user or "") or "\0" in (password or ""):
        raise Refused(BAD_SETTINGS, field="login")
    return Settings(host=host, port=port, security=security, user=user, password=password, hello=hello,
                    loopback=loopback, hosts=hosts)


def check_trust(pem: str) -> str:
    """The PEM text of `trusting`, or Refused(mail.bad_settings, field=certificates)."""
    from interpreter import http_client
    try:
        return http_client.check_trust(pem)
    except http_client.Refused:
        raise Refused(BAD_SETTINGS, field="certificates")


def send(s: Settings, d: Draft, now_seconds: int) -> Written:
    """Checks and writes the message, then keeps it (an outbox's mailer) or submits it (smtp.py). A message that passes
    its checks is counted in `mail_send_duration_seconds` under its server (`outbox` for an outbox's mailer) and its
    outcome; one that fails them is not, since nothing was sent (Platform 4.7, 6.6)."""
    import time
    from interpreter import metrics
    started = time.monotonic_ns()
    if s.outbox is not None:
        with s.outbox.lock:
            number = s.outbox.count + 1
            w = write(d, date(now_seconds), message_id(number, d.sender.address))
            if len(w.data) > s.max_size:
                raise Refused(TOO_LARGE, limit=s.max_size)
            s.outbox.count = number
            s.outbox.sent.append(w)
        metrics.REGISTRY.record_mail("outbox", "sent", time.monotonic_ns() - started)
        return w
    w = write(d, date(now_seconds), message_id(None, d.sender.address))
    if len(w.data) > s.max_size:
        raise Refused(TOO_LARGE, limit=s.max_size)
    submit(s, w, started)
    return w


OUTCOMES = {"mail.rejected": "rejected", "mail.deferred": "deferred"}


def submit(s: Settings, w: Written, started: int) -> None:
    """Submits a written message to the mailer's server in one SMTP session (smtp.py): one `CLIENT` span, `mail send`,
    whose status is `ERROR` with the failure's code when it fails, and the metric's outcome `sent`, `rejected`,
    `deferred` or `failed` (Platform 6.6)."""
    import time
    from interpreter import metrics, smtp, tracing
    span = tracing.start("mail send", 3, {"server.address": s.host, "server.port": s.port,
                                          "fortis.mail.recipients": len(w.recipients), "fortis.mail.message_id": w.message_id})
    outcome = "failed"
    try:
        smtp.session(s, w)
        outcome = "sent"
    except Refused as r:
        outcome = OUTCOMES.get(r.code, "failed")
        if span is not None:
            span.error(r.code)
        raise
    finally:
        metrics.REGISTRY.record_mail(s.host, outcome, time.monotonic_ns() - started)
        tracing.finish(span)
