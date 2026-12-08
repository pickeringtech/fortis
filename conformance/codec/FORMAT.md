# Fortis canonical formats, version 1

The two canonical encodings of Language Reference 6.10, published with the conformance suite. Both are
deterministic: one value has exactly one encoding. Encoding follows the value; decoding follows the expected
type, runs refinements and nominal validation, and fails with `codec.invalid` (malformed input, a value that does
not fit its type, trailing data), `codec.unknown_field` (text only: an object key the type does not declare) or
the refinement's own failure (`refinement.out_of_range`). The reference implementation is `interpreter/codec.py`;
golden files are in `conformance/codec/golden/`.

## Canonical text (`toText` / `fromText`)

JSON (RFC 8259) with no insignificant whitespace. Decoding accepts any RFC 8259 whitespace; encoding never emits it.

| Fortis type | Text |
|---|---|
| `Int`, `Int8`…`Int64`, `UInt`, `UInt8`…`UInt64`, `Byte` | integer, decimal digits, `-` for negatives |
| `Bool` | `true` / `false` |
| `Float`, `Float32` | the shortest digits that read back to the same value, with a fractional part (`2000.0`, `0.1`); of the shortest, the nearest the value, and of two equally near, the one whose last digit is even (`2^-25` is `0.000000029802322387695312`; X-1303, D-2003), a `Float32` those of its own binary32 (`0.1`, not the `0.10000000149011612` of the binary64 it widens to; D-2059); `"NaN"`, `"Infinity"`, `"-Infinity"` as strings; decoding reads a number of any size (an integer included) as the value nearest its digits, rounded once into the type, the infinity of its sign past it (LR 6.5; D-2132, D-2133) |
| `Decimal` | string of the value at its exact scale (`"12.50"`); decoding reads only that canonical text, the grammar of `as Decimal` (LR 6.13): no `+`, no leading zero, no negative zero, no separators, digits on both sides of a point (X-1188, D-1689) |
| `String` | string; only `"`, `\` and U+0000–U+001F are escaped (`\"`, `\\`, `\n`, `\r`, `\t`, `\b`, `\f`, else `\u00XX`); every other scalar is written as UTF-8 |
| `Scalar` | string of one scalar |
| `Bytes` | string, base64 (RFC 4648 §4, with padding), at every position: a field, an element of a list, array, set or fixed list, a map key or value, an optional, a tuple item, an enum payload, a newtype's representation and a `Bytes` decoded on its own (D-2001) |
| `Duration` | integer nanoseconds |
| `Timestamp` | string, RFC 3339 in UTC, seconds always, fraction only when non-zero with trailing zeros removed (`"1970-01-01T00:00:01.5Z"`); decoding refuses an instant outside the signed 64-bit nanosecond range, `codec.invalid` "timestamp out of range" (D-2135) |
| `List[T]`, `Array[T, N]`, `Set[T]`, `FixedList[T, N]` | array; a set in its iteration order (first insertion); an `Array[T, N]` decodes from exactly `N` elements, its capacity read in any of its spellings (`0x2`, `1_0`), else `codec.invalid` "expected N elements" (D-2002) |
| `Map[K, V]`, `OrderedMap[K, V]`, `FixedMap[K, V, N]` | array of `[key, value]` pairs in iteration order (keys need not be strings) |
| `T?` | `null` or the value (a nested optional `(T?)?` is not Encodable) |
| `(A, B, …)` | array |
| record `{ a: A, … }`, class | object, keys in declaration order |
| enum variant without payload | string of the variant name |
| enum variant with payload | object with one key, the variant name, whose value is the payload object |
| `type N = R` | the encoding of `R`; decoding validates the refinement |

A class field missing from the input takes its declared initialiser, else `null` when its type is optional,
else decoding fails `codec.invalid`.

**A failure's payload (X-1304, D-2004).** Every backend gives a rejected input the same failure, whole: its code
and its `detail`. A detail that names a text the input gave (a field, a variant, a number, a timestamp, a decimal)
quotes it as the canonical text writes a string (`bad decimal "1e2"`, `missing field "b"`, `unexpected "x" at 5`);
a `null` where the type is not optional is `null where a value is expected`; a one-key object naming a variant
without a payload is that variant (`{"Idle":{}}`). The input is judged in the reference implementation's order:
a list's elements before its count, a map's key before a duplicate key and a duplicate before its value, an
`OrderedMap`'s value before its duplicate key, and a fixed map's number of pairs before any pair.

