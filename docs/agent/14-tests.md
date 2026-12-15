# Test declarations (LR 14)

<!-- covers: LR 14 -->
*Agent mode. Human mode: [Tests](../guide/14-tests.md). Source of truth: LR 14.*

> v0.2: attached examples, expected failures, capability parameters, test-only modules in `tests/`, snapshot tests
> and the shared property runner (LR 14).

## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-14-01 | A table test binds its rows explicitly: `test "name" cases { "row": { f: v, … } … } as row { … }`; no implicit names enter scope. | LR 14 |
| LANG-14-02 | `expect e` takes a `Bool`; `expect e fails [ErrorName]` consumes an `Outcome` with a non-linear success type. Both record actual/expected evidence and fail when the assertion is false. | LR 14 |
| LANG-14-03 | In `test` and `property` bodies `or fail` is implied: a fallible call or `as` conversion that is not the operand of `expect … fails`, the left operand of `or` or `catch` or a `match` scrutinee (not an `if let` or `while let` test, which handles no failure) has its success type, and its failure fails the test with the failure's record. `let o = f()` keeps the outcome when the body later consumes `o` with `or`, `catch`, `match` or `expect … fails`, or annotates it `Outcome[…]`. Integer arithmetic the checker cannot prove safe is a checked region with the same implied `or fail` (LR 6.4): write `expect a * b == c`. A lambda in the body keeps its own rules; outside tests nothing changes (X-345). | LR 14 |
| LANG-14-04 | `expect` and `console.printed()` appear only in test, property and cases bodies and lambdas written there; a member of `fortis.security.testing` also in a function of a package's test module (X-1417); elsewhere `E-TYP-120`. | LR 14 |
| LANG-14-05 | Generate from resolved types and refinements through visible constructors; unsupported or bounded-uninhabited domains are `E-TST-001` before execution. The three runners share the versioned generation and replay protocol. | LR 14 |
| LANG-14-07 | `expect value matches snapshot "name"` compares a `String`, a `List[String]` (lines joined by `\n`) or a `Displayable` value's display text with the runner's file: `snapshots/STEM.NAME.txt` beside a single file, `tests/snapshots/MODULE.NAME.txt` in a package. A missing file fails (never created implicitly); a mismatch fails with a line diff; `--update-snapshots` writes every compared value. Refused in `cases`, `property` and `examples`, and for an invalid or repeated name (`E-TST-003`); another type is `E-TYP-040` (X-858 to X-861). | LR 14 |
| LANG-14-06 | A test names capability parameters after its title: `test "t" (clock: Clock) { … }`, also before `cases` and in `examples`. Each is a distinct core capability type from `Clock`, `Random`, `Console`, `FileSystem`, `Environment`, `Network` (loopback only, X-932), with no mode, default, optional or refinement; anything else is `E-TST-002`. Properties take none. Each test and each row gets fresh state. | LR 14 (R25, X-817, X-818) |

Further statements of LR 14:

- Tests are core declarations; no kit is needed to test a package (LR 14).
- A `test` body is an implicit `try` body: `or fail` is implied after a fallible call and may still be written;
  an escaping failure fails the test (LR 14). Write `expect f() == v`, not `expect (f() or fail) == v`.
- A row's record type is inferred from the body's uses; every row literal is then checked against it at compile
  time, exactly as the same literal in that position (LR 14).
- `expect expression fails [ErrorName]` consumes its outcome before implied propagation. The optional name resolves to an error declaration; success or a different error fails the test (LR 14, X-771).
- Fallible `as` conversions in test bodies have the same implied propagation as calls; lambdas retain their own function boundary (LR 14, X-772).
- `examples { test "name" { … } }` immediately follows a named core declaration, or a class/enum method, constant or conversion. It shares module visibility and the test-title namespace, with no implicit receiver, arguments or type parameters. It is checked documentation and runs only in test builds (LR 14, X-770).
- `property "name" forall (x: T, …) { … }` draws inputs from the parameter types, refinements included (LR 14).
- Test declarations are compiled only in test builds and may import test-only modules (LR 14).
- A package's `tests/` folder holds test-only modules: `tests/price.ft` in package `shop` is `shop.tests.price`. They
  import exported names only, can share fixtures with each other and with in-file tests, and are never built into
  a program. Program code that uses a test-only import is `E-TYP-120` at the use (LR 4.2, LR 4.3, X-815, X-816).
