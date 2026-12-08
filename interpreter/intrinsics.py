"""Kernel intrinsics of the core library (DEL-26).

Every `trusted` signature of `fortis.prelude`, `fortis.text`, `fortis.collections` and `fortis.numeric` that has no
Fortis body is implemented here, in one registry the coverage check reads (`conformance/tools/library_check.py`):

  METHODS[(Type, name)]  a method: fn(interp, receiver, positional args) -> value
  ASSOC[(Type, name)]    an associated function: fn(interp, positional args) -> value
  FUNCS[name]            a module-level function: fn(interp, positional args) -> value

Each implementation honours the contract written above its signature in `library/fortis/*.ft`. A fallible
intrinsic returns a `Failure` value (the dynamic form of `Outcome`); a dynamic check outside the kernel's rules
raises `FortisError`. Derived operations with Fortis bodies (List.reversed, map, filter, …) are not here: the
interpreter runs their bodies.
"""
from __future__ import annotations

import re
import threading
from dataclasses import dataclass, field
from typing import Any, Callable, Dict, List, Optional, Tuple

from interpreter import numeric, data
from interpreter.executor import FutureVal
from interpreter.values import outcome_success, outcome_value, optional_present, OptionalPresent
from interpreter.values import (VOID, BuilderVal, Capability, ClassInfo, EnumValue, Failure, FortisError, Instance, ListVal, display)
from interpreter.values import VariantMapVal

METHODS: Dict[Tuple[str, str], Callable] = {}
ASSOC: Dict[Tuple[str, str], Callable] = {}
FUNCS: Dict[str, Callable] = {}

INT_MIN, INT_MAX = -(2 ** 63), 2 ** 63 - 1


def method(t: str, *names: str):
    def deco(fn):
        for n in names:
            METHODS[(t, n)] = fn
        return fn
    return deco


def assoc(t: str, *names: str):
    def deco(fn):
        for n in names:
            ASSOC[(t, n)] = fn
        return fn
    return deco


def func(*names: str):
    def deco(fn):
        for n in names:
            FUNCS[n] = fn
        return fn
    return deco


# ---------------------------------------------------------------- values the core adds
from interpreter.values import MapVal


@dataclass
class SetVal:
    items: Dict[Any, Any] = field(default_factory=dict)
    custom_seq: int = 0

    def display(self) -> str:
        """`{item, …}` in first-insertion order (6.7, X-850; D-945)."""
        return "{" + ", ".join(display(x) for x in self.items.values()) + "}"


@dataclass
class ArrayVal(ListVal):
    """`Array[T, N]`: fixed size N."""


@dataclass
class CursorVal:
    items: List[Any]
    pos: int = 0


@dataclass
class AtomicVal:
    kind: str
    value: Any
    lock: Any = field(default_factory=threading.Lock, repr=False)


@dataclass
class MutexVal:
    value: Any
    held: bool = False
    # its holder stopped on a defect while holding it: every later lock fails `concurrency.poisoned` (X-952)
    poisoned: bool = False


@dataclass
class GuardVal:
    mutex: MutexVal
    # the task that took it, whose defect poisons its mutex (X-952, D-1150)
    task: Any = field(default=None, compare=False, repr=False)


@dataclass
class TimestampVal:
    ns: int

    def display(self) -> str:
        """RFC 3339 in UTC, with a fractional second only when the instant has one (15)."""
        import datetime
        secs, nanos = divmod(self.ns, 1_000_000_000)
        base = (datetime.datetime(1970, 1, 1) + datetime.timedelta(seconds=secs)).strftime("%Y-%m-%dT%H:%M:%S")
        return base + (("." + f"{nanos:09d}".rstrip("0")) if nanos else "") + "Z"


@dataclass
class BytesVal:
    data: bytes


class ReadyVal(FutureVal):
    """A cold intrinsic future whose operation completes without suspending."""
    def __init__(self, operation):
        super().__init__("Mutex.lock", None, None, None, False)
        self.operation = operation


def type_name(v) -> Optional[str]:
    """The core type of a runtime value, for intrinsic dispatch."""
    if isinstance(v, (data.Database, data.Db, data.Tx)): return type(v).__name__
    if type(v).__name__ in ("FixedListVal", "FixedMapVal"): return type(v).__name__[:-3]
    if isinstance(v, ArrayVal): return "Array"
    if isinstance(v, ListVal): return "List"
    if isinstance(v, bool): return "Bool"
    if isinstance(v, int): return "Int"
    if isinstance(v, str): return "String"
    if isinstance(v, BuilderVal): return "Builder"
    if isinstance(v, OrderedMapVal): return "OrderedMap"
    if isinstance(v, MapVal): return "Map"
    if isinstance(v, VariantMapVal): return "VariantMap"
    if isinstance(v, SetVal): return "Set"
    if isinstance(v, CursorVal): return "ListCursor"
    if isinstance(v, AtomicVal): return v.kind
    if isinstance(v, MutexVal): return "Mutex"
    if isinstance(v, GuardVal): return "MutexGuard"
    if isinstance(v, TimestampVal): return "Timestamp"
    if isinstance(v, BytesVal): return "BytesView"
    if isinstance(v, numeric.Dec): return "Decimal"
    if isinstance(v, numeric.Dur): return "Duration"
    if isinstance(v, Failure): return "Failure"
    if isinstance(v, Capability): return CAPABILITY_TYPES.get(v.kind)
    if isinstance(v, PathVal): return "Path"
    if isinstance(v, SecretVal): return "Secret"
    if isinstance(v, FileVal): return "File"
    if isinstance(v, RunningVal): return "RunningServer"
    if isinstance(v, TlsVal): return "Tls"
    if isinstance(v, ClientVal): return "Client"
    if isinstance(v, Instance) and getattr(v.cls, "intrinsic", None): return v.cls.intrinsic
    n = type(v).__name__
    return {"Scalar": "Scalar", "SharedVal": "Shared", "WeakVal": "Weak", "ScopeVal": "Scope", "TaskVal": "Task"}.get(n)


ALIASES = {"FixedList": ("ListView",), "String": ("StringView",), "List": ("ListView",), "Array": ("ListView",)}      # an `Array` read as a view (X-578)


def lookup_method(v, name: str) -> Optional[Callable]:
    from interpreter.test_capabilities import TestCapability, METHODS as TEST_METHODS
    if isinstance(v, TestCapability) and (v.kind, name) in TEST_METHODS:
        return TEST_METHODS[v.kind, name]
    t = type_name(v)
    if t is None:
        return None
    for tn in (t,) + ALIASES.get(t, ()):
        fn = METHODS.get((tn, name))
        if fn is not None:
            return fn
    return None


def freeze(v):
    """A hashable key with the equality of derived Equatable/Hashable (6.10): structural over fields and payloads."""
    if v is None or isinstance(v, (bool, int, str)):
        return (type(v).__name__, v)
    if isinstance(v, OptionalPresent):
        return ("present", freeze(v.value))
    if isinstance(v, ListVal):
        return ("list", tuple(freeze(x) for x in v.items))
    if isinstance(v, tuple):
        return ("tuple", tuple(freeze(x) for x in v))
    if isinstance(v, EnumValue):
        return ("enum", v.variant, tuple((k, freeze(x)) for k, x in v.payload.items()))   # one key type per map
    if isinstance(v, Instance):
        if "equals" in v.cls.methods or "hash" in v.cls.methods:
            raise FortisError(f"{v.cls.name} implements Hashable by hand; hand-written hash is outside the kernel")
        return ("inst", v.cls.name, tuple((k, freeze(x)) for k, x in v.fields.items()))
    if isinstance(v, numeric.Dec):
        return ("dec",) + numeric.dec_key(v)          # the value, not its representation: 1.0 is 1.00 (6.10; D-1672)
    if isinstance(v, numeric.Dur):
        return ("dur", v.ns)
    if type(v).__name__ == "Scalar":
        return ("scalar", v.text)
    if isinstance(v, BytesVal):
        return ("bytes", bytes(v.data))               # by content, as `equals` compares bytes (6.10; D-2056)
    raise FortisError(f"{display(v)} is not Hashable")


def own_equality(it, v) -> bool:
    """Whether `v`'s type writes its own `equals` or `hash`, or nests a value that does: a container then finds the
    key by that equality, not by a structural key, because a hand-written `hash` writes nothing (`Hasher` has no
    members in Language 1.0) and equal values must still be found by `equals` (6.10, X-516; D-84)."""
    if isinstance(v, Instance):
        if "equals" in v.cls.methods or "hash" in v.cls.methods:
            return True
        return any(own_equality(it, x) for x in v.fields.values())
    if isinstance(v, EnumValue):
        en = it.enums.get(v.enum) if v.enum else None
        if en is None and not v.enum:
            owners = [e for e in it.enums.values() if v.variant in e.variants]
            en = owners[0] if len(owners) == 1 else None
        if en is not None and ("equals" in en.methods or "hash" in en.methods):
            return True
        return any(own_equality(it, x) for x in v.payload.values())
    if isinstance(v, ListVal):
        return any(own_equality(it, x) for x in v.items)
    if isinstance(v, tuple):
        return any(own_equality(it, x) for x in v)
    return False



def fail(code: str, **payload) -> Failure:
    return Failure(code, dict(payload))


# ---------------------------------------------------------------- Int (6.4)
def _check(r: int, op: str):
    return fail("numeric.overflow", operation=op) if r < INT_MIN or r > INT_MAX else r


@assoc("Int", "add")
def int_add(it, p): return _check(p[0] + p[1], "add")


@assoc("Int", "sub")
def int_sub(it, p): return _check(p[0] - p[1], "sub")


@assoc("Int", "mul")
def int_mul(it, p): return _check(p[0] * p[1], "mul")


@assoc("Int", "div")
def int_div(it, p):
    a, b = p
    if b == 0: return fail("numeric.divide_by_zero")
    q = abs(a) // abs(b)
    return _check(q if (a >= 0) == (b >= 0) else -q, "div")


