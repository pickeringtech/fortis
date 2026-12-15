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
    removed: int = field(default=0, repr=False, compare=False)    # removals since `items` was compacted (D-543)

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
    if isinstance(v, MailerVal): return "Mailer"
    if isinstance(v, OutboxVal): return "Outbox"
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


# ---------------------------------------------------------------- Int and the sized integer types (6.4)
# Every integer type that declares the families has the same operations with its own bounds (X-1377); the table
# that generates their declarations is conformance/tools/integer_families.py. A value is a Python int whichever its
# type, so each operation is made for its type's width and signedness.
INTEGER_FAMILIES = {"Int": (64, True), "Int8": (8, True), "Int16": (16, True), "Int32": (32, True), "Int64": (64, True),
                    "UInt8": (8, False), "UInt16": (16, False), "UInt32": (32, False), "UInt64": (64, False), "UInt": (64, False)}


def integer_family(width: int, signed: bool) -> dict:
    """The operations of one integer type, by name: each takes the interpreter and its argument list."""
    lo, hi = (-(1 << (width - 1)), (1 << (width - 1)) - 1) if signed else (0, (1 << width) - 1)

    def check(r: int, op: str):
        return fail("numeric.overflow", operation=op) if r < lo or r > hi else r

    def div(it, p):
        a, b = p
        if b == 0: return fail("numeric.divide_by_zero")
        q = abs(a) // abs(b)
        return check(q if (a >= 0) == (b >= 0) else -q, "div")

    def rem(it, p):
        a, b = p
        if b == 0: return fail("numeric.divide_by_zero")
        r = abs(a) % abs(b)
        return r if a >= 0 else -r

    def shl(it, p):
        a, b = p
        if not 0 <= b < width: return fail("numeric.shift_range", bits=b)
        return check(a << b, "shiftLeft")

    def shr(it, p):
        a, b = p
        if not 0 <= b < width: return fail("numeric.shift_range", bits=b)
        return a >> b                                      # the floor: arithmetic on a signed type, logical on an unsigned

    def wrap(r: int) -> int:
        return (r - lo) % (1 << width) + lo

    def sat(r: int) -> int:
        return max(lo, min(hi, r))

    def power(it, p):
        base, exponent = p
        if exponent < 0: return fail("numeric.overflow", operation="pow")   # the refined exponent rules it out
        if abs(base) >= 2 and exponent >= width: return fail("numeric.overflow", operation="pow")  # |base|^e >= 2^width
        return check(base ** exponent, "pow")

    # the integer functions (X-1378): `abs` on a signed type only; `clamp`'s bounds are proved ordered by the checker,
    # and it is the nearer bound otherwise, as on the VM and native code
    functions = {
        "min": lambda it, p: min(p[0], p[1]),
        "max": lambda it, p: max(p[0], p[1]),
        "clamp": lambda it, p: min(max(p[0], p[1]), p[2]),
        "pow": power,
    }
    if signed:
        functions["abs"] = lambda it, p: check(abs(p[0]), "abs")
    return functions | {
        "add": lambda it, p: check(p[0] + p[1], "add"),
        "sub": lambda it, p: check(p[0] - p[1], "sub"),
        "mul": lambda it, p: check(p[0] * p[1], "mul"),
        "div": div, "rem": rem, "shiftLeft": shl, "shiftRight": shr,
        "wrappingAdd": lambda it, p: wrap(p[0] + p[1]),
        "wrappingSub": lambda it, p: wrap(p[0] - p[1]),
        "wrappingMul": lambda it, p: wrap(p[0] * p[1]),
        "saturatingAdd": lambda it, p: sat(p[0] + p[1]),
        "saturatingSub": lambda it, p: sat(p[0] - p[1]),
        "saturatingMul": lambda it, p: sat(p[0] * p[1]),
    }


for _type, (_width, _signed) in INTEGER_FAMILIES.items():
    for _op, _fn in integer_family(_width, _signed).items():
        ASSOC[(_type, _op)] = _fn
int_add, int_sub, int_mul = ASSOC[("Int", "add")], ASSOC[("Int", "sub")], ASSOC[("Int", "mul")]
int_div, int_rem = ASSOC[("Int", "div")], ASSOC[("Int", "rem")]
int_shl, int_shr = ASSOC[("Int", "shiftLeft")], ASSOC[("Int", "shiftRight")]
CHECKED_OPERATIONS = {"+": "add", "-": "sub", "*": "mul", "/": "div", "%": "rem", "<<": "shiftLeft", ">>": "shiftRight"}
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


@method("String", "slice")
@method("StringView", "slice")
def sv_slice(it, v, p):
    a, b = p
    if 0 <= a <= b <= len(v): return v[a:b]
    return fail("text.slice_bounds", start=a, end=b)


@method("String", "scalarAt")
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


# ---------------------------------------------------------------- fortis.regex (16.2; X-1405)
# interpreter/patterns.py's engine. A slot is a scalar offset, -1 for a group that took no part; the checker proved
# every pattern, so a refusal here, or a group it proved present that took no part, is a defect.
def _regex_program(p):
    from interpreter import patterns
    try:
        return patterns.program(p[0], tuple(p[1].items))
    except ValueError as e:
        raise FortisError(f"defect: {e}")


def _regex_group(p):
    at, k = list(p[1].items), p[2]
    if not 0 <= 2 * k + 1 < len(at):
        raise FortisError("defect: a group outside the match's slots")
    s, e = at[2 * k], at[2 * k + 1]
    return None if s < 0 else p[0][s:e]


def _regex_required(p):
    found = _regex_group(p)
    if found is None:
        raise FortisError("defect: a group the checker proved present took no part")
    return found


