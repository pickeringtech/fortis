#!/usr/bin/env python3
"""Generate the shared Unicode case mapping and normalisation tables (LR 6.6), offline and without dependencies.

conformance/unicode/text-properties.json records the Unicode 15.1 data that `Text.upper`, `Text.lower`,
`Text.nfc` and `Text.nfd` use: the canonical combining classes, canonical decompositions and full composition
exclusions of UAX #15, the full case mappings (UnicodeData's simple mappings with SpecialCasing's unconditional
ones over them) and the Cased and Case_Ignorable properties that Final_Sigma reads. Generating the interpreter's
and the runtime's tables, and --check, read only that file, so they run on any Python 3.12 or later.

--derive rebuilds that file from Python 3.12's unicodedata (Unicode 15.0.0, whose values are 15.1.0's for every
property here: 15.1 added CJK ideographs, ideographic description characters and one CJK stroke, none of which
decomposes, combines or has a case). With --normalization-test and --special-casing it also rebuilds the shared
test tables from Unicode's own NormalizationTest.txt and SpecialCasing.txt, of 15.1 or any later version: the
lines whose scalars are all assigned in 15.1, whose forms the normalisation stability policy keeps, each checked
against unicodedata before it is written.
"""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / 'conformance/unicode/text-properties.json'
VERSION = '15.1.0'
UNICODEDATA = '15.0.0'
# The scalars Unicode 15.1 assigned beyond 15.0: CJK Extension I, four ideographic description characters and a
# CJK stroke. None has a decomposition, a combining class or a case mapping, so the 15.0 values stand for 15.1.
ADDED_IN_15_1 = ((0x2EBF0, 0x2EE5D), (0x2FFC, 0x2FFF), (0x31EF, 0x31EF))
SCALARS = [n for n in range(0x110000) if not 0xD800 <= n <= 0xDFFF]
CHUNK = 200


def hexes(text):
    return ' '.join(f'{ord(c):04X}' for c in text)


def unhex(field):
    return ''.join(chr(int(x, 16)) for x in field.split())


def compact(points):
    ranges = []
    for n in sorted(points):
        if ranges and n == ranges[-1][1] + 1:
            ranges[-1][1] = n
        else:
            ranges.append([n, n])
    return ranges


def expand(ranges):
    return {n for a, b in ranges for n in range(int(a, 16), int(b, 16) + 1)}


def as_ranges(points):
    return [[f'{a:04X}', f'{b:04X}'] for a, b in compact(points)]


# ---------------------------------------------------------------------------------------------- derivation (3.12)

def unicodedata_15():
    import unicodedata
    if unicodedata.unidata_version != UNICODEDATA:
        raise SystemExit(f'--derive requires unicodedata {UNICODEDATA} (Python 3.12), not {unicodedata.unidata_version}')
    return unicodedata


