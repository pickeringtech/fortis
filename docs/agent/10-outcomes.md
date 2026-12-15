# Outcomes and failures (LR 10)

<!-- covers: LR 10 -->
*Agent mode. Human mode: [Outcomes and failures](../guide/10-outcomes.md). Source of truth: LR 10.*

## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-10-01 | An `Outcome[T]` stays wrapped until consumed by an operation of LR 10.2; its success value is never reachable otherwise. | LR 10.1 |
| LANG-10-02 | Linear obligations survive storage in collections, fields and closures; dropping one is rejected. | LR 10.7 |
| LANG-10-03 | A reported failure is unreachable afterwards; `annotate` keeps exactly one obligation. | LR 10.6 |
| LANG-10-04 | `noalloc try` functions use the bounded failure representation on success and failure paths. | LR 10.3 |
| LANG-10-05 | `recover` without a prior `report` adds the `recovers` effect. | LR 10.4 |
| LANG-10-06 | Defects follow the closed taxonomy and are never catchable. | LR 10.8 |

## Facts

- `try func f(…) T` returns `Outcome[T]`; `return v` = success, `fail f` = failure; the call needs no prefix
  (LR 10.1). Patterns `success(x)`, `failure(f)`; by hand: `Outcome.success(v)`, `Outcome.failure(move f)` for a failure binding `f` (LR 10.1).
- An optional `fails A, B` after the signature result bounds the escaping error identities by subset
  (`E-EFF-060`). Without a clause the checker infers them; `fortis view --decls` shows the set. Unknown
  `Failure` values, foreign boundaries and unconstrained callbacks remain open (LR 8.1, 10.1, 11.3; X-805).