def _regex_offset(p):
    at, k = list(p[0].items), p[1]
    if not 0 <= k < len(at) or at[k] < 0:
        raise FortisError("defect: a slot outside the match")
    return at[k]


def _regex_search(p):
    from interpreter import patterns
    found = patterns.search(_regex_program(p), p[2], 0, bool(p[3]))
    return None if found is None else ListVal(list(found))


def _regex_all(p):
    from interpreter import patterns
    return ListVal([ListVal(list(m)) for m in patterns.find_all(_regex_program(p), p[2])])


ASSOC[("Regex", "search")] = lambda it, p: _regex_search(p)
ASSOC[("Regex", "searchAll")] = lambda it, p: _regex_all(p)
def _regex_split(p):
    from interpreter import patterns
    return ListVal(patterns.split(_regex_program(p), p[2]))


def _regex_replace(p):
    from interpreter import patterns
    return patterns.replace(_regex_program(p), p[2], p[3])


ASSOC[("Regex", "splitText")] = lambda it, p: _regex_split(p)
ASSOC[("Regex", "replaceText")] = lambda it, p: _regex_replace(p)
ASSOC[("Regex", "fortisGroup")] = lambda it, p: _regex_required(p)
ASSOC[("Regex", "fortisOptionalGroup")] = lambda it, p: _regex_group(p)
ASSOC[("Regex", "fortisOffset")] = lambda it, p: _regex_offset(p)


def _regex_digits(p):
    found = _regex_group(p)
    if found is not None and not (1 <= len(found) <= 18 and found.isascii() and found.isdigit()):
        raise FortisError("defect: a digit group the checker proved took other text")
    return None if found is None else int(found)


def _regex_required_digits(p):
    found = _regex_digits(p)
    if found is None:
        raise FortisError("defect: a group the checker proved present took no part")
    return found


ASSOC[("Regex", "fortisDigits")] = lambda it, p: _regex_required_digits(p)
ASSOC[("Regex", "fortisOptionalDigits")] = lambda it, p: _regex_digits(p)


def _unicode_text(name):
    # Unicode 15.1 case mapping and normalisation from the shared tables, never the host's unicodedata (LR 6.6;
    # v0.8 R2 to R4); the tables load on first use
    def run(it, p):
        from interpreter import unicode_text
        return getattr(unicode_text, name)(p[0])
    return run


for _name in ("upper", "lower", "nfc", "nfd"):
    ASSOC[("Text", _name)] = _unicode_text(_name)
# `Text.trim`, a coercion (8.5, X-1413): the view without leading and trailing White_Space, as the method `trim`
ASSOC[("Text", "trim")] = lambda it, p: p[0].strip(WHITE_SPACE)


# ---------------------------------------------------------------- time (6.2; the full module is DEL-27)
_UNITS = {"days": 86_400_000_000_000, "hours": 3_600_000_000_000, "minutes": 60_000_000_000, "seconds": 1_000_000_000, "milliseconds": 1_000_000}
def _duration_of(ns):
    """`Duration.days` and the other unit constructors are total and saturate: a count whose nanoseconds leave the
    signed 64-bit range gives the largest `Duration` (the smallest below it), as the VM and native code do (15; the
    owner's decision of 10 December 2026, review Q8; D-1684)."""
    def make(it, p):
        return numeric.Dur(max(INT_MIN, min(INT_MAX, p[0] * ns)))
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


# a copy of the element, never the element itself (6.11; D-2980): the checkers require a Copyable element type, and a
# change to the copy never reaches the list, as on the VM and natively
@method("List", "at")
def list_at(it, v, p):
    from interpreter.values import deep_copy
    return deep_copy(v.items[p[0]]) if 0 <= p[0] < len(v.items) else fail("collection.index", index=p[0])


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


def entry_parts(entry):
    """The key and value of a `(key, value)` entry argument (6.7)."""
    return entry[0], entry[1]


@assoc("Map", "of")
def map_of(it, p):
    """The entries in argument order, as `default()` followed by `set` of each: a key given twice keeps its first
    position and its last value, the earlier value and the later key dropped (6.7; X-1160). The checkers allow a
    repeated key only at a non-linear value."""
    v = MapVal()
    for entry in p:
        map_set(it, v, entry_parts(entry))
    return v


def map_add(it, v, key, value, present: bool, store):
    """A map's `add`: a key already present fails `collection.duplicate_key` (no payload) and leaves the map unchanged;
    else `store` puts the entry in (6.7; X-1160). The rejected value and key are the call's: the evaluator disposes of
    them when the failure comes back (eval.py REJECTED_ON_FAILURE and `dispose_unadded`, as for `FixedMap.set`)."""
    if present:
        return Failure("collection.duplicate_key", {})
    store()
    return VOID


@method("Map", "add")
def map_add_method(it, v, p):
    return map_add(it, v, p[0], p[1], _map_slot(it, v, p[0]) is not None, lambda: map_set(it, v, p))


@method("Map", "replace")
def map_replace(it, v, p):
    """Puts the value under the key and hands back the one it replaced, now the caller's, or null when the key had no
    entry; replacing keeps the stored key and its position and drops the key given, as `set` does (6.7; X-1160)."""
    slot = _map_slot(it, v, p[0])
    if slot is None:
        if own_equality(it, p[0]):
            v.entries[("custom", v.custom_seq)] = (p[0], p[1])
            v.custom_seq += 1
        else:
            v.entries[freeze(p[0])] = (p[0], p[1])
        return None
    stored, old = v.entries[slot]
    v.entries[slot] = (stored, p[1])
    it.destroy(p[0])                                  # the key given is not stored (D-1001)
    return optional_present(old)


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


