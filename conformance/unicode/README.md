# Unicode data

Fortis pins one Unicode version, 15.1, for every text operation that depends on Unicode's tables (LR 6.6): grapheme
counting, case mapping (`Text.upper`, `Text.lower`) and normalisation (`Text.nfc`, `Text.nfd`, and the request paths
of Platform 4.1). The data is committed here; two generators turn it into the interpreter's Python tables and
`fortis-runtime`'s Rust tables, which the VM and native code share. No backend asks the host's Unicode library, so a
program gives the same text on every backend and machine. Generating and `--check` read only the committed data, so
they run on any Python 3.12 or later. Moving to a later Unicode version is a deliberate toolchain change that the
release notes name.

## Grapheme properties

`grapheme-properties.json` records the Unicode 15.1 properties used by UAX #29
GB3-GB9c and GB11-GB13. Its `sources` list names the Unicode Consortium data files.
Hangul GB6-GB8 remain unimplemented, as the library contract says.

The generator starts Extend with the general categories Mn and Me and SpacingMark
with Mc, recorded under `general_categories` from Python 3.12's `unicodedata`
(Unicode 15.0.0; 15.1 added no mark), then applies the published properties' exact
additions and removals. The other properties are kept as ranges. This avoids
treating every symbol as an emoji or every spacing mark as a grapheme extender.
Indic conjunct properties implement GB9c; controls and Prepend implement GB4, GB5
and GB9b. GB11 requires the preceding pictograph before the ZWJ.

```bash
python3 -I conformance/tools/gen_graphemes.py            # write the tables
python3 -I conformance/tools/gen_graphemes.py --check    # refuse stale tables
python3 -I conformance/tools/gen_graphemes.py --derive   # Python 3.12 only: refresh the mark sets
```

The unit gate checks both generated files. The interpreter imports the Python
table; the VM and native runtime share the Rust table and segmentation function.
Updating the Unicode version requires updating the recorded property differences
against that version's published files, then regenerating and running the shared
cases in `tests/cases/text/graphemes.json`.

That table also retains all 754 cases from Unicode 15.1's
`auxiliary/GraphemeBreakTest.txt` that contain no Hangul scalars, with their original
source line numbers. The other 433 official cases exercise the documented gap.

## Case mapping and normalisation

`text-properties.json` records, for Unicode 15.1, the canonical combining classes, the canonical decompositions and
the full composition exclusions of UAX #15, the full uppercase and lowercase mappings (UnicodeData's simple mappings
with SpecialCasing's unconditional ones over them; U+03A3's lowercase is the non-final `σ`), and the Cased and
Case_Ignorable properties that Final_Sigma reads. `conformance/tools/gen_unicode.py` generates
`interpreter/unicode_data.py` and `compiler/crates/fortis-runtime/src/unicode_data.rs` from it, with full (recursive)
decompositions and the primary composites by their pairs; `interpreter/unicode_text.py` and fortis-runtime's
`case.rs` and `normalise.rs` are the same algorithms over those tables.

The data was derived with `--derive` from Python 3.12's `unicodedata`, whose version, 15.0.0, has 15.1's values for
every property here: 15.1 added CJK Extension I, four ideographic description characters and one CJK stroke, none of
which decomposes, combines or has a case. The derivation checks each value against `unicodedata`'s own
normalisation and Python's `str.upper` and `str.lower`.

The same run derives the shared test tables from Unicode's own test data:

- `tests/cases/text/normalization.json` holds the lines of `NormalizationTest.txt` whose scalars are all assigned in
  Unicode 15.1, 200 to a row, with the source, NFC and NFD columns in the file's hexadecimal notation. The version
  15.1 file was not available offline (D-1632), so these are the lines of `NormalizationTest-17.0.0.txt`: 19,821 of
  its 20,034 test lines, whose forms the normalisation stability policy keeps from 15.1 on. Each was checked
  against `unicodedata` 15.0.0 and the generated tables before it was written.
- `tests/cases/text/case_mapping.json` holds every unconditional mapping of `SpecialCasing.txt` (103 entries), each
  checked against Python 3.12, and then every scalar whose uppercase or lowercase mapping differs from it, 200 to a
  row, with a digit between neighbours so that no context applies. The conditional mappings are language specific,
  which Fortis does not apply, except Final_Sigma, whose cases are in `tests/cases/text/unicode_text.json`.

```bash
python3 -I conformance/tools/gen_unicode.py              # write the tables
python3 -I conformance/tools/gen_unicode.py --check      # refuse stale tables
# Python 3.12 only: rebuild the data and the shared tables from Unicode's files (15.1 or later)
python3 -I conformance/tools/gen_unicode.py --derive \
  --normalization-test NormalizationTest.txt --special-casing SpecialCasing.txt
```

The interpreter, the VM and native code each run the three tables (`tests/python/text/test_unicode.py`,
`compiler/crates/fortis-vm/tests/unicode_text.rs`, `compiler/crates/fortis-native/tests/unicode_text.rs`). On
Python 3.12 the unit step also compares every scalar's mappings and forms with `unicodedata`.

The property data is distributed under the Unicode licence in `LICENSE.txt`.
