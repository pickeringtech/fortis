"""Numeric value semantics of the definitional interpreter (Language Reference 3.5, 6.4, 6.5, 15):
Float (binary64, strict IEEE, canonical NaN), Float32, Decimal (sign, 96-bit coefficient, scale
0..28, rust_decimal scale rules) and Duration (nanoseconds), with their display forms and the
checked intrinsics. Pure Python; the basic operations are bit-exact and the maths functions use LR 6.5's ULP tolerance
when compared with the VM and native backends (LANG-06-04)."""
from __future__ import annotations

import math
import struct
from dataclasses import dataclass
from decimal import Decimal as PyDec
from fractions import Fraction
from typing import Any, Optional

MAX_COEFF = 2 ** 96 - 1
MAX_SCALE = 28
INT64_MIN, INT64_MAX = -(2 ** 63), 2 ** 63 - 1


class Failure(Exception):
    """Raised by the intrinsics; the interpreter turns it into a Failure value."""
    def __init__(self, code: str, payload=None):
        super().__init__(code)
        self.code = code
        self.payload = payload or {}


# ---- Float ----------------------------------------------------------------------------
def canon(x: float) -> float:
    """Every NaN result is the positive quiet NaN with zero payload (6.5)."""
    return float("nan") if math.isnan(x) else x


def f64_op(op: str, a: float, b: float) -> float:
    if op == "+": return canon(a + b)
    if op == "-": return canon(a - b)
    if op == "*": return canon(a * b)
    if op == "/":
        if b == 0.0:
            if a == 0.0 or math.isnan(a): return float("nan")
            return math.copysign(float("inf"), a) * math.copysign(1.0, b)
        return canon(a / b)
    raise ValueError(op)


def f64_sqrt(x: float) -> float:
    return float("nan") if (x < 0 or math.isnan(x)) else math.sqrt(x)


def exact_cbrt(x: float, r: float) -> float:
    """The correctly rounded cube root of `x`, from the host's `r`: the float whose rounding interval holds the exact
    root, found by stepping from `r`, which libm leaves within a few ULP. An exact cube's root is therefore exact, as
    Rust's `f64::cbrt` gives it (`cbrt(-27.0)` is `-3.0`, where this host's libm is 1 ULP off; D-1886)."""
    if not math.isfinite(r) or r == 0.0 or not math.isfinite(x):
        return r
    sign, want, y = math.copysign(1.0, x), Fraction(abs(x)), abs(r)
    for _ in range(64):
        below, above = math.nextafter(y, 0.0), math.nextafter(y, math.inf)
        low, high = (Fraction(below) + Fraction(y)) / 2, (Fraction(y) + Fraction(above)) / 2
        if want > high ** 3 and math.isfinite(above):
            y = above
        elif want < low ** 3 and below > 0.0:
            y = below
        else:
            break
    return sign * y


def f64_math(op: str, x: float, y: float = 0.0) -> float:
    """LR 6.5: total libm operations, with canonical NaN and IEEE poles/overflow."""
    if op == "cbrt":
        return canon(exact_cbrt(x, math.cbrt(x)))
    fn = getattr(math, "log" if op == "ln" else op)
    try:
        return canon(fn(x, y) if op in ("atan2", "pow", "hypot") else fn(x))
    except ValueError:
        if op in ("ln", "log2", "log10") and x == 0.0:
            return -math.inf
        if op == "pow" and x == 0.0 and y < 0.0:
            return -math.inf if math.copysign(1.0, x) < 0 and y % 2 == 1 else math.inf
        return canon(math.nan)
    except OverflowError:
        if op == "sinh":
            return math.copysign(math.inf, x)
        if op == "pow" and x < 0.0 and y % 2 == 1:
            return -math.inf
        return math.inf


def f64_bits(x: float) -> int:
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def total_order(x: float) -> int:
    """IEEE 754 totalOrder as a signed 64-bit integer key (6.5)."""
    b = f64_bits(x)
    if b >> 63:
        b ^= 0x7FFFFFFFFFFFFFFF
    return b - 2 ** 64 if b >= 2 ** 63 else b


def fmt_float(x: float) -> str:
    """Shortest round-trip digits, plain notation, always a fractional part; NaN, Infinity, -Infinity."""
    if math.isnan(x): return "NaN"
    if math.isinf(x): return "Infinity" if x > 0 else "-Infinity"
    r = repr(x)
    if "e" in r or "E" in r:
        d = PyDec(r)
        r = format(d, "f")
    if "." not in r:
        r += ".0"
    if r == "-0.0":
        return "-0.0"
    return r


