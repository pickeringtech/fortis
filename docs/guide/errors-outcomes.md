# Errors: outcomes and obligations

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 10, LR 6.12.*

A function that can fail says `try` and returns an outcome: a value or a failure. An outcome is an **obligation**. It must
be dealt with exactly once, and it can neither be forgotten nor dealt with twice. The same holds for a task that is still
running and a transaction that is still open. The language calls such values *linear*. The codes on this page say that an
obligation would be lost, or that a failure has nowhere to go. The chapter behind them is
[Outcomes and failures](10-outcomes.md) (LR 10). The other classes are in [the index of codes](errors.md).

## E-OBL-001: something that must be handled is dropped (LR 10.1)

An outcome, a failure, a future, a task or another linear value reaches the end of its life without being used up. The
most common case is calling a function that can fail and ignoring what it returns.

```fortis
// reject: E-OBL-001
error Full {
  code: "demo.full"
}

try func save(count: Int) {
  if count > 100 {
    fail Full()
  }
}

func main() {
  save(101)                       // reject: E-OBL-001
}
```

In a language with exceptions this call might stop the program far away, and with error codes it might be silently lost.
Here you choose, on the line. Pass the failure on with `or fail`, replace it with a value using `or recover`, or look at
it with `catch` or `match`.

```fortis
// accept
error Full {
  code: "demo.full"
}

try func save(count: Int) {
  if count > 100 {
    fail Full()
  }
}

try func main() {
  save(10) or fail
}
```

`discard` is not an answer for an outcome: it says that a value does not matter, and a failure does. A failure that you
have caught is used up by `report`, by `fail`, or by `recover` in the `catch` block.

Other ways to meet this code are a task that nobody awaits, a `_` in a pattern that would swallow an outcome, a
`clear()` on a list of outcomes, and a database transaction that is neither committed nor rolled back.

