# Fortis: AI-written code people can review

Fortis is a statically checked, compiled language for software written mostly by AI agents. **People can read, review and trust it because every decision is written in the source.** Ownership, changes, failures and effects are explicit.

AI can think for you, but it can't know for you, and it can't take responsibility for you. So Fortis makes what an agent wrote easy to know: who owns a value, what can fail, where it can connect. The responsibility stays with a person who can read it.

Latest: Build the whole service (v1.1.0).

## Stability

A package that states edition 1 and checks with Fortis 1.0 keeps checking, and keeps computing the same results on the interpreter, the VM and native code, with every later 1.x toolchain. There are four exceptions. A soundness fix may refuse a program the Language Reference always rejected, with a diagnostic and a correction. A method that a later 1.x toolchain adds to a core type refuses an extension method of that name (LR 9.9), with a correction that renames it, and each release lists the core members it adds. What the Language Reference leaves unspecified may change: the timing of interleavings (LR 12.7), performance and the wording of messages. Anything marked as a preview may change. Incompatible changes come only in a new edition, which `fortis migrate` reaches mechanically, and every 1.x and 2.x toolchain builds edition 1 packages together with packages of later editions. Diagnostic codes, the record schemas and `fortis.project/v1` keep their meaning: fields may be added, never removed or changed. The core modules (LR 15) only grow within 1.x. Kits (`fortis.http`, `fortis.data`, `fortis.security` and the rest) follow semantic versioning within published compatibility sets (Platform Specification 1.3).

## Examples

### Failures you can see

The signature says that `mean` can fail, and that it changes nothing. Whoever calls it has to say what a failure means.

`mean.ft`, from `README.md`:

```fortis
import fortis.host { Console }

export error Empty {
  code: "demo.empty"
}

pure try func mean(readings: ListView[Int<0..1000>]) Int {
  let n = readings.count()
  if n <= 0 {
    fail Empty()
  }
  let mut total = 0
  for r in readings {
    total = total + r or fail
  }
  return total / n
}

func main(console: Console) {
  let mut readings: List[Int<0..1000>] = List.of(12, 30, 18)
  readings.push(40)
  let m = mean(readings) catch e {
    report e
    recover 0
  }
  console.print("mean of ${readings.count()} readings: ${m}")
}
```

Expected output:

```
mean of 4 readings: 25
```

Review notes:

1. **Checked purity**: `pure` rules out effects such as I/O and clock access. The checker verifies it. (line 7)
2. **Declared failure**: `try` declares that `mean` can fail. Its caller must handle the outcome. (line 7)
3. **Bounded input**: `Int<0..1000>` carries a range. `ListView` gives read-only access. (line 7)
4. **Visible propagation**: `total + r` is checked: an overflow is a failure, and `or fail` passes it to the caller. (line 14)
5. **Changes declared once**: `let mut` says that `readings` will change, so the `push` that changes it needs no other marker. (lines 20–21)
6. **Caller’s recovery**: `catch` handles the failure, reports it and recovers with `0`. (lines 22–24)
7. **Authority as a parameter**: `main` declares the console it needs, and the runtime supplies it. Printing uses that capability. (lines 19, 26)

### A mistake, caught and explained

This program uses a list after giving it away. The checker refuses it before it runs, and says which line, which value and which rule.

`basket.ft`, from `docs/guide/errors.md#1`:

```fortis
// reject: E-OWN-020
// file: basket.ft
func total(items: owned List[Int]) Int => items.count()

func main() {
  let items = List.of(1, 2, 3)
  discard total(move items)
  discard items.count()           // reject: E-OWN-020
}
```

`fortis check --format text basket.ft` says:

```
basket.ft:8:11: error E-OWN-020 [LANG-07-04] (Ownership, violated): `items` was moved and is used again (read)
    conflict: "use after move"
    loan_region: ""
    place: "items"
    spans: "items"
```

Review notes:

1. **Given away**: `owned` says that `total` takes the list for good. (line 3)
2. **Moved, in writing**: `move items` hands the list over. The name `items` holds nothing after this line. (line 7)
3. **Refused**: Reading `items` again is an error now, not a crash later. The record below gives the line, the column, the code and the reason. (line 8)
4. **Held to it**: `// reject:` is the documentation's own mark. Both checkers must report exactly this code on this line, or the documentation check fails. (lines 1, 8)

### A whole program on one page

Types, an interface, a failure, cleanup and a test, as they stand together in a real module. Nothing is set up anywhere else.

`todo.ft`, from `docs/guide/tour.md#2`:

```fortis
import fortis.host { Console }

export type TodoId = Int<1..>

export enum Status derive Equatable {
  Open
  Done(by: String)
  Dropped(reason: String)
}

export error EmptyTitle {
  code: "todo.empty_title"
  payload { id: TodoId }
  message: "to-do ${id} has an empty title"
}

export interface Describable {
  pure func describe(self) String
}

export mixin Labelled {
  requires pure func title(self) String
  export pure func label(self) String => "[${self.title()}]"
}

export class Todo implements Describable with Labelled {
  export id: TodoId
  name: String
  status: Status

  export pure try func create(id: TodoId, name: owned String) Todo {
    if name.byteCount() == 0 {
      fail EmptyTitle(id: id)
    }
    return Todo(id, name: move name, status: Open)
  }

  export pure func title(self) String => copy self.name

  export pure func finish(editable self, by: StringView) {
    self.status = Done(by: by as String)
  }

  export pure func isOpen(self) Bool => self.status == Open

  export pure func describe(self) String {
    let phase = match self.status {
      Open => "open"
      Done(by: who) => "done by ${who}"
      Dropped(reason: why) => "dropped: ${why}"
    }
    return "${self.id} ${self.label()} ${phase}"
  }
}

export pure func countOpen(todos: List[Todo]) Int {
  let open = pure noalloc fn(t: Todo) Bool => t.isOpen()
  return todos.countWhere(open)
}

func show(console: Console, todos: List[Todo]) {
  defer {
    console.print("${countOpen(todos)} open")
  }
  for t in todos {
    console.print(t.describe())
  }
}

try func main(console: Console) {
  let mut first = Todo.create(id: TodoId(1), name: "write the guide") or fail
  let second = Todo.create(id: TodoId(2), name: "check the examples") or fail
  first.finish("ada")
  let todos = [move first, move second]
  show(console, todos)
  let fallback = Todo.create(id: TodoId(3), name: "") catch e {
    report e
    recover Todo.create(id: TodoId(3), name: "untitled") or fail
  }
  console.print(fallback.describe())
}

test "a new to-do is open" {
  let t = Todo.create(id: TodoId(9), name: "x")
  expect t.isOpen()
}
```

Expected output:

```
1 [write the guide] done by ada
2 [check the examples] open
1 open
3 [untitled] open
```

Review notes:

