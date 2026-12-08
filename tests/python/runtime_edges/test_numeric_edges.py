"""LR 6.5, 6.10, 10.3 (v1.0 review round 1, stream IN): the interpreter's numeric conversions follow the VM's and native
code's IEEE semantics and raise no host exception (D-2131, D-2132, D-2133, D-2135), and a failure's origin names a
streamed source as every backend does (D-2134). The shared table tests/cases/runtime/numeric_edges.json is run here
through numeric.py and the codec, and by fortis-runtime's, fortis-vm's and fortis-native's tests/numeric_edges.rs."""
import support
import math
import os
import random
import struct
import tempfile
import unittest
from fractions import Fraction
from support import forall, table_tests
from interpreter import codec, dispatch, numeric, records

INT64 = ("int", -2 ** 63, 2 ** 63 - 1)
DESCRIPTORS = {"Float": ("float",), "Float32": ("float32",), "Int": INT64, "Duration": ("duration",),
               "Timestamp": ("timestamp",)}


def shown(typ, v):
    if typ == "Float": return numeric.fmt_float(v)
    if typ == "Float32": return v.display()
    if typ == "Duration": return str(v.ns)
    if typ == "Timestamp": return codec.to_text(v)
    return str(v)


def check(self, inp, expect):
    op = inp["op"]
    if op == "float32":
        got = numeric.f32_op(inp["operator"], numeric.F32.of_text(inp["a"]), numeric.F32.of_text(inp["b"])).display()
        self.assertEqual(got, expect["value"])
    elif op == "float32_text":
        self.assertEqual(numeric.F32.of_text(inp["text"]).display(), expect["value"])
    else:
        text = inp["text"] + (inp["repeat"][0] * inp["repeat"][1] if "repeat" in inp else "")
        try:
            got = {"value": shown(inp["type"], codec.from_text(DESCRIPTORS[inp["type"]], text, None))}
        except codec.Invalid as e:
            got = {"code": e.code, "detail": e.detail}
            expect = dict(expect, detail=expect["detail"].replace("{number}", text))
        self.assertEqual(got, expect)


class NumericEdges(unittest.TestCase):
    """The table's rows, and the rules behind them attacked with generated values."""


table_tests(NumericEdges, "runtime/numeric_edges.json", check)


def f32_value(bits):
    return struct.unpack("<f", struct.pack("<I", bits))[0]


def nearest32(v: Fraction) -> float:
    """The binary32 nearest the exact value v, ties to even, a signed infinity past the largest: a search over every
    binary32, slow and exact, the reference the one-rounding functions are held to."""
    a = abs(v)
    lo, hi = 0, 0x7F7FFFFF
    while lo < hi:                                      # the largest binary32 at or below a
        mid = (lo + hi + 1) // 2
        if Fraction(f32_value(mid)) <= a:
            lo = mid
        else:
            hi = mid - 1
    below = Fraction(f32_value(lo))
    above = Fraction(2 ** 128) if lo == 0x7F7FFFFF else Fraction(f32_value(lo + 1))
    if a - below < above - a or (a - below == above - a and lo % 2 == 0):
        r = f32_value(lo)
    else:
        r = math.inf if lo == 0x7F7FFFFF else f32_value(lo + 1)
    return -r if v < 0 else r


def near_tie(rng):
    """Decimal text at, just above or just below a tie between two adjacent binary32 values (or the overflow
    threshold), with the exact value it names."""
    bits = rng.choice([rng.randrange(0, 0x7F7FFFFF), 0x7F7FFFFF, 0x7F7FFFFE, 0, 1, 0x00800000, 0x3F800000])
    lo = Fraction(f32_value(bits))
    hi = Fraction(2 ** 128) if bits == 0x7F7FFFFF else Fraction(f32_value(bits + 1))
    tie = (lo + hi) / 2
    nudge = Fraction(rng.choice([-1, 0, 1]), 10 ** rng.randrange(20, 60)) * tie
    v = (tie + nudge) * rng.choice([1, -1])
    # exact decimal text of v: its numerator over a power of ten
    scale = 0
    while (v * 10 ** scale).denominator != 1 and scale < 400:
        scale += 1
    if (v * 10 ** scale).denominator != 1:              # a value no finite decimal names: write a nearby one instead
        n = round(v * 10 ** 300)
        return f"{n}e-300", Fraction(n, 10 ** 300)
    return f"{(v * 10 ** scale).numerator}e-{scale}", v


