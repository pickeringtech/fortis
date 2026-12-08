"""v0.8 review round 4, runtime (stream P5-runtime): the rules the interpreter keeps, checked as rules. Each behaviour
also runs end to end on all three backends in conformance/programs/exec_v08p5_*.ft.

- 6.10 (D-2056): `Bytes` is Hashable by its content: a set element, a map key, and a field of a hashable class key.
- 6.10 (D-2057): an integer past every native type is named in a codec diagnostic by its value's canonical text; the
  shared table tests/cases/codec/integer_text.json is the one fortis-runtime's `json::integer_text` tests read.
- 6.10 (D-2059): a `Float32`'s canonical text is the shortest digits that read back to the same binary32.
"""
import math
import struct
import unittest

from support import ROOT, forall, table_tests
from evaluation.context import evaluator
from interpreter import codec, intrinsics, numeric
from interpreter.values import ClassInfo, Instance


class BytesKeys(unittest.TestCase):
    def test_lr6_10_bytes_freeze_by_content(self):
        a = intrinsics.freeze(intrinsics.BytesVal(b"ab"))
        self.assertEqual(a, intrinsics.freeze(intrinsics.BytesVal(b"ab")))
        self.assertNotEqual(a, intrinsics.freeze(intrinsics.BytesVal(b"ac")))
        self.assertNotEqual(a, intrinsics.freeze("ab"), "a text and its bytes are different keys")

    def test_lr6_10_a_bytes_field_of_a_key_freezes_by_content(self):
        cls = ClassInfo("Key", {}, {}, {})
        one = Instance(cls, {"data": intrinsics.BytesVal(b"x"), "n": 1})
        same = Instance(cls, {"data": intrinsics.BytesVal(b"x"), "n": 1})
        other = Instance(cls, {"data": intrinsics.BytesVal(b"y"), "n": 1})
        self.assertEqual(intrinsics.freeze(one), intrinsics.freeze(same))
        self.assertNotEqual(intrinsics.freeze(one), intrinsics.freeze(other))

    def test_lr6_10_a_set_of_bytes_finds_a_duplicate(self):
        it = evaluator()
        s = intrinsics.SetVal()
        self.assertTrue(intrinsics.set_add(it, s, [intrinsics.BytesVal(b"a")]))
        self.assertFalse(intrinsics.set_add(it, s, [intrinsics.BytesVal(b"a")]))
        self.assertTrue(intrinsics.set_add(it, s, [intrinsics.BytesVal(b"b")]))
        self.assertEqual(len(s.items), 2)

    def test_lr6_10_a_set_of_bytes_decodes_and_refuses_a_duplicate(self):
        it = evaluator()
        got = codec.from_text(("set", ("bytes",)), '["YQ==","Yg=="]', it)
        self.assertEqual(len(got.items), 2)
        m = codec.from_text(("map", ("bytes",), ("int", None, None)), '[["YQ==",1]]', it)
        self.assertEqual(len(m.entries), 1)
        for d, text, why in ((("set", ("bytes",)), '["YQ==","YQ=="]', "duplicate set element"),
                             (("map", ("bytes",), ("int", None, None)), '[["YQ==",1],["YQ==",2]]', "duplicate map key")):
            with self.subTest(why=why):
                with self.assertRaises(codec.Invalid) as raised:
                    codec.from_text(d, text, it)
                self.assertEqual(raised.exception.detail, why)


def integer_row(case, inp, expect):
    text = inp["text"]
    case.assertEqual(str(int(text)), expect)
    n = int(text)
    if n < intrinsics.INT_MIN or n > intrinsics.INT_MAX:
        with case.assertRaises(codec.Invalid) as raised:
            codec._check_int(("int", intrinsics.INT_MIN, intrinsics.INT_MAX), n)
        case.assertEqual(raised.exception.detail, f"{expect} does not fit {intrinsics.INT_MIN}..{intrinsics.INT_MAX}")


class IntegerText(unittest.TestCase):
    pass


table_tests(IntegerText, ROOT / "tests" / "cases" / "codec" / "integer_text.json", integer_row)


class Float32Text(unittest.TestCase):
    def test_lr6_10_float32_text_is_its_own_shortest_digits(self):
        for x, want in ((0.1, "0.1"), (0.00024414062, "0.00024414062"), (16777216.0, "16777216.0"), (-0.0, "-0.0"),
                        (3.3, "3.3"), (2.0 ** -126, "0.000000000000000000000000000000000000011754944")):
            with self.subTest(x=x):
                self.assertEqual(codec.to_text(numeric.F32.of(x)), want)
        self.assertEqual(codec.to_text(numeric.F32.of(math.nan)), '"NaN"')
        self.assertEqual(codec.to_text(numeric.F32.of(math.inf)), '"Infinity"')
        self.assertEqual(codec.to_text(numeric.F32.of(-math.inf)), '"-Infinity"')
        self.assertEqual(codec.to_text(0.1), "0.1", "a binary64 keeps its own digits")

    @forall(lambda r: r.getrandbits(32))
    def test_lr6_10_float32_text_reads_back(self, bits):
        x = struct.unpack("<f", struct.pack("<I", bits))[0]
        if not math.isfinite(x):
            return
        t = codec.to_text(numeric.F32.of(x))
        self.assertEqual(struct.unpack("<f", struct.pack("<f", float(t)))[0], numeric.F32.of(x).v, t)


if __name__ == "__main__":
    unittest.main()