def removed_one(holder, store: dict):
    """After a removal from a `Map`'s entries or a `Set`'s items (D-543). The dict keeps first-insertion order, and a
    removal leaves its place a hole that the dict skips when it is walked and keeps until it grows, so removal is
    amortised O(1) and no other entry moves. When the removals since the last compaction outnumber the entries left,
    the dict is rebuilt in place in the same order, once for at least as many removals as there are entries, so a walk
    stays O(count): the holes and compaction of fortis-native's OrderedMap."""
    holder.removed += 1
    if holder.removed > len(store):
        kept = list(store.items())
        store.clear()
        store.update(kept)
        holder.removed = 0


@method("Map", "remove")
def map_remove(it, v, p):
    """The removed entry's value, now the caller's; the key it held is dropped. The rest keep their order, and the cost
    is amortised O(1) (6.7; D-543)."""
    slot = _map_slot(it, v, p[0])
    if slot is None:
        return None
    k, x = v.entries.pop(slot)
    removed_one(v, v.entries)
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


@assoc("OrderedMap", "of")
def ordered_map_of(it, p):
    """The entries in key order, as `default()` followed by `set` of each: a key given twice keeps its last value
    (6.7; X-1160)."""
    v = OrderedMapVal()
    for entry in p:
        k, x = entry_parts(entry)
        ordered_set(it, v, k, x)
    return v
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


@method("OrderedMap", "add")
def ordered_map_add(it, v, p):
    return map_add(it, v, p[0], p[1], ordered_find(it, v, p[0])[1] is not None, lambda: ordered_set(it, v, p[0], p[1]))


@method("OrderedMap", "replace")
def ordered_map_replace(it, v, p):
    """As `Map.replace`, in key order: the replaced value, now the caller's, or null for a new key (6.7; X-1160)."""
    _, slot = ordered_find(it, v, p[0])
    if slot is None:
        ordered_set(it, v, p[0], p[1])
        return None
    stored, old = v.entries[slot]
    v.entries[slot] = (stored, p[1])
    it.destroy(p[0])
    return optional_present(old)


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


@assoc("Set", "of")
def set_of(it, p):
    """The items in argument order, as `default()` followed by `add` of each: an item given twice keeps the first,
    the later one destroyed (6.7; X-1160). The checkers allow that only at a member type that is not linear."""
    v = SetVal()
    for item in p:
        set_add(it, v, [item])
    return v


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


def set_slot(it, v, item):
    """The dict key of the member equal to `item`, or None: by its own equality when the type writes one."""
    if own_equality(it, item):
        return next((fk for fk, x in v.items.items() if it.equal(x, item)), None)
    k = freeze(item)
    return k if k in v.items else None


@method("Set", "replace")
def set_replace(it, v, p):
    """Puts the item in and hands back the equal member it replaced, now the caller's, or null; the new member takes
    the old one's place in first-insertion order (6.7; X-1160)."""
    item = p[0]
    slot = set_slot(it, v, item)
    if slot is None:
        if own_equality(it, item):
            v.items[("custom", v.custom_seq)] = item
            v.custom_seq += 1
        else:
            v.items[freeze(item)] = item
        return None
    old = v.items[slot]
    v.items[slot] = item
    return optional_present(old)


@method("Set", "take")
def set_take(it, v, p):
    """Takes the member equal to the item out and hands it back, now the caller's, or null; the rest keep their order,
    and the cost is amortised O(1) (6.7; X-1160; D-543). The item is only read."""
    slot = set_slot(it, v, p[0])
    if slot is None:
        return None
    item = v.items.pop(slot)
    removed_one(v, v.items)
    return optional_present(item)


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
    item = v.items.pop(slot)
    removed_one(v, v.items)
    it.destroy(item)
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
        v.value = ASSOC[("Int", "wrappingAdd")](it, [old, p[0]])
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
    tracing.configure(host.head.name.split("@", 1)[0], getattr(it, "package_version", None))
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
    """`Tls` (X-942): the server context an HTTPS listener presents; the key stays in it, never a program value. A copy
    shares the context, as the VM's kept identity and native code's `Arc<ServerConfig>` are shared: nothing in it
    changes, and no copy's end closes it (6.11; D-3113)."""
    context: Any

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self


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


# ---------------------------------------------------------------- jobs and schedules (`fortis.jobs`; Platform 5.5, X-1410)

def _kit_type(table, name: str):
    """A class or enum of the kit by its name, under the key the program's table holds it."""
    if name in table:
        return name
    return next((k for k in table if k.split("@", 1)[0] == name), None)


def _job_runs(it, reports):
    """What a test's `runJobs()` or `advance(by:)` ran, as the kit's `JobRun` values."""
    from interpreter import jobs
    if isinstance(reports, str):
        return fail(reports)
    # the kit's own declarations when the program imports neither name, as it need not to call `runJobs` (D-2911; D-3082 its duplicate)
    key = _kit_type(it.classes, "JobRun")
    cls = it.classes[key] if key is not None else it.jobs_kit["JobRun"]
    enum = _kit_type(it.enums, "JobOutcome") or it.jobs_kit["JobOutcome"].name
    return ListVal([Instance(cls, {"job": r.name, "attempt": r.attempt, "outcome": EnumValue(enum, jobs.VARIANTS[r.outcome]),
                                   "code": r.code}) for r in reports])


@method("RunningServer", "runJobs")
def running_run_jobs(it, v, p):
    """`server.runJobs()`: every run due at the server's job time, one at a time on this thread (X-1410)."""
    return _job_runs(it, v.running.server.backend.ph.drive(None))


