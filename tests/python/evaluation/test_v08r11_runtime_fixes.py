"""v0.8 review round 3, runtime (stream R11): the rules the interpreter keeps, checked as rules.

- 7.9 (D-2000): the library's owning containers are one list, reference/library/owning-containers.json, read by
  fortis-types' `has_drop`, fortis-lower's `owns_cleanup_in` and this test of the interpreter's `destroy`: every
  fieldless generic class of the library is in it, and the interpreter destroys what each owning container holds.
- 6.5 (D-2003): a `Float` displays as its shortest round-trip digits, of those the nearest, of two equally near the
  even one; the shared table tests/cases/runtime/float_shortest.json is the one fortis-runtime's tests read.
- 6.10 (D-2004): a codec diagnostic quotes a text as the canonical text writes a string, from the shared table
  tests/cases/codec/diagnostic_quoting.json, and a `null` where a value is expected has one wording.
- 6.2, 6.10 (D-2002): an `Array[T, N]` decodes from exactly `N` elements.
"""
import json
import math
import re
import struct
import unittest
from decimal import Decimal as PyDec
from fractions import Fraction

from support import ROOT, forall, read_cases, table_tests
from evaluation.context import evaluator
from interpreter import codec, intrinsics, numeric
from interpreter.fixed import FixedListVal, FixedMapVal
from interpreter.values import ClassInfo, Instance, ListVal, SharedBox, SharedVal, VariantMapVal
import lexer
from tree import children, direct_tokens, find_all, name
from conformance.generated.fortis_parser import FortisParser

OWNING = json.loads((ROOT / "reference" / "library" / "owning-containers.json").read_text(encoding="utf-8"))


def fieldless_generic_classes():
    """Every class of library/fortis/*.ft with type parameters and no fields: the containers only the runtime reaches."""
    out = set()
    for path in sorted((ROOT / "library" / "fortis").glob("*.ft")):
        tree = FortisParser(lexer.lex(path.read_text(encoding="utf-8"))).parse("module")
        for c in find_all(tree, "classDecl"):
            if any(name(k) == "typeParams" for k in children(c)) and not find_all(c, "fieldDecl"):
                out.add(next(t.text for t in direct_tokens(c) if t.kind == "UPPER"))
    return out


def tok(n):
    return Instance(ClassInfo(f"Tok{n}", {}, {}, {}, cleanup=f"d{n}"), {})


def recorder():
    it = evaluator()
    seen = []
    it.run_block = lambda block, env: seen.append(block)
    return it, seen


def holding(it, container, values):
    """The interpreter's value of `container` holding `values` at its owned positions, in order (keys first for a map)."""
    a, b = (values + [None, None])[:2]
    if container in ("List", "ListView"):
        return ListVal([a])
    if container == "Array":
        return intrinsics.ArrayVal([a])
    if container == "FixedList":
        return FixedListVal([a], 2)
    if container == "Set":
        s = intrinsics.SetVal()
        s.items[0] = a
        return s
    if container in ("Map", "OrderedMap", "FixedMap"):
        m = {"Map": intrinsics.MapVal, "OrderedMap": intrinsics.OrderedMapVal}.get(container)
        m = m() if m else FixedMapVal(capacity=2)
        m.entries[0] = (a, b)
        return m
    if container == "VariantMap":
        return VariantMapVal({"A": a}, ())
    if container == "Outcome":
        return a                                   # a success is its value, directly (X-793)
    if container == "Shared":
        return SharedVal(SharedBox(a))
    if container == "Mutex":
        return intrinsics.MutexVal(a)
    if container == "Secret":
        return intrinsics.SecretVal(a)
    return None


class OwningContainers(unittest.TestCase):
    def test_lr7_9_every_library_container_is_in_the_one_list(self):
        listed = set(OWNING["owning"]) | set(OWNING["owns_nothing"])
        found = fieldless_generic_classes()
        self.assertIn("VariantMap", found)
        self.assertEqual(found - listed, set(), "library containers missing from reference/library/owning-containers.json")
        self.assertEqual(listed - found, set(), "listed but not a fieldless generic class of the library")
        self.assertEqual(set(OWNING["owning"]) & set(OWNING["owns_nothing"]), set())

    def test_lr7_9_the_interpreter_destroys_what_each_owning_container_holds(self):
        for container, owned in OWNING["owning"].items():
            with self.subTest(container=container):
                it, seen = recorder()
                values = [tok(i) for i in range(len(owned))]
                v = holding(it, container, values)
                self.assertIsNotNone(v, f"give the interpreter's value of {container} here")
                it.destroy(v)
                self.assertEqual(sorted(seen), sorted(f"d{i}" for i in range(len(owned))))