@assoc("Int", "rem")
def int_rem(it, p):
    a, b = p
    if b == 0: return fail("numeric.divide_by_zero")
    r = abs(a) % abs(b)
    return r if a >= 0 else -r


@assoc("Int", "shiftLeft")
def int_shl(it, p):
    a, b = p
    if not 0 <= b < 64: return fail("numeric.shift_range", bits=b)
    return _check(a << b, "shiftLeft")


@assoc("Int", "shiftRight")
def int_shr(it, p):
    a, b = p
    if not 0 <= b < 64: return fail("numeric.shift_range", bits=b)
    return a >> b


def _wrap(r: int) -> int:
    return (r + 2 ** 63) % 2 ** 64 - 2 ** 63


def _sat(r: int) -> int:
    return max(INT_MIN, min(INT_MAX, r))


ASSOC[("Int", "wrappingAdd")] = lambda it, p: _wrap(p[0] + p[1])
ASSOC[("Int", "wrappingSub")] = lambda it, p: _wrap(p[0] - p[1])
ASSOC[("Int", "wrappingMul")] = lambda it, p: _wrap(p[0] * p[1])
ASSOC[("Int", "saturatingAdd")] = lambda it, p: _sat(p[0] + p[1])
ASSOC[("Int", "saturatingSub")] = lambda it, p: _sat(p[0] - p[1])
ASSOC[("Int", "saturatingMul")] = lambda it, p: _sat(p[0] * p[1])
ASSOC[("Int", "validate")] = lambda it, p: p[0]          # unrefined Int: every value; a refinement is checked by the caller's bounds


# ---------------------------------------------------------------- floats (6.5)
ASSOC[("Float", "sqrt")] = lambda it, p: numeric.f64_sqrt(p[0])
for _math_op in ('sin', 'cos', 'tan', 'asin', 'acos', 'atan', 'atan2', 'sinh', 'cosh', 'tanh', 'exp', 'ln', 'log2', 'log10', 'pow', 'hypot', 'cbrt'):
    FUNCS[_math_op] = (lambda op: lambda it, p: numeric.f64_math(op, *p))(_math_op)
ASSOC[("Float", "isNaN")] = lambda it, p: p[0] != p[0]
ASSOC[("Float", "totalOrder")] = lambda it, p: numeric.total_order(p[0])
ASSOC[("Float", "bitsEqual")] = lambda it, p: numeric.f64_bits(p[0]) == numeric.f64_bits(p[1])
ASSOC[("Float32", "sqrt")] = lambda it, p: numeric.F32.of(numeric.f64_sqrt(p[0].v))
ASSOC[("Float32", "isNaN")] = lambda it, p: p[0].v != p[0].v


# ---------------------------------------------------------------- Decimal (6.4)
for _op in ("add", "sub", "mul", "div", "rem"):
    ASSOC[("Decimal", _op)] = (lambda op: lambda it, p: it.numeric_call(numeric.dec_op, op, p[0], p[1]))(_op)
ASSOC[("Decimal", "round")] = lambda it, p: it.numeric_call(numeric.dec_round, p[0], p[1], it.variant_name(p[2]))
ASSOC[("Decimal", "fromFloat")] = lambda it, p: it.numeric_call(numeric.dec_from_float, p[0], p[1], it.variant_name(p[2]))
METHODS[("Decimal", "scale")] = lambda it, v, p: v.scale


# ---------------------------------------------------------------- text (6.6)
ASSOC[("String", "from")] = lambda it, p: str(p[0])
for _t in ("String", "StringView"):
    METHODS[(_t, "scalarCount")] = lambda it, v, p: len(v)
    METHODS[(_t, "byteCount")] = lambda it, v, p: len(v.encode("utf-8"))


@method("StringView", "slice")
def sv_slice(it, v, p):
    a, b = p
    if 0 <= a <= b <= len(v): return v[a:b]
    return fail("text.slice_bounds", start=a, end=b)


@method("StringView", "scalarAt")
def sv_scalar_at(it, v, p):
    from interpreter.eval import Scalar
    i = p[0]
    return Scalar(v[i]) if 0 <= i < len(v) else fail("text.index", index=i)


# Unicode White_Space (the property Rust's `char::is_whitespace` uses), spelled out because Python's `str.isspace`
# and `str.split()` also take U+001C to U+001F: the three backends must trim and split at the same scalars (X-479).
WHITE_SPACE = "\t\n\x0b\x0c\r \x85\xa0                　"
ASCII_UPPER = {c: c - 32 for c in range(ord("a"), ord("z") + 1)}
ASCII_LOWER = {c: c + 32 for c in range(ord("A"), ord("Z") + 1)}


def split_once(text: str, delimiter: str):
    """X-783: owned text at the first delimiter, including the empty one at the start."""
    at = text.find(delimiter)
    return None if at < 0 else (text[:at], text[at + len(delimiter):])


def split_lines(v: str) -> list:
    """The lines of `v` (6.6): a line ends at `\\n`, and one `\\r` before that `\\n` ends with it; the text after the last
    terminator is a line only when it is not empty. A `\\r` not before a `\\n` stays in the line."""
    pieces = v.split("\n")
    last = pieces.pop()
    out = [x[:-1] if x.endswith("\r") else x for x in pieces]
    if last:
        out.append(last)
    return out


for _t in ("String", "StringView"):
    METHODS[(_t, "trim")] = lambda it, v, p: v.strip(WHITE_SPACE)
    METHODS[(_t, "trimStart")] = lambda it, v, p: v.lstrip(WHITE_SPACE)
    METHODS[(_t, "trimEnd")] = lambda it, v, p: v.rstrip(WHITE_SPACE)
    METHODS[(_t, "find")] = lambda it, v, p: (lambda i: None if i < 0 else i)(v.find(p[0]))
    METHODS[(_t, "startsWith")] = lambda it, v, p: v.startswith(p[0])
    METHODS[(_t, "endsWith")] = lambda it, v, p: v.endswith(p[0])
    METHODS[(_t, "splitOnce")] = lambda it, v, p: split_once(v, p[0])
    METHODS[(_t, "split")] = lambda it, v, p: ListVal([v] if p[0] == "" else v.split(p[0]))
    METHODS[(_t, "lines")] = lambda it, v, p: ListVal(split_lines(v))
    METHODS[(_t, "replace")] = lambda it, v, p: v if p[0] == "" else v.replace(p[0], p[1])
    METHODS[(_t, "asciiUpper")] = lambda it, v, p: v.translate(ASCII_UPPER)
    METHODS[(_t, "asciiLower")] = lambda it, v, p: v.translate(ASCII_LOWER)

METHODS[("BytesView", "byteCount")] = lambda it, v, p: len(v.data)
METHODS[("Bytes", "byteCount")] = lambda it, v, p: len(v.data)
METHODS[("BytesView", "count")] = lambda it, v, p: len(v.data)
METHODS[("BytesView", "get")] = lambda it, v, p: v.data[p[0]] if isinstance(p[0], int) and 0 <= p[0] < len(v.data) else None
METHODS[("Bytes", "get")] = METHODS[("BytesView", "get")]


def _consume_each(it, v, p):
    items, v.items = list(v.items), []
    for x in items:                                  # in order, each element transferred to the callback (10.7)
        it.call_value(p[0], [(None, x)])
    return None


METHODS[("List", "consumeEach")] = _consume_each


@assoc("Scalar", "of")
def scalar_of(it, p):
    from interpreter.eval import Scalar
    if len(p[0]) != 1:
        raise FortisError("Scalar.of of a view that is not one scalar")
    return Scalar(p[0])


ASSOC[("Scalar", "digitValue")] = lambda it, p: int(p[0].text) if len(p[0].text) == 1 and "0" <= p[0].text <= "9" else None
ASSOC[("Scalar", "hexValue")] = lambda it, p: int(p[0].text, 16) if len(p[0].text) == 1 and p[0].text.lower() in "0123456789abcdef" else None

ASSOC[("Builder", "create")] = lambda it, p: BuilderVal()
METHODS[("Builder", "append")] = lambda it, v, p: (v.parts.append(display(p[0])), VOID)[1]
METHODS[("Builder", "appendLine")] = lambda it, v, p: (v.parts.append(display(p[0]) + "\n"), VOID)[1]
METHODS[("Builder", "appendScalar")] = lambda it, v, p: (v.parts.append(p[0].text), VOID)[1]
METHODS[("Builder", "finish")] = lambda it, v, p: "".join(v.parts)


@func("graphemes")
def graphemes(it, p):
    from interpreter.graphemes import count
    return count(p[0])


WORD = re.compile("[^" + "".join(re.escape(c) for c in WHITE_SPACE) + "]+")
ASSOC[("Text", "words")] = lambda it, p: ListVal(WORD.findall(p[0]))


def _unicode_text(name):
    # Unicode 15.1 case mapping and normalisation from the shared tables, never the host's unicodedata (LR 6.6;
    # v0.8 R2 to R4); the tables load on first use
    def run(it, p):
        from interpreter import unicode_text
        return getattr(unicode_text, name)(p[0])
    return run


for _name in ("upper", "lower", "nfc", "nfd"):
    ASSOC[("Text", _name)] = _unicode_text(_name)


# ---------------------------------------------------------------- time (6.2; the full module is DEL-27)
_UNITS = {"days": 86_400_000_000_000, "hours": 3_600_000_000_000, "minutes": 60_000_000_000, "seconds": 1_000_000_000, "milliseconds": 1_000_000}
def _duration_of(ns):
    """`Duration.days` and the other unit constructors are total, so a count whose nanoseconds leave the signed 64-bit
    range is a defect, as natively, never a `Failure` kept as the duration's value (10.8; D-1684)."""
    def make(it, p):
        n = p[0] * ns
        if not INT_MIN <= n <= INT_MAX:
            from interpreter.executor import DefectSignal
            raise DefectSignal("numeric.overflow")
        return numeric.Dur(n)
    return make


