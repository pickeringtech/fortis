"""The canonical codec (Language Reference 6.10; DEL-29): `toText`/`fromText` and `toBytes`/`fromBytes`.

Both formats are published in `conformance/codec/FORMAT.md`. Encoding follows the value; decoding follows the
expected type (a descriptor built by the interpreter from the declaration), running refinements and nominal
validation, and fails with `codec.invalid`, `codec.unknown_field` or the refinement's own failure.

Descriptors are tuples:
  ("int", lo, hi) ("bool",) ("float",) ("float32",) ("decimal",) ("string", lo, hi) ("scalar",) ("bytes",)
  ("duration",) ("timestamp",) ("list", d) ("array", d, n) ("set", d) ("map", kd, vd) ("ordered_map", kd, vd)
  ("opt", d) ("tuple", [d])
  ("record", [(name, d)]) ("class", ClassInfo, {field: d}) ("enum", EnumInfo, {variant: [(field, d)]})
  ("newtype", name, d, lo, hi) ("sized", d, lo, hi) for a length-refined collection
"""
from __future__ import annotations

import base64
import re
import math
import struct
from typing import Any, Callable, Dict, List, Optional, Tuple

from interpreter import convert, numeric
from interpreter.values import EnumValue, Failure, FortisError, Instance, ListVal

MAGIC = b"FTB\x01"
URL_ALPHABET = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_")                      # "FTB", format version 1

# binary tags
T_NULL, T_FALSE, T_TRUE, T_INT, T_FLOAT, T_DECIMAL, T_STRING, T_BYTES = 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07
T_LIST, T_MAP, T_RECORD, T_VARIANT, T_DURATION, T_TIMESTAMP, T_SCALAR, T_FLOAT32, T_SET, T_TUPLE = 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11
# LEB128 lengths: an integer, count or code point takes at most 11 seven-bit groups (77 bits, past every integer
# type); a `Decimal` coefficient has its own limit, 14 groups (98 bits), and is then checked against 2^96 - 1
# (FORMAT.md; D-1686), as in fortis-vm's and fortis-native's codecs
VARINT_GROUPS, COEFF_GROUPS = 11, 14


class Invalid(Exception):
    def __init__(self, code: str, detail: str):
        super().__init__(detail)
        self.code, self.detail = code, detail


def bad(detail: str):
    raise Invalid("codec.invalid", detail)


# ---------------------------------------------------------------- values the codec meets
def _kinds():
    from interpreter import intrinsics as I
    from interpreter.eval import Scalar
    return I, Scalar


def float_text(x: float) -> str:
    if math.isnan(x): return '"NaN"'
    if math.isinf(x): return '"Infinity"' if x > 0 else '"-Infinity"'
    return numeric.fmt_float(x)


def float32_text(v) -> str:
    """A `Float32`'s text: the shortest digits that read back to the same binary32, as it displays (6.5, 6.10;
    D-2003, D-2059), not those of the binary64 it widens to."""
    if math.isnan(v.v) or math.isinf(v.v): return float_text(v.v)
    return v.display()


def json_string(s: str) -> str:
    out = ['"']
    for c in s:
        o = ord(c)
        if c == '"': out.append('\\"')
        elif c == "\\": out.append("\\\\")
        elif c == "\n": out.append("\\n")
        elif c == "\r": out.append("\\r")
        elif c == "\t": out.append("\\t")
        elif c == "\b": out.append("\\b")
        elif c == "\f": out.append("\\f")
        elif o < 0x20: out.append(f"\\u{o:04x}")
        else: out.append(c)
    out.append('"')
    return "".join(out)


NULL_VALUE = "null where a value is expected"      # one wording on every backend (D-2004; fortis-native `NULL_VALUE`)


def quoted(s: str) -> str:
    """A text a codec diagnostic names, quoted as the canonical text writes a string (6.10): one quoting for every codec
    and wire diagnostic on every backend, so a failure's whole payload agrees (D-2004; fortis-runtime `json::quoted`)."""
    return json_string(s)


# ---------------------------------------------------------------- canonical text
SAFE = 2 ** 53 - 1                      # the IEEE-safe integers: a JSON wire integer beyond them is a string (Platform 4.5)


def wire_int(n: int) -> str:
    """The wire text of an integer: a number within the safe range, else a string of its canonical text."""
    return str(n) if -SAFE <= n <= SAFE else json_string(str(n))


def base64url_encode(data: bytes) -> str:
    """Base64url (RFC 4648 section 5) without padding (Platform 4.5)."""
    return base64.urlsafe_b64encode(data).decode("ascii").rstrip("=")