- The runner's capabilities in a test: `Clock` at the Unix epoch whose `sleep` advances virtual time at once; `Random`
  seeded from the test's seed (`--seed S` repeats it); `Console` that records lines, read by `console.printed()`;
  `Environment` with no variables but those the run passes with `--env NAME` (X-1407); `FileSystem` in an empty confined
  folder removed after the test; `Network` limited
  to loopback, so `Orders.start(network, port: 0, state: …)` listens on `127.0.0.1` and `server.client()` sends real
  requests to it (LR 14, X-817, X-932).
- `fuzz` and `bench` are reserved words (LR A); fuzzing is `--fuzz` over every property (X-131).

## Commands

<!-- no-citation: the toolchain's test commands and records, not language rules -->

| Command | Backend | Options |
|---|---|---|
| `fortis test FILE\|DIR` | interpreter | shared test options below; `--format json` |
| `fortisc test FILE\|DIR` | VM | shared test options below; `--format json` |
| `fortisc native FILE --tests` | native | shared test options below, also accepted by the generated executable |

The shared options are `--test NAME`, `--case NAME`, `--seed S`, `--cases N`, `--shrink-budget N`,
`--fuzz [--budget N] [--corpus DIR]`, `--replay FILE`, `--update-snapshots` (write each snapshot assertion's value
to its file and pass it) and `--env NAME`, repeatable (pass the runner's variable NAME to every test's `Environment`, as
a secret, and to `Config.load` with it; X-1407). A property runs 100 generated cases by default.

Every case has one execution budget on all three runners (LR 14, X-870): 5,000,000 steps, a step being a call of a
function, method, closure or cleanup written in the program, or a pass of one of its loops (each `while` condition
test, each `for` and `loop` iteration); library code takes none, nor does a program's `equals`, `hash` or
`compare` reached through an operator or a `Set`, `Map` or sort (a written `a.equals(b)` takes one; X-871). Running
out is `error` with evidence `actual: hang: execution budget exhausted`. Once a case has ended (budget out, or an
expectation failed) its cleanups take no step of its budget (X-871); they share an allowance of 5,000,000 steps,
and each implicit `equals`/`hash`/`compare` call has a ceiling of 5,000,000 (each the `FORTIS_TEST_STEPS` allowance
when less; X-873). An implicit call that runs out in a live case is the hang error; a region that runs out after the
case ended abandons its remaining cleanups and the case keeps its verdict; later tests still run, on all three
runners, also when a cleanup calls a function that never ends (X-874). The first failure stands: a cleanup's closure
that fails after the case ended does not replace its verdict or evidence, and the block's other cleanups still run
(X-878, D-998). Native exception: a written `a.equals(b)`
through a type parameter takes no step (D-993). A table row's
expressions run before its case, outside the budget (X-872). The interpreter takes minutes to exhaust a budget;
prefer `fortisc test` in CI for suites that may hang.

Coverage, `fortis test` and `fortisc test` only (Programme 8.1, R26, X-819, X-820):

| Option | Effect |
|---|---|
| `--coverage` | after the tests, one line per module and a `total`: `lines H/T P%`, `branches H/T`, `failures H/T`, then `uncovered: FILE:LINE` and `never failed: FUNCTION fails ERROR` |
| `--coverage-min N` | exit 1 when the exact line ratio of the total is below N (0 to 100); an empty line set is 100% |
| `--coverage-out FILE` | write lcov (`DA`, `BRDA`, `LF`, `LH`, `BRF`, `BRH`); every count is 0 or 1 |

Either of the last two enables coverage. JSON: one `coverage` record per module (`module`, `file`, `lines`,
`branches`, `failures` as `{hit, total}`, with `line_hits`, `branch_hits`, `failure_hits`) and a last one with
`module: "total"`. Counted in program code: lines where a statement or expression starts; branch outcomes of
`if` (both, `else` or not), `match` arms, a `when` guard's false outcome, both sides of `??`, `or fail` and
`or recover`, and a `catch` handler running or not. A written `fails` identity is hit only when it escapes the
function. Excluded: tests, properties, `examples`, `tests/` modules, the standard library. `fortisc native
--tests` does not measure coverage and refuses the three options (exit 2). Raise coverage with tests; never lower
`--coverage-min` to pass.