- Core operations list their kinds with `fails`, so their sets are closed (LR 8.1; X-1401): `Int.add`
  `fails NumericOverflow`, `Int.div` `fails NumericDivideByZero, NumericOverflow`, `Int.rem` and an unsigned `div`
  `fails NumericDivideByZero`, `List.at` `fails CollectionIndex`, a map's `add` `fails CollectionDuplicateKey`, `FileSystem.readText` `fails FsOutsideRoot,
  FsNotFound, FsNotAFile, FsInvalidText`, `Money.add` `fails CurrencyMismatch, NumericOverflow`. `fortis view` shows
  each. A checked operator fails as its checked operation (`/` on `Int`: `NumericDivideByZero`, `NumericOverflow`; LR
  6.4), a built-in conversion with its row's kinds (`text as Int`: `ConversionParse`, `ConversionOutOfRange`; text to a
  refined integer adds `RefinementOutOfRange`; LR 6.13), `Failures.aggregate` returns a `FailureAggregate`. Still
  open: decoders (`fromText`, `fromJson`, `decode`), `tryEach`, `tryMap`, `tryFold`, `Outcome.collect`, a kit's
  operation without a bound, a conversion a type declares. A narrowed set keeps old code valid: a catch-all, an `is`
  arm or a `fails` entry for a kind no longer listed stays accepted (LR 4.8).
- Consuming operations, the complete list (LR 10.2):

  | Operation | Effect | Where |
  |---|---|---|
  | `e or fail` | propagate | `try` functions |
  | `e or recover v` | discharge, `v` lazy; adds `recovers` | anywhere |
  | `e catch n { … }` | block ends in `recover v`, `return`, `fail` or a `Never` call | anywhere |
  | `match e { success(x) => …, failure(f) => … }` | the `failure` arm consumes `f` | anywhere |
  | `report f` / `report f as r` | consume; `r: Report` receipt | `io` allowed (not `pure`) |
  | move to `owned Outcome[T]` / `owned Failure`, store in linear container or field | transfer | anywhere |
  | `fail f` (`f: Failure`) | propagate | `try` functions |

- No bare `or value`, no `?`, no call-site `try`, no `unwrap` (LR 10.2). `or` binds loosest: write
  `let v = f() or fail` on its own line (LR 1.1). One method on `Outcome[T]`: `map[U](owned self, f: pure fn(T)
  U) Outcome[U] where U: linear` consumes it, a success maps its value (read loan), a failure passes through with `f` not
  called; the result is handled on the line, and the receiver is a `try` call's result or `move result.map(f)`
  (X-479, LR 10.2).
- Integer arithmetic the checker cannot prove safe, as the left operand of an outcome operator, is a checked
  region handled like a call: `total = total + r or fail`, `value * 10 + d or recover 0` (LR 6.4).
- In `test` and `property` bodies `or fail` is implied after a fallible call nothing else consumes:
  `expect half(4) == 2` (LR 14).
- `Failure`: stable `code` (`StringView from static`), typed payload, origin, optional cause chain; linear, not
  copyable; created in a `pure` function it reads no clock and allocates no identifier; bounded payload (64 bytes
  inline) satisfies `noalloc` (LR 10.3). No constructor of its own: `Failure(…)` is `E-TYP-040`; a failure is made
  by an `error` declaration's constructor (X-1306, D-2015).
- `error Name { … }` with the lines `code: "…"`, optionally `payload { … }` and `message: "…${field}…"`, one per
  line: constructor `Name(…)` producing a `Failure`,
  pattern `is Name(…)`, display template over payload fields only (not rendered in records yet, and `Failure` is
  not `Displayable`: read `e.code` and payloads, X-154, D-57). Constructor calls are accepted wherever `Failure`
  is expected (D-52.1, X-806); payload
  fields trivial or length-bounded `String`/`Bytes` (LR 10.3).
- The library's failures have declared kinds, named from the code in UpperCamel case without the dot: `NumericOverflow`
  (`numeric.overflow`), `CollectionIndex`, `ConversionParse`, `RefinementOutOfRange`, ... in the prelude (no import);
  `FsNotFound`, `NetworkUnreachable`, `PathInvalid`, ... in `fortis.host` (imported). Use them as any error: `is K`,
  `expect e fails K`, a `failures:` key, `fail K()`. A kind binds only the fields every raising operation gives
  (`is CollectionIndex(index: i)`; `NumericOverflow` binds none): another field is `E-NAM-001`. Matched by code with
  the standard package's identity: a program's error with the same code is another identity; a program's own
  declaration of the name shadows the prelude's, `prelude.NumericOverflow` still names it (LR 10.3, 4.3; X-1401).
- `code` is required, first in the braces and stable across versions: logs, HTTP answers and callers match on it. Write
  `module.error_name` in snake case, `orders.too_many` for `TooMany` in module `orders`; the record of a missing code
  (`E-SYN-000`) suggests that one and carries the edit, with `_2` after it where the package declares it already (LR
  10.3, X-1364).
- Convention, not checked: a package keeps the errors it exports in `src/errors.ft` (a large one, one `errors.ft` per
  folder), and a module that fails with one imports it (`import shop.errors { TooMany }`). In a package module whose
  name ends in `errors`, the suggested code leaves that part out and starts with the package's name where nothing is
  left: `shop.too_many` in `src/errors.ft` of package `shop`, `billing.too_many` in `src/billing/errors.ft` (LR 10.3;
  X-1401). Worked example: `examples/apps/ledger/src/errors.ft`.
- Codes are unique per package, `tests/` modules included: a second error with a code is the warning `E-NAM-012`, an empty
  code the warning `E-NAM-013`; neither changes an exit status. Packages may share a code (LR 10.3, X-1364).
- `catch`: `return`/`fail` leave the function; `recover v` is the expression's value; `give` not allowed; covers
  only its left operand; `recover` after the failure was consumed (`report`, `fail`, `move`, `match`) adds
  nothing, otherwise it consumes and adds `recovers` (LR 10.4).
- Failure match: `match move f { is A(x: v) => …, is B as b => { …consume b… }, otherwise(o) => { …consume o… } }`;
  payloads bound by copy; `is` without `as` discharges (adds `recovers`); `otherwise(name)` is required for an open set.
  A closed set needs only its named identities; guards do not cover an identity, and imported kinds can be qualified
  (`is store.Missing`). Existing catch-alls remain accepted (X-806);
  `match f` without `move` inspects only and `f` must still be consumed (LR 10.5).
- `recovers` means a failure was discarded without a report, however completely it was matched: a `match` that
  names every identity of a closed `fails` set, with no catch-all, still adds `recovers` when an arm discharges
  (`is A =>` without `as`). Report the failure instead when anyone needs it (LR 10.5, LR 11.3; X-1430).
- A `pure` function that keeps going past bad input collects its failures, annotated, in a parameter
  `sink: editable List[Failure]`, and the caller reports each once: the one idiom for a pure parser's failures. Plain
  data in their place discharges each failure, so it adds `recovers` up to `main`; use it only where no caller needs
  the failure (LR 10.6, LR 11.3; X-1431).
- `report` is a statement; with the `log` statements, the `io` needing no capability (diagnostic plane only); a
  `pure` function cannot report (LR 10.6, LR 11.6). A failure is recorded with `report e` alone, never logged as
  well; `log.warn(…)` is for what is not a failure, such as a fallback taken (LR 13).
  `annotate(f: owned Failure, note: StringView) Failure`; `Failures.aggregate(list: owned List[Failure]) Failure`
  (LR 10.6).
- A failing `try main`: one report on standard error, exit status 1 (LR 4.6).
- A null test written alone (`x != null`, `x == null`) of a local linear optional consumes it on the path where it is
  null, so `if older != null { move older.abandon() }` consumes `older` on both paths (Q58; LR 6.12).
- Linear containers: `push(move x)` in, `pop()` out as a linear `T?`, `consumeEach(owned self, fn mut(owned T) Void)`
  (in order, no early exit), `clear()` on a linear element type and dropping a collection of that linear element type are
  rejected (`E-OBL-001`, X-522), `count()`/`isEmpty()` borrow;
  `Outcome.collect(move list) Outcome[List[T]]`; a generic function holding `T` linearly declares `T: linear`
  and consumes it, an `editable` parameter holding `T` by value (`editable List[T]`) counting as holding it, at a
  call or as a function value (X-1189; D-1890), and a user generic class or enum is instantiated at a linear argument only with `where T:
  linear` on the corresponding parameter (`E-OBL-003` otherwise; with the bound its owned contents must be
  consumed and dropping the instance is `E-OBL-001`; inference cannot bypass either rule, X-611); its members are
  judged as generic functions are, the owner's `T` counting as their own, at every call, constructor expression and
  function value (`Wiper[Outcome[Int]].wipe(editable xs)`, inferred `Wiper.wipe(editable xs)`; X-1305, D-2010). A consuming
  `for` (`for item in move xs`, LR 5.3) binds each element owned with its obligation. Consume it before body
  end or `continue` (`E-OBL-001`); `_` cannot discard it. The hidden remainder cannot be extracted in v0.1:
  `break`, `return`, outward `give`/`recover` are `E-OBL-001`; `fail`, `or fail`, `await` and `checkpoint` are
  `E-OBL-005`, without an `Abandonable` exemption. Labelled exits respect every loop crossed (LR 5.3, LR 10.7).
- Reading methods borrow items and keep their obligations in the list; `move` does not change their modes.
  Bind a fresh linear owner before borrowing it, then consume it (`E-OBL-001` otherwise). `filter` requires
  Copyable elements; fold accumulators, tryMap results and Outcome.map/collect input payloads must be non-linear
  (`E-OBL-003`); non-failing List.map and Outcome.map may return linear results (LR 10.7, X-621).
- These rules hold after unpacking a bounded generic class, for collection newtypes and user Consumable
  implementations. A ListView never consumes elements. A linear user cursor is `E-OBL-003`: `next()` returning
  null cannot consume it; transfer the contents to a standard collection. `consume`/`next` effects count
  (LR 5.3, LR 11.3, X-622).
- `consumeEach` transfers the item obligation into its owned callback parameter, which must be consumed
  before return; returning stays within traversal. Its callback is repeatable, synchronous and non-failing
  (LR 10.7).
- Defects (contract violation in trusted code, stack exhaustion, out of memory, runtime invariant): native aborts,
  the VM terminates the task; never a `Failure`, never caught, no completion value; observed only as
  `TaskCompletion.Defect` by a supervisor (LR 10.8). Stack exhaustion exactly at the 2,001st live activation in one
  task, `main`'s or a test body's included, on every backend alike; an aspect's hooks are not activations; natively,
  tasks nested inside each other and each deep in recursion share one stack and may stop sooner (LR 10.8).

## A closed failure set (LR 8.1, LR 10.5)

`fails A, B` is a checked upper bound on escaping error identities. A subset is permitted; omitting the clause
infers the set. `fortis view --decls` and the library reference show it. A guarded arm never proves coverage,
and open origins still require `otherwise`. Every path must consume its failure (X-805, X-806).

```fortis
// accept
error Missing {
  code: "stock.missing"
}
error Empty {
  code: "stock.empty"
}
try func reserve(found: Bool) Int fails Missing, Empty {
  if !found { fail Missing() }
  fail Empty()
}
recovers func answer(found: Bool) Int => reserve(found) catch problem {
  recover match move problem {
    is Missing => 1
    is Empty => 2
  }
}
test "closed identities" {
  expect answer(false) == 1
  expect answer(true) == 2
  expect reserve(false) fails Missing
}
```

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-OBL-001 | an outcome (or any linear value) dropped at the end of a statement or block, overwritten or discarded (a never-polled future holding nothing linear and no exclusive loan may be discarded, LR 12.3) | consume it: `or fail`, `or recover v`, `catch`, `match`, `report`, move | LR 10.1 |
| E-TYP-040 | an `Outcome[T]` used where `T` is expected | consume it first: `let v = f() or fail` | LR 10.1 |
| E-OBL-002 | a path through a `catch` block ends without `recover`, `return`, `fail` or a `Never` call | end every path | LR 10.4 |
| E-ERR-001 | `fail` outside a `try` function | declare the function `try` | LR 5.4 |
| E-SYN-000 | an `error` without its `code`, or with the `code` after the payload or the message | apply the record's correction: the suggested `code` first in the braces | LR 10.3 |
| E-NAM-012 | warning: two errors of the package have one `code` | give one of them another | LR 10.3 |
| E-NAM-013 | warning: an empty `code` | apply the record's correction, the suggested code | LR 10.3 |
| E-EFF-060 | escaping identities exceed a written `fails` bound, or remain open | handle the extra failures or widen the bound; remove it if the set must remain open | LR 8.1 |
| E-EFF-001 | a discharged, unreported failure in a function without `recovers` (the record carries a `correction` inserting `recovers `) | write `recovers`, or `report` the failure before `recover` | LR 11.1 |
| E-OWN-020 | a failure used after `report`, `fail` or `move` consumed it | consume it once | LR 7.4 |
| E-OBL-005 | a live linear loop remainder at an unwind or cancellation point (LR 5.3); a linear value live across a cancellation point, unless its type is `Abandonable` (as `Task` is); the future or task being awaited is not live across its own `await` | consume it before the `await`, pass it into the awaited call, or hold an `Abandonable` handle instead | LR 12.4 |
| E-OBL-006 | a `fn`/`fn mut` closure owning a linear value | `fn once` | LR 8.3 |
| E-OBL-007 | `...move` dropping a linear field | destructure and consume it | LR 9.2 |
| E-OBL-003 | a generic function holding its own `T` by value, or a user generic class or enum (X-611), instantiated at a linear type without declaring `T: linear` | declare `where T: linear` and consume the value, or take the `T` by loan only | LR 6.12, 10.7 |

## Correction patterns

### E-OBL-001: dropped outcome (LR 10.1)

```fortis
// reject: E-OBL-001
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure try func check(key: Int) Bool {
  lookup(key)                                  // reject: E-OBL-001
  return true
}