## Canonical binary (`toBytes` / `fromBytes`)

A 4-byte header `46 54 42 01` (`FTB`, version 1), then one tagged value. Integers in tags and lengths are unsigned
LEB128; signed integers are zigzag-encoded first (`n >= 0 → 2n`, `n < 0 → -2n - 1`). A LEB128 has at most 11
seven-bit groups, except a `Decimal` coefficient, which has at most 14 and is at most 2^96 − 1 (D-1686; golden files
`builtins/decimal_max` and `builtins/decimal_third`).

| Tag | Value | Body |
|---|---|---|
| `00` | null (`T?` absent) | — |
| `01` / `02` | `false` / `true` | — |
| `03` | integer (every integer type) | zigzag LEB128 |
| `04` | `Float` | 8 bytes IEEE 754 binary64, little-endian |
| `05` | `Decimal` | sign byte (0/1), scale byte (0–28), coefficient LEB128 |
| `06` | `String` | byte length LEB128, UTF-8 |
| `07` | `Bytes` | length LEB128, bytes |
| `08` | `List`, `Array`, `FixedList` | count LEB128, elements |
| `09` | `Map`, `OrderedMap`, `FixedMap` | count LEB128, then key and value per entry in iteration order |
| `0A` | record, class | field count LEB128, values in declaration order (no names) |
| `0B` | enum variant | variant index in declaration order LEB128, payload count LEB128, payload values in order |
| `0C` | `Duration` | zigzag LEB128 nanoseconds |
| `0D` | `Timestamp` | zigzag LEB128 nanoseconds since the epoch |
| `0E` | `Scalar` | code point LEB128 |
| `0F` | `Float32` | 4 bytes IEEE 754 binary32, little-endian |
| `10` | `Set` | count LEB128, elements in iteration order |
| `11` | tuple | arity LEB128, elements |

A present optional is the value's own encoding (no wrapper); a newtype is its representation. Decoding checks
every tag against the expected type, every count against the type (tuple arity, array size, field count),
and rejects a missing header, truncated input, invalid UTF-8, a non-scalar code point, duplicate set
elements or map keys, and trailing bytes, all with `codec.invalid`.

## Types without values yet, and types outside the codec

`FixedList` and `FixedMap` use the list and map mappings above, with golden files in the builtins case.
Decoding more occupied elements or entries than their capacity fails with `codec.invalid` (X-1176).
`OrderedMap`'s iteration order is ascending key order, so its pairs are written in key order (golden file
`builtins/ordered_map`); decoding puts the pairs in key order whatever their order in the input, and a key given
twice is `codec.invalid` (LR 6.7; X-1174).
`BigInt` is declared without operations and is not Encodable in version 1. `Instant` is a monotonic clock reading
that means nothing outside its process and is never Encodable. The excluded kinds of Language Reference 6.10
(`Secret[T]`, capabilities, loans and views, resources such as `File`, closures, futures and tasks) are rejected
at derivation with `E-TYP-090`; the fixtures are `conformance/programs/codec_reject_*.ft`.

## JSON wire text (`toJson` / `fromJson`, Platform 4.5)

The format of `fortis.codec.json` and the HTTP kit's bodies (X-903) is the canonical text with three departures,
implemented once in `fortis-runtime/src/json.rs` (with the VM's and native code's encoders) and in
`interpreter/jsonwire.py`; the shared table is `tests/cases/json/wire.json`.

| Fortis type | Wire text |
|---|---|
| an integer within ±(2^53 − 1) | the number, as in the canonical text |
| an integer beyond it | a string of its canonical text (`"9007199254740993"`); only a type whose range reaches beyond the safe range accepts one, and a safe value written as a string, or an unsafe one as a number, is `codec.invalid` |
| `Duration` | integer nanoseconds under the integer rule above |
| `Bytes` | base64url (RFC 4648 §5) without padding; padding, the standard alphabet or non-zero trailing bits are `codec.invalid` |
| enum variant with payload | object with `"kind"` naming the variant, then the payload fields (`{"kind":"Shipped","day":"mon"}`) |

Everything else is as in the canonical text. A request body's members are split without decoding
(`split_object`), assigned to the handler's body-bound parameters (`bind_body`), and each decoded by its type;
a `lenient` parameter ignores keys its type does not declare, at any depth.