for _u, _ns in _UNITS.items():
    ASSOC[("Duration", _u)] = _duration_of(_ns)
for _op in ("add", "sub", "multiply"):
    ASSOC[("Duration", _op)] = (lambda op: lambda it, p: it.numeric_call(numeric.dur_op, op, p[0], p[1]))(_op)
METHODS[("Duration", "nanoseconds")] = lambda it, v, p: v.ns
ASSOC[("Timestamp", "epoch")] = lambda it, p: TimestampVal(0)


@assoc("Timestamp", "add")
def ts_add(it, p):
    r = p[0].ns + p[1].ns
    return fail("numeric.overflow", operation="Timestamp.add") if r < INT_MIN or r > INT_MAX else TimestampVal(r)


ASSOC[("Timestamp", "after")] = lambda it, p: p[0].ns > p[1].ns
ASSOC[("Timestamp", "before")] = lambda it, p: p[0].ns < p[1].ns


# ---------------------------------------------------------------- money (15; DEL-27)
def _money(it, currency, amount):
    cls = it.classes.get("Money")
    if cls is None:
        raise FortisError("fortis.money is not loaded")
    return Instance(cls, {"currency": currency, "amount": amount})


@assoc("Money", "multiply")
def money_multiply(it, p):
    m, factor = p
    r = it.numeric_call(numeric.dec_op, "mul", m.fields["amount"], numeric.Dec(factor < 0, abs(factor), 0))
    return r if isinstance(r, Failure) else _money(it, m.fields["currency"], r)


@assoc("Money", "divide")
def money_divide(it, p):
    m, divisor = p
    r = it.numeric_call(numeric.dec_op, "div", m.fields["amount"], numeric.Dec(divisor < 0, abs(divisor), 0))
    return r if isinstance(r, Failure) else _money(it, m.fields["currency"], r)


# ---------------------------------------------------------------- collections (6.7)
ASSOC[("List", "default")] = lambda it, p: ListVal([])
ASSOC[("List", "of")] = lambda it, p: ListVal(list(p))
for _t in ("List", "ListView"):
    METHODS[(_t, "count")] = lambda it, v, p: len(v.items)
    METHODS[(_t, "get")] = lambda it, v, p: optional_present(v.items[p[0]]) if 0 <= p[0] < len(v.items) else None
METHODS[("List", "push")] = lambda it, v, p: (v.items.append(p[0]), VOID)[1]
METHODS[("List", "pop")] = lambda it, v, p: optional_present(v.items.pop()) if v.items else None
METHODS[("List", "at")] = lambda it, v, p: v.items[p[0]] if 0 <= p[0] < len(v.items) else fail("collection.index", index=p[0])


@method("List", "set")
def list_set(it, v, p):
    i, x = p
    if not 0 <= i < len(v.items):
        return fail("collection.index", index=i)
    it.destroy(v.items[i])
    v.items[i] = x
    return VOID


@method("List", "clear")
def list_clear(it, v, p):
    for x in v.items:
        it.destroy(x)
    v.items.clear()
    return VOID


METHODS[("List", "iterate")] = lambda it, v, p: CursorVal(v.items)


@method("ListCursor", "next")
def cursor_next(it, v, p):
    if v.pos >= len(v.items):
        return None
    v.pos += 1
    return optional_present(v.items[v.pos - 1])


@assoc("Array", "filled")
def array_filled(it, p, n: Optional[int] = None):
    if n is None:
        raise FortisError("Array.filled needs the size N from the type (Array[T, N])")
    from interpreter.values import deep_copy
    return ArrayVal([deep_copy(p[0]) for _ in range(n)])


# Fixed collections: inline native storage, interpreter bookkeeping (X-1176).
from interpreter.fixed import register as register_fixed
register_fixed(ASSOC, METHODS)

# `Deque.iterate` (X-576): the library class keeps its items in two lists, `front` with the first item last and `back`
# with the last item last, and the cursor walks them front to back
METHODS[("Deque", "iterate")] = lambda it, v, p: CursorVal(list(reversed(v.fields["front"].items)) + list(v.fields["back"].items))
METHODS[("Array", "count")] = lambda it, v, p: len(v.items)
METHODS[("Array", "get")] = lambda it, v, p: optional_present(v.items[p[0]]) if 0 <= p[0] < len(v.items) else None
METHODS[("Array", "asView")] = lambda it, v, p: v      # a view reads the array's own elements (X-578); ListView's methods reach it by ALIASES


@method("Array", "set")
def array_set(it, v, p):
    i, x = p
    if not 0 <= i < len(v.items):
        raise FortisError(f"Array.set index {i} outside 0..{len(v.items)} (proof-required)")
    it.destroy(v.items[i])
    v.items[i] = x
    return VOID


ASSOC[("Map", "default")] = lambda it, p: MapVal()


@method("Map", "get")
def map_get(it, v, p):
    if own_equality(it, p[0]):
        e = next((e for e in v.entries.values() if it.equal(e[0], p[0])), None)
        return None if e is None else optional_present(e[1])
    e = v.entries.get(freeze(p[0]))
    return None if e is None else optional_present(e[1])


@method("Map", "set")
def map_set(it, v, p):
    if own_equality(it, p[0]):
        hit = next((fk for fk, e in v.entries.items() if it.equal(e[0], p[0])), None)
        if hit is not None:
            it.destroy(v.entries[hit][1])
            v.entries[hit] = (v.entries[hit][0], p[1])     # replacing keeps the first insertion's position
            it.destroy(p[0])                               # and its key: the one given is not stored (D-1001)
        else:
            v.entries[("custom", v.custom_seq)] = (p[0], p[1])
            v.custom_seq += 1
        return VOID
    k = freeze(p[0])
    old = v.entries.get(k)
    if old is not None:
        it.destroy(old[1])
        v.entries[k] = (old[0], p[1])                 # replacing keeps the first insertion's position
        it.destroy(p[0])                              # and its key: the one given is not stored (D-1001)
    else:
        v.entries[k] = (p[0], p[1])
    return VOID


METHODS[("Map", "count")] = lambda it, v, p: len(v.entries)


def _map_slot(it, v, key):
    """The dict key of the entry for `key`, or None, by the container's key equality."""
    if type(v).__name__ == "FixedMapVal":
        from interpreter.fixed import slot
        return slot(it, v, key)
    if own_equality(it, key):
        return next((fk for fk, e in v.entries.items() if it.equal(e[0], key)), None)
    k = freeze(key)
    return k if k in v.entries else None


@method("Map", "containsKey")
def map_contains_key(it, v, p):
    return _map_slot(it, v, p[0]) is not None


@method("Map", "remove")
def map_remove(it, v, p):
    """The removed entry's value, now the caller's; the key it held is dropped. The rest keep their order (6.7)."""
    slot = _map_slot(it, v, p[0])
    if slot is None:
        return None
    k, x = v.entries.pop(slot)
    it.destroy(k)
    return optional_present(x)


# ---- ordered and variant maps (LR 6.7, 6.9; stream O, X-1173, X-1174) -------------------------------------------------
@dataclass
class OrderedMapVal(MapVal):
    """`OrderedMap[K, V]` (6.7; X-1174): `entries` in ascending key order by `compare`, each under a slot of its own,
    so display, the codecs, `for` and destruction read it as they read a `Map`; a key is found by `compare`, two keys
    being the same key when it gives `Equal`, as a `SortedSet` member is."""
    seq: int = 0            # the next slot: never reused after a removal
    # the slots of `entries` in key order: the index a lookup searches, so `get` and `containsKey` cost O(log n) steps,
    # not a copy of every entry (6.7; D-1679). `set` and `remove` keep it; a change made to `entries` directly (a
    # consuming `for` empties it) leaves it stale, and the next search rebuilds it.
    order: list = field(default_factory=list, repr=False, compare=False)


def ordered_slots(v):
    """The map's slots in key order, rebuilt from `entries` when a direct change left them stale (D-1679)."""
    if len(v.order) != len(v.entries):
        v.order = list(v.entries)
    return v.order


def ordered_find(it, v, key):
    """(position, slot) of the entry whose key `compare`s equal to `key`, or (the position it would take, None):
    a binary search over the slot index, O(log n) comparisons and O(log n) steps (6.7; X-1174, D-1679)."""
    order = ordered_slots(v)
    lo, hi = 0, len(order)
    while lo < hi:
        mid = (lo + hi) // 2
        entry = v.entries.get(order[mid])
        if entry is None:                     # stale: `entries` was changed directly, with the same count
            v.order = list(v.entries)
            return ordered_find(it, v, key)
        c = it.compare3(entry[0], key)
        if c < 0:
            lo = mid + 1
        elif c > 0:
            hi = mid
        else:
            return mid, order[mid]
    return lo, None


def ordered_set(it, v, key, value):
    """Inserts or replaces: replacing drops the old value and the key given, keeping the stored key (as `Map.set`,
    D-1001); a new key takes its place in key order, the entries after it moving up one (O(n))."""
    at, slot = ordered_find(it, v, key)
    if slot is not None:
        it.destroy(v.entries[slot][1])
        v.entries[slot] = (v.entries[slot][0], value)
        it.destroy(key)
        return
    items = list(v.entries.items())
    items.insert(at, (("ordered", v.seq), (key, value)))
    v.seq += 1
    v.entries.clear()
    v.entries.update(items)
    v.order = list(v.entries)


ASSOC[("OrderedMap", "default")] = lambda it, p: OrderedMapVal()
METHODS[("OrderedMap", "count")] = lambda it, v, p: len(v.entries)
METHODS[("OrderedMap", "containsKey")] = lambda it, v, p: ordered_find(it, v, p[0])[1] is not None


@method("OrderedMap", "get")
def ordered_map_get(it, v, p):
    _, slot = ordered_find(it, v, p[0])
    return None if slot is None else optional_present(v.entries[slot][1])


@method("OrderedMap", "set")
def ordered_map_set(it, v, p):
    ordered_set(it, v, p[0], p[1])
    return VOID