test "check" {
  expect check(1) or fail
}
```

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure try func check(key: Int) Bool {
  let found = lookup(key) or fail
  return found == key
}

test "check" {
  expect check(1)
}
```

### E-TYP-040: an outcome where a value is expected (LR 10.1)

```fortis
// reject: E-TYP-040
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure func double(n: Int) Int => Int.saturatingMul(n, 2)

pure try func twice(key: Int) Int {
  return double(lookup(key))                   // reject: E-TYP-040
}

test "twice" {
  expect twice(2) == 4
}
```

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure func double(n: Int) Int => Int.saturatingMul(n, 2)

pure try func twice(key: Int) Int {
  let v = lookup(key) or fail
  return double(v)
}

test "twice" {
  expect twice(2) == 4
}
```

### E-OBL-002: a `catch` path without an ending (LR 10.4)

The path that falls through also drops `e`: `E-OBL-001` on the same line (LR 10.1).

```fortis
// reject: E-OBL-002, E-OBL-001
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure recovers func safe(key: Int) Int {
  let v = lookup(key) catch e {                // reject: E-OBL-002, E-OBL-001
    if key > 100 {
      recover 0
    }
  }
  return v
}

test "safe" {
  expect safe(1) == 1
}
```

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure recovers func safe(key: Int) Int {
  let v = lookup(key) catch e {
    if key > 100 {
      recover 0
    }
    recover -1
  }
  return v
}

test "safe" {
  expect safe(1) == 1
  expect safe(7) == -1
}
```

