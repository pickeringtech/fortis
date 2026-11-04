# Property generation and replay, version 1

Language Reference 14, X-765 to X-767; R10 to R12 of v0.2. This document defines the protocol once.
`tests/cases/testing/` contains its shared cases. Python implements it in `interpreter/testing_protocol.py`;
the VM and native adapter use `fortis-runtime::testing`. Changing the sequence or wire meaning requires a new
version. Unit-test generators in `fortis-testkit` are independent of this user property protocol.

## Domains

Both checkers resolve property parameters before execution. The resulting JSON domain is carried into the
interpreter and typed IR. Its `kind` is `int`, `bool`, `unit`, `float`, `string`, `bytes`, `optional`, `tuple`,
`record`, `class`, `enum`, `newtype`, `list`, `set`, `map` or `empty`. Integer bounds `lo` and `hi` are decimal
strings; length bounds are JSON integers. `item`, `items`, ordered `[name, domain]` field pairs, `variants`,
`key` and `value` describe children. Nominal `name` includes the resolved declaration identity. Numeric
`representation` distinguishes float widths and the numeric wrappers. Concrete type arguments are substituted
using the checker's type substitution. Field and variant traversal follows declaration order.

The constructor must be visible at the property declaration. Private fields in another module, cleanup or
linear resources, capabilities, loans, views, functions and abstract types have no automatic construction
path. The intrinsic `BigInt` and `Instant` types have no common constructive runtime representation in this release and are diagnosed too. Newtypes use their checked representation. There is no integer fallback and no unchecked annotation.
A `cases` table can supply values through the program's validation functions when automatic construction is
unavailable. Recursive nominal expansion stops at depth 8, measured along type edges, yielding `empty`.
An enum may choose an inhabited variant, an optional may choose absence and a list may choose zero elements.
A product needs every child inhabited. A domain without an inhabitant at this bound is `E-TST-001`.
The total input budget is 8192 nodes, counting each scalar, product and container and each text scalar or byte.
Product generation reserves the minimum size of its remaining children, then gives the current child the
remaining budget. Collection lengths and enum choices are limited to those that fit; an optional chooses absence
when its child cannot fit. A required minimum above the total budget is E-TST-001. Mutation, reduction and replay
retain this bound. Length bounds are intersected with 0..4096. A required minimum above 4096 is `E-TST-001`. These are generation
bounds, not assertions about the entire source type's inhabitance.

## Random draws

The default run has 100 cases. The default seed is the unsigned 64-bit FNV-1a hash of the UTF-8 property title:
initial value `cbf29ce484222325`, xor each byte then multiply by `100000001b3`, modulo 2^64.
Case index `k`, starting at zero, has seed FNV-1a of the decimal text `seed/k`.

The generator is SplitMix64. Add `9e3779b97f4a7c15` modulo 2^64; xor with the unsigned value shifted right 30,
multiply by `bf58476d1ce4e5b9`; xor with the result shifted right 27, multiply by `94d049bb133111eb`; xor with
the result shifted right 31. Both products wrap at 64 bits. An inclusive draw `lo..hi` is
`lo + next_u64 % (hi - lo + 1)`. This intentionally specifies the small modulo bias.

Integers draw within the declared range intersected with -1000..1000; if that intersection is empty, they draw
within the declared range. Bool draws 0..1, with 1 true. Float values are finite exact integers in -1000..1000.
An optional draws 0..4, with 0 absent; an empty child is always absent and consumes no draw. Enum selection draws
among inhabited variants, in declaration order. Products draw their children in order. Text, bytes and lists
draw their length between the minimum and `min(maximum, minimum + 8)`. Text draws characters from `abcxyz `;
bytes draw 0..255. A fixed array has equal length bounds. Sets retain the first occurrence of each wire value.
Maps draw 0..8 entries, then a key and value per entry, retaining the first occurrence of each wire key.

## Wire values

Integers within signed 64-bit range are JSON integers. Other integers are canonical decimal strings.
Booleans, strings and absence use JSON booleans, strings and null. A float is `{"float": "42"}`. Bytes are
`{"bytes": "00ff"}`, with lowercase hexadecimal and complete pairs. A tuple is `{"tuple": [value, value]}`.
Records and classes are objects with exactly the declared fields. Enums are
`{"variant": "Name", "fields": {}}`, with their payload fields in the object. Newtypes use their representation's
wire value, retaining their nominal domain. Lists and sets are arrays; maps are arrays of `[key, value]` pairs.