def base64url_decode(text: str):
    """The bytes of base64url text without padding, or None for any other text; one text per value."""
    if len(text) % 4 == 1 or any(c not in URL_ALPHABET for c in text):
        return None
    data = base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))
    return data if base64url_encode(data) == text else None


def to_text(v, wire: bool = False) -> str:
    """The canonical text of v (6.10); with `wire`, the JSON wire text of Platform 4.5 (interpreter/json.py)."""
    I, Scalar = _kinds()
    if v is None: return "null"
    if isinstance(v, bool): return "true" if v else "false"
    if isinstance(v, int): return wire_int(v) if wire else str(v)
    if isinstance(v, float): return float_text(v)
    if isinstance(v, numeric.F32): return float32_text(v)
    if isinstance(v, str): return json_string(v)
    if isinstance(v, Scalar): return json_string(v.text)
    if isinstance(v, numeric.Dec): return json_string(v.display())
    if isinstance(v, numeric.Dur): return wire_int(v.ns) if wire else str(v.ns)
    if isinstance(v, I.TimestampVal): return json_string(v.display())
    if isinstance(v, I.BytesVal):
        if wire: return json_string(base64url_encode(v.data))
        return json_string(base64.b64encode(v.data).decode("ascii"))
    if isinstance(v, I.MapVal): return "[" + ",".join(f"[{to_text(k, wire)},{to_text(x, wire)}]" for k, x in v.entries.values()) + "]"
    if isinstance(v, I.SetVal): return "[" + ",".join(to_text(x, wire) for x in v.items.values()) + "]"
    if isinstance(v, ListVal): return "[" + ",".join(to_text(x, wire) for x in v.items) + "]"
    if isinstance(v, tuple): return "[" + ",".join(to_text(x, wire) for x in v) + "]"
    if isinstance(v, dict): return "{" + ",".join(f"{json_string(k)}:{to_text(x, wire)}" for k, x in v.items()) + "}"
    if isinstance(v, Instance) and v.cls.name == "PasswordHash": return json_string(v.fields["value"])
    if isinstance(v, Instance): return "{" + ",".join(f"{json_string(k)}:{to_text(v.fields[k], wire)}" for k in v.cls.fields) + "}"
    if isinstance(v, EnumValue):
        if not v.payload: return json_string(v.variant)
        if wire:                                             # `{"kind": "Issued", "on": ...}` (Platform 4.5)
            return "{" + json_string("kind") + ":" + json_string(v.variant) + "".join(f",{json_string(k)}:{to_text(x, wire)}" for k, x in v.payload.items()) + "}"
        return "{" + json_string(v.variant) + ":{" + ",".join(f"{json_string(k)}:{to_text(x, wire)}" for k, x in v.payload.items()) + "}}"
    raise FortisError(f"{type(v).__name__} is not Encodable")


HEX4 = re.compile(r"[0-9A-Fa-f]{4}")


# RFC 8259's number grammar, which every backend's JSON reader shares (fortis-runtime's `json::number_ok`; D-1805): an
# optional minus, a zero or a digit run without a leading zero, an optional fraction with digits, an optional exponent.
# `01`, `+1`, `1.`, `.5` and `1e` are malformed input, `codec.invalid` (Platform 4.5; tests/cases/json/numbers.json).
NUMBER = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?")


def number_ok(t: str) -> bool:
    """Whether t is one JSON number as RFC 8259 writes it (D-1805)."""
    return NUMBER.fullmatch(t) is not None and t.isascii()


def hex4(s: str, at: int) -> Optional[int]:
    """The code unit of the four hexadecimal digits at s[at:at + 4], or None (int() alone also takes a sign, spaces
    and underscores)."""
    h = s[at:at + 4]
    return int(h, 16) if HEX4.fullmatch(h) else None


# How deep arrays and objects may nest in a JSON text every backend decodes; fortis-runtime's `json::MAX_NESTING`
# (X-951, D-1162). A deeper text is `codec.invalid`, never a recursion as deep as the text.
MAX_NESTING = 128


