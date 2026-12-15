# Tests

<!-- covers: LR 14 -->
*Human mode. Agent mode: [Test declarations, by rule](../agent/14-tests.md). Source of truth: LR 14.*

> v0.2 adds attached examples, expected failures, capabilities as test parameters and separate test modules in a
> package's `tests/` folder to the shared property runner (LR 14).

Tests in Fortis are declarations, part of the core grammar, written in the same module as the code they test.
Every package can be tested without any kit, and the same runner handles example tests, tables, properties and
fuzzing (LR 14). Test declarations are compiled only in test builds, so they cost a production binary nothing,
and they may import modules meant only for tests (LR 14).

`expect` is test code only: a `test` or `property` body, its `cases` body, or a lambda written there.
A function, method, deferred block or lambda outside a test cannot contain it (`E-TYP-120`, LANG-14-04,
LR 14). A test-only module does not widen this rule: a helper in `tests/` cannot contain `expect` either.

## A first test

A `test` has a name and a body. The body behaves like the body of a `try` function, and a failure that escapes
it fails the test; a call that can fail needs no `or fail` there, because its failure fails the test anyway
([`or fail` is implied](#or-fail-is-implied), LR 14). `expect condition` checks a `Bool`, records what it
compared, and fails the test when the condition is false (LR 14).

```fortis
// accept
export error Negative {
  code: "demo.negative"
}

pure try func root(n: Int<-10000..10000>) Int {
  if n < 0 {
    fail Negative()
  }
  let mut r: Int<0..101> = 0
  while r < 100 && (r + 1) * (r + 1) <= n {
    r = r + 1
  }
  return r
}

test "square roots round down" {
  expect root(16) == 4
  expect root(17) == 4
  let zero = root(0)
  expect zero == 0
}
```

`expect condition` takes a `Bool`, the same rule as an `if` condition (LR 14, LR 5.2):

```fortis
// reject: E-TYP-010
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" {
  expect double(2)           // reject: E-TYP-010
}
```

The record an `expect` writes carries the actual and the expected value, so a failing test says what it saw
instead of only "assertion failed" (LR 14).

## Expecting a failure

Write `expect expression fails`, optionally followed by an error name: `expect average(10, 0) fails Empty`.
It evaluates the expression once and consumes the outcome. Success or a different error fails the test;
a non-fallible expression is rejected with `E-TYP-040` (LR 14, X-771). The older `catch` form stays accepted
when the test needs to inspect the payload or do more work (LR 10.4):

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

test "an empty cart has no average" {
  let result = average(10, 0) catch e {
    expect e.code == "cart.empty"
    recover -1
  }
  expect result == -1
}

test "a full cart averages" {
  expect average(10, 4) == 2
}
```

To check a failure's payload as well as its code, match the failure inside the `catch` block through a read loan
(`match e`, not `match move e`): that is inspection only, so it consumes nothing, and the block still ends in
`recover` (LR 10.5, LR 10.4):

```fortis
// accept
export error NotEven {
  code: "demo.not_even"
  payload { value: Int }
}

pure try func half(n: Int<0..1000>) Int {
  if n % 2 == 1 {
    fail NotEven(value: n)
  }
  return n / 2
}

test "an odd number is refused with its value" {
  let r = half(7) catch e {
    expect e.code == "demo.not_even"
    match e {
      is NotEven(value: v) => {
        expect v == 7
      }
      otherwise(other) => {
        expect false
      }
    }
    recover -1
  }
  expect r == -1
}
```

## Examples beside a declaration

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

## Tables

When one check runs over many inputs, write the inputs as a table. `cases { … }` holds named rows, and `as row`
binds each row explicitly to the name you choose; nothing else enters scope (LR 14).

```fortis
// accept
pure func grade(score: Int<0..100>) StringView from static {
  if score >= 70 {
    return "distinction"
  }
  if score >= 40 {
    return "pass"
  }
  return "fail"
}

test "grade boundaries" cases {
  "zero":            { score: 0, expected: "fail" }
  "just below pass": { score: 39, expected: "fail" }
  "pass":            { score: 40, expected: "pass" }
  "distinction":     { score: 70, expected: "distinction" }
  "top":             { score: 100, expected: "distinction" }
} as row {
  expect grade(row.score) == row.expected
}
```

Each row is its own case with its own result, so one wrong row does not hide the others. The type of `row` is
inferred from how the body uses its fields, and then every row is checked against it at compile time (LR 14).
Because `row.score` is passed to an `Int<0..100>` parameter, a row with `score: 150` is checked exactly as the
literal `150` would be there, and rejected as out of range (`E-REF-001`, LR 14, LR 3.5):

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

The binding is required: a table without `as name` is not a sentence of the grammar (`E-SYN-000`, LR 14, LR 3.2),
because a test whose body used `score` with no visible declaration would be one more thing a reader has to guess.

```fortis
// reject: E-SYN-000
pure func double(n: Int<0..1000>) Int => n * 2

test "doubling" cases {
  "one": { n: 1, expected: 2 }
} {                                   // reject: E-SYN-000
  expect double(n) == expected
}
```

## Properties

A property states something that must hold for every input of a type. The runner draws the inputs from the
parameter types, refinements included, so `Int<0..1000>` only ever produces values in that range (LR 14):

```fortis
// accept
pure func clampTo(n: Int<0..1000>, high: Int<0..1000>) Int {
  if n > high {
    return high
  }
  return n
}

property "clamping never exceeds the bound" forall (n: Int<0..1000>, high: Int<0..1000>) {
  expect clampTo(n, high) <= high
}

property "reversing twice is the identity" forall (items: List[Int<0..100>]) {
  expect items.reversed().reversed() == items
}
```

When a property fails, the runner reduces the input within its type and refinements, keeping the same failure
site or failure code. It reports the original and reduced inputs, the seed, a replay command and whether the
shrink budget ended. A completed search finds a local minimum under the available shrink steps, not necessarily
the smallest possible counterexample (LR 14, X-766).

### Properties over your own types

The parameter can be a domain type from the program. Here the runner constructs orders, choosing a size and
a quantity that satisfies the field's refinement (LR 14, LR 6.3):

```fortis
// accept
enum Size { Small
  Large }
class Order {
  export size: Size
  export quantity: Int<1..20>
}

property "an order has a positive bounded quantity" forall (order: Order) {
  expect order.quantity >= 1
  expect order.quantity * 350 <= 7000
}
```

Generation also constructs tuples, records, enum payloads, newtypes and concrete generic instances, including
nested collections and recursive data with a terminating constructor. It respects constructor visibility;
it cannot bypass private fields or a validation function. Put explicitly constructed values in a `cases`
table when a type needs a private construction path (LR 14, X-765).

Authority, loans, live tasks, linear resources, interfaces and function values are not random data domains.
`BigInt` and `Instant` are also unsupported. An unsupported domain, or one with no value within the bounds,
is `E-TST-001` before execution. The bounds are nominal depth 8, length 4096 and 8192 input nodes in total,
including text scalars and bytes (LR 14, X-765).

The default is 100 cases. All three runners use the same versioned seed-to-input protocol. A saved failure
contains the parameter domains and typed inputs, so `--replay FILE` works in a clean checkout without the old
build or fuzz corpus. Invalid replay data is rejected before the property runs. `--shrink-budget N` bounds
reduction attempts; `budget_ended` tells you when the search stopped early (LR 14, X-766, X-767).

## Fuzzing

`fortis test --fuzz`, `fortisc test --fuzz` and native tests share typed generation, mutation, shrinking and replay.
The interpreter and VM record the branches they cover; coverage is labelled by backend. The runner mutates inputs from a corpus,
keeps any input that reaches a new branch, and saves the corpus beside the package so the next run starts from it
(LR 14, X-131). There is no separate fuzz declaration; the keyword `fuzz` stays reserved (X-131).

## Capabilities in tests

A test that needs the clock, the console or the file system names it after the title, the way `main` receives
its capabilities. The runner supplies each one, so the test needs no setup and touches nothing real
(LR 14, R25, X-817):

```fortis
// accept
import fortis.host { Console, Clock, Random, Environment }

func greet(console: Console, name: StringView) {
  console.print("hello ${name}")
}

test "greets by name" (console: Console) {
  greet(console, "Ann")
  expect console.printed() == List.of("hello Ann")
}

test "the clock starts at the epoch and sleeps instantly" (clock: Clock) {
  expect clock.now() == Timestamp.epoch()
  await clock.sleep(Duration.seconds(2))
  expect clock.elapsedSince(Timestamp.epoch()).nanoseconds() == 2000000000
}

test "random repeats for the same seed" (random: Random, env: Environment) {
  let a = random.seeded(42)
  let b = random.seeded(42)
  expect a.below(1000000) == b.below(1000000)
  expect env.get("PATH") == null
}
```

What each capability is in a test:

| Parameter | What the runner gives the test |
|---|---|
| `Clock` | a clock at the Unix epoch. `await clock.sleep(d)` moves it forward by `d` at once, with no waiting. |
| `Random` | numbers from the test's seed. `--seed S` repeats them; a failed result records the seed. |
| `Console` | a console that records lines instead of printing. `console.printed()` returns them so far, as a list. |
| `Environment` | an empty environment: every `get` finds nothing, except a variable the run names with `--env NAME` (`fortis test --env APP__DATABASE_URL`), which it returns as a secret (X-1407). |
| `FileSystem` | an empty folder of its own, confined to that folder, removed when the test ends, also after a failure. |
| `Network` | loopback only: `resolve` finds `localhost` and nothing else, and an application the test starts with it listens on `127.0.0.1` only (X-932). |

`console.printed()` is test code, like `expect`: anywhere else it is `E-TYP-120` (LR 14). A failed test result keeps the
printed lines, so the report shows what the code said before it failed.

Every test, and every row of a table, starts with fresh capabilities, so one row cannot leave state for the next.
The same list works before `cases` and inside `examples`. Each capability type is named once. Properties do not
take capability parameters. `Process`, `RawSql`, `SecretAccess` and `Supervisor` are not
available in tests, and naming one, or naming a type twice, is `E-TST-002` before anything runs (LR 14):

```fortis
// reject: E-TST-002
import fortis.host { Clock }

test "two clocks" (a: Clock, b: Clock) {      // reject: E-TST-002
  expect true
}
```

## Snapshot tests

Some output is too long to write into a test: a report, a page of text, a list of lines. A snapshot test keeps the
expected text in a file and compares the value with it (LR 14, R31):

```yaml
# file: guide.report/project.yaml
schema: fortis.project/v1
name: guide.report
version: 1.0.0
exports: [report]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.report/src/report.ft
import fortis.host { Console }

export func printSummary(totals: List[Int], console: Console) {
  for total in totals {
    console.print("order total ${total}")
  }
}

test "summary report" (console: Console) {
  let totals: List[Int] = List.of(12, 30)
  printSummary(totals, console)
  expect console.printed() matches snapshot "summary"
}
```

```text
# file: guide.report/tests/snapshots/report.summary.txt
order total 12
order total 30
```

`expect value matches snapshot "name"` compares a `String`, the lines of a `List[String]` (joined with line breaks,
as above) or the display text of any `Displayable` value. A package keeps its snapshots in `tests/snapshots/`, one
file per name, prefixed with the module's name: this is `tests/snapshots/report.summary.txt`, so two modules can
both have a `"summary"`. A single file keeps them in `snapshots/` beside it, prefixed with the file's name:
`orders.ft`'s `"summary"` is `snapshots/orders.summary.txt`. The files are plain text you review and commit with
the code.

The first run has no file, and the test fails with `no snapshot summary; run fortis test --update-snapshots`. A
test never writes a snapshot by itself. Run it with `--update-snapshots` once you are happy with the output: every
snapshot assertion then writes its value to its file, and passes. When the output changes later, the test fails
and its evidence lists the lines that differ, `-2: order total 31` for a line of the snapshot that the value no
longer has and `+2: order total 30` for the new line, so you see the change before you accept it. The same flag
works on `fortis test`, `fortisc test` and `fortisc native --tests`.

The name is a plain word of letters, digits, `-`, `_` and `.`, and each name appears once in a module. A table
or a property would compare every row or input with the one file, so a snapshot is refused there, as it is in
attached `examples`; compare each row with `==` instead (`E-TST-003`, LR 14):

```fortis
// reject: E-TST-003
test "labels" cases {
  "one": { n: 1 }
  "two": { n: 2 }
} as row {
  expect "item ${row.n}" matches snapshot "label"     // reject: E-TST-003
}
```

## Tests in their own files

In-file tests sit beside the code and see its private names. When a test only needs the exported API, put it in
the package's `tests/` folder, next to `src/`. A file there is a test-only module: in the package `guide.cart`,
`tests/cart.ft` is `guide.cart.tests.cart`. It imports exported names with an ordinary `import` and cannot see
private ones. The folder can hold fixtures that several test modules share (LR 4.2, R24, X-815, X-816):

```yaml
# file: guide.cart/project.yaml
schema: fortis.project/v1
name: guide.cart
version: 1.0.0
exports: [cart]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.cart/src/cart.ft
import guide.cart.tests.fixtures { sampleLines }

export class Line {
  export item: String
  export pennies: Int<0..100000>
}

export pure func total(lines: List[Line]) Int {
  let mut sum = 0
  for line in lines {
    sum = Int.saturatingAdd(sum, line.pennies)
  }
  return sum
}

test "the sample basket" {
  expect total(sampleLines()) == 550
}
```

```fortis
// accept
// file: guide.cart/tests/fixtures.ft
import guide.cart.cart { Line }

export func sampleLines() List[Line] {
  return List.of(Line(item: "tea", pennies: 250), Line(item: "cake", pennies: 300))
}
```

```fortis
// accept
// file: guide.cart/tests/cart.ft
import guide.cart.cart { Line, total }
import guide.cart.tests.fixtures { sampleLines }

test "an empty basket costs nothing" {
  let none: List[Line] = List.of()
  expect total(none) == 0
}

test "the sample basket adds up" {
  expect total(sampleLines()) == 550
}
```

`src/cart.ft` imports the fixtures for its own in-file test, which is allowed. Its program code may not use
them, and the check names the use. In a package that imports `sampleLines` into a function the program runs:

```yaml
# file: guide.cartbad/project.yaml
schema: fortis.project/v1
name: guide.cartbad
version: 1.0.0
exports: [cart]
dependencies:
  fortis: "1.0"
```

```fortis
// reject: E-TYP-120
// file: guide.cartbad/src/cart.ft
import guide.cartbad.tests.fixtures { sampleLines }

export func sampleTotal() Int => sampleLines().count()     // reject: E-TYP-120
```

```fortis
// reject: E-TYP-120
// file: guide.cartbad/tests/fixtures.ft
export func sampleLines() List[Int] {
  return List.of(250, 300)
}
```

How the commands treat the folder:

- `fortis check`, `fortis fmt` and `fortis view` on the package include `tests/`.
- `fortis test PKG` and `fortisc test PKG` run the tests of the package itself, in `src/` and `tests/`. They do
  not run the tests of its dependencies. Naming one file under `tests/` runs that module's tests.
- `fortis run` and `fortis build` leave out every test-only module, and the built program does not depend on
  them. Test-only modules cannot be imported from another package, even when listed in `exports:`.
- A package cannot have both `tests/` and `src/tests/` (`E-NAM-011`, LR 4.2). A `.ft` file outside `src/` and `tests/` is
  ignored, and each one gets an `E-NAM-008` warning (LR 4.2): move it into one of them.
- A test module's imports count as used when a test uses them (`E-NAM-007` otherwise, LR 4.3).

## Running tests

Each backend has a command (LR 14 names the runner):

| Command | Runs the tests on | Notes |
|---|---|---|
| `fortis test FILE` or `fortis test DIR` | the definitional interpreter | the shared selection, generation, shrinking and replay options |
| `fortisc test FILE` or `fortisc test DIR` | the development VM | the full runner: `--test NAME`, `--case NAME`, `--seed S`, `--fuzz`, `--replay FILE`, `--cases N` |
| `fortisc native FILE --tests` | native code | builds the tests into an executable and runs it |

While you iterate, use `fortisc test` for the development VM, and check the same suite with the interpreter
and native runner before shipping (LR 14).

Every positive example in this guide with tests is checked and run on all three backends (LR 14).
All three runners accept `--test NAME`, `--case NAME`, `--seed S`, `--cases N`, `--shrink-budget N`,
`--replay FILE` and `--fuzz`. The interpreter supports selection, shrinking and replay since stream T1
(X-765 to X-767). Copy the printed replay command to repeat the selected failure, or pass its saved record
to `--replay`; a seed, case index and typed inputs mean the same thing on every backend.

A test that never ends is still reported. Each case may take 5,000,000 steps, where a step is a call of a
function, method, lambda or cleanup of your program or a pass of one of its loops; the standard library's own work
is not counted, and neither is your own `equals` or `compare` when an operator or a `Set`, `Map` or sort calls it
for you (a call you write as `a.equals(b)` is). Every runner counts the same way, so a test that runs out does so
on all three, with the error `hang: execution budget exhausted` (LR 14, X-870, X-871). Its cleanups still run as
it ends, all of them together within an allowance of their own of 5,000,000 steps, and each `equals` or `compare`
an operator or a container calls for you has a ceiling of 5,000,000 steps too (or your whole `FORTIS_TEST_STEPS`
allowance when that is less, X-873). Such an `equals` that never ends is reported as the same hang; a cleanup that
never ends after its test failed or ran out, or that calls a function that never ends, is cut short, along with the
test's remaining cleanups, and the test keeps its result. The tests after it still run, on all three runners alike
(X-874). Two limits: a table row's own expressions are worked out before
its case starts and outside the budget, so keep rows to plain values (X-872); and `fortis test` (the interpreter)
is far slower than `fortisc test` to use up 5,000,000 steps, minutes for a test that never ends, so for a suite
that may hang prefer `fortisc test` in CI.

## Coverage

Add `--coverage` to see what your tests reach. These tests try a small order and a large one, but never an order
over the limit:

```yaml
# file: guide.orders/project.yaml
schema: fortis.project/v1
name: guide.orders
version: 1.0.0
exports: [discount]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.orders/src/discount.ft
export error TooMany {
  code: "shop.too_many"
}

export try func discount(count: Int) Int fails TooMany {
  if count > 100 {
    fail TooMany()
  }
  if count >= 10 {
    return 10
  }
  return 0
}

test "a small order has no discount" {
  expect discount(3) == 0
}

test "a large order gets ten percent" {
  expect discount(12) == 10
}
```

```sh
fortis test guide.orders --coverage
```

```text
PASS a small order has no discount
PASS a large order gets ten percent
discount: 2 passed, 0 failed
2 passed, 0 failed
guide.orders.discount lines 4/5  80%   branches 3/4   failures 0/1
  uncovered: src/discount.ft:7
  never failed: discount fails TooMany
total                lines 4/5  80%   branches 3/4   failures 0/1
```

The report has one line per module and a total. Line 7, `fail TooMany()`, never ran (line 7 of `src/discount.ft`, which begins at `export error`: the two `//` lines above the listing are not part of the file); the first `if` never took
its true branch; and `TooMany` never escaped `discount`. A test such as `expect discount(500) fails TooMany`
covers all three. What is counted (LR 14, Programme 8.1, R26, X-819, X-820):

- **Lines**: each line of program code where a statement or expression starts. Comments, signatures and type
  declarations do not count. A function no test calls stays in the total.
- **Branches**: both outcomes of each `if`, also when it has no `else`; each `match` arm and the false outcome of
  each `when` guard; each side of `??`, `or fail` and `or recover`; and whether a `catch` handler runs. Loops,
  `&&` and `||` add none.
- **Failures**: each error in a function's written `fails` list counts once. It is covered only when it escapes
  the function to its caller; a failure the function handles itself does not count. A function without a
  written `fails` list adds nothing.
- **Left out**: the tests themselves, properties, `examples` blocks, test-only modules in `tests/` and the
  standard library. The program code that tests, property cases and fuzz inputs reach does count.

In CI, set a minimum and write an lcov file for your editor or coverage service:

```sh
fortis test guide.orders --coverage-min 90 --coverage-out cover.lcov
```

The run prints the same report, writes `cover.lcov` and exits with status 1, because 80% of the lines is below 90%.
The comparison uses the exact ratio, not the rounded percentage, and a package with no executable lines is at
100%. Either option turns coverage on. `--format json` writes one `coverage` record per module and one for the
total. `fortisc test` gives the same report on the development VM. Native code does not measure coverage:
`fortisc native --tests` refuses these options and names the two commands that measure it.

## Mutation testing

<!-- no-citation: the toolchain's mutation testing command (R29), not a language rule -->

Coverage tells you which lines your tests run. Mutation testing tells you whether the tests would notice if
those lines were wrong. `--mutants` changes the program one small step at a time: one operator, one constant,
or one call statement removed. Each changed program, a *mutant*, is checked and tested on a private copy of
the package. A mutant is *killed* when a test fails. It *survives* when every test still passes, which points
at a check your tests do not make (R29, X-852). On the `guide.orders` package above:

```sh
fortis test --mutants guide.orders
```

```text
6 mutants, 2 killed, 4 survived (33.3%)
survived: src/discount.ft:6  `count > 100` -> `count >= 100`
          no test fails; add a case with count 100
survived: src/discount.ft:6  `100` -> `101`
survived: src/discount.ft:9  `count >= 10` -> `count > 10`
          no test fails; add a case with count 10
survived: src/discount.ft:9  `10` -> `11`
```

No test orders exactly 10 or exactly 100, so either boundary can move by one and both tests still pass. The
hint names the case that tells the two programs apart: `expect discount(10) == 10` kills both mutants on line 9.
Changing `return 10` or `return 0` is noticed, so those two mutants are killed and not listed.

What changes, one mutant at a time (X-852):

| Operator | The change |
|---|---|
| `relational-boundary` | `<` becomes `<=`, `<=` becomes `<`, `>` becomes `>=`, `>=` becomes `>` |
| `equality` | `==` becomes `!=`, and `!=` becomes `==` |
| `arithmetic` | a binary `+` becomes `-`, and `-` becomes `+` |
| `boolean` | `&&` becomes `\|\|`, and `\|\|` becomes `&&` |
| `negation` | a prefix `!` is removed |
| `integer-constant` | an integer literal `n` becomes `n + 1` |
| `boolean-constant` | `true` becomes `false`, and `false` becomes `true` |
| `statement-removal` | a call whose result is discarded (`f(x)`, `await f(x)`, `discard f(x)`) or a `report e` is removed |

Only program code changes, the code coverage counts: the bodies of functions, methods, lambdas and cleanups.
Tests, properties, `examples` blocks, the test-only modules in `tests/`, constants, types and refinements,
patterns, parameter defaults and the expressions in a string's `${...}` are never changed.

Each mutant gets one verdict (X-854):

- **killed**: a test failed or ended in an error. A mutant's whole run may take twice the steps the unchanged
  run took, plus 10,000 (a step is a call of your code or a pass of one of its loops; X-870). A mutant that loops
  forever, or does far more counted work than your program, uses them up, which is an error, so it is killed too,
  by the same count on every runner. The work the count leaves out, inside an `equals` or `compare` an operator or
  a container calls for you and in the cleanups of a test that has ended, has a ceiling of its own: twice the
  largest such stretch the unchanged run took, plus 10,000 (at most 5,000,000). A mutant that only does your
  program's own work there survives, and one that never ends there runs out of that ceiling quickly and is killed
  by the count, the same on every runner (X-873, X-879).
- **survived**: every test passed. The report lists each survivor, with a hint where the operator gives one.
- **no coverage**: no test runs the mutant's line, so it is not run. The command measures coverage once, on the
  unchanged program, before any mutant runs. The report lists these lines after `no coverage:`.
- **stillborn**: the checker refuses the mutant, for example `10` -> `11` where the value is an `Int<0..10>`.
  It is discarded: it says nothing about the tests.
- **timed out**: the run took longer than twenty times the unchanged run plus two minutes. It counts as killed.
  The step count above ends a mutant that never finishes long before that, the same on every runner, so the
  clock is only a backstop and a busy machine does not change a verdict (D-1069).

The percentage is the share of mutants that were killed or timed out, of all mutants except the stillborn ones.
Mutants without coverage count against it. If the tests fail before any change, the command says so and exits 1.

In CI, set a minimum and cap the work:

```sh
fortis test --mutants guide.orders --mutants-min 80 --mutants-limit 200
```

`--mutants-min N` exits with status 1 when fewer than N percent of the mutants are killed, comparing the exact
ratio. `--mutants-limit N` runs at most N mutants, spread evenly over the list so every file is still sampled.
Mutants are listed in a fixed order, by file, line, column and operator, and each has a stable id such as
`src/discount.ft:6:12:relational-boundary`. `--format json` writes one `mutant` record per mutant and a final
`mutation-summary` record (X-853). `--test`, `--case`, `--seed` and `--cases` apply to every run;
`--coverage`, `--fuzz`, `--replay` and `--update-snapshots` cannot be combined with `--mutants`. Give one file or one package.

`fortisc test --mutants` lists the same mutants and gives the same verdicts on the development VM, and it is
much faster: each mutant is a full check and test run, so prefer it while you work. The native test runner does
not run mutants in v0.2.

## `or fail` is implied

A test can only react to a failure it did not expect by failing, so in `test` and `property` bodies `or fail` is
implied: a call of a fallible function or a fallible `as` conversion has its success type, and its failure fails the test with its record
(LR 14). So `expect root(16) == 4` checks the root, and fails the test if `root` fails. A call that `or`, `catch`
or `match` consumes keeps its outcome, so expecting a failure is as explicit as ever, and outside tests nothing
changes. Integer arithmetic works the same way: an operation the checker cannot prove safe fails the test if it
overflows, so `expect a * b == c` needs no handler (LR 6.4). Older tests write `expect (root(16) or fail) == 4`;
the explicit form is still accepted, and `fortis fmt` rewrites it.

```fortis
// accept
export error Negative {
  code: "demo.negative"
}

pure try func root(n: Int<-10000..10000>) Int {
  if n < 0 {
    fail Negative()
  }
  let mut r: Int<0..101> = 0
  while r < 100 && (r + 1) * (r + 1) <= n {
    r = r + 1
  }
  return r
}

test "square roots, with or fail implied" {
  expect root(16) == 4
  let zero = root(0)
  expect zero == 0
}
```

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
