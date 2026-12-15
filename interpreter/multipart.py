"""Multipart form bodies (Platform 4.2, Uploads; X-1408), the peer of `fortis-runtime/src/multipart.rs`: the boundary a
request's `Content-Type` names, the parts of a `multipart/form-data` body, a file name made safe, a declared media type
normalised, the signature table of `detectedType()`, and the body the test client writes (`postForm`). The case tables
`tests/cases/forms/multipart.json`, `signatures.json` and `tests/cases/http/multipart_client.json` drive both.

- **The boundary.** One `Content-Type` field whose type is `multipart/form-data`, any case, else `UNSUPPORTED` (415);
  exactly one `boundary` parameter of 1 to 70 of RFC 2046's boundary characters, not ending in a space, quoted or not,
  else `BAD` (400). Other parameters are ignored.
- **The parts.** The preamble and epilogue are ignored. A delimiter is `--boundary` at the body's start or after a
  CRLF, then optional spaces and tabs and a CRLF; the closing one is `--boundary--`, which must come. A part's head
  is at most `HEAD` bytes and `LINES` lines, each ending in CRLF with no other CR or LF, each a token, a colon and a
  value without control characters other than tab; it has one `Content-Disposition: form-data` with one `name` and at
  most one `filename` (`filename*` and other parameters are ignored), at most one `Content-Type`, and at most one
  `Content-Transfer-Encoding`, which is `binary`, `8bit` or `7bit`. A quoted parameter runs to the next quote, with
  `%22`, `%0D` and `%0A` decoded, as browsers write them; the name and the file name must then be UTF-8. A part
  without a file name is a text field, whose content must be UTF-8. More than `PARTS` parts is refused. The content
  is never decoded: a nested multipart body is content like any other."""
from __future__ import annotations

from dataclasses import dataclass
from typing import List, Optional, Tuple

HEAD = 8 * 1024
LINES = 16
PARTS = 256
UNSUPPORTED = "unsupported"
BAD = "bad"
OCTET_STREAM = "application/octet-stream"