class _Reader:
    """A strict JSON reader: the canonical text has no insignificant whitespace, but decoding accepts RFC 8259 input."""
    def __init__(self, s: str):
        self.s, self.i = s, 0
        self.depth = 0                                       # the arrays and objects open here (D-1162)

    def nested(self, open_):
        if self.depth >= MAX_NESTING: bad(f"nested more than {MAX_NESTING} deep")
        self.depth += 1
        v = open_()
        self.depth -= 1
        return v

    def ws(self):
        while self.i < len(self.s) and self.s[self.i] in " \t\r\n":
            self.i += 1

    def value(self):
        self.ws()
        if self.i >= len(self.s): bad("unexpected end of input")
        c = self.s[self.i]
        if c == "{": return self.nested(self.obj)
        if c == "[": return self.nested(self.arr)
        if c == '"': return self.string()
        if self.s.startswith("true", self.i): self.i += 4; return True
        if self.s.startswith("false", self.i): self.i += 5; return False
        if self.s.startswith("null", self.i): self.i += 4; return None
        return self.number()

    def obj(self):
        self.i += 1
        out: List[Tuple[str, Any]] = []
        self.ws()
        if self.s[self.i:self.i + 1] == "}":
            self.i += 1
            return ("object", out)
        while True:
            self.ws()
            k = self.string()
            self.ws()
            if self.s[self.i:self.i + 1] != ":": bad(f"expected ':' at {self.i}")
            self.i += 1
            out.append((k, self.value()))
            self.ws()
            c = self.s[self.i:self.i + 1]
            self.i += 1
            if c == "}": return ("object", out)
            if c != ",": bad(f"expected ',' or '}}' at {self.i - 1}")

    def arr(self):
        self.i += 1
        out = []
        self.ws()
        if self.s[self.i:self.i + 1] == "]":
            self.i += 1
            return out
        while True:
            out.append(self.value())
            self.ws()
            c = self.s[self.i:self.i + 1]
            self.i += 1
            if c == "]": return out
            if c != ",": bad(f"expected ',' or ']' at {self.i - 1}")

    def string(self):
        if self.s[self.i:self.i + 1] != '"': bad(f"expected a string at {self.i}")
        self.i += 1
        out = []
        while True:
            if self.i >= len(self.s): bad("unterminated string")
            c = self.s[self.i]
            if c == '"':
                self.i += 1
                return "".join(out)
            if c == "\\":
                e = self.s[self.i + 1:self.i + 2]
                m = {'"': '"', "\\": "\\", "/": "/", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t"}
                if e in m:
                    out.append(m[e]); self.i += 2
                elif e == "u":
                    cp = hex4(self.s, self.i + 2)
                    if cp is None:
                        bad("bad \\u escape")
                    self.i += 6
                    # a high surrogate pairs only with a low one; any other surrogate is no scalar (X-951)
                    lo = hex4(self.s, self.i + 2) if self.s[self.i:self.i + 2] == "\\u" else None
                    if 0xD800 <= cp < 0xDC00 and lo is not None and 0xDC00 <= lo < 0xE000:
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00)
                        self.i += 6
                    if 0xD800 <= cp < 0xE000:
                        bad("bad \\u escape")
                    out.append(chr(cp))
                else:
                    bad("bad escape")
            elif ord(c) < 0x20:
                bad("control character in string")
            else:
                out.append(c); self.i += 1

    def number(self):
        j = self.i
        while j < len(self.s) and self.s[j] in "+-0123456789.eE":
            j += 1
        t = self.s[self.i:j]
        if not t: bad(f"unexpected {quoted(self.s[self.i])} at {self.i}")
        self.i = j
        if not number_ok(t): bad(f"bad number {quoted(t)}")
        if any(ch in t for ch in ".eE"):
            return ("float", t)                              # its text: a Float and a Float32 each round it once
        return IntToken(numeric.parse_i128(t), t)


class IntToken:
    """A JSON integer token: its text, and its value when it fits a signed 128-bit integer (None beyond), as
    fortis-vm's and fortis-native's readers keep `J::Int(value, text)`. An integer type reads the value; a `Float` or
    `Float32` reads the text, so `-0` keeps its sign (D-2132, D-2156). Python never builds a value past 128 bits, so
    input of any length meets no host limit."""
    __slots__ = ("value", "text")

    def __init__(self, value: Optional[int], text: str):
        self.value = value
        self.text = text


def _int_of(t):
    """The integer a JSON integer token holds (None beyond 128 bits), or a plain int as given; anything else is not an
    integer, so the caller refuses it."""
    if isinstance(t, IntToken): return t.value
    if isinstance(t, int) and not isinstance(t, bool): return t
    bad("expected an integer")


def _wide(t) -> bool:
    """An integer token past a signed 128-bit integer: it fits no integer type."""
    return isinstance(t, IntToken) and t.value is None


def _float_of(t, k: str):
    """The `Float` or `Float32` (k) a JSON number or a non-finite string gives, each read from the number's text and
    rounded once from its exact value, a signed infinity past the type's range, so `-0` is negative zero on every
    backend (LR 6.5, 6.10; D-2131, D-2132, D-2133, D-2156)."""
    if isinstance(t, tuple) and t[0] == "float": text = t[1]
    elif isinstance(t, IntToken): text = t.text
    elif isinstance(t, int) and not isinstance(t, bool):         # a value built here, never read from text
        return numeric.int_to_float(t) if k == "float" else numeric.F32.of_int(t)
    elif t in ("NaN", "Infinity", "-Infinity"):
        x = float(t.replace("Infinity", "inf"))
        return x if k == "float" else numeric.F32.of(x)
    else: bad("expected a number")
    return float(text) if k == "float" else numeric.F32.of_text(text)