@method("OrderedMap", "remove")
def ordered_map_remove(it, v, p):
    """The removed entry's value, now the caller's; the key it held is dropped. The rest keep their order (6.7)."""
    at, slot = ordered_find(it, v, p[0])
    if slot is None:
        return None
    k, x = v.entries.pop(slot)
    del v.order[at]
    it.destroy(k)
    return optional_present(x)


@method("VariantMap", "get")
def variant_map_get(it, v, p):
    """The entry for a variant, by its name: the literal has one for every variant (6.9; X-1173, D-1643)."""
    key = p[0]
    if not isinstance(key, EnumValue) or key.variant not in v:
        raise FortisError(f"VariantMap.get: no entry for {display(key)}, which the checker proves cannot happen")
    return v[key.variant]
ASSOC[("Set", "default")] = lambda it, p: SetVal()


@method("Set", "add")
def set_add(it, v, p):
    if own_equality(it, p[0]):
        if any(it.equal(x, p[0]) for x in v.items.values()):
            it.destroy(p[0])                               # a duplicate is not stored, so it is destroyed (D-1001)
            return False
        v.items[("custom", v.custom_seq)] = p[0]
        v.custom_seq += 1
        return True
    k = freeze(p[0])
    if k in v.items:
        it.destroy(p[0])                                   # a duplicate is not stored, so it is destroyed (D-1001)
        return False
    v.items[k] = p[0]
    return True


def set_has(it, v, item) -> bool:
    """Whether the set holds `item`: by its own equality when the type writes one, else structurally."""
    return any(it.equal(x, item) for x in v.items.values()) if own_equality(it, item) else freeze(item) in v.items


METHODS[("Set", "contains")] = lambda it, v, p: set_has(it, v, p[0])
METHODS[("Set", "count")] = lambda it, v, p: len(v.items)


@method("Set", "remove")
def set_remove(it, v, p):
    if own_equality(it, p[0]):
        slot = next((fk for fk, x in v.items.items() if it.equal(x, p[0])), None)
    else:
        k = freeze(p[0])
        slot = k if k in v.items else None
    if slot is None:
        return False
    it.destroy(v.items.pop(slot))
    return True


# ---------------------------------------------------------------- outcomes (10)
ASSOC[("Must", "create")] = lambda it, p: VOID
ASSOC[("Must", "discharge")] = lambda it, p: VOID
ASSOC[("Outcome", "success")] = lambda it, p: outcome_success(p[0])
ASSOC[("Outcome", "failure")] = lambda it, p: p[0]


@assoc("Outcome", "collect")
def outcome_collect(it, p):
    items = p[0].items if isinstance(p[0], ListVal) else []
    first = next((x for x in items if isinstance(x, Failure)), None)
    return first if first is not None else ListVal([outcome_value(x) for x in items])


@assoc("Failures", "aggregate")
def failures_aggregate(it, p):
    fs = [f for f in p[0].items if isinstance(f, Failure)]
    agg = Failure("failure.aggregate", {"count": len(fs)}, origin=it.stack[-1] if it.stack else "main")
    prev = agg
    for f in fs:
        prev.cause = f
        prev = f
    return agg


@func("annotate")
def annotate(it, p):
    f = p[0]
    f.annotations.append(p[1])
    return f


# ---------------------------------------------------------------- concurrency (12)
@assoc("Shared", "create")
def shared_create(it, p):
    from interpreter.values import SharedBox, SharedVal
    return SharedVal(SharedBox(p[0]))


@method("Shared", "retain")
def shared_retain(it, v, p):
    from interpreter.values import SharedVal
    v.box.strong += 1
    return SharedVal(v.box)


@method("Shared", "downgrade")
def shared_downgrade(it, v, p):
    from interpreter.values import WeakVal
    return WeakVal(v.box)


@method("Weak", "upgrade")
def weak_upgrade(it, v, p):
    from interpreter.values import SharedVal
    if v.box.strong == 0:
        return None
    v.box.strong += 1
    return SharedVal(v.box)


@method("Weak", "retain")
def weak_retain(it, v, p):
    from interpreter.values import WeakVal
    return WeakVal(v.box)


ASSOC[("Mutex", "create")] = lambda it, p: MutexVal(p[0])


@method("Mutex", "lockBlocking")
def mutex_lock_blocking(it, v, p):
    if v.poisoned:
        # a holder stopped on a defect while it held the lock (12.7, 10.8; X-952, D-1124)
        return fail("concurrency.poisoned")
    if v.held:
        # the task already holds it: an expected condition, so an outcome, not a halt (12.7, 10.8; X-917, D-1066)
        return fail("mutex.deadlock")
    v.held = True
    g = GuardVal(v, it.sched.current)
    it.held_guards.append(g)
    return g


def mutex_lock(it, v, p):
    """`await m.lock()` (12.7): the task suspends until the lock is free, so another task that holds it across a
    `checkpoint()` or an await of its own gives way. It fails `mutex.deadlock` only when this task holds the lock, or
    when the holder is no task of this executor, which could never give way (X-917, X-1153; D-1614)."""
    me = it.sched.current
    while v.held and not v.poisoned:
        holder = next((g.task for g in reversed(it.held_guards) if g.mutex is v), None)
        if holder is me or not it.sched.has_task(holder):
            break
        it.sched.wait_for_lock(v)
    return mutex_lock_blocking(it, v, p)


METHODS[("Mutex", "lock")] = lambda it, v, p: ReadyVal(lambda: mutex_lock(it, v, p))


# the protected value, through the exclusive guard (12.7; D-23)
@method("MutexGuard", "get")
def guard_get(it, v, p):
    from interpreter.values import deep_copy
    return deep_copy(v.mutex.value)


@method("MutexGuard", "set")
def guard_set(it, v, p):
    old, v.mutex.value = v.mutex.value, p[0]
    it.destroy(old)                                   # the old value is dropped, as the VM and native code drop it (7.9)
    return VOID


@method("MutexGuard", "replace")
def guard_replace(it, v, p):
    old, v.mutex.value = v.mutex.value, p[0]
    return old
ASSOC[("AtomicInt", "create")] = lambda it, p: AtomicVal("AtomicInt", p[0])
ASSOC[("AtomicBool", "create")] = lambda it, p: AtomicVal("AtomicBool", p[0])
@method("AtomicInt", "load")
@method("AtomicBool", "load")
def atomic_load(it, v, p):
    with v.lock:
        return v.value


@method("AtomicInt", "store")
@method("AtomicBool", "store")
def atomic_store(it, v, p):
    with v.lock:
        v.value = p[0]
    return VOID


@method("AtomicInt", "compareExchange")
@method("AtomicBool", "compareExchange")
def atomic_compare_exchange(it, v, p):
    with v.lock:
        if v.value != p[0]:
            return False
        v.value = p[1]
        return True


@method("AtomicInt", "fetchAdd")
def atomic_fetch_add(it, v, p):
    with v.lock:
        old = v.value
        v.value = _wrap(old + p[0])
        return old


@method("Scope", "launch", "launchParallel", "launchBlocking")
def scope_launch(it, v, p, mname=None):
    raise AssertionError("dispatched by the interpreter (needs the method name)")


@method("Scope", "detach")
def scope_detach(it, v, p):
    raise AssertionError("dispatched by the interpreter")


@method("Task", "abandon")
def task_abandon(it, v, p):
    it.sched.cancel(v)
    it.sched.join(v)
    it.consume_task_result(v)
    return VOID


@func("join")
def join(it, p):
    from interpreter.executor import JoinVal
    return JoinVal(list(p))


@func("checkpoint")
def checkpoint(it, p):
    it.sched.checkpoint()
    return VOID


@func("injectDefect")
def inject_defect(it, p):
    from interpreter.executor import DefectSignal
    raise DefectSignal(p[0])


# ---------------------------------------------------------------- host: development adapters (15, 11.6; DEL-28)
CAPABILITY_TYPES = {"fileSystem": "FileSystem", "network": "Network", "clock": "Clock", "random": "Random", "environment": "Environment",
                    "process": "Process", "supervisor": "Supervisor", "console": "Console", "secretAccess": "SecretAccess", "rawSql": "RawSql"}


@dataclass
class PathVal:
    text: str

    def display(self) -> str:
        return self.text


class SecretVal:
    """`Secret[T]`: displays as a fingerprint, never the value; not encodable, not capturable (15)."""
    _key = None

    def __init__(self, value):
        self.value = value

    def display(self) -> str:
        import hashlib
        import hmac
        import os as _os
        if SecretVal._key is None:
            SecretVal._key = _os.urandom(16)               # per process: fingerprints compare within a run only
        digest = hmac.new(SecretVal._key, display(self.value).encode("utf-8"), hashlib.sha256).hexdigest()[:8]
        return f"Secret({digest})"


@dataclass
class FileVal:
    handle: Any                  # unbuffered OS file, held until close or destruction
    mode: str                    # r | w

    def close(self):
        handle, self.handle = self.handle, None
        if handle is not None:
            try:
                handle.close()
            except OSError:
                # Like native drop: closing a handle has no fallible Fortis result.
                pass


def temporary_parent() -> str:
    """D-1300: choose one parent; never ask tempfile to search for a writable fallback."""
    import os
    import tempfile
    return os.environ.get("TMPDIR") or ("/tmp" if os.name == "posix" else tempfile.gettempdir())


def _dev_root(it) -> str | None:
    """FORTIS_DEV_ROOT, or a fresh private directory this run owns and removes when it ends (D-1298). The root is
    canonical, fixed when the run starts (X-1238), as fortis-runtime's `development_root` is."""
    import os
    import tempfile
    if not getattr(it, "dev_root_initialised", False):
        it.dev_root_initialised = True
        root = os.environ.get("FORTIS_DEV_ROOT")
        if root:
            try:
                real = os.path.realpath(root)
            except OSError:
                real = None
            it.dev_root = real if real and os.path.isdir(real) else None
        else:
            try:
                made = tempfile.mkdtemp(prefix="fortis-dev-", dir=temporary_parent())
                it.dev_root, it.dev_root_owned = os.path.realpath(made), True
            except OSError:
                it.dev_root = None
    return it.dev_root