A saved failure carries `protocol: 1`, `test`, `domain` and `inputs`. A `property-failure` record is itself a
saved failure and also carries `original` and `minimal`. Replay checks the version, property, complete domain,
exact field names and tuple arity, scalar and length bounds, enum variant, and unique set/map keys before running
any body. Input files are limited to 1 MiB and 128 JSON nesting levels. Duplicate object keys are rejected. Unknown versions, mismatched domains and malformed input fail loudly.
Replay reconstructs fresh runtime storage, as does every shrink attempt.

## Reduction

Try parameters and fields in declaration order. Integer candidates are zero clamped to the domain, followed by
successively halved distances from the original towards that target. Boolean true reduces to false. An optional
first reduces to absence, then reduces its child. Text, bytes and lists first reduce to their minimum prefix,
then delete consecutive chunks of half the length, halving the chunk size down to one, then reduce each element.
Text elements reduce to `a`, bytes to zero. Tuples, records and classes reduce one child at a time. Newtypes
reduce their representation. An enum first tries each earlier inhabited variant, generated with seed zero,
then reduces its current payload. A map reduces its entries and each key/value; a set reduces its elements.
Discard unchanged, duplicate and invalid candidates.

Construct candidates on demand. Stop constructing them as soon as the budget ends or the first candidate retaining the original failure identity is accepted, then restart after acceptance. An expectation's identity is
its source line, column and status; a propagated failure retains its code. A runtime error retains its message and
status. A successful candidate is never kept. The default budget is 2000 attempted reductions. Records report
attempts, accepted `shrinks` and `budget_ended`. A local minimum means no available reduction retained the
failure, not that the counterexample is globally smallest.

## Runner records and options

An example or table row produces one `test-result`. A passing property produces one aggregate result with case
`100 cases` by default, and evidence naming the case count and seed. A failing property stops at its first failing
case, produces that result and one `property-failure`. The summary counts these results, not shrink trials.
Evidence is an object containing actual and expected displays and the expectation line and column; propagated failures
name the failure code. Native results use this same object, rather than a string.

A test with capability parameters also records `capabilities` in declaration order and its `seed` as
unsigned decimal text (X-817, X-818). A supplied clock adds `clock: "0"`, the initial Unix-epoch nanosecond
count. A failed or erroneous test with a console adds `printed`, its lines in order. Without an explicit
seed the UTF-8 test title uses the same FNV-1a hash as a property. Every selected table row starts afresh
with that seed; selection does not consume state for skipped rows. There are no temporary paths in a replay
record. `--test`, `--case` and `--seed` reproduce the activation in a clean checkout. These fields are
optional for existing tests without capability parameters; their records remain unchanged.

`--test TITLE` selects a declaration. `--case 'case K'` selects a generated case, with one-based K;
`--case NAME` selects a table row. `--seed` is an unsigned 64-bit decimal integer. `--cases` and `--budget` are
positive; `--shrink-budget` is non-negative. Selection preserves case seeds. A printed generated replay command
includes the source, title, seed, case count, case and shrink budget. Copying the source to a clean checkout and
using that checkout's source path reproduces the same input and reduction. `--replay FILE` reads a saved failure.
A generated native test executable accepts these options itself; `fortisc native --tests` forwards them.

`--fuzz` uses the same domains, wire inputs, validation, reduction and saved replay. With probability 9/10 it
mutates a retained coverage input, otherwise it generates a fresh input, using the case seed above. It retains
new coverage, then greedily minimises the corpus by serialised input length. A saved corpus is read in filename
order, validated and its coverage remeasured. Integer mutations include neighbours, doubling, halving and
boundaries; list mutations insert, remove, duplicate or mutate an element. Other shapes regenerate or mutate a
child. Invalid mutations keep the previous input. Coverage keys are backend-specific, explicitly labelled
`interpreter`, `vm` or `native`; coverage-guided sequences are therefore reproducible within that backend.
The saved typed input replays across backends without coverage or a previous corpus. Failure files are written
under the selected corpus directory, or `.fortis/fuzz`, with their printed replay command. Per-case execution
budgets turn loops into reported findings. Budget units are backend execution steps, not elapsed time.