1. **An id is not just a number**: `TodoId` is a type of its own, from 1 up. No other `Int` is taken for one by accident. (line 3)
2. **A closed set of states**: `Done` and `Dropped` carry what belongs to them, and the `match` has to answer all three. (lines 5–9, 47–51)
3. **Made only when valid**: `name` and `status` are private, so other modules go through `create`, which refuses an empty title. (lines 28–29, 31–36)
4. **Change is in the signature**: `editable self` says that `finish` changes the to-do. `describe` takes plain `self`, and cannot. (lines 40, 46)
5. **Runs on the way out**: `defer` prints the count when `show` ends, whichever way it ends. (lines 62–64)
6. **Passed on, or replaced**: `or fail` passes a failure up. `catch` reports it and carries on with another title. (lines 71–72, 76–79)
7. **The test is beside the code**: `fortis test` runs it. (lines 83–86)

### Recover, report or pass on

A failure is a value that somebody has to deal with. Here are the ways to do it, and each one shows on the line.

`half.ft`, from `docs/guide/10-outcomes.md#4`:

```fortis
import fortis.host { Console }

export error NotEven {
  code: "demo.not_even"
  payload { value: Int }
}

pure try func half(n: Int) Int {
  if n % 2 != 0 {
    fail NotEven(value: n)
  }
  return n / 2
}

pure recovers func halfOrZero(n: Int) Int => half(n) or recover 0

recovers func describe(n: Int) String {
  return match half(n) {
    success(v) => "half of ${n} is ${v}"
    failure(f) => {
      report f
      give "${n} has no half"
    }
  }
}

recovers func main(console: Console) {
  console.print("${halfOrZero(7)} ${halfOrZero(8)}")
  console.print(describe(6))
  console.print(describe(3))
}
```

Expected output:

```
0 4
half of 6 is 3
3 has no half
```

Review notes:

1. **Errors are declared**: An error has a stable code and a typed payload. (lines 3–6)
2. **Failing is in the signature**: `try` says `half` can fail, and `fail` is where it does. (lines 8, 10)
3. **Recover in place**: `or recover 0` handles the failure on the spot. (line 15)
4. **Or match on the outcome**: `match` sees success and failure as two explicit cases. (lines 18–20)
5. **Nothing is lost**: `report f` records the failure before carrying on with a value. (lines 21–22)
6. **Recovery is visible**: `recovers` is transitive: a function that absorbs a failure says so, and so does every function that reaches one, up to `main`. (lines 15, 17, 27)

### Cleanup without a collector

A value is cleaned up when its owner ends: once, in an order you can read. There is no garbage collector to wait for.

`resource.ft`, from `docs/guide/07-ownership.md#17`:

```fortis
import fortis.host { Console }

class Resource {
  export id: Int
  export console: Shared[Console]
  cleanup(editable self) {
    self.console.print("release ${self.id}")
  }
}

func work(console: Shared[Console]) {
  let first = Resource(id: 1, console: console.retain())
  let second = Resource(id: 2, console: console.retain())
  console.print("working")
}

func main(out: Console) {
  let console = Shared.create(move out)
  work(console)
  console.print("done")
}
```

Expected output:

```
working
release 2
release 1
done
```

Review notes:

1. **Cleanup belongs to the type**: `cleanup` runs exactly once, when a `Resource` is destroyed. (lines 6–8)
2. **Counted, explicit sharing**: `Shared[Console]` is reference-counted. `retain()` takes another reference, and says so. (lines 5, 12–13)
3. **Destroyed in reverse order**: When `work` returns, `second` is destroyed before `first`, so the output reads `release 2` then `release 1`. No garbage collector decides when. (lines 12–13, 15)
4. **Owned, then shared**: `main` owns the console it declares, and moves it into a `Shared` handle for the code it calls. (lines 17–18)
5. **Lent, not given away**: `work(console)` borrows the handle. `main` still owns it afterwards, and prints `done`. (lines 19–20)

### Patterns that take ownership

A value can be taken apart in one step. Whoever takes it apart owns the pieces, and the old name is gone.

`parcel.ft`, from `docs/guide/09-classes.md#32`:

```fortis
import fortis.host { Console }

class Parcel {
  export label: String
  export grams: Int
}

pure func heavy(p: owned Parcel) Bool {
  return match move p {
    Parcel(label: _, grams: g) => g > 1000
  }
}

func main(console: Console) {
  let parcel = Parcel(label: "books", grams: 2500)
  let Parcel(label: label, grams: grams) = move parcel
  console.print("${label}: ${grams} g")
  console.print("${heavy(Parcel(label: "feather", grams: 1))}")
}
```

Expected output:

```
books: 2500 g
false
```

Review notes:

1. **Ownership in the signature**: `owned Parcel` means `heavy` takes the parcel. The caller gives it up. (line 8)
2. **Pure, and checked**: `pure` rules out I/O and non-determinism. Local computation may allocate; `noalloc` is a separate claim. (line 8)
3. **Consume and take apart**: `match move p` consumes the parcel. The pattern binds the field it needs, and `_` discards the label. (lines 9–10)
4. **Destructuring a move**: `let Parcel(…) = move parcel` takes the fields out. `parcel` can't be used after this line. (line 16)
5. **Fresh values need no marker**: A constructor's result is a fresh value, so it goes straight into `heavy` without `move`. (line 18)

### Work that has to be finished

Forget to commit, and this program does not check. A `Tx` cannot simply be dropped: success has to commit it, and a failure abandons it on the way out.

`transaction.ft`, from `docs/guide/12-async.md#10`:

```fortis
import fortis.host { Console }

export error Odd {
  code: "demo.odd"
}

export class Tx implements Abandonable {
  witness: Must
  export console: Shared[Console]
  export func begin(console: Shared[Console]) Tx {
    console.print("begin")
    return Tx(witness: Must.create(), console: console.retain())
  }
  export func commit(owned self) {
    self.console.print("commit")
    let Tx(witness: w, console: c) = move self
    Must.discharge(move w)
  }
  func abandon(owned self) {
    self.console.print("abandon")
    let Tx(witness: w, console: c) = move self
    Must.discharge(move w)
  }
}

try func step(console: Shared[Console], n: Int) Int {
  console.print("step ${n}")
  if n % 2 == 1 {
    fail Odd()
  }
  return n
}

try func work(console: Shared[Console], n: Int) Int {
  let tx = Tx.begin(console)
  let v = step(console, n) or fail
  move tx.commit()
  return v
}

try func main(out: Console) {
  let console = Shared.create(move out)
  discard work(console, 2) or fail
  discard work(console, 1) or fail
}
```

Expected output:

```
begin
step 2
commit
begin
step 1
abandon
```

The program ends with status 1.

Review notes:

1. **It cannot be dropped**: The `Must` field makes every `Tx` an obligation. Letting one go out of scope is an error. (line 8)
2. **What a failure does**: `abandon` runs when the work is left by a failure, or cancelled. (lines 7, 19–23)
3. **Commit uses it up**: `owned self` takes the transaction, so it cannot be committed twice. (lines 14–18)
4. **It may fail here**: `tx` is open when `step` fails. The failure goes up, and `abandon` runs first. (line 36)
5. **It must succeed here**: Leave this line out, and the checker refuses `work` with `E-OBL-001`. (line 37)
6. **The second call fails**: `main` passes the failure on, so the program ends with status 1, after `abandon`. (line 44)

### Indexes proved before it runs

`xs[i]` is accepted only where the checker can prove that `i` is inside the list. No bounds error is left to happen at run time.

`positives.ft`, from `docs/guide/06-proofs.md#10`:

```fortis
import fortis.host { Console }

pure func positives(xs: List[Int]) Int {
  let mut found: Int<0..1000000> = 0
  for i in 0..<xs.count() {
    if xs[i] > 0 && found < 1000000 {
      found = found + 1
    }
  }
  return found
}

pure func itemOr(xs: List[Int], i: Int, fallback: Int) Int {
  if i >= 0 && i < xs.count() {
    return xs[i]
  }
  return fallback
}

func main(console: Console) {
  let xs = List.of(3, -1, 4, -1, 5)
  console.print("${positives(xs)} positive; xs[2] = ${itemOr(xs, 2, 0)}; xs[9] = ${itemOr(xs, 9, 0)}")
}
```

Expected output:

```
3 positive; xs[2] = 4; xs[9] = 0
```

Review notes:

1. **A range in the type**: `found` may hold 0 to 1,000,000, and everything assigned to it has to fit. (line 4)
2. **Proved by the loop**: `0..<xs.count()` keeps `i` inside the list, so `xs[i]` needs no check of its own. (lines 5–6)
3. **Proved by the test**: `found < 1000000` holds on this line, so adding 1 still fits. Without the test, the addition is refused. (lines 6–7)
4. **An index from outside**: Nothing is known about this `i`, so both comparisons are needed. Leave one out, and `xs[i]` is refused. (lines 14–15)

### Overflow is a failure

An expression tree, printed and evaluated in seventy lines. Overflow and division by zero come back as failures, beside the expression that caused them.

`evaluator.ft`, from `docs/guide/worked-examples.md#4`:

```fortis
import fortis.host { Console }

export error DivideByZero {
  code: "calc.divide_by_zero"
}

enum Expr {
  Number(value: Int)
  Add(left: Expr, right: Expr)
  Multiply(left: Expr, right: Expr)
  Divide(left: Expr, right: Expr)
  Negate(operand: Expr)
}

pure try func eval(e: Expr) Int {
  return match e {
    Number(value: v) => v
    Add(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      give a + b or fail
    }
    Multiply(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      give a * b or fail
    }
    Divide(left: l, right: r) => {
      let a = eval(l) or fail
      let b = eval(r) or fail
      if b == 0 {
        fail DivideByZero()
      }
      give a / b or fail
    }
    Negate(operand: o) => {
      let a = eval(o) or fail
      give 0 - a or fail
    }
  }
}

pure func show(e: Expr) String {
  return match e {
    Number(value: v) => "${v}"
    Add(left: l, right: r) => "(${show(l)} + ${show(r)})"
    Multiply(left: l, right: r) => "(${show(l)} * ${show(r)})"
    Divide(left: l, right: r) => "(${show(l)} / ${show(r)})"
    Negate(operand: o) => "-${show(o)}"
  }
}

pure func number(v: Int) Expr => Number(value: v)

func main(console: Console) {
  let examples = List.of(
    Expr.Add(left: number(2), right: Multiply(left: number(3), right: number(4))),
    Negate(operand: Divide(left: number(10), right: number(3))),
    Divide(left: number(1), right: Add(left: number(2), right: Negate(operand: number(2)))),
    Multiply(left: number(4611686018427387904), right: number(2)),
  )
  for e in examples {
    match eval(e) {
      success(v) => console.print("${show(e)} = ${v}")
      failure(f) => {
        console.print("${show(e)} fails: ${f.code}")
        report f
      }
    }
  }
}
```

Expected output:

```
(2 + (3 * 4)) = 14
-(10 / 3) = -3
(1 / (2 + -2)) fails: calc.divide_by_zero
(4611686018427387904 * 2) fails: numeric.overflow
```

Review notes:

1. **A tree that owns its branches**: `Expr` holds `Expr`. Each node owns its children, with no pointers to look after. (lines 7–13)
2. **Every shape has an answer**: Add a sixth variant, and the checker names both `match`es that do not cover it. (lines 16, 44)
3. **Checked arithmetic**: `a * b` can overflow, so its result has to be handled. `or fail` passes the overflow up. (lines 21, 26, 34, 38)
4. **A failure with a name**: Dividing by zero has an error of its own, with a stable code. (lines 3–5, 31–33)
5. **Too big for 64 bits**: Twice 4,611,686,018,427,387,904 does not fit. The output says `numeric.overflow`, and no number. (line 60)
6. **Both results, side by side**: The loop prints the value or the code, reports the failure and goes on. (lines 63–69)

### Maps, lists and closures

A program that counts words: state behind methods, a map, two kinds of closure and an answer that may be missing.

`tally.ft`, from `docs/guide/worked-examples.md#1`:

```fortis
import fortis.host { Console }
import fortis.text { Text, Builder }

class Entry {
  export word: String
  export count: Int
}

class Tally {
  counts: Map[String, Int]
  order: List[String]

  export pure func empty() Tally => Tally(counts: Map.default(), order: List.default())

  export func add(editable self, word: StringView) {
    let seen = self.counts.get(word) ?? 0
    if seen == 0 {
      self.order.push(word as String)
    }
    self.counts.set(word as String, Int.saturatingAdd(seen, 1))
  }

  export pure func entries(self) List[Entry] {
    let mut out: List[Entry] = List.default()
    for word in self.order {
      let n = self.counts.get(word) ?? 0
      out.push(Entry(word: copy word, count: n))
    }
    return out
  }
}

pure func mostFrequent(entries: ListView[Entry]) Entry? {
  let mut best: Entry? = null
  let mut bestCount = 0
  for entry in entries {
    if entry.count > bestCount {
      best = Entry(word: copy entry.word, count: entry.count)
      bestCount = entry.count
    }
  }
  return best
}

func main(console: Console) {
  let mut tally = Tally.empty()
  for word in Text.words("the cat and the hat and the bat") {
    tally.add(word)
  }
  let entries = tally.entries()
  for entry in entries {
    console.print("${entry.word}: ${entry.count}")
  }

  let threshold = 2
  let repeated = entries.countWhere(fn[threshold](e: Entry) Bool => e.count >= threshold)
  console.print("${repeated} words occur at least ${threshold} times")

  let mut summary = Builder.create()
  {
    let mut describe = fn mut[editable summary](e: Entry) Void {
      summary.append("[${e.word} ${e.count}]")
    }
    for entry in entries {
      describe(entry)
    }
  }
  console.print(summary.finish())

  match mostFrequent(entries) {
    present(top) => console.print("most frequent: ${top.word}")
    null => console.print("no words")
  }
}
```