def release_dev_root(it) -> None:
    """At the end of a run: remove the development root if this run made it (never a FORTIS_DEV_ROOT), as the VM and
    native code do (D-1298). `rmtree` deletes through directory handles, so a link inside is removed, not followed."""
    import shutil
    if getattr(it, "dev_root_owned", False) and it.dev_root:
        it.dev_root_owned = False
        shutil.rmtree(it.dev_root, ignore_errors=True)


@assoc("Host", "capabilities")
def host_capabilities(it, p):
    import os as _os
    # the capabilities are created once per run (11.6): the checker admits one direct call, in the entry `main`; a
    # second creation means that guarantee is broken, which is the runtime-invariant defect (10.8; D-110)
    if getattr(it, "capabilities_made", False):
        from interpreter.executor import DefectSignal
        raise DefectSignal("runtime_invariant")
    it.capabilities_made = True
    caps = ClassInfo("Capabilities", {}, {}, {})
    fields = {k: Capability(k) for k in CAPABILITY_TYPES}
    fields["fileSystem"].state["root"] = _dev_root(it)
    fields["random"].state["seed"] = int(_os.environ.get("FORTIS_DEV_SEED", "0"))
    return Instance(caps, fields)


# ---------------------------------------------------------------- the Runtime host kit (`fortis.runtime`; v0.3 R1, R3)
# The head's `run` and `start` call these (Platform 2.3; X-895); the server is interpreter/server.py, on Python's
# standard library, and the program's routes and values are interpreter/http_host.py's.

@dataclass
class RunningVal:
    """A server `start` started (R13): it serves until it is destroyed, and owns the state and the authenticator it
    serves with, which are destroyed after it stops (Platform 2.3)."""
    running: Any
    state: Any = None
    authenticate: Any = None
    tls: bool = False                     # it serves HTTPS (X-942), so its client asks with `https`
    hosts: Any = None                     # the hosts its `Network` was narrowed to, which its client keeps (X-1359)

    def __post_init__(self):
        from interpreter import server
        server.hold_for_program()         # its handlers evaluate only while the program waits outside (D-1126)


def _host_program(it, authenticate, state, clock=None, limits=None):
    # the authenticator `run` was given (`fortis.security`, R19; X-929) answers for an endpoint with `auth:`
    from interpreter import server
    from interpreter.http_host import ProgramHost
    from interpreter import request_limits as rl
    host = ProgramHost(it, state, authenticate, clock)
    host.host.limits = rl.from_value(limits)
    from interpreter import tracing
    tracing.configure(host.head.name.split("@", 1)[0])
    return server.ProgramBackend(host)


def listen_address(network, address: str = "127.0.0.1") -> Optional[str]:
    """Where the host listens (Platform 2.3; X-950): loopback for a test's `Network` (LR 14; R13, X-932) whatever the
    call names; otherwise the call's `address`, an IPv4 or IPv6 literal without a zone, or None for anything else, which
    the host reports as `runtime.port_unavailable` (fortis-runtime's `server::listen_address`)."""
    import ipaddress
    from interpreter.test_capabilities import TestCapability
    if isinstance(network, TestCapability):
        return "127.0.0.1"
    if "%" in address:
        return None
    try:
        return str(ipaddress.ip_address(address))
    except ValueError:
        return None


@dataclass
class TlsVal:
    """`Tls` (X-942): the server context an HTTPS listener presents; the key stays in it, never a program value."""
    context: Any


@assoc("Tls", "load")
def tls_load(it, p):
    """`Tls.load(files, certificate, key)`: both files resolved through the `FileSystem` (its root and its failures),
    then Python's `ssl`, which refuses files without a certificate or a key, or a key that is not the certificate's
    (`http.bad_identity`), as fortis-runtime's `tls::identity` does."""
    import os as _os
    import ssl
    files, certificate, key = p
    fds = []
    try:
        for path in (certificate, key):
            fd, err = _fs_handle(files, path, write=False)    # opened without following any link (D-1305)
            if err: return err
            fds.append(fd)
        # `ssl` reads files by name: the name of each open descriptor, so the files read are the ones checked
        by_handle = "/proc/self/fd" if _os.path.isdir("/proc/self/fd") else "/dev/fd"
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_2
        try:
            if _fs_windows():
                _tls_load_copies(ctx, fds)
            else:
                ctx.load_cert_chain(f"{by_handle}/{fds[0]}", f"{by_handle}/{fds[1]}", password=lambda: b"")
        except (ssl.SSLError, OSError, ValueError):
            return fail("http.bad_identity")
        return TlsVal(ctx)
    finally:
        for fd in fds: _os.close(fd)


def _tls_load_copies(ctx, fds):
    """Windows names no open descriptor by a path `ssl` can read, so `ssl` reads copies of the bytes read through the
    checked descriptors, written to a private directory that is removed at once (D-1783, X-1233)."""
    import os as _os
    import tempfile
    with tempfile.TemporaryDirectory(prefix="fortis-tls-") as private:
        names = []
        for fd, name in zip(fds, ("certificate.pem", "key.pem")):
            with open(_os.dup(fd), "rb") as source:
                data = source.read()
            names.append(_os.path.join(private, name))
            with open(names[-1], "wb") as copy:
                copy.write(data)
        ctx.load_cert_chain(names[0], names[1], password=lambda: b"")


def _context(tls):
    return None if tls is None else tls.context


@func("fortis.runtime.serve")
def runtime_serve(it, p):
    """`serve(network, clock, port, tls, authenticate, state, shutdownDeadline)`: serve, over HTTPS with `tls`
    (X-942), until SIGTERM or SIGINT and the shutdown that follows. A request still running at the deadline is
    reported, and `serve` fails (R3)."""
    from interpreter import lifecycle, server, tracing
    network, clock, port, tls, authenticate, state, deadline = p[:7]
    address = listen_address(network, p[9] if len(p) > 9 else "127.0.0.1")
    if address is None:
        return fail(lifecycle.PORT_UNAVAILABLE, port=port)
    from interpreter import request_limits as rl
    if not rl.from_value(p[7] if len(p) > 7 else None).valid(): return fail("runtime.bad_limits")
    try: blocks = rl.proxies(p[8].items if len(p) > 8 else [])
    except ValueError: return fail("runtime.bad_proxy")
    try:
        unfinished = server.serve(_host_program(it, authenticate, state, clock, p[7] if len(p) > 7 else None), port, deadline.ns / 1e9, address,
                                  tls=_context(tls), trusted_proxies=blocks)
    except tracing.BadTelemetry:
        return fail("runtime.bad_telemetry")
    except OSError:
        tracing.flush(0)
        return fail(lifecycle.PORT_UNAVAILABLE, port=port)
    if unfinished:
        # a request still running reads the state: it is not destroyed under it, and the process exits 1 (R4, DQ7;
        # X-933), so the state and the authenticator are no longer the statement's to destroy
        it.release(state)
        if authenticate is not None:
            it.release(authenticate)
        return fail(lifecycle.DEADLINE, requests=len(unfinished))
    return VOID


@func("fortis.runtime.start")
def runtime_start(it, p):
    """`start(...)`: serve on `port` (0 for one the system chooses) on threads of its own, over HTTPS with `tls`
    (X-942), and return the running server, which stops when it is destroyed (R13)."""
    from interpreter import lifecycle, server, tracing
    network, clock, port, tls, authenticate, state, deadline = p[:7]
    address = listen_address(network, p[9] if len(p) > 9 else "127.0.0.1")
    if address is None:
        return fail(lifecycle.PORT_UNAVAILABLE, port=port)
    from interpreter import request_limits as rl
    if not rl.from_value(p[7] if len(p) > 7 else None).valid(): return fail("runtime.bad_limits")
    try: blocks = rl.proxies(p[8].items if len(p) > 8 else [])
    except ValueError: return fail("runtime.bad_proxy")
    try:
        running = server.start(_host_program(it, authenticate, state, clock, p[7] if len(p) > 7 else None), port, deadline.ns / 1e9, address,
                               tls=_context(tls), trusted_proxies=blocks)
        return RunningVal(running, state, authenticate, tls is not None, network.state.get("hosts"))
    except tracing.BadTelemetry:
        return fail("runtime.bad_telemetry")
    except OSError:
        tracing.flush(0)
        return fail(lifecycle.PORT_UNAVAILABLE, port=port)


@method("RunningServer", "port")
def running_port(it, v, p):
    return v.running.port()


# ---------------------------------------------------------------- the HTTP client (`fortis.http.client`; v0.3 R6, R13)
# `Client.create(network)` and a running server's client (X-932, X-940); the transport is interpreter/http_client.py.

@dataclass
class ClientVal:
    """`Client`: its settings (where a path goes, whether its `Network` reaches loopback only, its limits and the
    authorities it trusts), an `http_client.Settings`."""
    settings: Any

    @property
    def port(self) -> int:
        """A running server's client's port (R13)."""
        return int(self.settings.base.rsplit(":", 1)[1])


HEADER = ClassInfo("Header", {"name": None, "value": None}, {"name": True, "value": True}, {})
RESPONSE = ClassInfo("Response", {"status": None, "headers": None, "body": None}, {"status": True, "headers": True, "body": True}, {})
RESPONSE.intrinsic = "Response"            # its methods are intrinsics (type_name)
# the kit classes a program constructs from their fields, by (module, name)
HTML = ClassInfo("Html", {"content": None}, {"content": False}, {})
KIT_CLASSES = {("fortis.http.client", "Header"): HEADER, ("fortis.web.ssr", "Html"): HTML}


@assoc("Header", "of")
def header_of(it, p):
    return Instance(HEADER, {"name": p[0], "value": p[1]})


