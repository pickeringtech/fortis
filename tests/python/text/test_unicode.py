"""LR 6.6 (v0.8 R2 to R4): Unicode 15.1 case mapping and normalisation through the interpreter's registry, on the
shared tables the VM and native tests read (fortis-vm/tests/unicode_text.rs, fortis-native/tests/unicode_text.rs).
The tables run on any Python; the oracle tests compare with Python 3.12's unicodedata 15.0.0, whose values are
15.1's for these properties, and are skipped on any other Python."""
import unicodedata
import unittest

from support import ROOT, forall, read_cases, table_tests
from conformance.tools.gen_unicode import generated
from interpreter import unicode_data, unicode_text
from interpreter.intrinsics import ASSOC

ORACLE = unicodedata.unidata_version == '15.0.0'
SCALARS = [n for n in range(0x110000) if not 0xD800 <= n <= 0xDFFF]


def run(op, text):
    return ASSOC[('Text', op)](None, [text])


def unhex(field):
    return ''.join(chr(int(x, 16)) for x in field.split())


class Tables(unittest.TestCase):
    def test_generated_tables_are_current(self):
        for path, text in generated().items():
            self.assertEqual((ROOT / path).read_text(encoding='utf-8'), text, path)

    def test_every_decomposable_scalar_is_in_part_1(self):
        # NormalizationTest's Part 1 lists every scalar whose forms differ from it; the rest are their own forms
        listed = {ord(unhex(s)) for r in read_cases('text/normalization.json') if r['input']['part'] == 1
                  for s in r['input']['sources'] if len(s.split()) == 1}
        hangul = set(range(0xAC00, 0xAC00 + 11172))
        self.assertLessEqual(set(unicode_data.DECOMPOSITION) | hangul, listed)

    def test_lookup_tables_are_ordered(self):
        for table in (unicode_data.COMBINING_CLASS, unicode_data.CASED, unicode_data.CASE_IGNORABLE):
            self.assertEqual(list(table), sorted(table))
            self.assertTrue(all(a[1] < b[0] for a, b in zip(table, table[1:])))


class Text(unittest.TestCase):
    pass


class NormalizationTest(unittest.TestCase):
    pass


class CaseMapping(unittest.TestCase):
    pass


def check_text(test, data, expect):
    test.assertEqual(run(data['op'], data['text']), expect)


def check_normalization(test, data, expect):
    for k, (source, forms) in enumerate(zip(data['sources'], expect)):
        with test.subTest(line=data['first_line'], index=k, source=source):
            test.assertEqual([run('nfc', unhex(source)), run('nfd', unhex(source))], [unhex(f) for f in forms])


def check_case(test, data, expect):
    text = unhex(data['text'])
    if 'op' in data:
        test.assertEqual(run(data['op'], text), unhex(expect))
    else:
        test.assertEqual({'lower': run('lower', text), 'upper': run('upper', text)},
                         {k: unhex(v) for k, v in expect.items()})


table_tests(Text, 'text/unicode_text.json', check_text)
table_tests(NormalizationTest, 'text/normalization.json', check_normalization)
table_tests(CaseMapping, 'text/case_mapping.json', check_case)


def mixed(rng):
    """A short text from scalars where the forms and the mappings are interesting."""
    pool = ([0x41, 0x61, 0x65, 0x3A3, 0x391, 0x27, 0x2E, 0x31, 0x20, 0xDF, 0x130, 0x1100, 0x1161, 0x11A8, 0xAC00]
            + list(range(0x300, 0x370)) + [0x1E0A, 0x1E0C, 0x212B, 0x958, 0xB47, 0xB3E, 0x344, 0x2B0, 0x345, 0x1D15E])
    return ''.join(chr(rng.choice(pool)) for _ in range(rng.randint(0, 12)))


class Properties(unittest.TestCase):
    @forall(mixed, cases=500)
    def test_forms_are_idempotent_and_agree(self, text):
        composed, decomposed = unicode_text.nfc(text), unicode_text.nfd(text)
        self.assertEqual(unicode_text.nfc(composed), composed)
        self.assertEqual(unicode_text.nfd(decomposed), decomposed)
        self.assertEqual(unicode_text.nfd(composed), decomposed)
        self.assertEqual(unicode_text.nfc(decomposed), composed)

    @forall(mixed, cases=500)
    def test_upper_maps_scalar_by_scalar(self, text):
        self.assertEqual(unicode_text.upper(text), ''.join(unicode_text.upper(c) for c in text))


@unittest.skipUnless(ORACLE, 'needs Python 3.12 (unicodedata 15.0.0) as the oracle')
class Oracle(unittest.TestCase):
    def test_every_scalar_maps_as_python_3_12_does(self):
        for n in SCALARS:
            c = chr(n)
            self.assertEqual(unicode_text.upper(c), c.upper(), f'U+{n:04X}')
            self.assertEqual(unicode_text.lower(c), c.lower(), f'U+{n:04X}')

    def test_every_scalar_normalises_as_python_3_12_does(self):
        for n in SCALARS:
            c = chr(n)
            self.assertEqual(unicode_text.nfc(c), unicodedata.normalize('NFC', c), f'U+{n:04X}')
            self.assertEqual(unicode_text.nfd(c), unicodedata.normalize('NFD', c), f'U+{n:04X}')

    @forall(mixed, cases=1000)
    def test_mixed_texts_normalise_as_python_3_12_does(self, text):
        self.assertEqual(unicode_text.nfc(text), unicodedata.normalize('NFC', text))
        self.assertEqual(unicode_text.nfd(text), unicodedata.normalize('NFD', text))

    @forall(mixed, cases=1000)
    def test_mixed_texts_map_as_python_3_12_does(self, text):
        # CPython skips a scalar that is both cased and case-ignorable (U+02B0, U+0345) before testing for a cased
        # one, where Table 3-17 counts it as cased (unicode_text.json's sigma_cased_ignorable rows), so those
        # two are left out of the comparison of lower
        self.assertEqual(unicode_text.upper(text), text.upper())
        if not ('ʰ' in text or 'ͅ' in text):
            self.assertEqual(unicode_text.lower(text), text.lower())


if __name__ == '__main__':
    unittest.main()