Mutation testing, `fortis test --mutants TARGET` and `fortisc test --mutants TARGET` only (R29, X-852 to X-854).
One file or package. Each mutant is one change to program code (the code coverage counts), checked and tested
on a private copy:

| Operator | Change |
|---|---|
| `relational-boundary` | `<` and `<=`, `>` and `>=`, each to the other |
| `equality` | `==` and `!=`, each to the other |
| `arithmetic` | binary `+` and `-`, each to the other |
| `boolean` | `&&` and `\|\|`, each to the other |
| `negation` | prefix `!` removed |
| `integer-constant` | integer literal `n` to `n + 1` |
| `boolean-constant` | `true` and `false`, each to the other |
| `statement-removal` | `f(x)`, `await f(x)`, `discard f(x)` or `report e` as a statement, removed |

Never mutated: tests, properties, `examples`, `tests/` modules, constants, types, refinements, patterns,
parameter defaults, `${...}` holes. Order: file, line, column, operator; id `FILE:LINE:COLUMN:OPERATOR`.

| Verdict | Meaning |
|---|---|
| `killed` | a test failed or errored (an exhausted execution budget is an error; a mutant's run may take 2 x the unchanged run's steps + 10,000, X-870; implicit `equals`/`compare` calls and an ended case's cleanups get 2 x the unchanged run's largest such region + 10,000, at most 5,000,000, X-879) |
| `survived` | every test passed; listed, with a hint for a boundary |
| `no-coverage` | no test runs the line (coverage of the unchanged run); not run |
| `stillborn` | the checker refuses the mutant; discarded, not killable |
| `timeout` | over 20 x the unchanged run + 120 s, a backstop behind the step allowance (D-1069); counts as killed |

| Option | Effect |
|---|---|
| `--mutants-min N` | exit 1 when (killed + timeout) / (mutants - stillborn) is below N percent (exact ratio; none killable is 100%) |
| `--mutants-limit N` | at most N mutants, spread evenly over the ordered list |

Text: `N mutants, K killed, S survived[, C no coverage][, T timed out][, B stillborn] (P%)`, then
`survived: FILE:LINE  ORIGINAL -> MUTATED` (or `removed STATEMENT`) with an indented hint, then
`no coverage: FILE:LINE, ...`. JSON: one `mutant` record per mutant (`id`, `file`, `line`, `column`,
`operator`, `original`, `mutated`, `status`, `hint`: a string for a hinted survivor, else null) and a final
`mutation-summary` (`mutants`, `killed`, `survived`, `no_coverage`, `timeout`, `stillborn`, `score`: one
decimal place as a string). Exit 1 when the unchanged tests fail or the score is below `--mutants-min`; exit 2
for `--coverage*`, `--fuzz`, `--replay`, `--corpus`, `--budget`, `--update-snapshots`, `--no-check` or more than one target.
Kill a survivor by adding the case its hint names; never lower `--mutants-min` to pass.

Generation constructs tuples, records, classes, enums, newtypes and concrete generic instances through visible
constructors, including bounded recursive data with a terminating constructor. It never bypasses a private
field or validation function. Limits: nominal depth 8, length 4096, total input size 8192 nodes. Authority,
loans, tasks, linear resources, interfaces, functions, `BigInt` and `Instant` have no automatic domain;
unsupported or bounded-uninhabited inputs are E-TST-001 before execution (LR 14, X-765).

Shrinking keeps the resolved type, refinements and original failure site or code. `budget_ended` distinguishes
an interrupted search from a local minimum under the available shrink steps. Saved failures carry the protocol,
domains and typed inputs; replay needs no previous build or corpus and validates the input before running
(LR 14, X-766, X-767).

```fortis
// accept
class Quantity { export value: Int<1..20> }
class Box[T] { export item: T }
property "a generated domain value keeps its refinement" forall (box: Box[Quantity]) {
  expect box.item.value >= 1
  expect box.item.value <= 20
}
```