def derive_properties():
    """The data file's content, read from unicodedata 15.0.0 and checked against its own normalisation and case
    functions."""
    ud = unicodedata_15()
    classes, decompositions, exclusions, upper, lower, cased, ignorable = {}, {}, set(), {}, {}, set(), set()
    for n in SCALARS:
        c = chr(n)
        if ud.combining(c):
            classes[n] = ud.combining(c)
        d = ud.decomposition(c)
        if d and not d.startswith('<'):
            decompositions[n] = d
            if ud.normalize('NFC', c) != c:
                exclusions.add(n)      # Full_Composition_Exclusion: singletons, non-starters and the listed exclusions
        if c.upper() != c:
            upper[n] = hexes(c.upper())
        if c.lower() != c:
            lower[n] = hexes(c.lower())
        if c.islower() or c.isupper() or ud.category(c) == 'Lt':
            cased.add(n)               # D135: Lowercase, Uppercase or Lt
        # D136 Case_Ignorable, read through CPython's Final_Sigma, which skips case-ignorable scalars: a sigma after
        # it is final when a cased letter precedes it, and not when a digit does
        if ('A' + c + 'Σ').lower()[-1] == 'ς' and ('1' + c + 'Σ').lower()[-1] == 'σ':
            ignorable.add(n)
    for n in SCALARS:
        if ud.category(chr(n)) in ('Mn', 'Me', 'Cf', 'Lm', 'Sk') and n not in ignorable:
            raise SystemExit(f'Case_Ignorable misses U+{n:04X}')
    ccc = []
    for n in sorted(classes):
        if ccc and ccc[-1][2] == classes[n] and int(ccc[-1][1], 16) == n - 1:
            ccc[-1][1] = f'{n:04X}'
        else:
            ccc.append([f'{n:04X}', f'{n:04X}', classes[n]])
    return {
        'unicode_version': VERSION,
        'unicodedata_version': UNICODEDATA,
        'sources': [
            'https://www.unicode.org/Public/15.1.0/ucd/UnicodeData.txt',
            'https://www.unicode.org/Public/15.1.0/ucd/SpecialCasing.txt',
            'https://www.unicode.org/Public/15.1.0/ucd/DerivedCoreProperties.txt',
            'https://www.unicode.org/Public/15.1.0/ucd/DerivedNormalizationProps.txt',
        ],
        'canonical_combining_class': ccc,
        'canonical_decomposition': {f'{n:04X}': d for n, d in sorted(decompositions.items())},
        'full_composition_exclusion': as_ranges(exclusions),
        'uppercase': {f'{n:04X}': m for n, m in sorted(upper.items())},
        'lowercase': {f'{n:04X}': m for n, m in sorted(lower.items())},
        'cased': as_ranges(cased),
        'case_ignorable': as_ranges(ignorable),
    }


def assigned_15_1(ud, n):
    return ud.category(chr(n)) != 'Cn' or any(a <= n <= b for a, b in ADDED_IN_15_1)


def derive_normalization(path, nfc, nfd):
    """tests/cases/text/normalization.json: NormalizationTest.txt's lines over 15.1's scalars, CHUNK to a row."""
    ud = unicodedata_15()
    parts, part = {}, None
    for number, line in enumerate(Path(path).read_text(encoding='utf-8').splitlines(), 1):
        body = line.split('#')[0].strip()
        if body.startswith('@Part'):
            part = int(body[5:])
            continue
        if not body:
            continue
        source, composed, decomposed = (unhex(f) for f in body.split(';')[:3])
        if not all(assigned_15_1(ud, ord(c)) for c in source):
            continue
        if (ud.normalize('NFC', source), ud.normalize('NFD', source)) != (composed, decomposed):
            raise SystemExit(f'{path}:{number}: unicodedata {UNICODEDATA} disagrees')
        if (nfc(source), nfd(source)) != (composed, decomposed):
            raise SystemExit(f'{path}:{number}: the generated tables disagree')
        parts.setdefault(part, []).append((number, source, composed, decomposed))
    rows = []
    for part, lines in sorted(parts.items()):
        for k in range(0, len(lines), CHUNK):
            chunk = lines[k:k + CHUNK]
            rows.append({'name': f'part{part}_{k // CHUNK:03d}',
                         'input': {'part': part, 'first_line': chunk[0][0], 'sources': [hexes(s) for _, s, _, _ in chunk]},
                         'expect': [[hexes(c), hexes(d)] for _, _, c, d in chunk]})
    return rows


def derive_special_casing(path, upper, lower):
    """tests/cases/text/case_mapping.json: SpecialCasing.txt's unconditional entries, then every scalar with a case
    mapping, CHUNK to a row, each checked against Python 3.12's str.upper and str.lower."""
    unicodedata_15()
    rows = []
    for number, line in enumerate(Path(path).read_text(encoding='utf-8').splitlines(), 1):
        fields = [f.strip() for f in line.split('#')[0].split(';')]
        if len(fields) < 4 or (len(fields) > 4 and fields[4]):
            continue                   # a comment, or a conditional mapping (Final_Sigma is in unicode_text.json)
        c = chr(int(fields[0], 16))
        expect = {'lower': fields[1], 'upper': fields[3]}
        if {'lower': hexes(c.lower()), 'upper': hexes(c.upper())} != expect:
            raise SystemExit(f'{path}:{number}: unicodedata {UNICODEDATA} disagrees')
        if {'lower': hexes(lower(c)), 'upper': hexes(upper(c))} != expect:
            raise SystemExit(f'{path}:{number}: the generated tables disagree')
        rows.append({'name': f'special_{ord(c):04x}', 'input': {'line': number, 'text': hexes(c)}, 'expect': expect})
    for op, own, oracle in (('upper', upper, str.upper), ('lower', lower, str.lower)):
        changed = [chr(n) for n in SCALARS if oracle(chr(n)) != chr(n)]
        for k in range(0, len(changed), CHUNK):
            # a digit between neighbours, so that no sigma is final and no scalar is another's context
            text = '1'.join(changed[k:k + CHUNK])
            if own(text) != oracle(text):
                raise SystemExit(f'every scalar, {op}: the generated tables disagree with str.{op}')
            rows.append({'name': f'every_{op}_{k // CHUNK:02d}', 'input': {'op': op, 'text': hexes(text)},
                         'expect': hexes(oracle(text))})
    return rows


