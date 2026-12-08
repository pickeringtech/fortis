"""The JSON wire codec of the HTTP kit (Platform 4.5; v0.3 R7, X-903, X-904).

The wire format is the canonical text of LR 6.10 (interpreter/codec.py) with Platform 4.5's departures: an integer
beyond the IEEE-safe range (2^53 - 1) is a string of its canonical text, `Bytes` are base64url without padding, and
an enum variant with a payload is `{"kind": "Variant", field: ...}`. `toJson` and `fromJson` (the mixins of
`fortis.codec.json`) and the server's request bodies and responses use it.

The request side has two more steps, shared with the Rust peer `fortis-runtime/src/json.rs` through the case tables
in `tests/cases/json/`: `split_object` splits a body into its top-level members without decoding them, and `bind_body`
assigns them to the handler's body-bound parameters (Platform 4.1's one-place rule). A body that does not decode is
a 422 problem (`problem`), which carries the failure's code and the parameter, never a value from the request."""
from __future__ import annotations

from typing import Dict, List, Optional, Tuple

from interpreter import codec

Invalid = codec.Invalid
SAFE = codec.SAFE
# the wire rules, one implementation with the codec (the Rust peer: fortis_runtime::json)
int_text = codec.wire_int
is_wide = codec.is_wide
int_from_number = codec.int_from_number
int_from_string = codec.int_from_string
base64url_encode = codec.base64url_encode
base64url_decode = codec.base64url_decode


def to_json(v) -> str:
    """The JSON wire text of v (Platform 4.5)."""
    return codec.to_text(v, wire=True)


def from_json(d, text: str, it, lenient: bool = False):
    """The value of descriptor d that the JSON wire text describes; fails as `fromText` does (6.10)."""
    return codec.from_text(d, text, it, wire=True, lenient=lenient)


# ---- request bodies (Platform 4.1, 4.5) -------------------------------------------------------------------------------
def _skip_ws(s: str, i: int) -> int:
    while i < len(s) and s[i] in " \t\r\n":
        i += 1
    return i


def _skip_string(s: str, i: int) -> int:
    """The index after the JSON string that starts at s[i], whose escapes are checked as decoding checks them, so a
    skipped value's bad escape is `codec.invalid` before any key is judged, as in fortis-runtime's `skip_value`."""
    r = codec._Reader(s)
    r.i = i
    r.string()
    return r.i


def _skip_value(s: str, i: int, depth: int = 0) -> int:
    """The index after the JSON value that starts at s[i] (whitespace skipped first); its syntax is checked when it is
    decoded, except the nesting, whose depth is bounded here."""
    if depth > codec.MAX_NESTING:
        codec.bad("nested more than 128 deep")
    i = _skip_ws(s, i)
    if i >= len(s):
        codec.bad("unexpected end of input")
    c = s[i]
    if c == '"':
        return _skip_string(s, i)
    if c in "[{":
        close = "]" if c == "[" else "}"
        i = _skip_ws(s, i + 1)
        if i < len(s) and s[i] == close:
            return i + 1
        while True:
            if c == "{":
                i = _skip_string(s, _skip_ws(s, i))
                i = _skip_ws(s, i)
                if i >= len(s) or s[i] != ":":
                    codec.bad(f"expected ':' at {i}")
                i += 1
            i = _skip_ws(s, _skip_value(s, i, depth + 1))
            if i < len(s) and s[i] == ",":
                i += 1
                continue
            if i < len(s) and s[i] == close:
                return i + 1
            codec.bad(f"expected ',' or '{close}' at {i}")
    j = i
    while j < len(s) and (s[j].isalnum() or s[j] in "+-."):
        j += 1
    if j == i:
        codec.bad(f"unexpected {codec.quoted(s[i])} at {i}")
    return j