Records (JSON lines with `--format json` or on a pipe): `test-result` (`test`, `case`, `status`, `evidence`),
`property-failure` (`protocol`, `domain`, `seed`, `original`, `minimal`, `attempts`, `shrinks`, `budget_ended`, `replay`), and a final `test-summary`
(`passed`, `failed`) (X-131). With `--format json`, the interpreter and VM write these records to standard
output. A native test executable writes records to standard error and its summary to standard output;
`fortisc native --tests` prefixes those records with `record:`. Exit status is 1 when any test fails.

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-TYP-120 | `expect` outside test code (also in a production function called by a test) | move the assertion into a `test`, `property` or `cases` body | LR 14 |
| E-TYP-040 | `expect … fails` of a non-outcome or a linear success, or a name that is not an error | supply a fallible expression and an error declaration; use `match` for a linear success | LR 14 |
| E-TYP-010 | `expect` of a non-`Bool` | compare: `expect f() == v` | LR 14, LR 5.2 |
| E-SYN-000 | a `cases` table without `as name` | add `as row` and use `row.field` | LR 14, LR 3.2 |
| E-REF-001 | a row literal outside the refinement of the position its field reaches | fix the row, or widen the parameter's type | LR 14, LR 3.5 |
| E-TST-003 | a snapshot assertion in a `cases` body, a `property` or `examples`; an invalid snapshot name; a name repeated in a module | compare rows with `==`; use an ordinary `test`; rename | LR 14 |
| E-TYP-040 | `expect … matches snapshot` of a value that is not a `String`, `List[String]` or `Displayable` | snapshot the text you mean: interpolate the fields, or call the function | LR 14 |
| E-TST-002 | a test capability parameter that is duplicated, unsupported (`Process`, `RawSql`, `SecretAccess`, `Supervisor`) or not a capability | name each supported capability once, with no mode or default; build data in the body | LR 14 |
| E-TYP-120 | a test-only import (from `tests/`) used in program code | use it only in `test`, `property` and `examples` bodies, or move the helper into `src/` | LR 14, LR 4.3 |
| E-NAM-008 | warning: a `.ft` file outside `src/` and `tests/` is ignored | move it into `src/` (program code) or `tests/` (tests) | LR 4.2 |
| E-NAM-011 | `tests/` and `src/tests/` both exist, or a test-only module path is also an ordinary module | keep one: move the files into `tests/` and rename the ordinary `tests` module | LR 4.2 |
| E-OBL-001 | a fallible call left unconsumed outside a test body, or in a lambda written in one (its body is its own function); in the body itself `or fail` is implied | `or fail`, or, to expect the failure, a `catch e` block that inspects `e` with `expect` and ends `recover v` (one statement per line) | LR 14, LR 10.1 |

## Correction patterns

### E-TYP-010: `expect` of a non-`Bool` (LR 14, LR 5.2)

```fortis
// reject: E-TYP-010
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" {
  expect double(2)           // reject: E-TYP-010
}
```

```fortis
// accept
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" {
  expect double(2) == 4
}
```

### E-SYN-000: rows not bound with `as` (LR 14, LR 3.2)

```fortis
// reject: E-SYN-000
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" cases {
  "one": { n: 1, expected: 2 }
} {                                   // reject: E-SYN-000
  expect double(n) == expected
}
```

```fortis
// accept
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" cases {
  "one": { n: 1, expected: 2 }
  "ten": { n: 10, expected: 20 }
} as row {
  expect double(row.n) == row.expected
}
```

### E-REF-001: a row outside the parameter's refinement (LR 14, LR 3.5)

```fortis
// reject: E-REF-001
pure func percent(part: Int<0..100>) Int => part

test "percent" cases {
  "low":      { part: 0, expected: 0 }
  "too high": { part: 150, expected: 150 }     // reject: E-REF-001
} as row {
  expect percent(row.part) == row.expected
}
```

```fortis
// accept
pure func percent(part: Int<0..100>) Int => part

test "percent" cases {
  "low":  { part: 0, expected: 0 }
  "high": { part: 100, expected: 100 }
} as row {
  expect percent(row.part) == row.expected
}
```

### E-OBL-001: an outcome dropped outside a test (LR 10.1, LR 14)

In a test or property body `or fail` is implied after a call of a fallible function (LANG-14-03, X-345). Outside
tests it is not: an outcome nothing consumes is dropped.

```fortis
// reject: E-OBL-001
export error Empty {
  code: "cart.empty"
}

pure try func average(total: Int<0..100000>, count: Int<0..1000>) Int {
  if count == 0 {
    fail Empty()
  }
  return total / count
}

func touch() {
  average(10, 0)             // reject: E-OBL-001
}
```