def from_text(d, text: str, it, wire: bool = False, lenient: bool = False):
    """Decode canonical text (6.10), or with `wire` the JSON wire text of Platform 4.5; `lenient` ignores object keys
    the type does not declare, at any depth (the `http` property `lenient`)."""
    r = _Reader(text)
    tree = r.value()
    r.ws()
    if r.i != len(text): bad("trailing characters after the value")
    return _build_text(d, tree, it, wire, lenient)


def is_wide(lo, hi) -> bool:
    """An integer type of range [lo, hi] (None: unbounded) reaches beyond the safe range, so its wire form may be a
    string."""
    return lo is None or lo < -SAFE or hi is None or hi > SAFE


def int_from_number(n) -> int:
    """A wire integer written as a JSON number: within the safe range only (a token past 128 bits never is)."""
    v = _int_of(n)
    if v is None or not -SAFE <= v <= SAFE:
        bad(f"{n.text if isinstance(n, IntToken) else n} is beyond the IEEE-safe range, so it is written as a string")
    return v


def int_from_string(text: str, wide: bool) -> int:
    """A wire integer written as a JSON string: canonical integer text beyond the safe range, for a wide type only."""
    body = text[1:] if text.startswith("-") else text
    if wide and body and body.isdigit() and body.isascii() and (body == "0" or not body.startswith("0")) and text != "-0":
        n = numeric.parse_i128(text)                         # a signed 128-bit value, as fortis-runtime reads it
        if n is not None and not -SAFE <= n <= SAFE:
            return n
    bad(f"{quoted(text)} is not an integer beyond the IEEE-safe range")


def wire_int_value(t, lo, hi):
    """A wire integer (Platform 4.5): a JSON number within the IEEE-safe range, or a string of canonical integer text
    beyond it, which only a type whose range reaches beyond the safe range can hold."""
    if isinstance(t, IntToken) or (isinstance(t, int) and not isinstance(t, bool)):
        return int_from_number(t)
    if isinstance(t, str):
        return int_from_string(t, is_wide(lo, hi))
    bad("expected an integer")


def _bounds(lo, hi):
    return f"{'' if lo is None else lo}..{'' if hi is None else hi}"


def _check_int(d, n):
    """("int", type_lo, type_hi, refined_lo, refined_hi): outside the type's range the input is malformed;
    outside a refinement the value fails the refinement (6.3)."""
    tlo, thi = d[1], d[2]
    rlo, rhi = (d[3], d[4]) if len(d) > 3 else (None, None)
    if (tlo is not None and n < tlo) or (thi is not None and n > thi):
        raise Invalid("codec.invalid", f"{n} does not fit {tlo}..{thi}")
    if (rlo is not None and n < rlo) or (rhi is not None and n > rhi):
        raise Invalid("refinement.out_of_range", f"integer outside {_bounds(rlo, rhi)}")
    return n


def _sized(d, v):
    I, _ = _kinds()
    n = len(v.items) if isinstance(v, (ListVal, I.SetVal)) else len(v.entries)
    if (d[2] is not None and n < d[2]) or (d[3] is not None and n > d[3]):
        raise Invalid("refinement.out_of_range", f"{n} elements outside {_bounds(d[2], d[3])}")
    return v