### E-EFF-001: a silent discard without `recovers` (LR 10.4, LR 11.1)

```fortis
// reject: E-EFF-001
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure func orZero(key: Int) Int => lookup(key) or recover 0     // reject: E-EFF-001

test "orZero" {
  expect orZero(9) == 0
}
```

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure recovers func orZero(key: Int) Int => lookup(key) or recover 0

test "orZero" {
  expect orZero(9) == 0
  expect orZero(2) == 2
}
```

Alternative when the discard must not be silent: a `catch e` block whose first line is `report e` and whose last
is `recover 0`, which adds no `recovers` but needs `io`, so the function cannot be `pure` (LR 10.4, LR 10.6).

### E-OWN-020: reporting and then propagating (LR 10.6, LR 7.4)

```fortis
// reject: E-OWN-020
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

try func strict(key: Int) Int {
  let v = lookup(key) catch e {
    report e
    fail e                                     // reject: E-OWN-020
  }
  return v
}

test "strict" {
  expect strict(1) == 1
}
```

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

try func strict(key: Int) Int {
  let v = lookup(key) catch e {
    fail annotate(move e, "strict lookup")
  }
  return v
}

test "strict" {
  expect strict(1) == 1
}
```

### Matching failures by kind (LR 10.5)

```fortis
// accept
export error NotANumber {
  code: "parse.not_a_number"
  payload { position: Int }
}

export error Empty {
  code: "parse.empty"
}

pure try func firstDigit(text: StringView) Int<0..9> {
  if text.scalarCount() == 0 {
    fail Empty()
  }
  let s = text.scalarAt(0) or fail
  let d = Scalar.digitValue(s)
  if d == null {
    fail NotANumber(position: 0)
  }
  return d
}

pure try recovers func classify(text: StringView) StringView from static {
  return match firstDigit(text) {
    success(d) => "digit"
    failure(f) => match move f {
      is NotANumber(position: p) => "not a number"
      is Empty => "empty"
      otherwise(other) => fail other
    }
  }
}

test "classify" cases {
  "digit": { text: "7x", expected: "digit" }
  "letter": { text: "x7", expected: "not a number" }
  "empty": { text: "", expected: "empty" }
} as row {
  expect classify(row.text) == row.expected
}
```