@dataclass(frozen=True)
class F32:
    v: float

    @staticmethod
    def of(x: float) -> "F32":
        """The binary32 nearest the binary64 `x`: IEEE rounding to nearest, ties to even, and past the largest finite
        binary32 a signed infinity, as Rust's `x as f32` (LR 6.5; D-2131). Every `Float32` operation, `+ - * /`
        and `sqrt`, rounds its binary64 result here, so its overflow is the infinity the VM and native code give,
        never a host exception."""
        return F32(canon(_as_f32(x)))

    @staticmethod
    def of_text(text: str) -> "F32":
        """The binary32 nearest the decimal number `text` (a literal's digits, a decoded JSON number), rounded once, as
        IEEE 754 reads decimal text and Rust's `str::parse::<f32>` does (LR 6.5; D-2133)."""
        return F32(_f32_once(float(text), lambda m: _text_side(text, m)))

    @staticmethod
    def of_int(n: int) -> "F32":
        """The binary32 nearest the integer `n`, rounded once, as Rust's `n as f32` from an `i128` (D-2133)."""
        return F32(_f32_once(int_to_float(n), lambda m: (abs(n) > m) - (abs(n) < m)))

    def display(self) -> str:
        x = self.v
        if math.isnan(x): return "NaN"
        if math.isinf(x): return "Infinity" if x > 0 else "-Infinity"
        s = format(PyDec(shortest32(x)), "f")
        if "." not in s:
            s += ".0"
        return s


def _as_f32(v: float) -> float:
    try:
        return struct.unpack("<f", struct.pack("<f", v))[0]
    except OverflowError:                               # past the largest binary32: it reads back as an infinity
        return math.copysign(math.inf, v)


F32_MAX = struct.unpack("<f", struct.pack("<I", 0x7F7FFFFF))[0]
F32_PAST = 2.0 ** 128                                   # where the binary32 after the largest would be


def _f32_step(r: float, up: bool) -> float:
    """The binary32 magnitude next to the binary32 magnitude `r`, up or down; up from the largest is `F32_PAST`."""
    if up and r == F32_MAX:
        return F32_PAST
    bits = struct.unpack("<I", struct.pack("<f", r))[0]
    return struct.unpack("<f", struct.pack("<I", bits + (1 if up else -1)))[0]


def _f32_once(x: float, side) -> float:
    """The binary32 nearest an exact value v, rounded once, from `x`, the binary64 nearest v, and `side(m)`, the sign of
    |v| - m for a binary64 magnitude m. Rounding `x` again gives the same binary32 except when `x` lies exactly on a
    tie between two binary32 values (or on the overflow threshold, the tie between the largest and `F32_PAST`) and v
    does not: then v's side of the tie decides. Every binary32 tie is a binary64, so no other case can differ."""
    y = _as_f32(x)
    if math.isnan(x) or math.isinf(x) or y == x:
        return canon(y)
    a, r = abs(x), abs(y)
    if r < a:
        lo, hi = r, _f32_step(r, True)
    else:
        lo, hi = (F32_MAX, F32_PAST) if math.isinf(r) else (_f32_step(r, False), r)
    if a != (lo + hi) / 2:                              # exact: two neighbours have at most 25 significant bits together
        return canon(y)
    s = side(a)
    if s == 0:
        return canon(y)                                 # on the tie itself: ties to even, as `x` already rounded
    m = hi if s > 0 else lo
    return math.copysign(math.inf if m == F32_PAST else m, x)


def _text_side(text: str, m: float) -> int:
    """The sign of |text| - m, exactly: decimal text against a binary64, both read without rounding."""
    try:
        d = PyDec(text).copy_abs()                      # exact: `abs` would round to the context's 28 digits
    except ArithmeticError:                             # an exponent past the decimal module's range: not on a tie
        return 0
    e = PyDec(m)
    return (d > e) - (d < e)


def int_to_float(n: int) -> float:
    """The binary64 nearest the integer `n`, ties to even, and a signed infinity past the largest finite binary64, as
    Rust parses the digits of an integer of any size into an `f64` (LR 6.5, 6.10; D-2132): never Python's
    OverflowError."""
    try:
        return float(n)
    except OverflowError:
        return math.inf if n > 0 else -math.inf


I128_MIN, I128_MAX = -(2 ** 127), 2 ** 127 - 1


def parse_i128(text: str) -> Optional[int]:
    """The value of the integer text `text` (an optional `-`, then ASCII digits), or None when it lies outside a signed
    128-bit integer, as Rust's `str::parse::<i128>` reads the integers of JSON text, a path segment or a query value
    (D-2132). The digits are counted before `int()` runs, so input of any length never meets Python's limit on
    integer text (4300 digits), which raises a ValueError."""
    body = text[1:] if text.startswith("-") else text
    if not body or not (body.isascii() and body.isdigit()):
        return None
    digits = body.lstrip("0") or "0"
    if len(digits) > 39:                                # 2^127 has 39 digits
        return None
    n = -int(digits) if text.startswith("-") else int(digits)
    return n if I128_MIN <= n <= I128_MAX else None