Expected output:

```
the: 3
cat: 1
and: 2
hat: 1
bat: 1
2 words occur at least 2 times
[the 3][cat 1][and 2][hat 1][bat 1]
most frequent: the
```

Review notes:

1. **State behind methods**: The fields are not exported, so other modules can change a `Tally` only through `add`. (lines 10–11, 15)
2. **A missing key has an answer**: `get` gives null for a word not seen yet, and `?? 0` says what that means. (lines 16, 26)
3. **A copy is always written**: `copy word` allocates, so it is never done behind your back. (lines 27, 38)
4. **Perhaps nothing**: `Entry?` says that there may be no entry, and the `match` has to deal with null. (lines 33, 70–73)
5. **What a closure takes**: `fn[threshold]` lists what it uses from around it. `fn mut[editable summary]` says that it changes something. (lines 56, 61)
6. **The loan ends at the brace**: `describe` holds `summary` until the block ends. After it, `summary` is free again. (lines 60–68)

### Code that cannot allocate

`noalloc` is a promise that the compiler checks, and the capacity is part of the type. It suits code that must not touch the heap.

`readings.ft`, from `docs/guide/06-types.md#27`:

```fortis
import fortis.host { Console }

noalloc try func remember(recent: editable FixedList[Int, 3], reading: Int) {
  recent.push(reading) or fail
}

try recovers func main(console: Console) {
  let mut recent: FixedList[Int, 3] = FixedList.default()
  for reading in List.of(12, 15, 11) {
    remember(editable recent, reading) or fail
  }
  remember(editable recent, 19) catch e {
    console.print("a fourth reading: ${e.code}")
    report e
    recover Void
  }
  console.print("${recent}: ${recent.count()} kept, first ${recent.first() ?? 0}")
  let mut codes: FixedMap[String, Int, 2] = FixedMap.default()
  codes.set("ok", 200) or fail
  codes.set("missing", 404) or fail
  codes.set("ok", 204) or fail
  console.print("${codes}, ok is ${codes.get("ok") ?? 0}")
}
```

Expected output:

```
a fourth reading: collection.full
[12, 15, 11]: 3 kept, first 12
{ok: 204, missing: 404}, ok is 204
```

Review notes:

1. **No allocation, checked**: A `noalloc` function that allocates, or calls one that does, is refused. (line 3)
2. **The size is in the type**: `FixedList[Int, 3]` holds up to three items, stored in place. (lines 3, 8)
3. **Changed where you can see it**: `editable recent` at the call says that `remember` changes the list. (lines 10, 12)
4. **Full is a failure**: A fourth reading fails with `collection.full`, and the list stays as it was. (lines 12–16)
5. **Maps work the same way**: Setting `ok` again replaces its value, which needs no more room. (lines 18–21)

### Authority as a parameter

A function that prints, waits or draws random numbers needs that capability as a parameter. A test is given its own, so it touches nothing real and waits for nothing.

`greet.ft`, from `docs/guide/14-tests.md#11`:

```fortis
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

`fortis test greet.ft` runs its tests, and they pass.

Review notes:

1. **Authority is a parameter**: `greet` can print because it is given a console. Without one, it could not. (line 3)
2. **A console that remembers**: The test's console keeps each line, and `printed()` gives them back. (lines 7–10)
3. **Two seconds, at once**: The test's clock starts at the epoch, and sleeping moves it on without waiting. (lines 12–16)
4. **Random, and repeatable**: The same seed gives the same numbers. (lines 18–21)
5. **Nothing from your machine**: The environment is empty in a test, even `PATH`. (line 22)

### Only the hosts you name

Code reaches the network only through a `Network` that it is handed. Hand it one that reaches your payment provider and nothing else, and a reviewer sees in one line where its data can go.

`payments.ft`, from `docs/guide/web-service.md#7`:

```fortis
import fortis.host { Console, Network }
import fortis.http.client { Client }

recovers func asked(client: Client, target: StringView) String {
  let answer = client.get(target) catch e {
    return "${e.code}"
  }
  return "${answer.status}"
}

try recovers func main(network: Network, console: Console) {
  let payments = network.allowHosts(List.of("api.example.com")) or fail
  let client = Client.create(payments)          // reaches api.example.com and nothing else
  console.print(asked(client, "https://example.com/"))
  console.print(asked(client, "https://v1.api.example.com/"))
}

test "the payments client reaches no other host" (network: Network) {
  let payments = network.allowHosts(List.of("api.example.com"))
  let client = Client.create(payments).withTimeout(Duration.seconds(5))
  expect asked(client, "https://example.com/") == "network.not_allowed"
  expect asked(client, "https://api.example.com/") == "network.unreachable"         // listed, but a test reaches loopback only
  expect network.allowHosts(List.of("https://api.example.com")) fails               // a URL is no host
}
```

Expected output:

```
network.not_allowed
network.not_allowed
```

Review notes:

1. **One line to review**: `payments` reaches `api.example.com` and nothing else. (line 12)
2. **The client keeps the limit**: Whoever is given this client cannot widen it. Nothing gives the full `Network` back. (line 13)
3. **Refused before anything is sent**: The host is not on the list, so it is not even looked up. A subdomain is another host. (lines 14–15)
4. **A test can prove it**: The test asks for another host and expects the refusal. (lines 18–21)
5. **A mistake in the list is a failure**: A URL is not a host. The call fails, so a wrong entry is never ignored. (line 23)

### Tests beside the code

One file holds an order's rules, its price and the tests for both. The property is tried on orders that the runner makes from the types.

`orders.ft`, from `examples/showcase/v0.2.0-orders.ft`:

```fortis
import fortis.host { Console }

const maxQuantity = 20
enum Size derive Equatable, convert from String {
  Small
  Large
}
class Order {
  export size: Size
  export quantity: Int<1..maxQuantity>
}
error BadLine {
  code: "orders.separator"
}
error Closed {
  code: "orders.closed"
}
error SoldOut {
  code: "orders.sold_out"
}

try func parse(line: StringView) Order {
  let (size, text) = line.splitOnce(",") or fail BadLine()
  return Order(size: size as Size or fail, quantity: text as Int<1..maxQuantity> or fail)
}
examples {
  test "a readable order" {
    let order = parse("large,2")
    expect order.size == Large
    expect order.quantity == 2
  }
  test "a missing separator fails" {
    expect parse("large") fails BadLine
  }
  test "a quantity outside the domain fails" {
    expect "21" as Int<1..maxQuantity> fails
  }
}

pure func price(order: Order) Int {
  let unitPrice = if order.size == Large { give 350 } else { give 250 }
  return order.quantity * unitPrice
}

pure try func reserve(order: Order, open: Bool) Int fails Closed, SoldOut {
  if !open { fail Closed() }
  if order.quantity > 8 { fail SoldOut() }
  return price(order)
}

pure recovers func quoted(order: Order, open: Bool) Int {
  return reserve(order, open) catch problem {
    recover match move problem {
      is Closed => 0
      is SoldOut => -1
    }
  }
}

func customer() String => "Ann"

try recovers func main(console: Console) {
  let order = parse("large,2") or fail
  let orders = List.of(Order(size: Small, quantity: 1), Order(size: Large, quantity: 2))
  let total = orders.sumOf(fn(item) => price(item)) or fail
  let large = orders.countBy(fn(item) => item.size == Large)
  let missing: String? = null
  console.print("${customer()}: ${price(order)}p")
  console.print("basket ${total}p, large ${large}, guest ${missing ?? "nobody"}")
  console.print("closed ${quoted(order, false)}, open ${quoted(order, true)}")
}

property "domain orders have bounded prices" forall (order: Order) {
  expect price(order) >= 250
  expect price(order) <= 7000
}

test "each declared reservation failure is reachable" {
  expect reserve(Order(size: Small, quantity: 1), false) fails Closed
  expect reserve(Order(size: Large, quantity: 9), true) fails SoldOut
}
```

Expected output:

```
Ann: 700p
basket 950p, large 1, guest nobody
closed 0, open 700
```

Review notes:

1. **The rule is the type**: A quantity is 1 to 20, and `"21"` cannot become one. (lines 3, 10, 35–37)
2. **Text becomes a value once**: `as Size` and `as Int<1..maxQuantity>` read and check in one step. `or fail` passes a bad line up. (lines 22–25)
3. **Examples that run**: They stand under `parse`, where a reader looks, and they are tests. (lines 26–38)
4. **Every way it can fail**: `fails Closed, SoldOut` is the whole list, so the `match` needs no case for anything else. (lines 45, 53–56)
5. **True for every order**: The runner makes 100 orders from the fields' types and checks the price of each one. (lines 73–76)
6. **Both failures can happen**: This test makes `reserve` fail in each of the two ways it declares. (lines 78–81)

### Tasks that end with their scope

Concurrent work lives inside a block. When the block has ended, each of its tasks has finished or been cancelled, and none is left running.

`batches.ft`, from `docs/guide/worked-examples.md#5`:

```fortis
import fortis.host { Console }

export error Empty {
  code: "stats.empty"
}

async try func total(readings: owned List[Int]) Int {
  if readings.isEmpty() {
    fail Empty()
  }
  let mut sum = 0
  for r in readings {
    sum = sum + r or fail
  }
  return sum
}

async func peak(readings: owned List[Int]) Int? {
  let mut best: Int? = null
  for r in readings {
    let current = best ?? r
    if r >= current {
      best = r
    }
  }
  return best
}

async try func sumAll(console: Console, a: owned List[Int], b: owned List[Int]) Int {
  scope tasks {
    let first = tasks.launch(total(move a))
    let second = tasks.launch(total(move b))
    let x = await first or fail
    let y = await second or fail
    console.print("batch totals ${x} and ${y}")
    return x + y or fail
  }
}

async try func main(console: Console) {
  defer {
    console.print("finished")
  }
  let all = await sumAll(console, List.of(3, 5, 8), List.of(13, 21)) or fail
  console.print("grand total ${all}")

  let peaks = await join(peak(List.of(4, 9, 2)), peak(List.default()))
  console.print("peaks ${peaks.0 ?? -1} and ${peaks.1 ?? -1}")

  let empty = await sumAll(console, List.of(1), List.default()) catch f {
    console.print("could not sum: ${f.code}")
    report f
    recover 0
  }
  console.print("after the failure: ${empty}")
}
```

Expected output:

```
batch totals 16 and 34
grand total 50
peaks 9 and -1
could not sum: stats.empty
after the failure: 0
finished
```

Review notes:

1. **A block that owns its tasks**: `scope` starts two sums, and neither task can leave it. (lines 30–32)
2. **Each task has its own data**: `move a` gives the batch to its task, so no two tasks share one. (lines 31–32)
3. **Waiting and failing show**: `await first or fail` takes the result or leaves, and leaving cancels what is still running. (lines 33–34)
4. **Two futures, no scope**: `join` waits for both and gives both results. (line 47)
5. **A batch with nothing in it**: The failure from inside the scope arrives here. It is reported, and the program goes on. (lines 50–54)
6. **Always last**: `defer` prints `finished` whichever way `main` ends. (lines 41–43)

### Ask three suppliers at once

Three HTTP calls that block, side by side in native code. Each answer is checked before it counts as a price.

`quotes.ft`, from `examples/showcase/v1.0.0-prices/prices/src/quotes.ft`:

```fortis
import fortis.http.client { Client, Response }

export class Quote {
  export supplier: String
  export pence: Int<0..1_000_000>
}

export error Unavailable {
  code: "prices.unavailable"
}

export error NoQuotes {
  code: "prices.no_quotes"
}

export pure try func quoteOf(supplier: String, response: Response) Quote {
  if response.status != 200 {
    fail Unavailable()
  }
  let pence = response.body as Int<0..1_000_000> or fail
  return Quote(supplier: copy supplier, pence)
}

export pure try func cheapest(quotes: ListView[Quote]) Quote {
  let first = quotes.get(0) ?? fail NoQuotes()
  let mut supplier = copy first.supplier
  let mut pence: Int<0..1_000_000> = first.pence
  for q in quotes {
    if q.pence < pence {
      supplier = copy q.supplier
      pence = q.pence
    }
  }
  return Quote(supplier: move supplier, pence)
}

export async try func gather(client: Client, north: String, south: String, east: String) List[Quote] {
  scope calls {
    let a = calls.launchBlocking(fn once[copy client, copy north]() Outcome[Response] {
      return client.get(north)
    })
    let b = calls.launchBlocking(fn once[copy client, copy south]() Outcome[Response] {
      return client.get(south)
    })
    let c = calls.launchBlocking(fn once[copy client, copy east]() Outcome[Response] {
      return client.get(east)
    })
    let ra = await a or fail
    let rb = await b or fail
    let rc = await c or fail
    let mut quotes: List[Quote] = List.of()
    quotes.push(quoteOf("north", ra) or fail)
    quotes.push(quoteOf("south", rb) or fail)
    quotes.push(quoteOf("east", rc) or fail)
    return quotes
  }
}
```

`main.ft`, from `examples/showcase/v1.0.0-prices/prices/src/main.ft`:

```fortis
import fortis.host { Network, Console }
import fortis.http.client { Client }
import showcase.prices.quotes { cheapest, gather }

async try func main(network: Network, console: Console, args: List[String]) {
  let path = args.get(0) ?? "/price"
  let north = args.get(1) ?? "http://127.0.0.1:8081"
  let south = args.get(2) ?? "http://127.0.0.1:8082"
  let east = args.get(3) ?? "http://127.0.0.1:8083"
  let client = Client.create(network)
  let quotes = await gather(client, "${north}${path}", "${south}${path}", "${east}${path}") or fail
  for q in quotes {
    console.print("${q.supplier}: ${q.pence} pence")
  }
  let best = cheapest(quotes) or fail
  console.print("cheapest: ${best.supplier} at ${best.pence} pence")
}
```

Expected output:

```
north: 17 pence
south: 19 pence
east: 15 pence
cheapest: east at 15 pence
```

Review notes:

1. **Three calls, side by side**: `launchBlocking` runs each call on a thread of its own in native code. The interpreter and the VM run them in turn, with the same result. (lines 39–47)
2. **A closure lists what it takes**: `fn once[copy client, copy north]` runs once, with copies of its own. (lines 39, 42, 45)
3. **One failure ends the rest**: `await a or fail` leaves the scope, which cancels the others and waits for them. (lines 48–50)
4. **An answer becomes a price**: The body has to be a number from 0 to 1,000,000. Anything else is a failure. (lines 16–22)
5. **No quotes is a failure too**: `?? fail NoQuotes()` answers for an empty list on the line that reads it. (line 25)
6. **The network is handed in**: `main` is given `Network` and makes a client from it. Code with neither cannot send a request. (main.ft, lines 5, 10)

### A JSON web service

The routes, who may call them, which failure gives which status, the log line and the counter all stand beside the handler.

`main.ft`, from `docs/guide/web-service.md#4`:

```fortis
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network }
import fortis.http.server { PublicApi, RequestContext, get, operations, post }
import fortis.security { Algorithm, ApiKeys, Authenticators, Jwt }
import showcase.orders.access { Caller, OrderAccess }
import showcase.orders.orders { NewOrder, NoSuchOrder, Order, OrderCount, TooMany }
import showcase.orders.settings { OrdersConfig, listener }

observation OrderPlaced {
  large: Bool
}

export class OrderBook {
  maxQuantity: Int<1..1000>
  orders: Mutex[Map[Int, Order]]

  export func create(maxQuantity: Int<1..1000>) OrderBook => OrderBook(maxQuantity: maxQuantity, orders: Mutex.create(Map.default()))

  export func loaded(self) Bool => true

  @get("/orders/{id}", auth: OrderAccess.Read, failures: { NoSuchOrder: 404 })
  export PublicApi try func getOrder(self, who: Caller, id: Int<1..>) Order {
    let guard = self.orders.lockBlocking() or fail
    let orders = guard.get()
    let order = orders.get(id) or fail NoSuchOrder(id: id)
    return copy order
  }

  @get("/orders", auth: OrderAccess.Read)
  export PublicApi try func countOrders(self, who: Caller) OrderCount {
    let guard = self.orders.lockBlocking() or fail
    return OrderCount(count: guard.get().count())
  }

  @post("/orders", status: 201, auth: OrderAccess.Write, failures: { TooMany: 422 })
  export PublicApi try func placeOrder(self, who: Caller, request: RequestContext, order: NewOrder) Order {
    if order.quantity > self.maxQuantity {
      fail TooMany(limit: self.maxQuantity)
    }
    let guard = self.orders.lockBlocking() or fail
    let mut orders = guard.get()
    let next = orders.count() + 1 or fail
    let id = next as Int<1..> or fail
    let placed = Order(id: id, item: copy order.item, quantity: order.quantity, account: who.account)
    orders.set(id, copy placed)
    guard.set(move orders)
    request.log.info("order placed", id: id, quantity: order.quantity, account: who.account)
    record OrderPlaced(large: order.quantity > 10)
    return placed
  }
}

export application Orders {
  state: OrderBook
  caller: Caller
  routes: [OrderBook.getOrder, OrderBook.countOrders, OrderBook.placeOrder, operations]
  readiness: [OrderBook.loaded]
  metrics: [OrderPlaced]
  shutdownDeadline: 10s
}

try func main(network: Network, clock: Clock, environment: Environment, files: FileSystem, args: List[String]) {
  let config: OrdersConfig = Config.load(environment, files, args) or fail
  let jwt = Jwt.verifier(key: config.jwtKey, algorithm: RS256, issuer: config.issuer, audience: "orders", identify: Caller.fromClaims) or fail
  let keys = ApiKeys.header("X-Api-Key", key: config.apiKey, caller: Caller.service())
  let authenticate = Authenticators.of(move jwt, move keys)
  let tls = listener(files, config.tlsDirectory) or fail
  Orders.run(network, clock, port: config.port, tls: move tls, authenticate: move authenticate, state: OrderBook.create(config.maxQuantity)) or fail
}
```

`orders.ft`, from `docs/guide/web-service.md#1`:

```fortis
export error NoSuchOrder {
  code: "orders.no_such_order"
  payload { id: Int }
}

export error TooMany {
  code: "orders.too_many"
  payload { limit: Int }
}

export class NewOrder derive Codec {
  export item: String<scalars: 1..40>
  export quantity: Int<1..1000>
}

export class Order derive Codec {
  export id: Int<1..>
  export item: String
  export quantity: Int
  export account: Int
}

export class OrderCount derive Codec {
  export count: Int
}
```

Requests that its tests make (`docs/guide/web-service.md#5`), and the answers they require:

```
POST /orders {"item":"tea","quantity":2}
201 {"id":1,"item":"tea","quantity":2,"account":1}
POST /orders {"item":"tea","quantity":"two"}
422
GET /orders/9
404
```

Review notes:

1. **State behind a lock**: The orders sit in a `Mutex`, which a request holds while it reads or changes them. (lines 15, 23, 40)
2. **Who may call it**: `auth:` names a rule. A request with no valid caller never reaches the handler. (lines 21, 29, 35)
3. **Failures become statuses**: `NoSuchOrder: 404` is part of the route, and the handler only says `fail`. (lines 21, 25, 35, 38)
4. **Checked before it arrives**: `NewOrder` is what a body may hold. An unknown key or a value of the wrong type is answered with 422 before the handler runs. (orders.ft, lines 11–14)
5. **The log line and the counter**: `request.log` writes a line for this request, and `record` adds one to a counter in `/metrics`. (lines 47–48)
6. **The application in one block**: `operations` adds `/health`, `/ready` and `/metrics` to the routes. (lines 53–60)
7. **Everything it may touch**: `main` is given the network, the clock, the environment and the files, and passes on what each part needs. (line 62)

### A database and a transaction

One declaration is the table and the type. Taking the last item happens in a transaction, and the test runs it all against a real SQLite file.