def _build_text(d, t, it, wire: bool = False, lenient: bool = False):
    I, Scalar = _kinds()
    if d[0] == "lazy":
        d = it.type_desc(d[1], d[2])          # a type reached again through an indirection, described where read (D-2720)
    k = d[0]
    if k == "sized":
        return _sized(d, _build_text(d[1], t, it, wire, lenient))
    if k == "opt":
        return None if t is None else _build_text(d[1], t, it, wire, lenient)
    if t is None: bad(NULL_VALUE)
    if k == "int":
        if wire:
            return _check_int(d, wire_int_value(t, d[1], d[2]))
        if _wide(t): bad(f"{t.text} does not fit {_bounds(d[1], d[2])}")
        return _check_int(d, _int_of(t))
    if k == "bool":
        if not isinstance(t, bool): bad("expected true or false")
        return t
    if k in ("float", "float32"):
        return _float_of(t, k)
    if k == "decimal":
        if not isinstance(t, str): bad("expected a decimal string")
        # the canonical text only, the grammar of `as Decimal` (LR 6.13; D-1689): never the literal reader
        v = convert.canonical_decimal(t)
        if v is None: bad(f"bad decimal {quoted(t)}")
        return v
    if k == "string":
        if not isinstance(t, str): bad("expected a string")
        n = len(t)
        if (d[1] is not None and n < d[1]) or (d[2] is not None and n > d[2]):
            raise Invalid("refinement.out_of_range", f"string of {n} scalars outside {_bounds(d[1], d[2])}")
        return t
    if k == "scalar":
        if not isinstance(t, str) or len(t) != 1: bad("expected a one-scalar string")
        return Scalar(t)
    if k == "bytes":
        if not isinstance(t, str): bad("expected base64 text")
        if wire:                                             # base64url without padding (Platform 4.5)
            data = base64url_decode(t)
            if data is None: bad("bad base64url")
            return I.BytesVal(data)
        try:
            return I.BytesVal(base64.b64decode(t, validate=True))
        except Exception:  # noqa: BLE001
            bad("bad base64")
    if k == "duration":
        if wire:
            t = wire_int_value(t, None, None)
        if _wide(t): raise Invalid("numeric.overflow", "duration out of range")
        if not isinstance(t, (int, IntToken)) or isinstance(t, bool): bad("expected nanoseconds")
        t = _int_of(t)
        try:
            return numeric.Dur.make(t)
        except numeric.Failure:
            raise Invalid("numeric.overflow", "duration out of range")
    if k == "timestamp":
        if not isinstance(t, str): bad("expected an RFC 3339 string")
        return I.TimestampVal(parse_rfc3339(t))
    if k == "fixedlist":
        from interpreter.fixed import FixedListVal
        xs = _build_text(("list", d[1]), t, it, wire, lenient).items
        if len(xs) > d[2]: bad("fixed capacity exceeded")
        return FixedListVal(xs, d[2])
    if k == "fixedmap":
        from interpreter.fixed import FixedMapVal, map_set, slot
        if not isinstance(t, list): bad("expected an array of pairs")
        if len(t) > d[3]: bad("fixed capacity exceeded")
        m = FixedMapVal(capacity=d[3])
        for pair in t:
            if not isinstance(pair, list) or len(pair) != 2: bad("expected a [key, value] pair")
            key = _build_text(d[1], pair[0], it, wire, lenient)
            if slot(it, m, key) is not None: bad("duplicate map key")
            map_set(it, m, [key, _build_text(d[2], pair[1], it, wire, lenient)])
        return m
    if k in ("list", "array", "set"):
        if not isinstance(t, list): bad("expected an array")
        items = [_build_text(d[1], x, it, wire, lenient) for x in t]
        if k == "array":
            if len(items) != d[2]: bad(f"expected {d[2]} elements")
            return I.ArrayVal(items)
        if k == "set":
            s = I.SetVal()
            for x in items:
                if not I.set_add(it, s, [x]): bad("duplicate set element")
            return s
        return ListVal(items)
    if k == "ordered_map":
        # an `OrderedMap`: a map's pairs, put in key order by `compare`, so they may come in any order (6.7; X-1174)
        if not isinstance(t, list): bad("expected an array of pairs")
        m = I.OrderedMapVal()
        for pair in t:
            if not isinstance(pair, list) or len(pair) != 2: bad("expected a [key, value] pair")
            key = _build_text(d[1], pair[0], it, wire, lenient)
            value = _build_text(d[2], pair[1], it, wire, lenient)
            if I.ordered_find(it, m, key)[1] is not None: bad("duplicate map key")
            I.ordered_set(it, m, key, value)
        return m
    if k == "map":
        if not isinstance(t, list): bad("expected an array of pairs")
        m = I.MapVal()
        for pair in t:
            if not isinstance(pair, list) or len(pair) != 2: bad("expected a [key, value] pair")
            key = _build_text(d[1], pair[0], it, wire, lenient)
            if I.freeze(key) in m.entries: bad("duplicate map key")
            I.map_set(it, m, [key, _build_text(d[2], pair[1], it, wire, lenient)])
        return m
    if k == "tuple":
        if not isinstance(t, list) or len(t) != len(d[1]): bad(f"expected {len(d[1])} elements")
        return tuple(_build_text(x, y, it, wire, lenient) for x, y in zip(d[1], t))
    if k == "record":
        return _fields_text(dict(d[1]), t, it, lambda f: dict(f), wire=wire, lenient=lenient)
    if k == "class":
        cls = d[1]
        if cls.name == "PasswordHash":
            if not isinstance(t, str): bad("expected a password hash string")
            return Instance(cls, {"value": t})
        return _fields_text(d[2], t, it, lambda f: Instance(cls, f), defaults=lambda n: it.class_default(cls, n), wire=wire, lenient=lenient)
    if k == "enum":
        en = d[1]
        if isinstance(t, str):
            if t not in en.variants or d[2].get(t): bad(f"no payload-free variant {quoted(t)}")
            return EnumValue(en.name, t, {})
        if wire:                                             # `{"kind": "Issued", "on": ...}` (Platform 4.5)
            if not (isinstance(t, tuple) and t[0] == "object"): bad("expected a variant")
            kinds = [v for key, v in t[1] if key == "kind"]
            if len(kinds) != 1 or not isinstance(kinds[0], str): bad("a variant with a payload names its variant in one `kind` string")
            vname = kinds[0]
            if vname not in en.variants or not d[2].get(vname): bad(f"no variant with a payload {quoted(vname)}")
            payload = _fields_text(dict(d[2][vname]), ("object", [(key, v) for key, v in t[1] if key != "kind"]), it, lambda f: f, wire=wire, lenient=lenient)
            return EnumValue(en.name, vname, payload)
        if isinstance(t, tuple) and t[0] == "object" and len(t[1]) == 1:
            vname, body = t[1][0]
            if vname not in en.variants: bad(f"no variant {quoted(vname)}")
            payload = _fields_text(dict(d[2][vname]), body, it, lambda f: f)
            return EnumValue(en.name, vname, payload)
        bad("expected a variant")
    if k == "newtype":
        inner = _build_text(d[2], t, it, wire, lenient)
        return _check_int(("int", None, None, d[3], d[4]), inner) if isinstance(inner, int) and not isinstance(inner, bool) else inner
    raise FortisError(f"no decoder for {k}")


