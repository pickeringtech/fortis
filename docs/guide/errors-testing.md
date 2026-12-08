# Errors: observation and tests

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 13, LR 14.*

Two parts of Fortis exist to tell people the truth about a program: observations, which record what a function did, and
tests, which check it. The codes on this page protect that. A record must hold what its schema promises, and a test must
mean the same thing each time it runs. The chapters behind them are [Observation](13-observation.md) and
[Tests](14-tests.md) (LR 13, LR 14). The other classes are in [the index of codes](errors.md).

## E-OBS-001: a required field may be missing from the record (LR 13)

The schema says that a field is `required: all`, so every way out of the function must have captured it first. One way out
has not. An `await` counts as a way out, because a task can be cancelled there.

```fortis
// reject: E-OBS-001
async func pause() {
}

observation Wait {
  tier: Int        required: all
}

@observe(Wait)
async func slow(tier: Int) Int {
  await pause()                   // reject: E-OBS-001
  capture tier = tier
  return tier
}

async func main() {
}
```

Capture the field as soon as its value is known, before anything that can leave.

```fortis
// accept
async func pause() {
}

observation Wait {
  tier: Int        required: all
}

@observe(Wait)
async func slow(tier: Int) Int {
  capture tier = tier
  await pause()
  return tier
}

async func main() {
  discard await slow(2)
}
```

When a field really has no value on some exits, its schema can say so: `required: success` covers only the exits that
succeed, and `required: none` covers none. That changes what every reader of the records can rely on, so do not do it only
to silence the code.

*Read more:* [Every required field on every exit](13-observation.md#every-required-field-on-every-exit), LR 13.

## E-OBS-010: a field is captured twice (LR 13)

Each field of a record is written once. A second `capture` on the same path would replace the first, and nobody reading the
record could tell that there had been two. A `capture` in a `defer` counts where the deferred block runs.

```fortis
// reject: E-OBS-010
observation Trace {
  tier: Int        required: all
}

@observe(Trace)
pure func process(n: Int<0..100>) Int {
  capture tier = n
  capture tier = n + 1            // reject: E-OBS-010
  return n
}

func main() {
}
```

Work the value out first, and capture the final one. If both numbers matter, give the schema two fields.

```fortis
// accept
observation Trace {
  given: Int       required: all
  tier: Int        required: all
}

@observe(Trace)
pure func process(n: Int<0..100>) Int {
  capture given = n
  capture tier = n + 1
  return n
}

test "each field once" {
  expect process(1) == 1
}
```

*Read more:* [One capture per field, and none in loops](13-observation.md#one-capture-per-field-and-none-in-loops), LR 13.

## E-OBS-011: a `capture` is inside a loop (LR 13)

A loop can run many times, or not at all, and a field is written exactly once.

```fortis
// reject: E-OBS-011
observation Batch {
  last: Int        required: none
}

@observe(Batch)
pure func visit(items: List[Int]) {
  for item in items {
    capture last = item           // reject: E-OBS-011
  }
}

func main() {
}
```

Capture a total after the loop. To keep something for each item, use `record`, which writes an event of its own each time.

```fortis
// accept
observation Batch {
  count: Int       required: all
}

observation Item {
  value: Int       required: all
}

@observe(Batch)
pure func visit(items: List[Int]) Int {
  capture count = items.count()
  for item in items {
    record Item(value: item)
  }
  return items.count()
}

test "one batch, two items" {
  expect visit(List.of(4, 5)) == 2
}
```

*Read more:* [`record`: events](13-observation.md#record-events), LR 13.

## E-OBS-012: this cannot be captured here (LR 13)

There are four causes. The function has no `@observe`, the name is no field of the schema, the expression does something
besides compute, or the `capture` is in a closure or an aspect's hook, which have no record of their own to write in.

```fortis
// reject: E-OBS-012
observation Batch {
  count: Int       required: all
}

@observe(Batch)
pure func size(items: List[Int]) Int {
  capture count = items.count()
  capture colour = 3              // reject: E-OBS-012
  return items.count()
}

func main() {
}
```

Add the field to the schema, or correct its name. For an expression that does more, or a value that a closure makes, bind
the result in the function's own body and capture the binding.

```fortis
// accept
observation Batch {
  count: Int       required: all
  colour: Int      required: all
}

@observe(Batch)
pure func size(items: List[Int]) Int {
  capture count = items.count()
  capture colour = 3
  return items.count()
}

test "both fields are declared" {
  expect size(List.of(1)) == 1
}
```

*Read more:* [`capture`: a snapshot into the frame](13-observation.md#capture-a-snapshot-into-the-frame), LR 13.

## E-TST-001: the test tool cannot invent values of this type (LR 14)

A `property` runs its body with many generated values. The type after `forall` must be one whose values can be made up: a
number, text, a list, or a class or enum built of these that this module can construct. A function, a capability, or text
that must be thousands of characters long is not.

```fortis
// reject: E-TST-001
property "applying twice" forall (f: fn(Int) Int) {   // reject: E-TST-001
  expect true
}

func main() {
}
```

Generate the data that matters, and write the rest yourself.

```fortis
// accept
pure func double(n: Int<0..1000>) Int => n * 2

property "doubling never makes a number smaller" forall (n: Int<0..1000>) {
  expect double(n) >= n
}
```

Where a few chosen values say more than many random ones, use a `cases` table.

*Read more:* [Properties](14-tests.md#properties),
[Properties over your own types](14-tests.md#properties-over-your-own-types), LR 14.

## E-TST-002: a test asks for a capability that it cannot have (LR 14)

A test receives its capabilities as parameters, and they are stand-ins: a clock that the test controls, and a console that
remembers what was printed. Each kind can be asked for once, by its plain type. This test asks for one twice, or for
something that is not a capability tests can have.

```fortis
// reject: E-TST-002
import fortis.host { Clock }

test "two clocks" (a: Clock, b: Clock) {   // reject: E-TST-002
  expect true
}

func main() {
}
```

Ask for each kind once. If two parts of a test need the same clock, lend it to both.

```fortis
// accept
import fortis.host { Clock, Console }

test "one clock, one console" (clock: Clock, console: Console) {
  console.print("tick")
  expect console.printed() == List.of("tick")
  expect clock.now() == Timestamp.epoch()
}
```

Ordinary data does not come through parameters: make it in the test's body.

*Read more:* [Capabilities in tests](14-tests.md#capabilities-in-tests), LR 14. The same rules for `main` are
`E-NAM-005` and `E-NAM-006` (LR 4.6).

## E-TST-003: a snapshot has no single file of its own (LR 14)

`matches snapshot "label"` compares a value with the text of one file, named after the module and the snapshot. In a
`cases` table or a `property` the body runs many times, so many values would share one file. A name that is used twice in a
module, or that cannot be a file name, has the same problem.

```fortis
// reject: E-TST-003
pure func label(n: Int) String => "item ${n}"

test "labels" cases {
  "one": { n: 1 }
  "two": { n: 2 }
} as row {
  expect label(row.n) matches snapshot "label"   // reject: E-TST-003
}

func main() {
}
```

In a table, put the expected text in the row. Keep snapshots for ordinary tests, each with a name of its own.

```fortis
// accept
pure func label(n: Int) String => "item ${n}"

test "labels" cases {
  "one": { n: 1, text: "item 1" }
  "two": { n: 2, text: "item 2" }
} as row {
  expect label(row.n) == row.text
}
```

*Read more:* [Snapshot tests](14-tests.md#snapshot-tests), [Tables](14-tests.md#tables), LR 14. An `expect` outside a test
is `E-TYP-120`.