`shop.ft`, from `docs/guide/data.md#1`:

```fortis
import fortis.data { BadRow, Busy, Conflict, Database, Unavailable }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem, Network }
import fortis.http.server { PublicApi, get, operations, post }

export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String<scalars: 1..80>
  stock: Int<0..> = 0

  export pure func inStock(self) Bool => self.stock > 0
}

export error NoSuchItem {
  code: "shop.no_such_item"
  payload { id: ItemId }
}

export error OutOfStock {
  code: "shop.out_of_stock"
  payload { id: ItemId }
}

export class Shop {
  database: Database

  export func create(database: owned Database) Shop => Shop(database: move database)
  export func databaseUp(self) Bool => self.database.reachable()

  @get("/items/{id}", failures: { NoSuchItem: 404, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func getItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let found = Item.find(db, id) or fail
    return move found or fail NoSuchItem(id: id)
  }

  @post("/items/{id}/take", failures: { NoSuchItem: 404, OutOfStock: 409, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func takeItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let mut tx = db.transaction() or fail
    let found = Item.find(tx, id) or fail
    let mut item = move found or fail NoSuchItem(id: id)
    if item.stock == 0 {
      fail OutOfStock(id: id)
    }
    item.stock = item.stock - 1
    item.save(editable tx) or fail
    move tx.commit() or fail
    return item
  }
}

export application Shopfront {
  state: Shop
  routes: [Shop.getItem, Shop.takeItem, operations]
  readiness: [Shop.databaseUp]
}

export try func openShop(files: FileSystem) Shop {
  let database = Sqlite.open(files, "shop.db") or fail
  let mut db = database.connect() or fail
  Item.createTable(editable db) or fail
  return Shop.create(move database)
}

test "a model's default and method are ordinary values" {
  let item = Item(id: ItemId(1), name: "tea")
  expect item.stock == 0
  expect !item.inStock()
}

test "a route reads and changes a stored item" (files: FileSystem, network: Network) {
  let shop = openShop(files)
  let database = Sqlite.open(files, "shop.db")
  let mut db = database.connect()
  let made = Item.create(editable db, name: "tea", stock: 1)
  let server = Shopfront.start(network, state: move shop)
  let client = server.client()
  expect client.get("/ready").status == 200
  let read = client.get("/items/1")
  expect read.status == 200
  expect Item.fromText(read.body) == made
  expect client.post("/items/1/take", json: "{}").status == 200
  expect client.post("/items/1/take", json: "{}").status == 409
  let remaining = Item.fromText(client.get("/items/1").body)
  expect remaining.stock == 0
}
```

`fortis test shop.ft` runs its tests, and they pass.

Review notes:

1. **One declaration, one table**: `model` gives `Item` its columns, their checked types and its queries. (lines 8–15)
2. **Queries have types**: `Item.find` gives an `Item` or null. There is no SQL text to build, and every value is bound as a parameter. (lines 36, 44)
3. **A transaction is an obligation**: Success has to commit `tx`. If anything fails first, it is rolled back. (lines 43, 51)
4. **Stock cannot go below zero**: `stock` is `Int<0..>`. Taking 1 away is accepted because the lines above rule out 0. (lines 12, 46–49)
5. **Writes are marked**: `editable tx` shows the call that changes the database. (line 50)
6. **A busy database has a status**: `Busy: 503` says what a client is told. (lines 33, 40)
7. **Tested over HTTP**: The test starts the service on loopback and takes the only item. The second request gets 409. (lines 75–90)

### A web form, from page to answer

The fields are a type, so the handler gets a valid booking or a form to show again. Whatever a guest types goes into the page as text.

`booking.ft`, from `docs/guide/web-apps.md#3`:

````fortis
import fortis.host { Network }
import fortis.http.client { Header }
import fortis.http.server { PublicApi, get, post }
import fortis.web.forms { Form, Shown }
import fortis.web.ssr { Body, Html, Page }

export class Booking {
  export name: String<scalars: 1..40>
  export seats: Int<1..6>
}

func bookingForm(shown: Shown[Booking]) Html[Body] => ```html
<h1>Book a table</h1>
<form method="post" action="/book">
  ${shown.input("name", label: "Name")}
  ${shown.input("seats", label: "Seats")}
  <button type="submit">Book</button>
</form>
```

pure func thanks(booking: Booking) Html[Body] => ```html
<h1>Thank you, ${booking.name}</h1>
<p>We have kept ${booking.seats} seats for you.</p>
```

export class Restaurant {
  @get("/book")
  export PublicApi func ask(self) Page => Page.html(bookingForm(Shown[Booking].blank()), title: "Book a table")

  @post("/book")
  export PublicApi func book(self, form: Form[Booking]) Page => match form {
    Valid(booking) => Page.html(thanks(booking), title: "Booked")
    Invalid(shown) => Page.html(bookingForm(shown), title: "Book a table")
  }
}

export application Bookings {
  state: Restaurant
  routes: [Restaurant.ask, Restaurant.book]
}

test "a name is only ever text, and seven seats are refused" (network: Network) {
  let server = Bookings.start(network, state: Restaurant())
  let client = server.client()
  expect client.get("/book").body.contains("<h1>Book a table</h1>")

  let form = List.of(Header.of("Content-Type", "application/x-www-form-urlencoded"))
  let booked = client.send("POST", "/book", form, "name=%3Cscript%3E&seats=2")
  expect booked.body.contains("<h1>Thank you, &lt;script&gt;</h1>")

  let refused = client.send("POST", "/book", form, "name=Ann&seats=7")
  expect refused.body.contains("Enter a whole number from 1 to 6")
}
````

`fortis test booking.ft` runs its tests, and they pass.

Review notes:

1. **What may be sent**: A name of 1 to 40 characters, and 1 to 6 seats. The handler needs no checks of its own. (lines 7–10)
2. **HTML the checker reads**: The block is checked with the rest of the program. A mis-nested tag is an error, with a line number. (lines 12–19, 21–24)
3. **Labels and messages included**: `shown.input` writes the label, the field and what was wrong with it. (lines 15–16)
4. **Always text**: The test sends `<script>` as a name, and the page says `&lt;script&gt;`. (lines 22, 48–49)
5. **Valid, or shown again**: The `match` needs both cases, so the second one cannot be forgotten. (lines 31–34)
6. **Seven seats are refused**: The message comes from the type, `Int<1..6>`. (lines 51–52)

### Limits and metrics on the route

How long a request may take, and how often one may come, are part of the route. The test shows the second request being refused.

`visits.ft`, from `docs/guide/production.md#1`:

```fortis
import fortis.host { Network }
import fortis.http.server { HttpLimits, PublicApi, Rate, get, operations }

observation Visit {
  accepted: Bool
}
export class State {
  @observe(Visit)
  @get("/visit", limits: { timeout: 5s, rate: { requests: 5, per: 1min } })
  export PublicApi func visit(self) Int {
    capture accepted = true
    record Visit(accepted: true)
    return 1
  }
}
application Service {
  state: State
  routes: [State.visit, operations]
  metrics: [Visit]
}
test "the server can lower a route ceiling" (network: Network) {
  let server = Service.start(network, state: State(), limits: HttpLimits(timeout: 2s, rate: Rate(requests: 1, per: 1min)))
  let client = server.client()
  expect client.get("/visit").status == 200
  let refused = client.get("/visit")
  expect refused.status == 429
  expect refused.header("Retry-After") != null
  expect client.get("/health").status == 200
  expect client.get("/ready").status == 200
  expect client.get("/metrics").body.contains("visit_total{accepted=\"true\"} 1")
}
```

`fortis test visits.ft` runs its tests, and they pass.

Review notes:

1. **Limits beside the path**: Five seconds for a request, and five requests a minute. (line 9)
2. **What is counted**: `observation` declares the fields, and `metrics:` turns them into a counter. (lines 4–6, 19)
3. **Watching changes nothing**: `capture` and `record` write to the records. They never feed a value back into the program. (lines 11–12)
4. **The stricter limit holds**: This server allows one request a minute, below the route's five. (line 22)
5. **Refused, and told when**: The second visit gets 429 and a `Retry-After` header. (lines 25–27)
6. **Ready to run**: `operations` adds `/health`, `/ready` and `/metrics`, where the counter is. (lines 18, 28–30)

### An architecture that is checked

The layers are declared in the package's manifest. If the domain reaches for the database, the package does not check, whoever wrote the change.

`project.yaml`, from `examples/showcase/v0.6.0-orders/orders/project.yaml`:

```yaml
schema: fortis.project/v1
name: orders
version: 0.6.0
entry: main
exports: []
dependencies:
  fortis: "1.0"
  pricing: "1.0.0"
architecture:
  style: hexagonal
  domain: [orders.domain, pricing]
  application: [orders.application]
  adapters: [orders.adapters]
```

`domain.ft`, from `examples/showcase/v0.6.0-orders/orders/src/domain.ft`:

```fortis
export class Order {
  export pence: Int
}

export interface OrderStore {
  try func save(self, order: Order)
}
```

`application.ft`, from `examples/showcase/v0.6.0-orders/orders/src/application.ft`:

```fortis
import orders.domain { Order, OrderStore }
import pricing.prices { total }

export try func place(store: dynamic OrderStore, pence: Int<0..10000>, quantity: Int<1..100>) Order {
  let order = Order(pence: total(pence, quantity))
  store.save(order) or fail
  return order
}
```

`adapters.ft`, from `examples/showcase/v0.6.0-orders/orders/src/adapters.ft`:

```fortis
import fortis.data { Database }
import orders.domain { Order, OrderStore }

model StoredOrder {
  table: "orders"
  key id: Int
  pence: Int
}

export class DatabaseOrders implements OrderStore {
  database: Database

  export func create(database: owned Database) DatabaseOrders => DatabaseOrders(database: move database)

  export try func save(self, order: Order) {
    let mut db = self.database.connect() or fail
    StoredOrder.createTable(editable db) or fail
    discard StoredOrder.create(editable db, id: 1, pence: order.pence) or fail
    let found = StoredOrder.find(db, 1) or fail
    let stored = move found or fail MissingOrder()
    if stored.pence != order.pence {
      fail MissingOrder()
    }
    move stored.delete(editable db) or fail
  }
}

error MissingOrder {
  code: "orders.missing_order"
}
```

Expected output:

```
orders  (hexagonal, checked)
  domain       domain                       no authority
    port OrderStore <- adapters.DatabaseOrders (holds Database, Db)
  domain       pricing.prices               no authority
  application  application                  no authority
  adapters     adapters                     holds Database, Db
  root         main
```

Review notes:

1. **The layers**: Each module belongs to one layer, and imports may point inward only. (lines 9–13)
2. **The domain says what it needs**: `OrderStore` is a port: something that can save an order, and nothing about how. (domain.ft, lines 5–7)
3. **The use case has no authority**: `place` works with any `OrderStore`, so a test can hand it a fake one. (application.ft, lines 4–8)
4. **The database stays at the edge**: The domain and the application may not import `fortis.data` or hold a `Database`. (adapters.ft, lines 1, 11)
5. **The adapter fills the port**: `implements OrderStore` is checked, so the two cannot drift apart. (adapters.ft, lines 10, 15)

## Try it

On Linux (x86-64 or ARM64) or a Mac with Apple silicon, with Python 3.12 or later:

```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
export PATH="$HOME/.fortis/bin:$PATH"
fortis new hello
cd hello
fortis test .
fortis run .
```

The same program runs on the definitional interpreter (`fortis run`), the development VM (`fortis run --vm`) and native code (`fortis build`, which also needs Rust), and all three must agree.

## Roadmap

- **v0.0.1**: write, check, run, build, format and test programs. Modules, functions, classes, enums, ownership and failures.
- **v0.0.2**: code that says only what matters. Fewer markers, capabilities as parameters and built-in logging.
- **v0.1.0**: model a domain. Refinements, newtypes, conversions, interfaces, generics, contracts, text and collections.
- **v0.2.0**: trust effects and test properly. Checked effects and capabilities, and property tests.
- **v0.3.0**: build a web service. An HTTP server with health, readiness and metrics built in, typed configuration and secrets, authentication and authorisation.
- **v0.3.1**: keep a web service's data. SQLite and typed queries.
- **v0.4.0**: build web apps. Checked HTML, typed forms, cookie sessions with CSRF protection, and migrations.
- **v0.5.0**: run it in production. OpenTelemetry traces, timeouts, rate limits and readiness.
- **v0.6.0**: organise code. Packages with dependencies and lockfiles, and checked architecture.
- **v0.7.0 to v0.9.0**: async in your own code, a complete standard library, and the review, editor and agent tools for large code bases.
- **v1.0.0**: rely on it. Edition 1 and the stability promise, `fortis migrate`, and blocking work on OS threads in native code.
- **v1.0.1**: say where it can connect. A program limited to the hosts you name, container images, more programs that check and build natively, and every error code explained.
- **v1.1.0 (latest)**: build the whole service. Install without compiling, `fortis new` and a tutorial, `--watch` and your editor; jobs and schedules, monitoring with `fortis metrics`, an OpenAPI document and file uploads; `fortis doc`; list literals, `regex` blocks, newtype arithmetic and parameter coercions.

## Who makes Fortis

Pickering Technologies Ltd, known as PickTech: a small, remote-first British software consultancy, run by Richard Pickering, that builds websites and apps and gives senior engineering help. [About PickTech](https://picktech.co.uk/about).

## Licence

Developed by Pickering Technologies Ltd. Released under the MIT License.