class OneRounding(unittest.TestCase):
    @forall(near_tie, cases=300)
    def test_decimal_text_rounds_once(self, case):
        text, exact = case
        self.assertEqual(numeric.F32.of_text(text).v, nearest32(exact), text)

    @forall(lambda rng: rng.choice([1, -1]) * rng.randrange(0, 2 ** rng.randrange(1, 128)), cases=300)
    def test_an_integer_rounds_once(self, n):
        self.assertEqual(numeric.F32.of_int(n).v, nearest32(Fraction(n)), n)

    @forall(lambda rng: struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0], cases=500)
    def test_every_binary64_rounds_without_a_host_exception(self, x):
        got = numeric.F32.of(x).v
        if math.isnan(x):
            self.assertTrue(math.isnan(got))
        else:
            self.assertEqual(got, nearest32(Fraction(x)) if math.isfinite(x) else x)

    def test_float32_arithmetic_overflows_to_infinity(self):
        big = numeric.F32.of_text("1.0e20")
        self.assertEqual(numeric.f32_op("*", big, big).v, math.inf)
        self.assertEqual(numeric.f32_op("*", numeric.F32.of(-1.0e20), big).v, -math.inf)
        self.assertEqual(numeric.F32.of(float("nan")).v != numeric.F32.of(float("nan")).v, True)

    def test_a_literal_is_rounded_once(self):
        from runtime_edges.context import checked_runtime
        source = ('import fortis.host { Console }\nfunc main(console: Console) {\n'
                  '  console.print("${1.00000005960464477539062500001f32} ${3.4028235677973366e38f32} ${1.0e39f32}")\n'
                  '  let n = 1.0e20f32\n  console.print("${n * n} ${-n * n}")\n}\n')
        runtime = checked_runtime(source, "literal.ft")
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual(runtime.out, ["1.0000001 340282350000000000000000000000000000000.0 Infinity",
                                       "Infinity -Infinity"])


class IntegerText(unittest.TestCase):
    def test_parse_i128_bounds(self):
        self.assertEqual(numeric.parse_i128(str(2 ** 127 - 1)), 2 ** 127 - 1)
        self.assertEqual(numeric.parse_i128(str(-2 ** 127)), -2 ** 127)
        self.assertIsNone(numeric.parse_i128(str(2 ** 127)))
        self.assertIsNone(numeric.parse_i128(str(-2 ** 127 - 1)))
        self.assertIsNone(numeric.parse_i128("9" * 5000))
        self.assertEqual(numeric.parse_i128("0" * 5000 + "12"), 12)
        for bad in ("", "-", "+1", "1_0", "1.0", "١"):
            self.assertIsNone(numeric.parse_i128(bad), bad)

    def test_no_text_meets_the_host_digit_limit(self):
        self.assertIsNone(dispatch.int_value("9" * 5000))
        with self.assertRaises(codec.Invalid) as e:
            codec.int_from_string("9" * 5000, True)
        self.assertEqual(e.exception.detail, f'"{"9" * 5000}" is not an integer beyond the IEEE-safe range')
        with self.assertRaises(codec.Invalid) as e:
            codec.from_text(INT64, "9" * 5000, None, wire=True)
        self.assertEqual(e.exception.detail, f"{'9' * 5000} is beyond the IEEE-safe range, so it is written as a string")
        self.assertEqual(numeric.int_to_float(10 ** 400), math.inf)
        self.assertEqual(numeric.int_to_float(-10 ** 400), -math.inf)


class TimestampRange(unittest.TestCase):
    def test_binary_refuses_a_count_past_int64(self):
        for ns in (2 ** 63, -2 ** 63 - 1, 2 ** 70):
            data = codec.MAGIC + bytes([codec.T_TIMESTAMP]) + codec._varint(codec._zigzag(ns))
            with self.assertRaises(codec.Invalid) as e:
                codec.from_bytes(("timestamp",), data, None)
            self.assertEqual((e.exception.code, e.exception.detail), ("codec.invalid", "timestamp out of range"))
        data = codec.MAGIC + bytes([codec.T_TIMESTAMP]) + codec._varint(codec._zigzag(-2 ** 63))
        self.assertEqual(codec.from_bytes(("timestamp",), data, None).ns, -2 ** 63)