```fortis
// accept
export error Empty {
  code: "cart.empty"
}

pure try func average(total: Int<0..100000>, count: Int<0..1000>) Int {
  if count == 0 {
    fail Empty()
  }
  return total / count
}

test "empty" {
  let r = average(10, 0) catch e {
    expect e.code == "cart.empty"
    recover -1
  }
  expect r == -1
  expect average(10, 5) == 2
}
```

## Patterns

Property over a refined domain (LR 14):

```fortis
// accept
pure func clampTo(n: Int<0..1000>, high: Int<0..1000>) Int {
  if n > high {
    return high
  }
  return n
}

property "clamp never exceeds the bound" forall (n: Int<0..1000>, high: Int<0..1000>) {
  expect clampTo(n, high) <= high
}
```

- Replay a failing property: run the `replay` command of its `property-failure` record (`--test`, `--seed`,
  `--case`) with `fortisc test` (X-131).
- Never change an expected value, remove an `expect` or weaken a property to make a test pass.

## `expect` belongs in the test (LR 14)

```fortis
// reject: E-TYP-120
pure func double(n: Int<0..100>) Int {
  expect n >= 0                     // reject: E-TYP-120
  return n * 2
}
```

```fortis
// accept
pure func double(n: Int<0..100>) Int => n * 2
test "double a non-negative input" {
  expect double(3) == 6
}
```

## Unsupported property domain

`E-TST-001` means automatic generation cannot construct that domain (LR 14, X-765). Supply values through the
program's checked constructor in a `cases` table, or use a supported constructible parameter type. Do not expose
private fields or remove an invariant to make generation work. See [the protocol](../../reference/testing-protocol.md)
for the bounds, record format and replay options (LR 14, X-766, X-767).

```fortis
// reject: E-TST-001
property "a function is not random data" forall (f: fn(Int) Int) { // reject: E-TST-001
  expect true
}
```

```fortis
// accept
property "an integer domain" forall (n: Int<0..10>) {
  expect n >= 0
}
```

## Attached tests and expected conversions

An `examples` block immediately after a declaration keeps its checked documentation beside the code. It contains
named tests or properties, including tables. The runner compiles them only for tests, and `fortis view` and the
library reference show them with their declaration. There is no implicit receiver, call or argument: setup makes
any value it needs (LR 14, X-770).

```fortis
// accept
error BadDrink {
  code: "drinks.bad"
}

class Drink {
  export size: Int
  try convert from StringView(text) {
    if text == "small" {
      return Drink(size: 1)
    }
    fail BadDrink()
  }
}
examples {
  test "a small drink" {
    let drink = "small" as Drink
    expect drink.size == 1
  }
  test "unknown drinks fail" cases {
    "empty": { line: "" }
    "unknown": { line: "large" }
  } as row {
    expect row.line as Drink fails BadDrink
  }
}
```

A fallible conversion in a test fails that test if it fails unexpectedly. `expect … fails` consumes its outcome
before that implied propagation, and the optional error name is resolved as a declaration (LR 14, X-771, X-772).
A success containing a linear value needs an explicit `match`, so the assertion cannot drop an obligation
(`E-TYP-040`, LR 14). Examples have their enclosing module's visibility; a method's examples do not inherit
`self`, parameters or generic type parameters (LR 14).

## Capability parameters

`E-TST-002` means the parameter list is not one the runner can fill (LR 14, X-817). Name each supported capability
once and do not wrap it. For anything else, build the data in the body.

```fortis
// reject: E-TST-002
import fortis.host { Clock }

test "two clocks" (a: Clock, b: Clock) {      // reject: E-TST-002
  expect true
}
```

```fortis
// accept
import fortis.host { Clock, Console }

test "one clock, one console" (clock: Clock, console: Console) {
  console.print("tick")
  expect console.printed() == List.of("tick")
  expect clock.now() == Timestamp.epoch()
}
```

`console.printed()` outside a test is `E-TYP-120`, like `expect` (LR 14):

```fortis
// reject: E-TYP-120
import fortis.host { Console }

func lines(console: Console) List[String] {
  return console.printed()                    // reject: E-TYP-120
}
```