@method("RunningServer", "advance")
def running_advance(it, v, p):
    """`server.advance(by: d)`: job time moves by `d`, and what falls due on the way runs, in time order (X-1410)."""
    return _job_runs(it, v.running.server.backend.ph.drive(p[0].ns))


@method("Queue", "enqueue")
def queue_enqueue(it, v, p):
    """`queue.enqueue(payload)`: the payload's wire text into its job's queue; fails job.full or job.stopping."""
    code = v.host.enqueue(v.job, p[0])
    return fail(code) if code is not None else VOID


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
# `fortis.security`'s `Anonymous`, the caller of an application whose head names none: a class with no fields, which the
# library loader takes for an intrinsic type, so a program constructs it here, as the VM and native code do (D-2875)
ANONYMOUS = ClassInfo("Anonymous", {}, {}, {})
KIT_CLASSES = {("fortis.http.client", "Header"): HEADER, ("fortis.web.ssr", "Html"): HTML, ("fortis.security", "Anonymous"): ANONYMOUS}
# one part of the multipart form `postForm` sends (Platform 4.6; X-1408)
FORM_PART = ClassInfo("FormPart", {"name": None, "fileName": None, "mediaType": None, "bytes": None}, {"name": False, "fileName": False, "mediaType": False, "bytes": False}, {})


@assoc("FormPart", "text")
def form_part_text(it, p):
    return Instance(FORM_PART, {"name": p[0], "fileName": None, "mediaType": "", "bytes": BytesVal(p[1].encode("utf-8"))})


@assoc("FormPart", "file")
def form_part_file(it, p):
    return Instance(FORM_PART, {"name": p[0], "fileName": p[1], "mediaType": p[2], "bytes": BytesVal(bytes(p[3].data))})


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
# the connections a client keeps (Platform 4.6.1; X-1420): the interpreter keeps none, and writes `Connection: close`
# only when the idle timeout is zero or less
method("Client", "withIdleTimeout")(_with("idle_timeout_ns", lambda d: d.ns))
method("Client", "withMaxConnections")(_with("max_connections", int))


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


@method("Client", "postForm")
def client_post_form(it, v, p):
    """`postForm(target, parts)`: POST with a multipart form body, the same bytes on every backend (X-1408)."""
    from interpreter import http_client, server
    parts = [(f.fields["name"], f.fields["fileName"], f.fields["mediaType"], f.fields["bytes"].data) for f in p[1].items]
    try:
        with server.outside():
            status, got, text = http_client.post_form(v.settings, p[0], parts)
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
        return _fs_open_at(fd, names[-1], not_a_file)
    finally:
        os.close(fd)


def _fs_open_at(fd: int, name: str, not_a_file: str = "fs.not_a_file") -> int:
    """A descriptor for the regular file `name` in the directory `fd`, opened for reading through no link, as `_fs_open_read`
    opens a path's last name (interpreter/files.py reads a served folder by it; X-1366)."""
    import os
    import stat
    try:
        handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY, dir_fd=fd)
    except OSError:
        mode = _fs_kind(fd, name)
        raise _Refused("fs.not_found" if mode is None or stat.S_ISREG(mode)
                       else "fs.outside_root" if stat.S_ISLNK(mode) else not_a_file) from None
    if not stat.S_ISREG(os.fstat(handle).st_mode):
        os.close(handle)
        raise _Refused(not_a_file)
    os.set_blocking(handle, True)
    return handle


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
    """`network.resolve(host)` (Platform 2.2; D-1062, X-1420): the first address the system's resolver gives that the
    `Network`'s rules permit, looked up on a helper thread within 10 seconds or the enclosing request's deadline."""
    from interpreter import connect, request_limits
    left = request_limits.remaining_ns()
    timeout = connect.RESOLVE_TIMEOUT_NS if left is None else min(connect.RESOLVE_TIMEOUT_NS, left)
    address, refused = connect.resolve(v.state.get("hosts"), _loopback(v), p[0], timeout)
    return address if refused is None else fail(refused[0], host=refused[1])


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


@assoc("Tokens", "claimTexts")
def tokens_claim_texts(it, p):
    from interpreter import auth
    return ListVal(auth.claim_texts(p[0], p[1]))


@assoc("Tokens", "claimScopes")
def tokens_claim_scopes(it, p):
    from interpreter import auth
    return ListVal(auth.claim_scopes(p[0]))


# ---------------------------------------------------------------- an issuer's keys (`fortis.security.issuers`; X-1417)
# interpreter/issuers.py holds each issuer, by a handle its `Issuer` value and its verifiers keep; fortis-runtime's
# issuers.rs is the VM's and native code's peer. A failure carries its code alone.
ISSUER = ClassInfo("Issuer", {"handle": None}, {"handle": False}, {})
ISSUER.intrinsic = "Issuer"