# ------------------------------------------------------------------------------------------- generation (any 3.12+)

def py_text(text):
    return "'" + ''.join(f'\\u{ord(c):04x}' if ord(c) < 0x10000 else f'\\U{ord(c):08x}' for c in text) + "'"


def rs_char(n):
    return f"'\\u{{{n:x}}}'"


def rs_text(text):
    return '"' + ''.join(f'\\u{{{ord(c):x}}}' for c in text) + '"'


def tables(data):
    """The generated tables' content: full (recursive) canonical decompositions, the primary composites by their
    pairs, the combining classes and the case mappings."""
    single = {int(k, 16): [int(x, 16) for x in v.split()] for k, v in data['canonical_decomposition'].items()}

    def full(n):
        return [m for p in single[n] for m in (full(p) if p in single else [p])]

    excluded = expand(data['full_composition_exclusion'])
    composites = sorted((v[0], v[1], n) for n, v in single.items() if len(v) == 2 and n not in excluded)
    return {
        'classes': [(int(a, 16), int(b, 16), c) for a, b, c in data['canonical_combining_class']],
        'decompositions': [(n, ''.join(map(chr, full(n)))) for n in sorted(single)],
        'composites': composites,
        'uppercase': [(int(k, 16), unhex(v)) for k, v in data['uppercase'].items()],
        'lowercase': [(int(k, 16), unhex(v)) for k, v in data['lowercase'].items()],
        'cased': [(int(a, 16), int(b, 16)) for a, b in data['cased']],
        'case_ignorable': [(int(a, 16), int(b, 16)) for a, b in data['case_ignorable']],
    }


def generated(data=None):
    data = data or json.loads(DATA.read_text(encoding='utf-8'))
    t = tables(data)
    header = (f"Generated by conformance/tools/gen_unicode.py; Unicode {data['unicode_version']}; "
              f"unicodedata {data['unicodedata_version']}. Do not edit.")
    py = [f'# {header}', '# Canonical combining classes other than 0: (first, last, class).', 'COMBINING_CLASS = (']
    py += [f'    (0x{a:X}, 0x{b:X}, {c}),' for a, b, c in t['classes']]
    py += [')', '# Full canonical decompositions (Hangul syllables are algorithmic).', 'DECOMPOSITION = {']
    py += [f'    0x{n:X}: {py_text(d)},' for n, d in t['decompositions']]
    py += ['}', '# Primary composites by their canonical pairs.', 'COMPOSITION = {']
    py += [f'    (0x{a:X}, 0x{b:X}): 0x{n:X},' for a, b, n in t['composites']]
    py += ['}']
    rs = [f'// {header}', '/// Canonical combining classes other than 0: (first, last, class).',
          'pub const COMBINING_CLASS: &[(u32, u32, u8)] = &[']
    rs += [f'    (0x{a:X}, 0x{b:X}, {c}),' for a, b, c in t['classes']]
    rs += ['];', '/// Full canonical decompositions, by scalar (Hangul syllables are algorithmic).',
           'pub const DECOMPOSITION: &[(char, &str)] = &[']
    rs += [f'    ({rs_char(n)}, {rs_text(d)}),' for n, d in t['decompositions']]
    rs += ['];', '/// Primary composites by their canonical pairs, ordered by the pair.',
           'pub const COMPOSITION: &[(char, char, char)] = &[']
    rs += [f'    ({rs_char(a)}, {rs_char(b)}, {rs_char(n)}),' for a, b, n in t['composites']]
    rs += ['];']
    for name, doc in (('uppercase', 'Full uppercase mappings'), ('lowercase', 'Full lowercase mappings (U+03A3 not final)')):
        py += [f'# {doc}, by scalar.', f'{name.upper()} = {{']
        py += [f'    0x{n:X}: {py_text(m)},' for n, m in t[name]]
        py += ['}']
        rs += [f'/// {doc}, by scalar.', f'pub const {name.upper()}: &[(char, &str)] = &[']
        rs += [f'    ({rs_char(n)}, {rs_text(m)}),' for n, m in t[name]]
        rs += ['];']
    for name, doc in (('cased', 'Cased (D135)'), ('case_ignorable', 'Case_Ignorable (D136)')):
        py += [f'# {doc}: (first, last).', f'{name.upper()} = (']
        py += [f'    (0x{a:X}, 0x{b:X}),' for a, b in t[name]]
        py += [')']
        rs += [f'/// {doc}: (first, last).', f'pub const {name.upper()}: &[(u32, u32)] = &[']
        rs += [f'    (0x{a:X}, 0x{b:X}),' for a, b in t[name]]
        rs += ['];']
    return {'interpreter/unicode_data.py': '\n'.join(py) + '\n',
            'compiler/crates/fortis-runtime/src/unicode_data.rs': '\n'.join(rs) + '\n'}