*Read more:* [Consuming an outcome](10-outcomes.md#consuming-an-outcome), [Linear types](06-types.md#linear-types),
LR 10.1, LR 10.2, LR 6.12. An ordinary result that is ignored is `E-TYP-140` (LR 5.5).

## E-OBL-002: a `catch` block ends without deciding (LR 10.4)

`let v = f() catch e { … }` must give `v` a value or leave the function. A path through this block does neither, so there
would be nothing to put in `v`.

```fortis
// reject: E-OBL-002
error Missing {
  code: "demo.missing"
}

try func load(key: Int) Int {
  if key == 0 {
    fail Missing()
  }
  return key
}

func main() {
  let value = load(0) catch e {   // reject: E-OBL-002
    report e
  }
  discard value
}
```

`report` records the failure, and the block still has to say what happens next. End every path with `recover` and a value,
`return`, `fail`, or a call that never returns.

```fortis
// accept
error Missing {
  code: "demo.missing"
}

try func load(key: Int) Int {
  if key == 0 {
    fail Missing()
  }
  return key
}

func loadOrOne(key: Int) Int {
  return load(key) catch e {
    report e
    recover 1
  }
}

test "a missing key counts as one" {
  expect loadOrOne(0) == 1
  expect loadOrOne(5) == 5
}
```

*Read more:* [`catch` and `recover`](10-outcomes.md#catch-and-recover), LR 10.4. A function body that ends without a
result is `E-TYP-110` (LR 5.4).

## E-OBL-003: generic code would lose an obligation (LR 10.7)

`sink[T]` below accepts a value of any type and drops it, which is fine for a number. It is not fine for an outcome. A
generic function or class that holds a `T` can only be used with a linear type if it declares `T: linear`, because its
body is then checked to use each `T` up.

```fortis
// reject: E-OBL-003
func sink[T](item: owned T) {
}

func main() {
  let pending = Outcome[Int].success(3)
  sink(move pending)              // reject: E-OBL-003
}
```

If the function only passes the value on, add the bound. If it only looks at the value, take it as a plain parameter,
which is a loan and leaves the obligation with the caller.

```fortis
// accept
func handOn[T](item: owned T) T where T: linear => move item

test "the obligation comes back" {
  let pending = handOn(Outcome[Int].success(3))
  expect (move pending or fail) == 3
}
```

Standard operations that might drop an element are refused in the same way: `set` on a map or a list of outcomes, or a
`Shared` of one. Keep linear values in a `List`, whose `push`, `pop` and consuming loop lose nothing, or in a `Map`
or an `OrderedMap`, whose `replace` hands back the value it displaces for you to handle.

*Read more:* [Linear containers](10-outcomes.md#linear-containers), [Linear types](06-types.md#linear-types), LR 10.7,
LR 6.12.

## E-OBL-005: an obligation could be lost half way (LR 12.4)

Some lines can leave the function early: `or fail` when there is a failure, and an `await` or a `checkpoint()` when the
task is cancelled. If an obligation is still open at such a line, leaving would lose it.

```fortis
// reject: E-OBL-005
try func main() {
  let pending = Outcome[Int].success(3)
  checkpoint()                    // reject: E-OBL-005
  discard pending or fail
}
```

Deal with the obligation first, and then do the thing that may leave.

```fortis
// accept
try func main() {
  let value = Outcome[Int].success(3) or fail
  checkpoint()
  discard value
}
```

In a `catch` block the open obligation is the failure you caught. Failing with a new error there would lose the first
one: `report e` before the new `fail`, or keep both with `fail annotate(move e, "while saving")`.

A type can state what should happen to it on an early exit by implementing `Abandonable`. Such a value may stay open
across these lines.

*Read more:* [Cancellation](12-async.md#cancellation),
[Translating a caught failure](10-outcomes.md#translating-a-caught-failure), LR 12.4, LR 10.4. An obligation that is never
dealt with on any path is `E-OBL-001`.

## E-OBL-006: a closure that can run twice holds an obligation (LR 8.3)

A linear value is used up exactly once. A `fn` or `fn mut` closure may be called many times, or never, so it cannot be the
owner of one. The body below does not use its outcome up either, which the second code reports.

```fortis
// reject: E-OBL-006, E-OBL-001
recovers func main() {
  let pending = Outcome[Int].success(3)
  let mut later = fn mut[move pending]() Int {   // reject: E-OBL-006, E-OBL-001
    return 0
  }
  discard later()
}
```

Declare it `fn once`. It is then called exactly once, with `move`, and the checker holds you to that.

```fortis
// accept
recovers func later() Int {
  let pending = Outcome[Int].success(3)
  let finish = recovers fn once[move pending]() Int {
    return move pending or recover 0
  }
  return move finish()
}

test "once, and only once" {
  expect later() == 3
}
```

*Read more:* [Closures and linear values](08-functions.md#closures-and-linear-values), LR 8.3, LR 10.1. A closure whose
kind is too weak for what its body does is `E-FUN-010`.

## E-OBL-007: building one value from another loses an obligation (LR 9.2)

`Label(...move job)` builds a `Label` from the fields of `job` that have the same names, and drops the rest. One of the
fields it would drop is an outcome.

```fortis
// reject: E-OBL-007
class Job {
  export name: String
  export result: Outcome[Int]
}

class Label {
  export name: String
}

func label(job: owned Job) Label => Label(...move job)   // reject: E-OBL-007

func main() {
}
```

Take the value apart by name, and handle the outcome where you can see it.

```fortis
// accept
class Job {
  export name: String
  export result: Outcome[Int]
}

class Label {
  export name: String
}

try func label(job: owned Job) Label {
  let Job(name: name, result: result) = move job
  discard result or fail
  return Label(name: move name)
}

test "the result was looked at" {
  let made = label(Job(name: "print", result: Outcome[Int].success(1)))
  expect made.name == "print"
}
```

*Read more:* [Spreading one value into another](09-classes.md#spreading-one-value-into-another), LR 9.2, LR 10.7.

## E-OBL-008: an aspect could fail while it holds an obligation (LR 11.8)

An aspect's `after` hook sees the function's result before the caller does. If the hook fails, its failure replaces that
result. When the result is itself an obligation, such as an outcome, it would be lost.

```fortis
// reject: E-OBL-008
error Stop {
  code: "demo.stop"
}

aspect strict[R]() {
  after(result: R) {
    fail Stop()                   // reject: E-OBL-008
  }
}

@strict()
try func produce(n: Int) Outcome[Int] {
  return Outcome.success(n)
}

func main() {
}
```

Apply a failing hook only to functions whose result may be dropped, such as a number.

```fortis
// accept
error Stop {
  code: "demo.stop"
}

aspect positive() {
  after(result: Int) {
    if result < 0 {
      fail Stop()
    }
  }
}

@positive()
try func produce(n: Int) Int => n

test "the hook judges a plain value" {
  expect produce(3) == 3
  expect produce(-3) fails Stop
}
```

*Read more:* [Declaring an aspect](11-effects.md#declaring-an-aspect), LR 11.8.

## E-ERR-001: this function may not fail (LR 5.4)

The body uses `fail` or `or fail`, and the function's head does not say `try`. A reader of the head, and every caller,
relies on that word to know that a call can fail.

```fortis
// reject: E-ERR-001
error TooLarge {
  code: "demo.too_large"
}

func check(n: Int) {
  if n > 100 {
    fail TooLarge()               // reject: E-ERR-001
  }
}

func main() {
}
```

Write `try` in the head. Callers then have an outcome to handle, and the checker shows you each of them (`E-OBL-001`,
LR 10.1).

```fortis
// accept
error TooLarge {
  code: "demo.too_large"
}

try func check(n: Int) {
  if n > 100 {
    fail TooLarge()
  }
}

test "too large" {
  check(5)
  expect check(101) fails TooLarge
}
```

If the function should not fail, deal with the problem inside it, with `or recover` or `catch`.

*Read more:* [Fallible functions](10-outcomes.md#fallible-functions), LR 5.4, LR 10.1. The other words of a head (`pure`,
`async`, `recovers`) are checked by `E-EFF-001` (LR 11.1).