@assoc("Tokens", "verifyIssued")
def tokens_verify_issued(it, p):
    from interpreter import issuers
    token, handle, audience, algorithms, now = p
    status, value = issuers.held(handle).verify(token, audience, list(algorithms.items), now.ns // 1_000_000_000)
    return value if status == "ok" else fail(value)


@assoc("Tokens", "refreshIssued")
def tokens_refresh_issued(it, p):
    from interpreter import auth, issuers
    # a bearer token: one over 8 KiB, which its check refuses, names no `kid` to fetch for (D-3145)
    code = issuers.held(p[1]).refresh(p[0], auth.MAX_TOKEN)
    return fail(code) if code is not None else VOID


def issuer_warning(it):
    """How an issuer whose key set could not be fetched again says so: one `warn` record, the failure's code alone."""
    from interpreter import issuers, records
    def warn(reason: str):
        it.emit(records.validate({"kind": "log", "level": "warn", "message": issuers.NOT_REFRESHED, "function": "host",
                                  "rule": "LANG-13-04", "fields": {"reason": reason}}))
    return warn


@assoc("Issuer", "create")
def issuer_create(it, p):
    """`Issuer.create(client, url)`: the issuer's metadata and key set, each fetched once through the client."""
    from interpreter import issuers
    state, value = issuers.create(p[0].settings, p[1], issuer_warning(it))
    if state != "ok":
        code, payload = value
        return fail(code, **payload)
    return Instance(ISSUER, {"handle": value})


@method("Issuer", "url")
def issuer_url(it, v, p):
    from interpreter import issuers
    return issuers.held(v.fields["handle"]).meta.issuer


# ---------------------------------------------------------------- a test's own issuer (`fortis.security.testing`; X-1417)
# interpreter/test_issuer.py runs it; fortis-runtime's test_issuer.rs is the VM's and native code's peer.
TEST_CLAIMS = ClassInfo("TestClaims", {"claims": None}, {"claims": False}, {})
TEST_CLAIMS.intrinsic = "TestClaims"
TEST_ISSUER = ClassInfo("TestIssuer", {"url": None, "handle": None}, {"url": True, "handle": False}, {})
TEST_ISSUER.intrinsic = "TestIssuer"


@assoc("TestClaims", "of")
def test_claims_of(it, p):
    from interpreter import test_issuer
    return Instance(TEST_CLAIMS, {"claims": test_issuer.claims_of(p[0], p[1] if len(p) > 1 else None)})


def _claim(build):
    def call(it, v, p):
        from interpreter import test_issuer
        return Instance(TEST_CLAIMS, {"claims": build(test_issuer, v.fields["claims"], p)})
    return call


method("TestClaims", "text")(_claim(lambda ti, c, p: ti.with_claim(c, p[0], p[1])))
method("TestClaims", "flag")(_claim(lambda ti, c, p: ti.with_claim(c, p[0], bool(p[1]))))
method("TestClaims", "integer")(_claim(lambda ti, c, p: ti.with_claim(c, p[0], int(p[1]))))
method("TestClaims", "texts")(_claim(lambda ti, c, p: ti.with_claim(c, p[0], list(p[1].items))))
method("TestClaims", "email")(_claim(lambda ti, c, p: ti.with_claim(ti.with_claim(c, "email", p[0]), "email_verified", bool(p[1]))))
method("TestClaims", "scopes")(_claim(lambda ti, c, p: ti.with_claim(c, "scope", " ".join(p[0].items))))


@assoc("TestIssuer", "start")
def test_issuer_start(it, p):
    """`TestIssuer.start(network, clock, algorithm)`: an issuer on the test's loopback network."""
    from interpreter import test_issuer
    clock, algorithm = p[1], p[2].variant if len(p) > 2 else "RS256"      # an intrinsic's defaults are its own
    if algorithm not in test_issuer.SIGNS_WITH:
        return fail("auth.algorithm")                                      # RS256 or EdDSA alone (D-2874)
    now = lambda: it.invoke_method(clock, "now", []).ns // 1_000_000_000
    try:
        handle, url = test_issuer.start(algorithm, now)
    except OSError:
        return fail("network.unreachable")
    return Instance(TEST_ISSUER, {"url": url, "handle": handle})


@method("TestIssuer", "token")
def test_issuer_token(it, v, p):
    from interpreter import test_issuer
    valid_for = p[1].ns // 1_000_000_000 if len(p) > 1 else 3600
    return test_issuer.running(v.fields["handle"]).token(p[0].fields["claims"], valid_for)


@method("TestIssuer", "rotate")
def test_issuer_rotate(it, v, p):
    from interpreter import test_issuer
    test_issuer.running(v.fields["handle"]).rotate()
    return VOID


@method("Issuer", "verifier")
def issuer_verifier(it, v, p):
    """`issuer.verifier(audience, identify, algorithms)`: an `Authenticator` whose token verifier is this issuer's,
    for `audience`, by `algorithms` (never empty, never HMAC)."""
    audience, identify = p[0], p[1]
    labels = [a.variant for a in p[2].items] if len(p) > 2 else ["RS256"]
    if not labels or any(a.startswith("HS") for a in labels):
        return fail("auth.algorithm")
    if not audience.strip():
        return fail("auth.audience")
    check = Instance(it.classes["IssuerCheck"], {"handle": v.fields["handle"], "audience": audience, "algorithms": ListVal(labels)})
    return Instance(it.classes["Authenticator"], {"session": None, "token": None, "identify": identify, "keys": ListVal([]), "issuer": check})


# fortis.data: the adapter owns path authority, values and structured cleanup reporting.
def data_failure(e):
    if e.kind == "MigrationMismatch": return fail("data.migration_mismatch")
    # a database host the `Network` does not reach, as its HTTP client names it (X-1359, X-1407)
    if e.kind == "NotAllowed": return fail("network.not_allowed", host=e.detail)
    if e.kind == "Unreachable": return fail("network.unreachable", host=e.detail)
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


@assoc("Postgres", "open")
def data_open_postgres(it, p):
    """`Postgres.open(network, url:, poolSize:, certificates:)` (X-1407): the URL a secret, read here and never shown;
    the `Network`'s `allowHosts` list and a test's loopback limit apply before anything is looked up."""
    network, url = p[0], p[1]
    # the defaulted parameters a call leaves out are absent (by_declaration): an Int is `poolSize` and text or null is
    # `certificates`, whose types differ
    rest = list(p[2:])
    size = rest.pop(0) if rest and type(rest[0]) is int else 10
    certificates = rest[0] if rest else None
    return data_call(it, lambda: data.open_postgres(url.value, size, certificates, network.state.get("hosts"), _loopback(network)))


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


def data_statement(conn, p):
    """The statement of the call for the connection's engine: one text, or one per engine (X-1407)."""
    return (p[1], p[2].items) if len(p) == 3 else (conn.choose(p[1], p[2]), p[3].items)


@func("fortis.data.execute")
def data_execute(it, p):
    if not isinstance(p[0], (data.Db, data.Tx)):
        return data_failure(data.DataError('Unavailable', 'connection has no database adapter'))
    return data_call(it, lambda: p[0].execute(*data_statement(p[0], p)))


@func("fortis.data.query")
def data_query(it, p):
    if not isinstance(p[0], (data.Db, data.Tx)):
        return data_failure(data.DataError('Unavailable', 'connection has no database adapter'))
    return data_call(it, lambda: ListVal(p[0].query(*data_statement(p[0], p))))


# The values of `sqlite` blocks (LR 16.3, Platform 5.1; X-1406). The kit's Fortis bodies run on the VM and in
# native code; here the same steps are intrinsics: run the statement, decode each row with the block's decoder, and a
# row that does not decode fails BadRow (its cause is consumed in the kit, which writes no record, as on the VM).
def _block_class(name, decoded):
    fields = {"statement": None, "params": None, **({"decode": None} if decoded else {})}
    info = ClassInfo(name, fields, {k: False for k in fields}, {})
    info.intrinsic = name
    return info


BLOCK_CLASSES = {name: _block_class(name, decoded) for name, decoded in
                 (("Query", True), ("Change", False), ("ChangeReturning", True), ("RawQuery", True), ("RawChange", False))}
KIT_CLASSES.update({("fortis.data", name): info for name, info in BLOCK_CLASSES.items()})


def _block_run(it, v, conn, query):
    if not isinstance(conn, (data.Db, data.Tx)):
        return data_failure(data.DataError('Unavailable', 'connection has no database adapter'))
    run = conn.query if query else conn.execute
    return data_call(it, lambda: ListVal(run(v.fields["statement"], v.fields["params"].items)) if query else run(v.fields["statement"], v.fields["params"].items))


def _block_decode(it, v, row):
    item = it.call_value(v.fields["decode"], [(None, row)])
    if isinstance(item, Failure):
        return data_failure(data.DataError('BadRow', 'a row does not decode', ''))
    return outcome_value(item)


def block_all(it, v, p):
    rows = _block_run(it, v, p[0], True)
    if isinstance(rows, Failure):
        return rows
    out = []
    for row in rows.items:
        item = _block_decode(it, v, row)
        if isinstance(item, Failure):
            return item
        out.append(item)
    return ListVal(out)


def block_first(it, v, p):
    rows = _block_run(it, v, p[0], True)
    if isinstance(rows, Failure) or not rows.items:
        return rows if isinstance(rows, Failure) else None
    item = _block_decode(it, v, rows.items[0])
    return item if isinstance(item, Failure) else optional_present(item)


def block_change(it, v, p):
    return _block_run(it, v, p[0], False)


for _name in ("Query", "ChangeReturning", "RawQuery"):
    METHODS[(_name, "all")] = block_all
    METHODS[(_name, "first")] = block_first
for _name in ("Change", "RawChange"):
    METHODS[(_name, "run")] = block_change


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
from interpreter import multipart, web, web_adapter
ASSOC[("LocalPath", "parse")] = lambda it, p: web_adapter.parse(it, "LocalPath", p[0])
ASSOC[("SafeUrl", "parse")] = lambda it, p: web_adapter.parse(it, "SafeUrl", p[0])
ASSOC[("Page", "html")] = web_adapter.page_html
ASSOC[("Page", "redirect")] = web_adapter.page_redirect
METHODS[("Shown", "text")] = lambda it, v, p: web.shown_get(v.fields["state"], p[0])
METHODS[("Shown", "error")] = lambda it, v, p: web.shown_get(v.fields["state"], p[0], True)
METHODS[("Shown", "input")] = web_adapter.shown_input
# a handler's file answer (Platform 4.2, Downloads; X-1408)
ASSOC[("Download", "of")] = lambda it, p: Instance(it.http_policy_classes["Download"], {"bytes": BytesVal(bytes(p[0].data)), "mediaType": p[1], "name": p[2] if len(p) > 2 else None})
# an upload's size and the type its first bytes show (Platform 4.2, Uploads; X-1408)
METHODS[("Upload", "size")] = lambda it, v, p: len(v.fields["bytes"].data)
METHODS[("Upload", "detectedType")] = lambda it, v, p: multipart.detected_type(v.fields["bytes"].data)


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
    return Instance(it.classes["Authenticator"], {"session": handle, "token": None, "identify": None, "keys": ListVal([]), "issuer": None})


@assoc("Sessions", "createTable")
def sessions_create(it, p):
    from interpreter import sessions
    result = data_call(it, lambda: p[0].create_sessions())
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


# ---------------------------------------------------------------- mail (`fortis.mail`; Platform 4.7; X-1419)
# Addresses, the message's checks and its writing, and the outbox are interpreter/mail.py; a mailer keeps the
# authority of the `Network` and the `Clock` it was made from, as a client keeps its `Network`'s.

@dataclass
class MailerVal:
    """`Mailer`: its settings (a `mail.Settings`; an outbox's mailer keeps the outbox) and the `Clock` that dates its
    messages."""
    settings: Any
    clock: Any


@dataclass
class OutboxVal:
    """`Outbox`: what the host keeps for it (a `mail.Outbox`)."""
    outbox: Any


# the kit's failures' messages, as fortis.mail declares them
MAIL_MESSAGES = {"mail.bad_message": "the message's ${field} cannot be sent", "mail.bad_settings": "the mailer's ${field} cannot be used",
                 "mail.too_large": "the message is longer than ${limit} bytes", "mail.rejected": "the server refused the ${stage} (${reply} ${status})",
                 "mail.deferred": "the server deferred the ${stage} (${reply} ${status})", "mail.login_failed": "the server refused the login (${reply})"}


def mail_failure(r) -> Failure:
    f = fail(r.code, **r.payload)
    if r.code in MAIL_MESSAGES:
        f.message = MAIL_MESSAGES[r.code]
    return f


def _unopt(v):
    return v.value if isinstance(v, OptionalPresent) else v


def _mailbox(v):
    from interpreter import mail
    return mail.Mailbox(address=v.fields["address"], name=_unopt(v.fields["name"]))


def _draft(m):
    """A `Message`'s fields as interpreter/mail.py reads them."""
    from interpreter import mail
    f = m.fields
    reply = _unopt(f["replyTo"])
    html = _unopt(f["html"])
    return mail.Draft(sender=_mailbox(f["sender"]), to=[_mailbox(a) for a in f["to"].items], cc=[_mailbox(a) for a in f["cc"].items],
                      bcc=[_mailbox(a) for a in f["bcc"].items], reply_to=_mailbox(reply) if reply is not None else None,
                      subject=f["subject"], text=f["text"], html=html.fields["content"] if html is not None else None,
                      attachments=[mail.File(name=a.fields["name"], content_type=a.fields["contentType"], content=bytes(a.fields["content"].data))
                                   for a in f["attachments"].items],
                      headers=[(h.fields["name"], h.fields["value"]) for h in f["headers"].items])


@assoc("Address", "parse")
def mail_address_parse(it, p):
    from interpreter import mail
    try:
        text = mail.parse_address(p[0])
    except mail.Refused as r:
        return mail_failure(r)
    return Instance(it.mail_classes["Address"], {"address": text, "name": None})


@method("Address", "withName")
def mail_address_with_name(it, v, p):
    return Instance(it.mail_classes["Address"], {"address": v.fields["address"], "name": p[0]})


@assoc("SmtpLogin", "of")
def mail_login_of(it, p):
    """`SmtpLogin.of(user, password, access)`: writes the `secret.reveal` audit record for this call, as `reveal` does
    (Platform 8.1); the password stays a Secret inside the kit."""
    it.emit({"kind": "audit", "event": "secret.reveal", "secret": p[1].display(),
             "at": getattr(it, "intrinsic_at", f"{it.file}:0")})
    return Instance(it.mail_classes["SmtpLogin"], {"user": p[0], "password": SecretVal(p[1].value)})


@assoc("Mailer", "create")
def mail_create(it, p):
    """`Mailer.create(network, clock, server)`: a test's `Network` reaches loopback only, and one `allowHosts` narrowed
    its hosts only, as a client's does."""
    from interpreter import mail
    s = p[2].fields
    login = _unopt(s["login"])
    try:
        settings = mail.create(s["host"], s["port"], s["security"].variant, login.fields["user"] if login is not None else None,
                               login.fields["password"].value if login is not None else None, s["hello"], _loopback(p[0]), p[0].state.get("hosts"))
    except mail.Refused as r:
        return mail_failure(r)
    return MailerVal(settings, p[1])


method("Mailer", "withTimeout")(lambda it, v, p: MailerVal(__import__("dataclasses").replace(v.settings, timeout_ns=p[0].ns), v.clock))
method("Mailer", "withMaxSize")(lambda it, v, p: MailerVal(__import__("dataclasses").replace(v.settings, max_size=int(p[0])), v.clock))


@method("Mailer", "trusting")
def mail_trusting(it, v, p):
    import dataclasses
    from interpreter import mail
    try:
        pem = mail.check_trust(p[0])
    except mail.Refused as r:
        return mail_failure(r)
    return MailerVal(dataclasses.replace(v.settings, trust=v.settings.trust + (pem,)), v.clock)


@method("Mailer", "send")
def mail_send(it, v, p):
    """Checks and writes the message, then keeps it in the outbox or submits it to the server."""
    from interpreter import mail, server
    now = lookup_method(v.clock, "now")(it, v.clock, [])
    try:
        with server.outside():            # a started server's handler may answer meanwhile (D-1126)
            mail.send(v.settings, _draft(p[0]), now.ns // 1_000_000_000)
    except mail.Refused as r:
        return mail_failure(r)
    return VOID


@assoc("Outbox", "create")
def mail_outbox_create(it, p):
    from interpreter import mail
    return OutboxVal(mail.Outbox())


@method("Outbox", "mailer")
def mail_outbox_mailer(it, v, p):
    from interpreter import mail
    return MailerVal(mail.Settings(outbox=v.outbox), p[0])


@method("Outbox", "sent")
def mail_outbox_sent(it, v, p):
    with v.outbox.lock:
        kept = list(v.outbox.sent)
    cls = it.mail_classes["Sent"]
    return ListVal([Instance(cls, {"sender": w.sender, "recipients": ListVal(list(w.recipients)), "subject": w.subject, "text": w.text,
                                   "html": w.html, "attachments": ListVal(list(w.attachments)), "data": w.data}) for w in kept])


# ---------------------------------------------------------------- sign-in (`fortis.security.openid`; X-1418)
# interpreter/openid.py holds each provider by a handle; fortis-runtime's openid.rs is the VM's and native code's peer.
# `begin` and `complete` read the request they run for (its cookies, query and path, the application's clock), which
# the dispatcher records; a refusal is one of the kit's two declared errors, its reason the request's `warn` record.
OPENID_PROVIDER = ClassInfo("OpenIdProvider", {"handle": None}, {"handle": False}, {})
OPENID_PROVIDER.intrinsic = "OpenIdProvider"
SIGN_IN = ClassInfo("SignIn", {"issuer": None, "subject": None, "claims": None, "next": None},
                    {"issuer": True, "subject": True, "claims": True, "next": True}, {})
SIGN_IN.intrinsic = "SignIn"


def _current_request(what):
    from interpreter import dispatch
    req, host = getattr(dispatch.CURRENT, "request", None), getattr(dispatch.CURRENT, "host", None)
    if req is None or host is None:
        raise FortisError(f"OpenIdProvider.{what} outside a request's handler")
    cookies = [v for k, v in req.headers if k.lower() == "cookie"]
    from interpreter import sessions
    session = sessions.current()
    return req, cookies, session.id if session is not None else None, host.now().ns // 1_000_000_000


def _page(it, location, cookie=None):
    return Instance(it.web_classes["Page"], {"body": "", "title": None, "location": location, "cookie": cookie})


@assoc("OpenIdProvider", "create")
def openid_create(it, p):
    from interpreter import issuers, openid
    issuer = issuers.held(p[0].fields["handle"])
    scopes = list(p[5].items) if len(p) > 5 else ["openid", "email", "profile"]
    algorithms = [a.variant for a in p[6].items] if len(p) > 6 else ["RS256"]
    try:
        provider = openid.create(p[0].fields["handle"], issuer.settings, p[1], p[2], p[3].value, p[4], scopes, algorithms)
    except openid.Refusal as e:
        return fail(e.code, **e.payload)
    return Instance(OPENID_PROVIDER, {"handle": openid.register(provider)})


@assoc("OpenIdProvider", "createTable")
def openid_create_table(it, p):
    from interpreter import openid
    result = data_call(it, lambda: openid.create_table(p[0]))
    return result if isinstance(result, Failure) else VOID


@method("OpenIdProvider", "begin")
def openid_begin(it, v, p):
    from interpreter import openid
    _, cookies, session, now = _current_request("begin")
    provider = openid.held(v.fields["handle"])
    nxt = p[2] if len(p) > 2 else None
    try:
        location, cookie = openid.begin(provider, cookies, session, p[1].fields["value"], nxt, now)
    except data.DataError as e:
        return data_failure(e)
    # the kit's redirect to an issuer sets the binding cookie every time (D-3146), and the dispatcher sends
    # `Cache-Control: no-store` with every one (Platform 4.2; D-2878)
    return _page(it, location, cookie)


@method("OpenIdProvider", "complete")
def openid_complete(it, v, p):
    from interpreter import dispatch, http_client, issuers, openid, records
    req, cookies, session, now = _current_request("complete")
    provider = openid.held(v.fields["handle"])
    path, _, query = req.target.split("#", 1)[0].partition("?")
    pairs = dispatch.query_pairs(query) or []

    def exchange(form, headers):
        try:
            status, _, body = issuers.get_or_post(issuers.fetch_settings(provider.settings), "POST", provider.issuer.meta.token_endpoint,
                                                  headers, form, max_body=openid.TOKEN_BODY_MAX)
        except http_client.Refused as r:
            raise openid.Refusal(openid.FAILED, r.code)
        return status, body
    try:
        got = openid.complete(provider, pairs, path, cookies, session, now, exchange)
    except openid.Refusal as e:
        context = p[0]
        it.emit(records.request_log("warn", openid.REFUSED, "host", {"reason": e.reason}, context.fields["id"], context.fields["route"]))
        return fail(e.code)
    except data.DataError as e:
        return data_failure(e)
    nxt = web_adapter.parse(it, "LocalPath", got.next) if got.next is not None else None
    return Instance(SIGN_IN, {"issuer": got.issuer, "subject": got.subject, "claims": Instance(it.classes["Claims"], {"payload": got.payload}),
                              "next": nxt})


@method("OpenIdProvider", "signOut")
def openid_sign_out(it, v, p):
    from interpreter import openid
    return _page(it, openid.sign_out(openid.held(v.fields["handle"]), p[0].fields["value"]))


@method("SignIn", "verifiedEmail")
def sign_in_verified_email(it, v, p):
    from interpreter import openid
    return openid.verified_email(v.fields["claims"].fields["payload"])


def _browse(it, v, client, start, user):
    """`signIn` and `declineSignIn`: the test issuer plays a browser through the application's client."""
    import dataclasses
    from interpreter import http_client, server, test_issuer
    settings = dataclasses.replace(client.settings, max_redirects=0)

    def request(method_, target, headers):
        with server.outside():               # the application's handlers answer meanwhile (D-1126)
            return http_client.request(settings, method_, target, headers, "")
    try:
        status, got, text = test_issuer.sign_in(v.fields["handle"], request, start, user)
    except http_client.Refused as r:
        return fail(r.code, **r.payload)
    hs = ListVal([Instance(HEADER, {"name": k, "value": val}) for k, val in got])
    return Instance(RESPONSE, {"status": status, "headers": hs, "body": text})


method("TestIssuer", "signIn")(lambda it, v, p: _browse(it, v, p[0], p[1], p[2].fields["claims"]))
method("TestIssuer", "declineSignIn")(lambda it, v, p: _browse(it, v, p[0], p[1], None))
