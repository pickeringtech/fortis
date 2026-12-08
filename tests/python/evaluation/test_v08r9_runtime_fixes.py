"""v0.8 review round 2, runtime (stream R9): the rules the interpreter keeps for every shape, checked as rules.

- 6.5, 6.10 (D-1685, D-1688): every `Decimal` step is exact integer arithmetic, as fortis-runtime's is, so the shared
  table tests/cases/runtime/decimal_exact.json gives the same row for row; no module of interpreter/ computes a
  `Decimal` in a host decimal context.
- 6.10 (D-1686): a `Decimal` coefficient reads up to 14 LEB128 groups and 2^96 - 1; every other varint keeps 11.
- 6.13 (D-1689): a codec reads a `Decimal` from text with the one grammar of `as Decimal`.
- 10.8 (D-1687): unary `-` on the minimum `Duration` is the `numeric.overflow` defect.
- 6.5 (D-1886): `cbrt` of an exact cube is exact.
"""
import math
import re
import unittest
from fractions import Fraction

from support import ROOT, forall, read_cases, table_tests
from evaluation.context import evaluator
from interpreter import codec, convert, numeric
from interpreter.executor import DefectSignal

MAX = numeric.MAX_COEFF


def dec(text: str) -> numeric.Dec:
    return numeric.Dec.parse(text)


def exact(d: numeric.Dec) -> Fraction:
    return Fraction(-d.coeff if d.neg else d.coeff, 10 ** d.scale)


def random_dec(r) -> numeric.Dec:
    """A `Decimal` with a coefficient of any width up to 96 bits, often a full 29 digits, and any scale."""
    coeff = r.choice((r.randrange(MAX + 1), MAX - r.randrange(1000), r.randrange(10 ** r.randrange(1, 30)) % (MAX + 1)))
    return numeric.Dec(r.random() < 0.5 and coeff != 0, coeff, r.randrange(29))


class DecimalExact(unittest.TestCase):
    def test_lr6_5_no_host_decimal_context(self):
        # the sweep of D-1685: a host context (28 digits by default) rounds silently, so no module computes with one
        host = re.compile(r"\b(localcontext|getcontext|setcontext)\b|\.(quantize|scaleb|to_integral_value)\(")
        for path in sorted((ROOT / "interpreter").glob("*.py")):
            found = host.search(path.read_text(encoding="utf-8"))
            self.assertIsNone(found, f"{path.name} uses {found and found.group(0)}")

    @forall(lambda r: (random_dec(r), random_dec(r)))
    def test_lr6_10_compare_is_the_exact_order(self, pair):
        a, b = pair
        x, y = exact(a), exact(b)
        self.assertEqual(numeric.dec_cmp(a, b), (x > y) - (x < y))
        self.assertEqual(numeric.dec_cmp(a, b) == 0, numeric.dec_key(a) == numeric.dec_key(b))

    @forall(lambda r: (random_dec(r), random_dec(r), r.choice(("add", "sub", "mul", "div", "rem"))))
    def test_lr6_5_an_operation_is_its_exact_value_rounded_once(self, case):
        # the result is the exact value at the largest scale up to the rule's that fits, rounded half to even once
        a, b, op = case
        try:
            got = numeric.dec_op(op, a, b)
        except numeric.Failure as f:
            self.assertIn(f.code, ("numeric.overflow", "numeric.divide_by_zero"))
            return
        x, y = exact(a), exact(b)
        value = {"add": x + y, "sub": x - y, "mul": x * y, "div": x / y if y else None,
                 "rem": (x - y * math.trunc(x / y)) if y else None}[op]
        self.assertLessEqual(got.coeff, MAX)
        self.assertLessEqual(abs(exact(got) - value), Fraction(1, 2 * 10 ** got.scale))

    @forall(lambda r: (random_dec(r), r.randrange(29), r.choice(tuple(numeric.ROUNDING))))
    def test_lr6_5_round_keeps_a_value_already_at_its_scale(self, case):
        a, scale, mode = case
        if a.scale > scale:
            return
        if a.coeff * 10 ** (scale - a.scale) <= MAX:
            self.assertEqual(exact(numeric.dec_round(a, scale, mode)), exact(a))
        else:
            self.assertRaises(numeric.Failure, numeric.dec_round, a, scale, mode)

    def test_lr6_5_from_float_past_the_range_fails_as_an_outcome(self):
        for x in (1.0e308, -1.0e308, 1.0e29, 2.0 ** 96):
            with self.assertRaises(numeric.Failure) as caught:
                numeric.dec_from_float(x, 0, "HalfEven")
            self.assertEqual((caught.exception.code, caught.exception.payload), ("numeric.overflow", {"operation": "fromFloat"}))
        self.assertEqual(numeric.dec_from_float(2.675, 2, "HalfEven").display(), "2.68")