def shortest32(x: float) -> str:
    """The shortest round-trip digits of a binary32 (6.5; D-2003): the fewest significant digits that read back as `x`;
    of those, the nearest `x`; of two equally near, the one whose last digit is even, as `repr` chooses for a binary64.
    The nearest digits of each length come first; when they do not read back, the interval around `x` may still hold
    their neighbour on its wider side (at a power of two). fortis-runtime `float::shortest_e32`."""
    for p in range(1, 10):
        s = format(x, f".{p - 1}e")                     # the nearest p digits, ties to even
        if _as_f32(float(s)) == x:
            return s
        d = PyDec(s)
        unit = PyDec((0, (1,), d.as_tuple().exponent))
        for c in (d - unit, d + unit):
            if _as_f32(float(c)) == x:
                return str(c)
    return repr(x)


def f32_op(op: str, a: F32, b: F32) -> F32:
    return F32.of(f64_op(op, a.v, b.v))


# ---- Decimal ---------------------------------------------------------------------------
# Every step is exact integer arithmetic on a ratio ±num/den, as fortis-runtime/src/decimal.rs's is: no host decimal
# context rounds an intermediate value, so a 29-digit coefficient compares, rounds and divides as it does on the VM
# and natively (D-1685, D-1688).
ROUNDING = {m: m for m in ("HalfEven", "HalfAwayFromZero", "TowardZero", "AwayFromZero")}


def round_div(num: int, den: int, mode: str = "HalfEven") -> int:
    """num/den (num >= 0, den > 0) rounded to an integer by `mode` (fortis-runtime `round_div`)."""
    q, r = divmod(num, den)
    if r == 0 or mode == "TowardZero":
        return q
    if mode == "AwayFromZero":
        return q + 1
    twice = 2 * r
    if twice != den:
        return q + 1 if twice > den else q
    return q + 1 if mode == "HalfAwayFromZero" or q % 2 else q


@dataclass(frozen=True)
class Dec:
    """sign, coefficient (0..2^96-1) and scale (0..28); value = ±coefficient / 10^scale."""
    neg: bool
    coeff: int
    scale: int

    @staticmethod
    def parse(text: str) -> "Dec":
        """A `Decimal` literal's text (`1_000.50d`), which both checkers have bounded (LR 6.5). Decoded text never
        comes here: it has one canonical grammar, `convert.parse_decimal` (LR 6.13; D-1689)."""
        t = text.rstrip("d").replace("_", "")
        neg = t.startswith("-")
        t = t.lstrip("-")
        if "." in t:
            ip, fp = t.split(".")
            return Dec.make(neg, int(ip + fp), len(fp))
        return Dec.make(neg, int(t), 0)

    @staticmethod
    def make(neg: bool, coeff: int, scale: int) -> "Dec":
        if coeff > MAX_COEFF or scale > MAX_SCALE:
            raise Failure("numeric.overflow", {"operation": "decimal"})
        return Dec(neg and coeff != 0, coeff, scale)

    @staticmethod
    def round_to(neg: bool, num: int, den: int, scale: int, mode: str = "HalfEven") -> "Dec":
        """±num/den rounded to exactly `scale` fractional digits by `mode`; fails when the coefficient does not fit
        96 bits (fortis-runtime `Decimal::quantize`)."""
        c = round_div(num * 10 ** scale, den, mode)
        if c > MAX_COEFF or scale > MAX_SCALE:
            raise Failure("numeric.overflow", {"operation": "decimal"})
        return Dec(neg and c != 0, c, scale)

    @staticmethod
    def fit(neg: bool, num: int, den: int, scale: int) -> "Dec":
        """±num/den at the largest scale <= `scale` whose coefficient fits, rounding half to even (div, and the
        overflow handling of add, sub, mul and rem; fortis-runtime `Decimal::fit`)."""
        s = min(scale, MAX_SCALE)
        while s >= 0:
            c = round_div(num * 10 ** s, den)
            if c <= MAX_COEFF:
                return Dec(neg and c != 0, c, s)
            s -= 1
        raise Failure("numeric.overflow", {"operation": "decimal"})

    def signed(self, scale: int) -> int:
        """The value times 10^scale, for a scale at least the value's own: an exact signed integer."""
        c = self.coeff * 10 ** (scale - self.scale)
        return -c if self.neg else c

    def display(self) -> str:
        digits = str(self.coeff).rjust(self.scale + 1, "0")
        if self.scale:
            digits = digits[:-self.scale] + "." + digits[-self.scale:]
        return ("-" if self.neg else "") + digits