def _loopback(network) -> bool:
    """Whether a `Network` reaches loopback only: a test's (LR 14; X-932)."""
    from interpreter.test_capabilities import TestCapability
    return isinstance(network, TestCapability)


@method("RunningServer", "client")
def running_client(it, v, p):
    from interpreter import http_client
    scheme = "https" if v.tls else "http"
    return ClientVal(http_client.Settings(base=f"{scheme}://{http_client.LOOPBACK}:{v.running.port()}", loopback=True,
                                          hosts=v.hosts))


@assoc("Client", "create")
def client_create(it, p):
    """`Client.create(network)` (Platform 4.6, 8.3; R6, X-940): Platform 8.3's limits; a test's `Network` reaches
    loopback only, and one `allowHosts` narrowed its hosts only (X-1359)."""
    from interpreter import http_client
    return ClientVal(http_client.Settings(loopback=_loopback(p[0]), hosts=p[0].state.get("hosts")))


def _with(name: str, convert):
    def call(it, v, p):
        import dataclasses
        return ClientVal(dataclasses.replace(v.settings, **{name: convert(p[0])}))
    return call


method("Client", "withTimeout")(_with("timeout_ns", lambda d: d.ns))
method("Client", "withMaxBody")(_with("max_body", int))
method("Client", "withMaxRedirects")(_with("max_redirects", int))


@method("Client", "trusting")
def client_trusting(it, v, p):
    """`client.trusting(certificates)`: the same client, also trusting the authorities in the PEM text."""
    import dataclasses
    from interpreter import http_client
    try:
        pem = http_client.check_trust(p[0])
    except http_client.Refused as r:
        return fail(r.code, **r.payload)
    return ClientVal(dataclasses.replace(v.settings, trust=v.settings.trust + (pem,)))


def _exchange(v: ClientVal, method_: str, path: str, headers, body: str):
    from interpreter import http_client, server
    try:
        with server.outside():            # a started server's handler may answer meanwhile (D-1126)
            status, got, text = http_client.request(v.settings, method_, path, headers, body)
    except http_client.Refused as r:
        return fail(r.code, **r.payload)
    hs = ListVal([Instance(HEADER, {"name": k, "value": val}) for k, val in got])
    return Instance(RESPONSE, {"status": status, "headers": hs, "body": text})


@method("Client", "send")
def client_send(it, v, p):
    headers = [(h.fields["name"], h.fields["value"]) for h in p[2].items]
    return _exchange(v, p[0], p[1], headers, p[3])


def _client_method(verb: str, with_json: bool):
    def call(it, v, p):
        if with_json:
            return _exchange(v, verb, p[0], [("Content-Type", "application/json")], p[1])
        return _exchange(v, verb, p[0], [], "")
    return call


for _verb, _json in (("get", False), ("delete", False), ("post", True), ("put", True), ("patch", True)):
    method("Client", _verb)(_client_method(_verb.upper(), _json))


@method("Response", "text")
def response_text(it, v, p):
    return v.fields["body"]


@method("Response", "header")
def response_header(it, v, p):
    from interpreter import http_client
    hs = [(h.fields["name"], h.fields["value"]) for h in v.fields["headers"].items]
    found = http_client.header(hs, p[0])
    return None if found is None else optional_present(found)


@assoc("Config", "load")
def config_load(it, p):
    # `fortis.config` (Platform 10.1, X-905): the loader core is interpreter/config.py; the interpreter supplies the class
    return it.config_load(p[0], p[1], p[2])


@assoc("Path", "parse")
def path_parse(it, p):
    t = p[0]
    if t == "" or "\0" in t:
        return fail("path.invalid", text=t)
    return PathVal(t)


@func("reveal")
def reveal(it, p):
    from interpreter.values import deep_copy
    it.emit({"kind": "audit", "event": "secret.reveal", "secret": p[0].display(),
             "at": getattr(it, "intrinsic_at", f"{it.file}:0")})
    return deep_copy(p[0].value)


def _fs_relative(text: str, p) -> str | None:
    """The path's names below a root, normalised by the host's path rules `p` (posixpath or ntpath), or None when it
    has a root, a drive or a share of its own (`/a`; on Windows also `\\a`, `Z:a`, `Z:\\a`, `\\\\server\\share`), which a
    join would put in the root's place, or climbs above where it starts (D-2104)."""
    drive, rest = p.splitdrive(text)
    if drive or p.isabs(text) or rest[:1] in (p.sep, p.altsep or p.sep):
        return None
    norm = p.normpath(text)
    if norm == p.pardir or norm.startswith(p.pardir + p.sep):
        return None
    return norm


def _fs_existing(path: str, p, lexists):
    """(the longest prefix of `path` that exists, the names after it, last first), splitting by the host's path rules
    `p`; (None, None) when nothing on the way exists, not even the volume's root: a split that makes no progress (a
    drive that is not there) ends the search rather than repeating it (D-2104)."""
    existing, tail = path, []
    while not lexists(existing):
        head, name = p.split(existing)
        if not name or head == existing:
            return None, None
        existing = head
        tail.append(name)
    return existing, tail


def _fs_resolve(cap: Capability, path: PathVal):
    import os as _os
    root = cap.state.get("root")
    if root is None or not _os.path.isdir(root):
        return None, fail("fs.outside_root", path=path.text)
    t = path.text
    norm = _fs_relative(t, _os.path)
    if norm is None:
        return None, fail("fs.outside_root", path=t)
    # the root is fixed when its file system is made, so it is canonical; one that no longer resolves to itself,
    # because a link was put in its own path, confines nothing (X-1238). `realpath` itself can fail while a link in
    # the path is being swapped (a link removed between its lstat and its readlink), which is the same refusal.
    try:
        if _os.path.realpath(root) != root:
            return None, fail("fs.outside_root", path=t)
    except OSError:
        return None, fail("fs.outside_root", path=t)
    # as fortis-runtime's `confined`: resolve the longest existing prefix, which must resolve (a dangling link does
    # not, wherever it points), then append the rest (D-1303)
    existing, tail = _fs_existing(_os.path.join(root, norm), _os.path, _os.path.lexists)
    if existing is None:
        return None, fail("fs.outside_root", path=t)
    try:
        resolved = _os.path.realpath(existing, strict=True)
        # on Windows a path on another drive has no common path with the root at all (ValueError)
        if _os.path.commonpath((root, resolved)) != root:
            return None, fail("fs.outside_root", path=t)
    except (OSError, ValueError):
        return None, fail("fs.outside_root", path=t)
    return _os.path.join(resolved, *reversed(tail)), None


# ---- opens that follow no link (D-1305, X-1238), as fortis-runtime's `open_read`, `open_write` and `make_dir`.
# `_fs_resolve` names the path; the open then walks to it from `/` through directory handles (`dir_fd`), entering
# each name without following a link, so a link another process swaps in after the check is refused, never followed.
# Windows has no `dir_fd`: there interpreter/winfs.py walks from the volume's root holding each directory, so that it
# cannot be swapped, and refuses every reparse point (D-1783, X-1233).

UNSUPPORTED = "the file system cannot open a path on this host without following symbolic links (D-1783)"


class _Refused(Exception):
    """A confined open's refusal, carrying the operation's failure code."""
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def _fs_windows() -> bool:
    """Whether the opens are Windows's (interpreter/winfs.py) rather than POSIX's directory handles."""
    import os
    return os.name == "nt"


def _fs_host_nofollow() -> bool:
    import os
    if _fs_windows():
        from interpreter import winfs
        return winfs.supported()
    return (all(hasattr(os, flag) for flag in ("O_NOFOLLOW", "O_DIRECTORY", "O_NONBLOCK"))
            and {os.open, os.stat, os.mkdir} <= os.supports_dir_fd)


def _fs_on_windows(call):
    """One of interpreter/winfs.py's operations (D-1783), its refusal given as `_Refused`."""
    from interpreter import winfs
    try:
        return call(winfs)
    except winfs.Refused as refused:
        raise _Refused(refused.code) from None


_FS_NOFOLLOW = _fs_host_nofollow()


def _fs_nofollow() -> bool:
    """Whether this host opens relative to directory handles without following links; where it cannot (Windows),
    every file-system operation is refused loudly (X-1239)."""
    return _FS_NOFOLLOW


def _fs_dir_flags() -> int:
    import os
    # O_PATH names the entry itself, a link included, and needs no read permission; elsewhere O_NOFOLLOW refuses one
    return os.O_PATH | os.O_NOFOLLOW if hasattr(os, "O_PATH") else os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def _fs_kind(fd: int, name: str):
    """The mode of `name` in the directory `fd`, not following a link, or None when it is missing."""
    import os
    try:
        return os.stat(name, dir_fd=fd, follow_symlinks=False).st_mode
    except OSError:
        return None


def _fs_enter(fd: int, name: str) -> int:
    """The directory `name` below `fd`, held open; a link there is outside the root."""
    import os
    import stat
    try:
        child = os.open(name, _fs_dir_flags(), dir_fd=fd)
    except OSError:
        mode = _fs_kind(fd, name)
        raise _Refused("fs.outside_root" if mode is not None and stat.S_ISLNK(mode) else "fs.not_found") from None
    mode = os.fstat(child).st_mode
    if not stat.S_ISDIR(mode):
        os.close(child)
        raise _Refused("fs.outside_root" if stat.S_ISLNK(mode) else "fs.not_found")
    return child


def _fs_names(path: str) -> list:
    names = [n for n in path.split("/") if n]
    if any(n in (".", "..") for n in names):
        raise _Refused("fs.outside_root")
    return names


def _fs_walk(names, fd=None) -> int:
    """The directory reached from `/` (or `fd`, which this takes over) through `names`, each entered as above."""
    import os
    fd = os.open("/", _fs_dir_flags() | os.O_DIRECTORY) if fd is None else fd
    try:
        for name in names:
            child = _fs_enter(fd, name)
            os.close(fd)
            fd = child
    except BaseException:
        os.close(fd)
        raise
    return fd