def dump(data):
    """The data file: one key per line at the top, one entry per line below it."""
    def entries(items, opening, closing, show):
        return [opening] + [f'  {show(x)}' + (',' if j < len(items) - 1 else '') for j, x in enumerate(items)] + [closing]
    lines, keys = ['{'], list(data)
    for i, key in enumerate(keys):
        value, end = data[key], (',' if i < len(keys) - 1 else '')
        if isinstance(value, dict):
            lines += entries(list(value.items()), f' {json.dumps(key)}: {{', ' }' + end,
                             lambda kv: f'{json.dumps(kv[0])}: {json.dumps(kv[1])}')
        elif isinstance(value, list):
            lines += entries(value, f' {json.dumps(key)}: [', ' ]' + end, json.dumps)
        else:
            lines.append(f' {json.dumps(key)}: {json.dumps(value)}{end}')
    return '\n'.join(lines + ['}']) + '\n'


def write_cases(path, rows):
    (ROOT / 'tests/cases' / path).write_text(
        '[\n' + ',\n'.join(json.dumps(r, ensure_ascii=False) for r in rows) + '\n]\n', encoding='utf-8', newline='')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--check', action='store_true', help='refuse stale generated tables')
    parser.add_argument('--derive', action='store_true', help='rebuild the data file (Python 3.12 only)')
    parser.add_argument('--normalization-test', help='with --derive: NormalizationTest.txt, 15.1 or later')
    parser.add_argument('--special-casing', help='with --derive: SpecialCasing.txt, 15.1 or later')
    args = parser.parse_args()
    if args.derive:
        data = derive_properties()
        DATA.write_text(dump(data), encoding='utf-8', newline='')
        for path, text in generated(data).items():
            (ROOT / path).write_text(text, encoding='utf-8', newline='')
        if args.normalization_test or args.special_casing:
            import sys
            sys.path.insert(0, str(ROOT))
            from interpreter import unicode_text     # the tables just written
            if args.normalization_test:
                write_cases('text/normalization.json',
                            derive_normalization(args.normalization_test, unicode_text.nfc, unicode_text.nfd))
            if args.special_casing:
                write_cases('text/case_mapping.json',
                            derive_special_casing(args.special_casing, unicode_text.upper, unicode_text.lower))
        return
    stale = []
    for path, text in generated().items():
        target = ROOT / path
        if args.check:
            if not target.exists() or target.read_text(encoding='utf-8') != text:
                stale.append(path)
        else:
            target.write_text(text, encoding='utf-8', newline='')
    if stale:
        raise SystemExit('stale Unicode tables: ' + ', '.join(stale))


if __name__ == '__main__':
    import sys
    import os
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    main()