def split_object(text: str) -> List[Tuple[str, str]]:
    """The members of a JSON object, each key with its value's text as written (keys unescaped); fails `codec.invalid`
    for text that is not one object, or that names a key twice."""
    i = _skip_ws(text, 0)
    if i >= len(text) or text[i] != "{":
        codec.bad("a request body is a JSON object")
    out: List[Tuple[str, str]] = []
    i = _skip_ws(text, i + 1)
    if i < len(text) and text[i] == "}":
        if _skip_ws(text, i + 1) != len(text):
            codec.bad("trailing characters after the value")
        return out
    while True:
        start = _skip_ws(text, i)
        end = _skip_string(text, start)
        key = codec._Reader(text[start:end]).string()
        if any(k == key for k, _ in out):
            codec.bad(f"duplicate field {codec.quoted(key)}")
        i = _skip_ws(text, end)
        if i >= len(text) or text[i] != ":":
            codec.bad(f"expected ':' at {i}")
        vstart = _skip_ws(text, i + 1)
        vend = _skip_value(text, vstart)
        out.append((key, text[vstart:vend]))
        i = _skip_ws(text, vend)
        if i < len(text) and text[i] == ",":
            i += 1
            continue
        if i < len(text) and text[i] == "}":
            if _skip_ws(text, i + 1) != len(text):
                codec.bad("trailing characters after the value")
            return out
        codec.bad(f"expected ',' or '}}' at {i}")


def bind_body(text: str, params: List[Tuple[str, bool, bool]]) -> Dict[str, Optional[str]]:
    """The text of each body-bound parameter's value, or None for an absent optional one (Platform 4.1, 4.5).
    `params` is [(name, optional, whole)]: a handler whose one body-bound parameter is `whole` (a class) takes the whole
    body as that value; otherwise each parameter is the body's member of its name. An empty body is the empty object.
    Fails `codec.unknown_field` for a member no parameter names, `codec.invalid` for a missing required parameter or a
    body that is not one JSON object."""
    if len(params) == 1 and params[0][2]:
        if not text.strip(" \t\n\r"):
            codec.bad(f"missing field {codec.quoted(params[0][0])}")
        return {params[0][0]: text}
    members = split_object(text if text.strip(" \t\n\r") else "{}")
    names = {n for n, _, _ in params}
    for key, _ in members:
        if key not in names:
            raise Invalid("codec.unknown_field", key)
    got = dict(members)
    out: Dict[str, Optional[str]] = {}
    for n, optional, _ in params:
        if n in got:
            out[n] = got[n]
        elif optional:
            out[n] = None
        else:
            codec.bad(f"missing field {codec.quoted(n)}")
    return out


def decode_body(it, text: str, params) -> Tuple[Optional[Dict[str, object]], Optional[Tuple[str, Optional[str]]]]:
    """A request body decoded into a handler's body-bound parameters (Platform 4.1, 4.5; X-904): `params` is
    [(name, descriptor, optional, whole, lenient)]. The values by name (None for an absent optional), or the failure's
    code and the parameter it concerns, which the server answers with a 422 `problem`."""
    try:
        raw = bind_body(text, [(n, optional, whole) for n, _, optional, whole, _ in params])
    except Invalid as e:
        return None, (e.code, None)
    values: Dict[str, object] = {}
    for n, d, _, _, lenient in params:
        if raw[n] is None:
            values[n] = None
            continue
        try:
            values[n] = from_json(d, raw[n], it, lenient)
        except Invalid as e:
            return None, (e.code, n)
    return values, None


TITLES = {400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 405: "Method Not Allowed",
          408: "Request Timeout", 409: "Conflict", 410: "Gone", 411: "Length Required", 413: "Content Too Large",
          414: "URI Too Long", 415: "Unsupported Media Type", 422: "Unprocessable Content",
          431: "Request Header Fields Too Large", 500: "Internal Server Error", 503: "Service Unavailable"}


def problem(status: int, code: str, request_id: str, parameter: Optional[str] = None) -> str:
    """An RFC 9457 problem body (`application/problem+json`): its status and title, the failure's code and the request
    ID, and the parameter a decoding failure concerns; never a value from the request or a failure's payload (X-887)."""
    parts = [f'"type":"about:blank"', f'"title":{codec.json_string(TITLES.get(status, "Error"))}', f'"status":{status}',
             f'"code":{codec.json_string(code)}', f'"requestId":{codec.json_string(request_id)}']
    if parameter is not None:
        parts.append(f'"parameter":{codec.json_string(parameter)}')
    return "{" + ",".join(parts) + "}"