def _fs_open_read(resolved: str, not_a_file: str = "fs.not_a_file") -> int:
    """A descriptor for the regular file at the resolved path, opened for reading (O_NONBLOCK keeps a pipe from
    blocking the open; it is then refused)."""
    import os
    import stat
    if _fs_windows():
        return _fs_on_windows(lambda w: w.open_read(resolved, not_a_file))
    names = _fs_names(resolved)
    if not names:
        raise _Refused(not_a_file)
    fd = _fs_walk(names[:-1])
    try:
        try:
            handle = os.open(names[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY, dir_fd=fd)
        except OSError:
            mode = _fs_kind(fd, names[-1])
            raise _Refused("fs.not_found" if mode is None or stat.S_ISREG(mode)
                           else "fs.outside_root" if stat.S_ISLNK(mode) else not_a_file) from None
        if not stat.S_ISREG(os.fstat(handle).st_mode):
            os.close(handle)
            raise _Refused(not_a_file)
        os.set_blocking(handle, True)
        return handle
    finally:
        os.close(fd)


def _fs_read_directory(resolved: str, select) -> list:
    """(name, bytes) for each regular file in the directory at the resolved path that `select(name)` chooses, through
    no link (D-1785): the directory is reached by the walk and held, listed through its handle, and each chosen file is
    opened relative to it as `_fs_open_read` opens one; a chosen entry that is a link leaves the root, and one that is
    not a regular file is `fs.not_a_file`. `select` may raise to refuse a name. Windows lists the held directory by its
    path, which no other process can rename while it is held, and opens each file through the walk (winfs)."""
    import os
    import stat
    if _fs_windows():
        import ntpath
        from interpreter import winfs

        def on_windows(w):
            walk = w.hold_directory(resolved)
            try:
                result = []
                for name in os.listdir(resolved):
                    if select(name):
                        with open(w.open_read(ntpath.join(resolved, name)), "rb") as handle:
                            result.append((name, handle.read()))
                return result
            finally:
                walk.close()
        return _fs_on_windows(on_windows)
    fd = _fs_walk(_fs_names(resolved))
    try:
        listing = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=fd)
        try:
            names = os.listdir(listing)
        finally:
            os.close(listing)
        result = []
        for name in names:
            if not select(name):
                continue
            try:
                handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY, dir_fd=fd)
            except OSError:
                mode = _fs_kind(fd, name)
                raise _Refused("fs.outside_root" if mode is not None and stat.S_ISLNK(mode) else "fs.not_found") from None
            with open(handle, "rb") as opened:
                if not stat.S_ISREG(os.fstat(handle).st_mode):
                    raise _Refused("fs.not_a_file")
                os.set_blocking(handle, True)
                result.append((name, opened.read()))
        return result
    finally:
        os.close(fd)


def _fs_open_write(resolved: str) -> int:
    """A descriptor for the file at the resolved path, opened for writing, created or truncated. O_NONBLOCK keeps a
    pipe from blocking the open and O_NOCTTY a terminal from becoming the program's; anything but a regular file is
    then refused as `fs.not_found` and keeps what it holds, and a regular file is truncated only after that (D-2103)."""
    import os
    import stat
    if _fs_windows():
        return _fs_on_windows(lambda w: w.open_write(resolved))
    names = _fs_names(resolved)
    if not names:
        raise _Refused("fs.not_found")
    fd = _fs_walk(names[:-1])
    try:
        try:
            handle = os.open(names[-1], os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY, 0o666,
                             dir_fd=fd)
        except OSError:
            mode = _fs_kind(fd, names[-1])
            raise _Refused("fs.outside_root" if mode is not None and stat.S_ISLNK(mode) else "fs.not_found") from None
        try:
            try:
                if not stat.S_ISREG(os.fstat(handle).st_mode):
                    raise _Refused("fs.not_found")
                os.ftruncate(handle, 0)
                os.set_blocking(handle, True)
            except OSError:
                raise _Refused("fs.not_found") from None
        except BaseException:
            os.close(handle)
            raise
        return handle
    finally:
        os.close(fd)


def _fs_make(root: str, resolved: str) -> None:
    """The directories of the resolved path below the canonical root, each made if missing (`mkdir` never follows
    a link as its last name) and then entered."""
    import os
    if _fs_windows():
        return _fs_on_windows(lambda w: w.make(root, resolved))
    if os.path.commonpath((root, resolved)) != root:
        raise _Refused("fs.outside_root")
    fd = _fs_walk(_fs_names(root))
    try:
        for name in _fs_names(resolved[len(root):]):
            try:
                child = _fs_enter(fd, name)
            except _Refused as refused:
                if refused.code != "fs.not_found":
                    raise
                try:
                    os.mkdir(name, dir_fd=fd)
                except FileExistsError:
                    pass
                except OSError:
                    raise _Refused("fs.not_found") from None
                child = _fs_enter(fd, name)
            os.close(fd)
            fd = child
    finally:
        os.close(fd)


def _fs_handle(cap: Capability, path: PathVal, write: bool, not_a_file: str = "fs.not_a_file"):
    """(descriptor, None) for path below cap's root, opened without following any link, or (None, its failure)."""
    if cap.state.get("root") is not None and not _fs_nofollow():
        raise FortisError(UNSUPPORTED)
    full, err = _fs_resolve(cap, path)
    if err:
        return None, err
    try:
        return (_fs_open_write(full) if write else _fs_open_read(full, not_a_file)), None
    except _Refused as refused:
        return None, fail(refused.code, path=path.text)


def _fs_file(fd: int, path: PathVal, *args, **kwargs):
    """A file object over the descriptor, or (closing it) the operation's `fs.not_found`."""
    import os as _os
    try:
        return open(fd, *args, **kwargs), None
    except OSError:
        _os.close(fd)
        return None, fail("fs.not_found", path=path.text)


@method("FileSystem", "readText")
def fs_read_text(it, v, p):
    fd, err = _fs_handle(v, p[0], write=False)
    if err: return err
    handle, err = _fs_file(fd, p[0], encoding="utf-8", newline="")
    if err: return err
    try:
        with handle:
            return handle.read()  # the exact text, as fortis-runtime reads it (D-1278)
    except UnicodeDecodeError:
        return fail("fs.invalid_text", path=p[0].text)
    except OSError:
        return fail("fs.not_found", path=p[0].text)


@method("FileSystem", "writeAll")
def fs_write_all(it, v, p):
    fd, err = _fs_handle(v, p[0], write=True)
    if err: return err
    handle, err = _fs_file(fd, p[0], "w", encoding="utf-8", newline="")
    if err: return err
    try:
        with handle:
            handle.write(p[1])
        return VOID
    except OSError:
        return fail("fs.not_found", path=p[0].text)


@method("FileSystem", "readAll")
def fs_read_all(it, v, p):
    fd, err = _fs_handle(v, p[0], write=False)
    if err: return err
    handle, err = _fs_file(fd, p[0], "rb")
    if err: return err
    try:
        with handle:
            return BytesVal(handle.read())
    except OSError:
        return fail("fs.not_found", path=p[0].text)


@method("FileSystem", "open")
def fs_open(it, v, p):
    fd, err = _fs_handle(v, p[0], write=False, not_a_file="fs.not_found")
    if err: return err
    handle, err = _fs_file(fd, p[0], "rb", buffering=0)
    return err or FileVal(handle, "r")


@method("FileSystem", "create")
def fs_create(it, v, p):
    fd, err = _fs_handle(v, p[0], write=True)
    if err: return err
    handle, err = _fs_file(fd, p[0], "wb", buffering=0)
    return err or FileVal(handle, "w")


@method("FileSystem", "subtree")
def fs_subtree(it, v, p):
    if v.state.get("root") is not None and not _fs_nofollow():
        raise FortisError(UNSUPPORTED)
    full, err = _fs_resolve(v, p[0])
    sub = Capability("fileSystem")
    if err is None:
        try:
            _fs_make(v.state["root"], full)                 # made without following any link (D-1305)
            sub.state["root"] = full
        except (_Refused, OSError):
            pass
    return sub                                          # an escaping path gives a confinement that refuses everything


@method("File", "readAll")
def file_read_all(it, v, p):
    if v.handle is None: return fail("fs.closed")
    if v.mode != "r": return fail("fs.wrong_mode")
    try:
        return BytesVal(v.handle.read())
    except OSError:
        from interpreter.executor import DefectSignal
        raise DefectSignal("runtime_invariant") from None


@method("File", "writeAll")
def file_write_all(it, v, p):
    if v.handle is None: return fail("fs.closed")
    if v.mode != "w": return fail("fs.wrong_mode")
    try:
        data = memoryview(p[0].data)
        while data:
            written = v.handle.write(data)
            if not written: raise OSError("file write made no progress")
            data = data[written:]
        return VOID
    except OSError:
        from interpreter.executor import DefectSignal
        raise DefectSignal("runtime_invariant") from None


@method("File", "close")
def file_close(it, v, p):
    v.close()
    return VOID


@method("Network", "allowHosts")
def net_allow_hosts(it, v, p):
    """`network.allowHosts(hosts)` (Platform 2.2; D-1061, X-1359): this `Network`, reaching only those of its hosts that
    are in the list. A test's stays a test's, limited to loopback (LR 14)."""
    import dataclasses
    from interpreter import egress
    try:
        hosts = egress.narrow(v.state.get("hosts"), p[0].items)
    except egress.BadHost as bad:
        return fail(egress.BAD_HOST, index=bad.index)
    return dataclasses.replace(v, state={**v.state, "hosts": hosts})


@method("Network", "resolve")
def net_resolve(it, v, p):
    from interpreter import egress
    if not egress.permits(v.state.get("hosts"), p[0]):
        return fail(egress.NOT_ALLOWED, host=egress.shown(p[0]))
    return "127.0.0.1" if p[0] == "localhost" else fail("network.unreachable", host=p[0])


@method("Clock", "sleep")
def clock_sleep(it, v, p):
    from interpreter.executor import SleepVal
    return SleepVal(p[0].ns)