Do not read the clock or random numbers from the real host in a test to avoid a parameter: `Host.capabilities()`
stays `E-EFF-010` there (LR 14, LR 11.6). Ask for the capability.

## Snapshot tests

`expect value matches snapshot "name"` compares the value's text with a file the runner keeps (LR 14, X-858 to
X-861): `tests/snapshots/MODULE.NAME.txt` in a package, `snapshots/STEM.NAME.txt` beside a single file. The text is
a `String` itself, a `List[String]`'s lines joined by `\n`, or a `Displayable` value's display text. Evidence of a
failure: `actual` (`no snapshot NAME; run ...` or `the text differs from snapshot NAME`), `expected` (`snapshot
NAME`), `snapshot` (the file), `diff` (`-N: line` from the snapshot, `+N: line` from the value, at most 50), `line`,
`column`. Never edit a snapshot file to make a test pass without reading the diff; run `--update-snapshots` only
when the new text is the intended one.

```yaml
# file: agent.report/project.yaml
schema: fortis.project/v1
name: agent.report
version: 1.0.0
exports: [report]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: agent.report/src/report.ft
export class Total derive Displayable {
  export order: Int
  export pennies: Int
}

test "a total" {
  expect Total(order: 7, pennies: 250) matches snapshot "total"
}
```

```text
# file: agent.report/tests/snapshots/report.total.txt
Total(order: 7, pennies: 250)
```

`E-TST-003` in a table: every row would compare its text with one file. Compare each row with `==` instead (LR 14):

```fortis
// reject: E-TST-003
func label(n: Int<0..9>) String => "item ${n}"

test "labels" cases {
  "one": { n: 1 }
  "two": { n: 2 }
} as row {
  expect label(row.n) matches snapshot "label"     // reject: E-TST-003
}
```

```fortis
// accept
func label(n: Int<0..9>) String => "item ${n}"

test "labels" cases {
  "one": { n: 1, text: "item 1" }
  "two": { n: 2, text: "item 2" }
} as row {
  expect label(row.n) == row.text
}
```

`E-TYP-040`: the value has no text (a function value). Compare what it gives (LR 14):

```fortis
// reject: E-TYP-040
func answer() Int => 42

test "the answer" {
  expect answer matches snapshot "answer"     // reject: E-TYP-040
}
```

```fortis
// accept
func answer() Int => 42

test "the answer" {
  expect answer() == 42
}
```

## Test-only modules

A helper used by tests belongs in `tests/`, not in `src/` behind an export that only tests use. A program module
that calls it is `E-TYP-120` at the call. Move the use into a test, or move the helper into `src/` if the program
needs it (LR 4.3, X-816):

```yaml
# file: agent.cartbad/project.yaml
schema: fortis.project/v1
name: agent.cartbad
version: 1.0.0
exports: [cart]
dependencies:
  fortis: "1.0"
```

```fortis
// reject: E-TYP-120
// file: agent.cartbad/src/cart.ft
import agent.cartbad.tests.fixtures { sampleLines }

export func sampleTotal() Int => sampleLines().count()     // reject: E-TYP-120
```

```fortis
// reject: E-TYP-120
// file: agent.cartbad/tests/fixtures.ft
export func sampleLines() List[Int] {
  return List.of(250, 300)
}
```

```yaml
# file: agent.cart/project.yaml
schema: fortis.project/v1
name: agent.cart
version: 1.0.0
exports: [cart]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: agent.cart/src/cart.ft
import agent.cart.tests.fixtures { sampleLines }

export func sampleTotal(lines: List[Int]) Int => lines.count()

test "the sample has two lines" {
  expect sampleTotal(sampleLines()) == 2
}
```

```fortis
// accept
// file: agent.cart/tests/fixtures.ft
export func sampleLines() List[Int] {
  return List.of(250, 300)
}
```

```fortis
// accept
// file: agent.cart/tests/cart.ft
import agent.cart.cart { sampleTotal }
import agent.cart.tests.fixtures { sampleLines }

test "black-box: the sample has two lines" {
  expect sampleTotal(sampleLines()) == 2
}
```

`fortis test agent.cart` runs the tests of `src/` and `tests/`; `fortis run` and `fortis build` leave `tests/` out.
Test modules see exported names only; a private name is refused as in any import. They cannot be imported from another
package, and a test helper is still not a place for `expect` (`E-TYP-120`, LR 14).