TCHAR = frozenset(b"!#$%&'*+-.^_`|~0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ")
BCHARS = frozenset(b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'()+_,-./:=? ")
WHITESPACE = " \t"


@dataclass
class Part:
    name: str
    file_name: Optional[str]           # as sent, escapes decoded; None for a text field
    content_type: Optional[str]        # the part's Content-Type as sent, or None
    data: bytes
    text: Optional[str] = None         # a text field's content

    def absent(self) -> bool:
        """An empty file input: a file part with an empty file name and no content."""
        return self.file_name == "" and not self.data


def boundary(headers) -> Tuple[str, Optional[bytes]]:
    """("ok", boundary) for a multipart form's `Content-Type`, (UNSUPPORTED, None) for another media type, or
    (BAD, None) for a missing, repeated or malformed boundary."""
    values = [v for k, v in headers if k.lower() == "content-type"]
    if len(values) != 1:
        return UNSUPPORTED, None
    pieces = values[0].split(";")
    if pieces[0].strip(WHITESPACE).lower() != "multipart/form-data":
        return UNSUPPORTED, None
    found = []
    for piece in pieces[1:]:
        if not piece.strip(WHITESPACE):
            continue
        key, eq, value = piece.partition("=")
        if not eq:
            return BAD, None
        if key.strip(WHITESPACE).lower() == "boundary":
            found.append(value.strip(WHITESPACE))
    if len(found) != 1:
        return BAD, None
    b = found[0]
    if len(b) >= 2 and b.startswith('"') and b.endswith('"'):
        b = b[1:-1]
    elif " " in b:
        return BAD, None
    if not b.isascii():
        return BAD, None
    raw = b.encode("ascii")
    if not 1 <= len(raw) <= 70 or raw.endswith(b" ") or not all(c in BCHARS for c in raw):
        return BAD, None
    return "ok", raw


def _unescape(value: bytes) -> bytes:
    out, i = bytearray(), 0
    while i < len(value):
        three = value[i:i + 3].upper()
        if three in (b"%22", b"%0D", b"%0A"):
            out.append({b"%22": 0x22, b"%0D": 0x0D, b"%0A": 0x0A}[three])
            i += 3
        else:
            out.append(value[i])
            i += 1
    return bytes(out)


def _disposition(value: bytes):
    """(name, file name or None) of a `form-data` disposition, or None when it is not one."""
    at = value.find(b";")
    kind = (value if at < 0 else value[:at]).strip(b" \t")
    if kind.lower() != b"form-data":
        return None
    i, n = (len(value) if at < 0 else at), len(value)
    params = {}
    while True:
        while i < n and value[i] in b" \t":
            i += 1
        if i == n:
            break
        if value[i] != 0x3B:                                   # ;
            return None
        i += 1
        while i < n and value[i] in b" \t":
            i += 1
        if i == n:
            break
        start = i
        while i < n and value[i] in TCHAR:
            i += 1
        key = value[start:i].lower()
        if not key:
            return None
        while i < n and value[i] in b" \t":
            i += 1
        if i == n or value[i] != 0x3D:                         # =
            return None
        i += 1
        while i < n and value[i] in b" \t":
            i += 1
        if i < n and value[i] == 0x22:                         # a quoted value runs to the next quote
            end = value.find(b'"', i + 1)
            if end < 0:
                return None
            v, i = value[i + 1:end], end + 1
        else:
            start = i
            while i < n and value[i] in TCHAR:
                i += 1
            v = value[start:i]
            if not v:
                return None
        if key in (b"name", b"filename"):
            if key in params:
                return None
            params[key] = v
    if b"name" not in params:
        return None
    try:
        name = _unescape(params[b"name"]).decode("utf-8")
        file_name = _unescape(params[b"filename"]).decode("utf-8") if b"filename" in params else None
    except UnicodeDecodeError:
        return None
    return name, file_name


def _head(lines: List[bytes]):
    """A part's (name, file name, content type) from its head's lines, or None."""
    disposition, kind, encoding = [], [], []
    for line in lines:
        colon = line.find(b":")
        if colon <= 0 or not all(c in TCHAR for c in line[:colon]):
            return None
        value = line[colon + 1:].strip(b" \t")
        if any(c < 0x20 and c != 0x09 or c == 0x7F for c in value):
            return None
        key = line[:colon].lower()
        if key == b"content-disposition":
            disposition.append(value)
        elif key == b"content-type":
            kind.append(value)
        elif key == b"content-transfer-encoding":
            encoding.append(value)
    if len(disposition) != 1 or len(kind) > 1 or len(encoding) > 1:
        return None
    if encoding and encoding[0].lower() not in (b"binary", b"8bit", b"7bit"):
        return None
    got = _disposition(disposition[0])
    if got is None:
        return None
    return got[0], got[1], kind[0].decode("latin-1") if kind else None


def parse(body: bytes, b: bytes) -> Optional[List[Part]]:
    """The parts of a multipart body whose boundary is `b`, or None for a body that is not one (400)."""
    dash = b"--" + b
    if body.startswith(dash):
        at = len(dash)
    else:
        found = body.find(b"\r\n" + dash)
        if found < 0:
            return None
        at = found + 2 + len(dash)
    parts: List[Part] = []
    while True:
        if body.startswith(b"--", at):
            return parts                                       # the closing delimiter: the epilogue is ignored
        while at < len(body) and body[at] in b" \t":
            at += 1
        if not body.startswith(b"\r\n", at):
            return None
        at += 2
        if len(parts) == PARTS:
            return None
        start, lines = at, []
        while True:
            nl = body.find(b"\n", at)
            if nl < 0 or nl + 1 - start > HEAD:
                return None
            line = body[at:nl + 1]
            if not line.endswith(b"\r\n") or b"\r" in line[:-2]:
                return None
            at = nl + 1
            if line == b"\r\n":
                break
            lines.append(line[:-2])
            if len(lines) > LINES:
                return None
        head = _head(lines)
        if head is None:
            return None
        end = body.find(b"\r\n" + dash, at)
        if end < 0:
            return None
        part = Part(head[0], head[1], head[2], body[at:end])
        if part.file_name is None:
            try:
                part.text = part.data.decode("utf-8")
            except UnicodeDecodeError:
                return None
        parts.append(part)
        at = end + 2 + len(dash)


def file_name(raw: str) -> str:
    """A file name as the program sees it: the last segment after `/` or `\\`, without C0 and C1 controls or U+007F,
    in NFC, and empty for `.` or `..`. A name is never a path."""
    from interpreter.dispatch import nfc
    last = raw.replace("\\", "/").rsplit("/", 1)[-1]
    kept = nfc("".join(c for c in last if not (ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F)))
    return "" if kept in (".", "..") else kept


def media_type(declared: Optional[str]) -> str:
    """A declared media type in lower case without its parameters, or `application/octet-stream` for none or one that
    is not `type/subtype`."""
    if declared is None:
        return OCTET_STREAM
    kind = declared.split(";", 1)[0].strip(WHITESPACE).lower()
    top, slash, sub = kind.partition("/")
    token = lambda s: s != "" and all(ord(c) < 128 and ord(c) in TCHAR for c in s)
    return kind if slash and token(top) and token(sub) else OCTET_STREAM


def detected_type(data: bytes) -> Optional[str]:
    """The media type the content's first bytes show, from a fixed table, or None (`detectedType()`)."""
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    if data.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if data.startswith(b"GIF87a") or data.startswith(b"GIF89a"):
        return "image/gif"
    if len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "image/webp"
    if len(data) >= 12 and data[4:8] == b"ftyp" and data[8:12] in (b"avif", b"avis"):
        return "image/avif"
    if data.startswith(b"%PDF-"):
        return "application/pdf"
    if data[:4] in (b"PK\x03\x04", b"PK\x05\x06"):
        return "application/zip"
    return None


def limit_text(n: int) -> str:
    """A file limit as its message writes it: whole MiB or KiB, otherwise bytes."""
    if n > 0 and n % (1 << 20) == 0:
        return f"{n >> 20} MiB"
    if n > 0 and n % 1024 == 0:
        return f"{n >> 10} KiB"
    return "1 byte" if n == 1 else f"{n} bytes"


def csrf_fields(headers, body: bytes) -> Optional[List[str]]:
    """The `_csrf` text fields of a multipart form body (Platform 8.2), or None when the request is not one."""
    ok, b = boundary(headers)
    if ok != "ok":
        return None
    parts = parse(body, b)
    return [] if parts is None else [p.text for p in parts if p.name == "_csrf" and p.text is not None]


def _quoted(s: str) -> bytes:
    return s.encode("utf-8").replace(b'"', b"%22").replace(b"\r", b"%0D").replace(b"\n", b"%0A")


def encode(parts) -> Tuple[str, bytes]:
    """The `Content-Type` and body `postForm` sends for `parts`, each (name, file name or None, media type, bytes): the
    boundary is `fortis-form-N` for the smallest N whose delimiter appears in no part, so every backend sends the same
    bytes."""
    heads = []
    for name, file_name_, kind, data in parts:
        head = b'Content-Disposition: form-data; name="' + _quoted(name) + b'"'
        if file_name_ is not None:
            head += b'; filename="' + _quoted(file_name_) + b'"\r\nContent-Type: ' + kind.encode("utf-8")
        heads.append((head, data))
    n = 0
    while any(b"--fortis-form-%d" % n in h or b"--fortis-form-%d" % n in d for h, d in heads):
        n += 1
    b = b"fortis-form-%d" % n
    body = b"".join(b"--" + b + b"\r\n" + h + b"\r\n\r\n" + d + b"\r\n" for h, d in heads) + b"--" + b + b"--\r\n"
    return "multipart/form-data; boundary=" + b.decode("ascii"), body