def check_exact(self, inp, expect):
    op, args = inp["op"], inp["args"]
    try:
        if op == "compare":
            got = {-1: "Less", 0: "Equal", 1: "Greater"}[numeric.dec_cmp(dec(args[0]), dec(args[1]))]
        elif op == "round":
            got = numeric.dec_round(dec(args[0]), int(args[1]), args[2]).display()
        elif op == "fromFloat":
            got = numeric.dec_from_float(float(args[0]), int(args[1]), args[2]).display()
        else:
            got = numeric.dec_op(op, dec(args[0]), dec(args[1])).display()
    except numeric.Failure as f:
        got = {"code": f.code}
    self.assertEqual(got, expect)


table_tests(DecimalExact, "runtime/decimal_exact.json", check_exact)


def leb(n: int) -> bytes:
    out = bytearray()
    while True:
        b, n = n & 0x7F, n >> 7
        out.append(b | 0x80 if n else b)
        if not n:
            return bytes(out)


class DecimalCodec(unittest.TestCase):
    def decode(self, body: bytes):
        return codec._dec(("decimal",), codec._Bin(bytes([codec.T_DECIMAL, 0, 0]) + body), None)

    def test_lr6_10_every_coefficient_reads_back(self):
        for n in (0, 1, 2 ** 77 - 1, 2 ** 77, 2 ** 90, MAX):
            self.assertEqual(self.decode(leb(n)), numeric.Dec(False, n, 0))
        self.assertEqual(len(leb(MAX)), 14)

    def test_lr6_10_a_coefficient_past_96_bits_or_14_groups_is_invalid(self):
        for body in (leb(MAX + 1), bytes([0x80] * 14 + [0x01])):
            with self.assertRaises(codec.Invalid) as caught:
                self.decode(body)
            self.assertEqual(caught.exception.code, "codec.invalid")

    def test_lr6_10_other_varints_keep_eleven_groups(self):
        with self.assertRaises(codec.Invalid):
            codec._Bin(leb(2 ** 77)).varint()
        self.assertEqual(codec._Bin(leb(2 ** 77 - 1)).varint(), 2 ** 77 - 1)

    def test_lr6_13_text_is_the_canonical_grammar(self):
        for row in read_cases("runtime/numeric_text.json"):
            if row["input"]["target"] != "Decimal":
                continue
            text, want = row["input"]["value"], row["expect"]
            try:
                got = codec._build_text(("decimal",), text, None).display()
            except codec.Invalid as e:
                got = e.code
            self.assertEqual(got, "codec.invalid" if isinstance(want, dict) else want, row["name"])
            parsed = convert.canonical_decimal(text)
            self.assertEqual(None if isinstance(want, dict) else want, parsed.display() if parsed else None, row["name"])

    def test_lr6_13_the_generated_corpus_program_is_current(self):
        # exec_v08r9_decimal_text_codec.ft runs the same rows on all three backends
        import importlib.util
        spec = importlib.util.spec_from_file_location("gen", ROOT / "tests" / "tools" / "generate_decimal_text_codec.py")
        gen = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(gen)
        self.assertEqual(gen.OUT.read_text(encoding="utf-8"), gen.render())


class DurationNegation(unittest.TestCase):
    def test_lr10_8_negating_the_minimum_is_a_defect(self):
        it = evaluator()
        self.assertEqual(it.negate(numeric.Dur(2)), numeric.Dur(-2))
        self.assertEqual(it.negate(numeric.Dur(numeric.INT64_MAX)), numeric.Dur(-numeric.INT64_MAX))
        with self.assertRaises(DefectSignal) as caught:
            it.negate(numeric.Dur(numeric.INT64_MIN))
        self.assertEqual(caught.exception.kind, "numeric.overflow")


class ExactCubes(unittest.TestCase):
    @forall(lambda r: r.randrange(-208063, 208064))
    def test_lr6_5_an_exact_cube_has_an_exact_root(self, k):
        # k^3 is exact in binary64 for |k| < 2^53^(1/3)
        self.assertEqual(numeric.f64_math("cbrt", float(k ** 3)), float(k))

    @forall(lambda r: r.choice((r.uniform(-1e6, 1e6), r.uniform(-1e-300, 1e-300), r.uniform(-1e300, 1e300))))
    def test_lr6_5_every_root_is_correctly_rounded(self, x):
        # the exact root lies within half an ULP of the result, so the result is within X-1170's 4 ULP of the reference
        got = numeric.f64_math("cbrt", x)
        y, want = abs(got), Fraction(abs(x))
        low = (Fraction(math.nextafter(y, 0.0)) + Fraction(y)) / 2
        high = (Fraction(y) + Fraction(math.nextafter(y, math.inf))) / 2
        self.assertTrue(low ** 3 <= want <= high ** 3, got)
        self.assertEqual(math.copysign(1.0, got), math.copysign(1.0, x))


if __name__ == "__main__":
    unittest.main()