class ShortestDigits(unittest.TestCase):
    @forall(lambda r: r.getrandbits(32))
    def test_lr6_5_binary32_digits_are_shortest_and_nearest(self, bits):
        x = struct.unpack("<f", struct.pack("<I", bits))[0]
        if not math.isfinite(x):
            return
        s = numeric.shortest32(x)
        as32 = numeric._as_f32
        self.assertEqual(as32(float(s)), x, s)
        d = PyDec(s)
        n = len(d.as_tuple().digits)
        if n > 1 and x != 0:
            self.assertNotEqual(as32(float(format(x, f".{n - 2}e"))), x, f"{s} is not the shortest")
        nearest = format(x, f".{n - 1}e")
        if as32(float(nearest)) == x:
            self.assertEqual(PyDec(nearest), d)

    def test_lr6_5_from_float_rounds_the_even_tie(self):
        x = 2.0 ** -25
        for scale, want in ((24, "0.000000029802322387695312"), (28, "0.0000000298023223876953120000")):
            for mode in ("HalfEven", "HalfAwayFromZero", "TowardZero", "AwayFromZero"):
                self.assertEqual(numeric.dec_from_float(x, scale, mode).display(), want)
                self.assertEqual(numeric.dec_from_float(-x, scale, mode).display(), "-" + want)


def shortest_row(case, inp, expect):
    if inp["width"] == 64:
        x = struct.unpack("<d", struct.pack("<Q", int(inp["bits"], 16)))[0]
        case.assertEqual(float(expect["digits"]), x)
        case.assertEqual(PyDec(expect["digits"]), PyDec(repr(x)))
        case.assertEqual(numeric.fmt_float(x), expect["display"])
    else:
        x = struct.unpack("<f", struct.pack("<I", int(inp["bits"], 16)))[0]
        case.assertEqual(PyDec(expect["digits"]), PyDec(numeric.shortest32(x)))
        case.assertEqual(numeric.F32(x).display(), expect["display"])


table_tests(ShortestDigits, ROOT / "tests" / "cases" / "runtime" / "float_shortest.json", shortest_row)


class CodecDiagnostics(unittest.TestCase):
    def test_lr6_10_no_codec_diagnostic_quotes_with_repr(self):
        # the sweep of D-2004: Python's `!r` and `repr` quote as Python does; every diagnostic uses `quoted`
        for module in ("codec.py", "jsonwire.py"):
            text = (ROOT / "interpreter" / module).read_text(encoding="utf-8")
            found = re.search(r"bad\(f[\"'][^\n]*(!r\}|repr\()", text)
            self.assertIsNone(found, f"{module}: {found and found.group(0)}")

    def test_lr6_10_null_where_a_value_is_expected(self):
        for d in (("int", None, None, None, None), ("string", None, None), ("list", ("bool",)), ("map", ("bool",), ("bool",))):
            with self.assertRaises(codec.Invalid) as raised:
                codec.from_text(d, "null", evaluator())
            self.assertEqual(raised.exception.detail, codec.NULL_VALUE)

    def test_lr6_2_an_array_decodes_from_exactly_its_count(self):
        d = ("array", ("int", None, None, None, None), 2)
        for text in ("[]", "[1]", "[1,2,3]"):
            with self.assertRaises(codec.Invalid) as raised:
                codec.from_text(d, text, evaluator())
            self.assertEqual(raised.exception.detail, "expected 2 elements")
        self.assertEqual(codec.from_text(d, "[1,2]", evaluator()).items, [1, 2])


def quoting_row(case, inp, expect):
    case.assertEqual(codec.quoted(inp["text"]), expect)


table_tests(CodecDiagnostics, ROOT / "tests" / "cases" / "codec" / "diagnostic_quoting.json", quoting_row)


if __name__ == "__main__":
    unittest.main()