@unittest.skipUnless(os.name == "posix", "links and /dev/stdin are POSIX")
class StreamedSourceOrigin(unittest.TestCase):
    """A source that names no file once its links are followed is shown by the path it was given (D-2134)."""
    def test_a_link_to_no_file_is_named_by_itself(self):
        with tempfile.TemporaryDirectory() as tmp:
            link = os.path.join(tmp, "prog.ft")
            os.symlink("pipe:[4026532]", link)          # what /proc/self/fd/0 points at behind a pipe
            # named relative to the directory, so the test does not depend on where the temporary directory lies
            self.assertEqual(records.shown_path(link, tmp), "prog.ft")
            self.assertEqual(records.real_path(link), os.path.abspath(link))

    def test_a_link_to_a_file_is_named_by_the_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = os.path.join(tmp, "real.ft")
            open(target, "w", encoding="utf-8", newline="").close()
            link = os.path.join(tmp, "link.ft")
            os.symlink(target, link)
            self.assertEqual(records.shown_path(link, tmp), "real.ft")

    @unittest.skipUnless(hasattr(os, "mkfifo"), "POSIX named pipes")
    def test_a_link_to_a_stream_that_exists_is_named_by_itself(self):
        # D-2213: macOS's /dev/stdin resolves to /dev/fd/0, a name that exists, and the source was named `0`; a link
        # to a named pipe is the same case on every POSIX host
        with tempfile.TemporaryDirectory() as tmp:
            fifo = os.path.join(tmp, "pipe")
            os.mkfifo(fifo)
            link = os.path.join(tmp, "stdin")
            os.symlink(fifo, link)
            self.assertEqual(records.shown_path(link, tmp), "stdin")
            self.assertEqual(records.real_path(link), os.path.abspath(link))

    def test_a_pipe_on_standard_input_is_stdin_every_time(self):
        read, write = os.pipe()
        try:
            saved = os.dup(0)
            os.dup2(read, 0)
            try:
                names = {records.shown_path("/dev/stdin") for _ in range(3)}
            finally:
                os.dup2(saved, 0)
                os.close(saved)
        finally:
            os.close(read)
            os.close(write)
        self.assertEqual(names, {"stdin"})


if __name__ == "__main__":
    unittest.main()


class NegativeZero(unittest.TestCase):
    """D-2156 (v1.0 review round 2): every number decoded into a `Float` or a `Float32` is read from its text, in the
    canonical text and the JSON wire alike, so `-0` keeps its sign as it does on the VM and natively; an integer type
    and a `Duration` read the token's value, a plain int."""

    TEXTS = ["-0", "-0.0", "-0e0", "-0E+5", "-0.000e-3", "-1e-400"]

    def test_a_float_reads_the_sign_of_zero(self):
        for wire in (False, True):
            for text in self.TEXTS:
                for k in ("float", "float32"):
                    with self.subTest(wire=wire, text=text, k=k):
                        v = codec.from_text((k,), text, None, wire=wire)
                        x = v if k == "float" else v.v
                        self.assertEqual(x, 0.0)
                        self.assertEqual(math.copysign(1.0, x), -1.0)

    def test_inside_a_list_the_sign_is_kept(self):
        got = codec.from_text(("list", ("float",)), "[-0,0,-0e0]", None)
        self.assertEqual([math.copysign(1.0, x) for x in got.items], [-1.0, 1.0, -1.0])

    def test_an_integer_type_reads_the_value(self):
        for wire in (False, True):
            n = codec.from_text(INT64, "-0", None, wire=wire)
            self.assertIs(type(n), int)
            self.assertEqual(n, 0)
            d = codec.from_text(("duration",), "-0", None, wire=wire)
            self.assertIs(type(d.ns), int)
            self.assertEqual(d.ns, 0)

    def test_a_plain_int_still_converts(self):
        """A value the interpreter built (never read from text) is converted by its value."""
        self.assertEqual(codec._float_of(3, "float"), 3.0)
        self.assertEqual(codec._float_of(16777217, "float32").display(), "16777216.0")

    def test_the_token_keeps_text_and_value(self):
        r = codec._Reader("-0")
        t = r.value()
        self.assertEqual((t.value, t.text), (0, "-0"))
        wide = codec._Reader("9" * 50).value()
        self.assertEqual((wide.value, wide.text), (None, "9" * 50))