def _fields_text(fields: Dict[str, Any], t, it, make: Callable, defaults: Callable = None, wire: bool = False, lenient: bool = False):
    if not (isinstance(t, tuple) and t[0] == "object"): bad("expected an object")
    got: Dict[str, Any] = {}
    for key, val in t[1]:
        if key not in fields:
            if lenient:
                continue
            raise Invalid("codec.unknown_field", key)
        if key in got: bad(f"duplicate field {quoted(key)}")
        got[key] = _build_text(fields[key], val, it, wire, lenient)
    out = {}
    for name_, fd in fields.items():
        if name_ in got:
            out[name_] = got[name_]
        elif defaults is not None and defaults(name_) is not None:
            out[name_] = defaults(name_)
        elif fd[0] == "opt":
            out[name_] = None
        else:
            bad(f"missing field {quoted(name_)}")
    return make(out)


def parse_rfc3339(t: str) -> int:
    import datetime
    import re
    m = re.fullmatch(r"(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?Z", t)
    if not m: bad(f"not an RFC 3339 UTC timestamp: {quoted(t)}")
    y, mo, da, h, mi, s, frac = m.groups()
    try:
        base = datetime.datetime(int(y), int(mo), int(da), int(h), int(mi), int(s))
    except ValueError:
        bad(f"bad date {quoted(t)}")
    secs = int((base - datetime.datetime(1970, 1, 1)).total_seconds())
    ns = secs * 1_000_000_000 + (int(frac.ljust(9, "0")) if frac else 0)
    # an instant outside the signed 64-bit nanosecond range is no Timestamp, as in the binary form (D-2135)
    if not numeric.INT64_MIN <= ns <= numeric.INT64_MAX: bad("timestamp out of range")
    return ns