def dec_op(op: str, a: Dec, b: Dec) -> Dec:
    if op in ("add", "sub"):
        s = max(a.scale, b.scale)
        v = a.signed(s) + (b.signed(s) if op == "add" else -b.signed(s))
        return Dec.fit(v < 0, abs(v), 10 ** s, s)
    if op == "mul":
        return Dec.fit(a.neg != b.neg, a.coeff * b.coeff, 10 ** (a.scale + b.scale), a.scale + b.scale)
    if op in ("div", "rem") and b.coeff == 0:
        raise Failure("numeric.divide_by_zero", {})
    if op == "div":
        return Dec.fit(a.neg != b.neg, a.coeff * 10 ** b.scale, b.coeff * 10 ** a.scale, MAX_SCALE)
    if op == "rem":
        # a - trunc(a/b) * b: the remainder of the magnitudes at the larger scale, with the dividend's sign
        s = max(a.scale, b.scale)
        r = (a.coeff * 10 ** (s - a.scale)) % (b.coeff * 10 ** (s - b.scale))
        return Dec.fit(a.neg, r, 10 ** s, s)
    raise ValueError(op)


def _named_overflow(operation: str, make):
    """The result of `make`, its overflow naming `operation` as the VM's and native code's do (D-1680)."""
    try:
        return make()
    except Failure as f:
        if f.code == "numeric.overflow":
            raise Failure("numeric.overflow", {"operation": operation}) from None
        raise


def dec_round(a: Dec, scale: int, mode: str) -> Dec:
    if not 0 <= scale <= MAX_SCALE:
        raise Failure("numeric.overflow", {"operation": "round"})
    return _named_overflow("round", lambda: Dec.round_to(a.neg, a.coeff, 10 ** a.scale, scale, ROUNDING[mode]))


def dec_from_float(x: float, scale: int, mode: str) -> Dec:
    """The shortest decimal text that reads back as `x` (its display, `repr`), rounded to `scale` by `mode`
    (fortis-runtime `Decimal::from_float`; LR 6.5, D-1885). Exact: `as_integer_ratio` of that text uses no context,
    so a finite float past the coefficient's range fails `numeric.overflow` (D-1688)."""
    if math.isnan(x) or math.isinf(x) or not 0 <= scale <= MAX_SCALE:
        raise Failure("numeric.overflow", {"operation": "fromFloat"})
    n, d = PyDec(repr(x)).as_integer_ratio()
    return _named_overflow("fromFloat", lambda: Dec.round_to(n < 0, abs(n), d, scale, ROUNDING[mode]))


def dec_key(a: Dec) -> tuple:
    """(neg, coefficient, scale) of `a`'s value with no trailing fractional zeros: one key for every representation
    of one value (1.0 and 1.00, -0 and 0), so hashing agrees with `==` (6.10; D-1672), as fortis-runtime's
    `Decimal::normalized`."""
    c, s = a.coeff, a.scale
    while s > 0 and c % 10 == 0:
        c, s = c // 10, s - 1
    return (a.neg and c != 0, c, s)


def dec_cmp(a: Dec, b: Dec) -> int:
    """Numeric order by integer coefficients brought to one scale, as fortis-runtime's `Ord for Decimal` (D-1685)."""
    s = max(a.scale, b.scale)
    x, y = a.signed(s), b.signed(s)
    return (x > y) - (x < y)

# ---- Duration --------------------------------------------------------------------------
UNITS = {"ns": 1, "us": 1_000, "ms": 1_000_000, "s": 1_000_000_000, "min": 60_000_000_000, "h": 3_600_000_000_000}


@dataclass(frozen=True)
class Dur:
    ns: int

    @staticmethod
    def parse(text: str) -> "Dur":
        t = text.replace("_", "")
        for u in ("min", "ms", "us", "ns", "h", "s"):
            if t.endswith(u):
                return Dur.make(int(t[:-len(u)]) * UNITS[u])
        raise ValueError(text)

    @staticmethod
    def make(ns: int) -> "Dur":
        if ns < INT64_MIN or ns > INT64_MAX:
            raise Failure("numeric.overflow", {"operation": "duration"})
        return Dur(ns)

    def display(self) -> str:
        """The largest unit that divides the value exactly (0 displays as 0s)."""
        if self.ns == 0:
            return "0s"
        for u in ("h", "min", "s", "ms", "us", "ns"):
            if self.ns % UNITS[u] == 0:
                return f"{self.ns // UNITS[u]}{u}"
        return f"{self.ns}ns"


def dur_op(op: str, a: Dur, b: Any) -> Dur:
    if op == "add": return Dur.make(a.ns + b.ns)
    if op == "sub": return Dur.make(a.ns - b.ns)
    if op == "multiply": return Dur.make(a.ns * b)
    raise ValueError(op)