### Consuming a list of outcomes (LR 10.7)

```fortis
// accept
export error Missing {
  code: "store.missing"
}

pure try func lookup(key: Int) Int {
  if key > 3 {
    fail Missing()
  }
  return key
}

pure try func sumAll(keys: List[Int]) Int {
  let mut outcomes: List[Outcome[Int]] = List.default()
  for k in keys {
    outcomes.push(lookup(k))
  }
  let values = Outcome.collect(move outcomes) or fail
  let mut total = 0
  for v in values {
    total = Int.saturatingAdd(total, v)
  }
  return total
}

test "sumAll" {
  expect sumAll(List.of(1, 2, 3)) == 6
  let bad = sumAll(List.of(1, 9)) catch e {
    expect e.code == "store.missing"
    recover -1
  }
  expect bad == -1
}
```

## Consuming every loop item

Leaving a consuming loop would drop its unvisited linear elements (LR 5.3, LR 10.7):

```fortis
// reject: E-OBL-001
recovers func stop(items: owned List[Outcome[Int]]) {
  for item in move items {
    discard item or recover 0
    break                                 // reject: E-OBL-001
  }
}
```

Finish the traversal, consuming every item. `continue` is allowed once that iteration's item is consumed:

```fortis
// accept
import fortis.host { Console }

recovers func main(console: Console) {
  let items = List[Outcome[Int]].of(Outcome.success(1), Outcome.success(2))
  for item in move items {
    let n = item or recover 0
    if n == 1 {
      continue
    }
    console.print("${n}")
  }
}
```

```output
2
```

Propagating a failure also abandons the remainder, so handle each failure inside the loop instead
(LR 5.3, LR 10.7):

```fortis
// reject: E-OBL-005
try func propagate(items: owned List[Outcome[Int]]) {
  for item in move items {
    discard item or fail                   // reject: E-OBL-005
  }
}
```

```fortis
// accept
func drain(items: owned List[Outcome[Int]]) {
  for item in move items {
    match move item {
      success(n) => {
        discard n
      }
      failure(f) => {
        report f
      }
    }
  }
}

test "drain every outcome" {
  drain(List[Outcome[Int]].of(Outcome.success(1), Outcome.success(2)))
}
```