# ---------------------------------------------------------------- canonical binary
def _varint(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def _zigzag(n: int) -> int:
    return (n << 1) if n >= 0 else ((-n << 1) - 1)


def to_bytes(v, it) -> bytes:
    return MAGIC + _enc(v, it)


def _enc(v, it) -> bytes:
    I, Scalar = _kinds()
    if v is None: return bytes([T_NULL])
    if isinstance(v, bool): return bytes([T_TRUE if v else T_FALSE])
    if isinstance(v, int): return bytes([T_INT]) + _varint(_zigzag(v))
    if isinstance(v, float): return bytes([T_FLOAT]) + struct.pack("<d", v)
    if isinstance(v, numeric.F32): return bytes([T_FLOAT32]) + struct.pack("<f", v.v)
    if isinstance(v, str):
        b = v.encode("utf-8")
        return bytes([T_STRING]) + _varint(len(b)) + b
    if isinstance(v, Scalar): return bytes([T_SCALAR]) + _varint(ord(v.text))
    if isinstance(v, numeric.Dec): return bytes([T_DECIMAL, 1 if v.neg else 0, v.scale]) + _varint(v.coeff)
    if isinstance(v, numeric.Dur): return bytes([T_DURATION]) + _varint(_zigzag(v.ns))
    if isinstance(v, I.TimestampVal): return bytes([T_TIMESTAMP]) + _varint(_zigzag(v.ns))
    if isinstance(v, I.BytesVal): return bytes([T_BYTES]) + _varint(len(v.data)) + v.data
    if isinstance(v, I.MapVal): return bytes([T_MAP]) + _varint(len(v.entries)) + b"".join(_enc(k, it) + _enc(x, it) for k, x in v.entries.values())
    if isinstance(v, I.SetVal): return bytes([T_SET]) + _varint(len(v.items)) + b"".join(_enc(x, it) for x in v.items.values())
    if isinstance(v, ListVal): return bytes([T_LIST]) + _varint(len(v.items)) + b"".join(_enc(x, it) for x in v.items)
    if isinstance(v, tuple): return bytes([T_TUPLE]) + _varint(len(v)) + b"".join(_enc(x, it) for x in v)
    if isinstance(v, dict): return bytes([T_RECORD]) + _varint(len(v)) + b"".join(_enc(x, it) for x in v.values())
    if isinstance(v, Instance) and v.cls.name == "PasswordHash": return _enc(v.fields["value"], it)
    if isinstance(v, Instance): return bytes([T_RECORD]) + _varint(len(v.cls.fields)) + b"".join(_enc(v.fields[k], it) for k in v.cls.fields)
    if isinstance(v, EnumValue):
        owners = [it.enums[v.enum]] if v.enum else [e for e in it.enums.values() if v.variant in e.variants]
        idxs = {list(e.variants).index(v.variant) for e in owners}
        if len(idxs) != 1:
            raise FortisError(f"the unprefixed variant {v.variant} reached the codec without its enum")
        idx = idxs.pop()
        return bytes([T_VARIANT]) + _varint(idx) + _varint(len(v.payload)) + b"".join(_enc(x, it) for x in v.payload.values())
    raise FortisError(f"{type(v).__name__} is not Encodable")


class _Bin:
    def __init__(self, data: bytes):
        self.d, self.i = data, 0

    def byte(self) -> int:
        if self.i >= len(self.d): bad("truncated input")
        b = self.d[self.i]
        self.i += 1
        return b

    def take(self, n: int) -> bytes:
        if self.i + n > len(self.d): bad("truncated input")
        out = self.d[self.i:self.i + n]
        self.i += n
        return out

    def varint(self, groups: int = VARINT_GROUPS) -> int:
        """An unsigned LEB128 of at most `groups` seven-bit groups."""
        n, shift = 0, 0
        while True:
            b = self.byte()
            n |= (b & 0x7F) << shift
            if not b & 0x80:
                return n
            shift += 7
            if shift >= 7 * groups: bad("varint too long")

    def zigzag(self) -> int:
        n = self.varint()
        return (n >> 1) if not n & 1 else -((n + 1) >> 1)

    def expect(self, tag: int, what: str):
        b = self.byte()
        if b != tag: bad(f"expected {what} (tag {tag:#04x}), found tag {b:#04x}")


def from_bytes(d, data: bytes, it):
    if data[:4] != MAGIC: bad("missing canonical binary header FTB\\x01")
    r = _Bin(data)
    r.i = 4
    v = _dec(d, r, it)
    if r.i != len(data): bad("trailing bytes after the value")
    return v


def _dec(d, r: _Bin, it):
    I, Scalar = _kinds()
    if d[0] == "lazy":
        d = it.type_desc(d[1], d[2])          # a type reached again through an indirection, described where read (D-2720)
    k = d[0]
    if k == "sized":
        return _sized(d, _dec(d[1], r, it))
    if k == "opt":
        if r.d[r.i:r.i + 1] == bytes([T_NULL]):
            r.i += 1
            return None
        return _dec(d[1], r, it)
    if k == "int":
        r.expect(T_INT, "an integer")
        return _check_int(d, r.zigzag())
    if k == "bool":
        b = r.byte()
        if b not in (T_FALSE, T_TRUE): bad("expected a boolean")
        return b == T_TRUE
    if k == "float":
        r.expect(T_FLOAT, "a float")
        return struct.unpack("<d", r.take(8))[0]
    if k == "float32":
        r.expect(T_FLOAT32, "a float32")
        return numeric.F32.of(struct.unpack("<f", r.take(4))[0])
    if k == "decimal":
        r.expect(T_DECIMAL, "a decimal")
        neg, scale = r.byte(), r.byte()
        coeff = r.varint(COEFF_GROUPS)
        if neg not in (0, 1) or scale > 28 or coeff > numeric.MAX_COEFF: bad("bad decimal")
        return numeric.Dec(bool(neg) and coeff != 0, coeff, scale)
    if k == "string":
        r.expect(T_STRING, "a string")
        try:
            s = r.take(r.varint()).decode("utf-8")
        except UnicodeDecodeError:
            bad("invalid UTF-8")
        if (d[1] is not None and len(s) < d[1]) or (d[2] is not None and len(s) > d[2]):
            raise Invalid("refinement.out_of_range", f"string of {len(s)} scalars outside {_bounds(d[1], d[2])}")
        return s
    if k == "scalar":
        r.expect(T_SCALAR, "a scalar")
        cp = r.varint()
        if cp > 0x10FFFF or 0xD800 <= cp <= 0xDFFF: bad("not a Unicode scalar")
        return Scalar(chr(cp))
    if k == "bytes":
        r.expect(T_BYTES, "bytes")
        return I.BytesVal(r.take(r.varint()))
    if k == "duration":
        r.expect(T_DURATION, "a duration")
        try:
            return numeric.Dur.make(r.zigzag())
        except numeric.Failure:
            raise Invalid("numeric.overflow", "duration out of range")
    if k == "timestamp":
        r.expect(T_TIMESTAMP, "a timestamp")
        ns = r.zigzag()                                      # up to 77 bits: an `i64` count only, as on the VM (D-2135)
        if not numeric.INT64_MIN <= ns <= numeric.INT64_MAX: bad("timestamp out of range")
        return I.TimestampVal(ns)
    if k == "fixedlist":
        from interpreter.fixed import FixedListVal
        xs = _dec(("list", d[1]), r, it).items
        if len(xs) > d[2]: bad("fixed capacity exceeded")
        return FixedListVal(xs, d[2])
    if k == "fixedmap":
        from interpreter.fixed import FixedMapVal, map_set, slot
        r.expect(T_MAP, "a map"); n = r.varint()
        if n > d[3]: bad("fixed capacity exceeded")
        m = FixedMapVal(capacity=d[3])
        for _ in range(n):
            key = _dec(d[1], r, it)
            if slot(it, m, key) is not None: bad("duplicate map key")
            map_set(it, m, [key, _dec(d[2], r, it)])
        return m
    if k in ("list", "array"):
        r.expect(T_LIST, "a list")
        items = [_dec(d[1], r, it) for _ in range(r.varint())]
        if k == "array":
            if len(items) != d[2]: bad(f"expected {d[2]} elements")
            return I.ArrayVal(items)
        return ListVal(items)
    if k == "set":
        r.expect(T_SET, "a set")
        s = I.SetVal()
        for _ in range(r.varint()):
            if not I.set_add(it, s, [_dec(d[1], r, it)]): bad("duplicate set element")
        return s
    if k == "ordered_map":
        r.expect(T_MAP, "a map")
        m = I.OrderedMapVal()
        for _ in range(r.varint()):
            key = _dec(d[1], r, it)
            value = _dec(d[2], r, it)
            if I.ordered_find(it, m, key)[1] is not None: bad("duplicate map key")
            I.ordered_set(it, m, key, value)
        return m
    if k == "map":
        r.expect(T_MAP, "a map")
        m = I.MapVal()
        for _ in range(r.varint()):
            key = _dec(d[1], r, it)
            if I.freeze(key) in m.entries: bad("duplicate map key")
            I.map_set(it, m, [key, _dec(d[2], r, it)])
        return m
    if k == "tuple":
        r.expect(T_TUPLE, "a tuple")
        if r.varint() != len(d[1]): bad("wrong tuple arity")
        return tuple(_dec(x, r, it) for x in d[1])
    if k == "class" and d[1].name == "PasswordHash":
        return Instance(d[1], {"value": _dec(d[2]["value"], r, it)})
    if k in ("record", "class"):
        r.expect(T_RECORD, "a record")
        fields = dict(d[1]) if k == "record" else d[2]
        if r.varint() != len(fields): bad("wrong field count")
        vals = {n: _dec(fd, r, it) for n, fd in fields.items()}
        return dict(vals) if k == "record" else Instance(d[1], vals)
    if k == "enum":
        r.expect(T_VARIANT, "a variant")
        en = d[1]
        idx = r.varint()
        names = list(en.variants)
        if idx >= len(names): bad("variant index out of range")
        vname = names[idx]
        fields = d[2].get(vname, [])
        if r.varint() != len(fields): bad("wrong payload count")
        return EnumValue(en.name, vname, {n: _dec(fd, r, it) for n, fd in fields})
    if k == "newtype":
        inner = _dec(d[2], r, it)
        return _check_int(("int", None, None, d[3], d[4]), inner) if isinstance(inner, int) and not isinstance(inner, bool) else inner
    raise FortisError(f"no decoder for {k}")