@method("Clock", "now")
def clock_now(it, v, p):
    import time as _time
    if "frozen" in v.state:
        return v.state["frozen"]
    return TimestampVal(_time.time_ns())


@method("Clock", "frozen")
def clock_frozen(it, v, p):
    c = Capability("clock")
    c.state["frozen"] = p[0]
    return c


@method("Clock", "elapsedSince")
def clock_elapsed(it, v, p):
    now = clock_now(it, v, [])
    if p[0].ns > now.ns:
        return fail("clock.future")
    return it.numeric_call(numeric.Dur.make, now.ns - p[0].ns)


def _splitmix(state: int):
    state = (state + 0x9E3779B97F4A7C15) % 2 ** 64
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) % 2 ** 64
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) % 2 ** 64
    return state, z ^ (z >> 31)


@method("Random", "below")
def random_below(it, v, p):
    bound = p[0]
    if bound < 1:
        raise FortisError("Random.below needs bound >= 1 (proof-required)")
    limit = (2 ** 64 // bound) * bound                  # rejection sampling: no modulo bias
    while True:
        v.state["seed"], z = _splitmix(v.state.get("seed", 0))
        if z < limit:
            return z % bound


@method("Random", "seeded")
def random_seeded(it, v, p):
    r = Capability("random")
    r.state["seed"] = p[0] % 2 ** 64
    return r


@method("Environment", "get")
def env_get(it, v, p):
    import os as _os
    name = p[0]
    if name == "" or "=" in name:
        return None
    val = _os.environ.get(name)
    return None if val is None else SecretVal(val)


@method("Process", "run")
def process_run(it, v, p):
    program = p[0]
    if program == "true": return 0
    if program == "false": return 1
    return fail("process.denied", program=program)


@method("Console", "print")
def console_print(it, v, p):
    line = display(p[0])
    it.out.append(line)
    if getattr(it, "stream", None) is not None:
        from interpreter import output
        output.write(it.stream, line + "\n")
    return VOID


@method("RawSql", "execute")
def sql_execute(it, v, p):
    return fail("sql.unavailable")


@method("Console", "printed")
def console_printed(it, v, p):
    from interpreter.test_capabilities import TestCapability, printed
    if not isinstance(v, TestCapability):
        raise FortisError("Console.printed needs a test console")
    return printed(it, v, p)


# ---------------------------------------------------------------- the token verifiers (`fortis.security`; v0.3 R19)
# The checks are interpreter/auth.py's, which fortis-runtime's auth.rs matches for the VM and native code (X-926 to
# X-929). A failure carries its code alone: never the token, the key or a claim.

@assoc("Tokens", "checkKey")
def tokens_check_key(it, p):
    from interpreter import auth
    code = auth.check_key(p[0], p[1].value)
    return fail(code) if code is not None else VOID


@assoc("Tokens", "verify")
def tokens_verify(it, p):
    from interpreter import auth
    token, algorithm, key, issuer, audience, now = p
    status, value = auth.verify(token, algorithm, key.value, issuer, audience, now.ns // 1_000_000_000)
    return value if status == "ok" else fail(value)


@assoc("Tokens", "claimText")
def tokens_claim_text(it, p):
    from interpreter import auth
    return auth.claim(p[0], p[1], "text")


@assoc("Tokens", "claimInteger")
def tokens_claim_integer(it, p):
    from interpreter import auth
    return auth.claim(p[0], p[1], "integer")


@assoc("Tokens", "claimFlag")
def tokens_claim_flag(it, p):
    from interpreter import auth
    return auth.claim(p[0], p[1], "flag")


@assoc("Tokens", "bearer")
def tokens_bearer(it, p):
    from interpreter import auth
    return auth.bearer(p[0])


@assoc("Tokens", "sameKey")
def tokens_same_key(it, p):
    from interpreter import auth
    return auth.same_key(p[0], p[1].value)


# fortis.data: the adapter owns path authority, values and structured cleanup reporting.
def data_failure(e):
    if e.kind == "MigrationMismatch": return fail("data.migration_mismatch")
    payload = {"message": e.detail}
    if e.kind == "BadRow": payload["column"] = e.column
    f = fail({"Busy":"data.busy", "Conflict":"data.conflict", "BadRow":"data.bad_row", "Unavailable":"data.unavailable"}[e.kind], **payload)
    f.message = "${column}: ${message}" if e.kind == "BadRow" else "${message}"
    return f


def data_call(it, fn, tx=None):
    try:
        from interpreter import server
        with server.outside(): result = fn()
        return VOID if result is None else result
    except data.DataError as e:
        return data_failure(e)
    finally:
        if tx is not None:
            errors, tx.cleanup_errors = tx.cleanup_errors, []
            for e in errors: it.emit_report(data_failure(e), "cleanup")


@assoc("Sqlite", "open")
def data_open(it, p):
    path = p[1]
    if not path or path == ":memory:" or "\0" in path:
        return fail("path.invalid", text=path)
    full, err = _fs_resolve(p[0], PathVal(path))
    if err: return err
    return data_call(it, lambda: data.open(full))


@method("Database", "connect")
def data_connect(it, v, p): return data_call(it, v.connect)


@method("Database", "reachable")
def data_reachable(it, v, p): return data_call(it, v.reachable)


@method("Db", "transaction")
def data_begin(it, v, p): return data_call(it, v.begin)


@method("Tx", "commit")
def data_commit(it, v, p): return data_call(it, v.commit, v)


@method("Tx", "rollback", "abandon")
def data_rollback(it, v, p):
    # The kit declares rollback infallible: its engine failure is a cleanup report, as abandon's is.
    return data_call(it, v.abandon, v)


@func("fortis.data.execute")
def data_execute(it, p):
    if not isinstance(p[0], (data.Db, data.Tx)):
        return data_failure(data.DataError('Unavailable', 'connection has no database adapter'))
    return data_call(it, lambda: p[0].execute(p[1], p[2].items))


@func("fortis.data.query")
def data_query(it, p):
    if not isinstance(p[0], (data.Db, data.Tx)):
        return data_failure(data.DataError('Unavailable', 'connection has no database adapter'))
    return data_call(it, lambda: ListVal(p[0].query(p[1], p[2].items)))


# v0.4 B1 seed: these signatures are present before their runtime streams land. The refusal is deliberately
# shared by associated and receiver calls and happens before examining placeholder runtime values.
def _unavailable_seed(module, owner):
    def refuse(*_args):
        raise FortisError(f"kit not available: `{owner}` comes from {module}, which this kernel does not implement")
    return refuse

for _module, _owner, _members, _receiver in (
    ("fortis.web.ssr", "SafeUrl", ("parse",), False),
    ("fortis.web.ssr", "Page", ("html", "redirect"), False),
    ("fortis.web.forms", "Shown", ("blank",), False),
    ("fortis.web.forms", "Shown", ("text", "error", "input"), True),
):
    for _member in _members:
        (METHODS if _receiver else ASSOC)[(_owner, _member)] = _unavailable_seed(_module, _owner)

# Page and form operations share the checked URL rule with the session adapter.
from interpreter import web, web_adapter
ASSOC[("LocalPath", "parse")] = lambda it, p: web_adapter.parse(it, "LocalPath", p[0])
ASSOC[("SafeUrl", "parse")] = lambda it, p: web_adapter.parse(it, "SafeUrl", p[0])
ASSOC[("Page", "html")] = web_adapter.page_html
ASSOC[("Page", "redirect")] = web_adapter.page_redirect
METHODS[("Shown", "text")] = lambda it, v, p: web.shown_get(v.fields["state"], p[0])
METHODS[("Shown", "error")] = lambda it, v, p: web.shown_get(v.fields["state"], p[0], True)
METHODS[("Shown", "input")] = web_adapter.shown_input


@assoc("Passwords", "hash")
def password_hash(it, p):
    from interpreter import passwords
    return Instance(it.classes["PasswordHash"], {"value": passwords.hash_password(p[0].value)})


@assoc("Passwords", "dummyMatch")
def password_dummy(it, p):
    from interpreter import passwords
    return passwords.dummy_match(p[0].value)


@method("PasswordHash", "matches")
def password_matches(it, v, p):
    from interpreter import passwords
    return passwords.matches(v.fields["value"], p[0].value)


@method("Database", "migrate")
def data_migrate(it, v, p):
    full, err = _fs_resolve(p[0], PathVal(p[1]))
    if err: return err
    return data_call(it, lambda: v.migrate(full))


@assoc("Authenticators", "requireApi")
def authenticators_require_api(it, p):
    if any(v.fields.get("session") is not None for v in p):
        raise FortisError("a session authenticator cannot be combined")
    return VOID


@assoc("Sessions", "cookie")
def sessions_cookie(it, p):
    from interpreter import sessions
    try: handle = sessions.configure(p[0], p[1].value, p[2].ns, p[3].fields["value"])
    except ValueError as e: raise FortisError(str(e)) from e
    return Instance(it.classes["Authenticator"], {"session": handle, "token": None, "identify": None, "keys": ListVal([])})


@assoc("Sessions", "createTable")
def sessions_create(it, p):
    from interpreter import sessions
    result = data_call(it, lambda: p[0].execute(sessions.TABLE, []))
    return result if isinstance(result, Failure) else VOID


@method("Session", "start")
def session_start(it, v, p):
    from interpreter import sessions, jsonwire
    try: request = sessions.current(v.fields["handle"])
    except ValueError as e: raise FortisError(str(e)) from e
    return data_call(it, lambda: request.start(jsonwire.to_json(p[0])))


@method("Session", "end")
def session_end(it, v, p):
    from interpreter import sessions
    try: request = sessions.current(v.fields["handle"])
    except ValueError as e: raise FortisError(str(e)) from e
    return data_call(it, request.end)


@method("CsrfToken", "markup")
def csrf_markup(it, v, p):
    from interpreter import sessions
    return sessions.markup(v.fields["value"])
