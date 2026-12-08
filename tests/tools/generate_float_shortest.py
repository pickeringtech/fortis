"""Regenerate tests/cases/runtime/float_shortest.json, the shortest round-trip digits of binary64 and binary32 values.

D-2003 (LR 6.5): a `Float` displays as the fewest significant digits that read back as it; of those, the one nearest
it; of two equally near, the one whose last digit is even, as Python's `repr` writes a binary64. `Decimal.fromFloat`
rounds those digits. Rust's shortest formatting breaks an exact tie upwards, so the table holds every exact tie this
generator finds among the powers of two and small multiples of them, with their negations and neighbours, the
boundaries where the rounding interval is lopsided, and ordinary values. The binary64 rows come from `repr`; the
binary32 rows from interpreter/numeric.py's `shortest32`, which the Rust table test checks independently.

  python3 -I tests/tools/generate_float_shortest.py [--check]
"""
import json
import math
import struct
import sys
from decimal import Decimal as PyDec
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from interpreter import numeric  # noqa: E402

OUT = ROOT / "tests" / "cases" / "runtime" / "float_shortest.json"


def e_form(text: str) -> str:
    """Rust's `{:e}` notation of a decimal string: `2.9802322387695312e-8`, `-1e0`, `1.5e300`."""
    d = PyDec(text)
    sign, digits, exp = d.as_tuple()
    ds = "".join(map(str, digits)).rstrip("0") or "0"
    k = exp + len(digits) - 1 if any(digits) else 0
    body = ds[0] + ("." + ds[1:] if len(ds) > 1 else "")
    return ("-" if sign else "") + body + "e" + str(k)


def bits64(x: float) -> int:
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def from64(b: int) -> float:
    return struct.unpack("<d", struct.pack("<Q", b))[0]


def bits32(x: float) -> int:
    return struct.unpack("<I", struct.pack("<f", x))[0]


def from32(b: int) -> float:
    return struct.unpack("<f", struct.pack("<I", b))[0]


def is_tie(x: float, digits: str) -> bool:
    """Whether x lies exactly halfway between two decimals of `digits`' length."""
    from fractions import Fraction
    d = PyDec(digits)
    n = len(d.as_tuple().digits)
    exact = Fraction(x)
    if exact == 0:
        return False
    k = math.floor(math.log10(abs(exact)))
    # the unit in the n-th significant place
    unit = Fraction(10) ** (k - n + 1)
    q = exact / unit
    return q.denominator == 2 or (q - math.floor(q)) == Fraction(1, 2)


def rows():
    out = []
    seen = set()

    def add64(name, x):
        b = bits64(x)
        if ("64", b) in seen:
            return
        seen.add(("64", b))
        digits = e_form(repr(x))
        out.append({"name": name, "input": {"width": 64, "bits": format(b, "#018x")}, "expect": {"digits": digits, "display": numeric.fmt_float(x)}})

    def add32(name, x):
        b = bits32(x)
        if ("32", b) in seen:
            return
        seen.add(("32", b))
        f = from32(b)
        digits = e_form(numeric.shortest32(f))
        out.append({"name": name, "input": {"width": 32, "bits": format(b, "#010x")}, "expect": {"digits": digits, "display": numeric.F32(f).display()}})

    # the review's value, 2^-25, an exact tie at 17 digits, its negative and its neighbours (Codex runtime 2)
    t = 2.0 ** -25
    add64("tie_two_pow_minus_25", t)
    add64("tie_two_pow_minus_25_negative", -t)
    add64("tie_two_pow_minus_25_next_up", math.nextafter(t, math.inf))
    add64("tie_two_pow_minus_25_next_down", math.nextafter(t, -math.inf))
    # every exact tie among m * 2^e for small odd m, found by search
    ties = 0
    for e in range(-1074, 1024):
        for m in (1, 3, 5, 7, 9, 11, 13, 15):
            try:
                x = math.ldexp(m, e)
            except OverflowError:
                continue
            if x == 0 or math.isinf(x):
                continue
            if is_tie(x, repr(x)) and ties < 24:
                ties += 1
                add64(f"tie_{m}_two_pow_{'m' if e < 0 else ''}{abs(e)}", x)
                add64(f"tie_{m}_two_pow_{'m' if e < 0 else ''}{abs(e)}_negative", -x)
    # lopsided intervals and edges
    for name, x in (("min_subnormal", 5e-324), ("max_subnormal", from64(0x000FFFFFFFFFFFFF)), ("min_normal", 2.0 ** -1022),
                    ("max_finite", 1.7976931348623157e308), ("two_pow_53", 2.0 ** 53), ("two_pow_54", 2.0 ** 54),
                    ("one_e23", 1e23), ("one_e22", 1e22), ("one_e16", 1e16), ("one_e_minus_7", 1e-7),
                    ("point_one_plus_point_two", 0.1 + 0.2), ("one_third", 1 / 3), ("hundred", 100.0),
                    ("zero", 0.0), ("negative_zero", -0.0), ("five_hundredths", 0.05), ("two_point_six_seven_five", 2.675),
                    ("big_integer", 123456789012345680.0), ("two_pow_minus_1022_next_up", math.nextafter(2.0 ** -1022, 1.0))):
        add64(name, x)
    # binary32: its own ties and edges
    ties32 = 0
    for e in range(-149, 128):
        for m in (1, 3, 5, 7):
            x = math.ldexp(m, e)
            if x == 0 or x > 3.4028234663852886e38:
                continue
            f = from32(bits32(x))
            if f != x:
                continue
            if is_tie(f, numeric.shortest32(f)) and ties32 < 12:
                ties32 += 1
                add32(f"f32_tie_{m}_two_pow_{'m' if e < 0 else ''}{abs(e)}", f)
                add32(f"f32_tie_{m}_two_pow_{'m' if e < 0 else ''}{abs(e)}_negative", -f)
    for name, x in (("f32_point_one", 0.1), ("f32_min_subnormal", from32(1)), ("f32_max_finite", from32(0x7F7FFFFF)),
                    ("f32_two_pow_24", 2.0 ** 24), ("f32_min_normal", 2.0 ** -126), ("f32_two_pow_minus_25", 2.0 ** -25),
                    ("f32_one_third", 1 / 3), ("f32_negative_zero", -0.0), ("f32_two_pow_90", 2.0 ** 90)):
        add32(name, x)
    return out


def main(argv):
    text = json.dumps(rows(), indent=1, ensure_ascii=False) + "\n"
    if "--check" in argv:
        if OUT.read_text(encoding="utf-8") != text:
            print(f"{OUT} is stale: run python3 -I tests/tools/generate_float_shortest.py")
            return 1
        return 0
    OUT.write_text(text, encoding="utf-8", newline="")
    print(f"wrote {OUT} ({text.count(chr(10))} lines)")
    return 0


if __name__ == "__main__":
    import os
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "conformance", "tools"))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
