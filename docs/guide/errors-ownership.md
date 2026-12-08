# Errors: ownership and closures

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 7, LR 8.*

Every value in Fortis has one owner, and every other use of it is a loan or a transfer that the line says out loud.
The codes on this page are what the checker reports when a line leaves that unsaid, or when two uses of one value
cannot both be true. The chapters behind them are [Ownership](07-ownership.md) and
[Functions and closures](08-functions.md) (LR 7, LR 8). The other classes are in [the index of codes](errors.md).

## E-OWN-001: a value is reused without saying how (LR 7.5)

You assigned, returned, stored or handed over a value that already has an owner, and the line does not say what
should happen to that owner. Three things could: the new place gets its own duplicate (`copy`), it only looks at the
original (`alias`), or it takes the value and the original is gone (`move`). In many languages `=` picks one of these
silently. Fortis refuses to guess, because the three cost different things and behave differently afterwards.

```fortis
// reject: E-OWN-001
func main() {
  let basket: List[String] = List.of("tea", "milk")
  let saved = basket              // reject: E-OWN-001
}
```

Write the marker that says what you mean. The message names all three, and its correction writes `copy`, or `move` where
the value cannot be copied.

```fortis
// accept
test "a copy is independent of its source" {
  let mut basket: List[String] = List.of("tea", "milk")
  let saved = copy basket
  basket.push("bread")
  expect saved.count() == 2
  expect basket.count() == 3
}
```

The same code has two other common causes. Calling a method that changes its receiver on a plain `let` is one: the
binding cannot change, so declare it `let mut`.

```fortis
// reject: E-OWN-001
func main() {
  let basket: List[String] = List.of("tea")
  basket.push("milk")             // reject: E-OWN-001
}
```

The other is returning what a collection only lends you. `names.get(0)` is a loan of the list's own element, so a
function that promises an owned result copies it: `let first = names.get(0)`, then `return copy first`. A trivial value,
such as an `Int` or a `Bool`, never needs `copy`, `alias` or `move`. Only lending it to be changed is marked: `editable
count`.

*Read more:* [Markers and where they are needed](07-ownership.md#markers-and-where-they-are-needed), LR 7.5, LR 7.6.
If you wrote `copy` and it was refused, see `E-OWN-002`. If you assign a new value to a plain `let`, that is
`E-NAM-002` (LR 5.1).

## E-OWN-002: this value cannot be copied (LR 7.5)

`copy` makes an independent duplicate, and some values have none. A `Shared` handle is counted, a capability or
another resource stands for one real thing, and a type parameter `T` might be any of these. The same code appears
when a loan of such a value is used where an owned one is expected, because the only way to get one would be to copy.

```fortis
// reject: E-OWN-002
class Settings {
  export name: String
}

func main() {
  let first = Shared.create(Settings(name: "production"))
  let second = copy first         // reject: E-OWN-002
}
```

For a `Shared` or `Weak`, ask for another handle with `retain()`, which says at the line that the count goes up.

```fortis
// accept
class Settings {
  export name: String
}

test "two handles, one value" {
  let first = Shared.create(Settings(name: "production"))
  let second = first.retain()
  expect second.name == "production"
}
```

For a generic function, say that the type must be copyable: `where T implements Copyable`. For anything else, lend
the value (`alias`), or move it.

*Read more:* [Shared ownership](07-ownership.md#shared-ownership),
[Trivial and copyable types](06-types.md#trivial-and-copyable-types), LR 7.5, LR 7.8, LR 6.11. A missing marker is
`E-OWN-001`.

## E-OWN-010: a loan conflicts with another loan (LR 7.3)

At any moment a value has either one exclusive loan, which may change it, or any number of read loans, never both.
Here something still holds a loan of the value, and the line takes another that cannot live beside it. A loan held by
a binding lasts until the end of the block that declares the binding, not until its last use.

```fortis
// reject: E-OWN-010
test "read while changing" {
  let mut basket: List[String] = List.of("tea")
  let first = basket.get(0)
  basket.push("milk")             // reject: E-OWN-010
}
```

The rule is what makes `first` safe to read: `push` may have to move the list's storage, and `first` would then point
at nothing. Close a block around the first loan, so that it has ended before the change.

```fortis
// accept
test "read, then change" {
  let mut basket: List[String] = List.of("tea")
  {
    let first = basket.get(0)
    expect first != null
  }
  basket.push("milk")
  expect basket.count() == 2
}
```

A copy works too, when you need the value for longer than the block.

*Read more:* [Loans are lexical](07-ownership.md#loans-are-lexical), LR 7.3. `E-OWN-010` is a second loan that
conflicts; `E-OWN-011` is the owner itself being used while it is lent. A closure that captures one value twice, at
least once as `editable`, gives this code as well (LR 8.3).

## E-OWN-011: the owner is used while it is lent (LR 7.3)

A value that is lent exclusively cannot be used under its own name until the loan ends, and a value that is lent for
reading cannot be moved, reassigned or changed. The record names the binding that holds the loan, and says when the loan
ends.

```fortis
// reject: E-OWN-011
class Counter {
  export value: Int
}

test "the owner is suspended" {
  let mut counter = Counter(value: 0)
  let edit = editable counter
  edit.value = 1
  expect counter.value == 1       // reject: E-OWN-011
}
```

While `edit` may change the counter, nobody else may look at it: a reader would see a value that is only half changed.
End the loan first, by closing its block.

```fortis
// accept
class Counter {
  export value: Int
}

test "the loan has ended" {
  let mut counter = Counter(value: 0)
  {
    let edit = editable counter
    edit.value = 1
  }
  expect counter.value == 1
}
```

Often the binding is not needed at all: `counter.value = 1` changes the owner directly.

*Read more:* [Loans are lexical](07-ownership.md#loans-are-lexical), LR 7.3. If you come from Rust, note that a loan
here does not end at its last use ([Fortis for Rust readers](from-rust.md)). Its neighbour is `E-OWN-010`, two loans that
conflict.

## E-OWN-012: one argument takes what another argument uses (LR 5.7)

Arguments are evaluated from left to right. An earlier argument has already reserved a value for the call, and a later
one moves it, assigns it or asks for it exclusively before the call has begun.

```fortis
// reject: E-OWN-012
class Buffer {
  export bytes: Int
}

func resize(target: editable Buffer, size: Int) {
  target.bytes = size
}

func sizeOf(buffer: owned Buffer) Int => buffer.bytes

func main() {
  let mut buffer = Buffer(bytes: 8)
  resize(editable buffer, sizeOf(move buffer))   // reject: E-OWN-012
}
```

Work the second argument out first, on its own line, and do not consume the value the call still needs.

```fortis
// accept
class Buffer {
  export bytes: Int
}

func resize(target: editable Buffer, size: Int) {
  target.bytes = size
}

func sizeOf(buffer: Buffer) Int => buffer.bytes

test "one step at a time" {
  let mut buffer = Buffer(bytes: 8)
  let size = sizeOf(buffer)
  resize(editable buffer, size)
  expect buffer.bytes == 8
}
```

*Read more:* [Evaluation order](05-statements.md#evaluation-order), LR 5.7, LR 7.3. The same clash between two
statements, rather than two arguments, is `E-OWN-010` or `E-OWN-011`.

## E-OWN-020: the value has been moved away (LR 7.4)

`move` hands a value to a new owner, and the old name then holds nothing. This line uses the old name. The checker
follows every path, so a value moved in one branch of an `if` counts as gone after it, unless that branch leaves the
function.

```fortis
// reject: E-OWN-020
func total(items: owned List[Int]) Int => items.count()

func main() {
  let items = List.of(1, 2, 3)
  discard total(move items)
  discard items.count()           // reject: E-OWN-020
}
```

First ask whether the function needs to own its argument. `total` only reads, so it can take a plain parameter, which
borrows for the call, and the caller keeps its list.

```fortis
// accept
func total(items: List[Int]) Int => items.count()

test "a plain parameter borrows" {
  let items = List.of(1, 2, 3)
  expect total(items) == 3
  expect items.count() == 3
}
```

Where the function does need to own the value, pass `copy items`, or give a `let mut` binding a new value after the
move.

*Read more:* [Moves](07-ownership.md#moves), LR 7.4. A value that a `defer` still needs is `E-DEF-002` (LR 12.1), and
moving only a field is `E-OWN-040` (LR 7.2).

## E-OWN-030: a trivial class holds a field that is not trivial (LR 6.11)

A `trivial class` is a promise that its values are plain bits: they are copied without a marker, and nothing happens
when they are dropped. `Int`, `Bool` and other trivial classes keep that promise. A `String`, a `List` or anything
that owns storage does not.

```fortis
// reject: E-OWN-030
trivial class Tag {               // reject: E-OWN-030
  export name: String
}

func main() {
}
```

Drop the word `trivial`, and the class is an ordinary owned value whose copies are written. Or keep it, and make every
field trivial.

```fortis
// accept
trivial class Point {
  export x: Int
  export y: Int
}

test "a trivial value needs no marker" {
  let a = Point(x: 1, y: 2)
  let b = a
  expect a.x == b.x
}
```

*Read more:* [Trivial and copyable types](06-types.md#trivial-and-copyable-types), LR 6.11.

## E-OWN-040: part of a value cannot be moved out (LR 7.2)

A value is moved whole or not at all. Moving one field would leave an object with a hole in it: every later use, and
the cleanup at the end, would have to know which parts are still there.

```fortis
// reject: E-OWN-040
class Order {
  export id: Int
  export lines: List[String]
}

func main() {
  let order = Order(id: 7, lines: List.of("tea"))
  let lines = move order.lines    // reject: E-OWN-040
}
```

Take the whole value apart with a pattern. Each part gets a name and an owner of its own, and `order` is gone.

```fortis
// accept
class Order {
  export id: Int
  export lines: List[String]
}

test "take it apart" {
  let order = Order(id: 7, lines: List.of("tea"))
  let Order(id: id, lines: lines) = move order
  expect id == 7
  expect lines.count() == 1
}
```

If the order must stay whole, `copy order.lines` duplicates the field and `alias order.lines` borrows it.

*Read more:* [Places and owners](07-ownership.md#places-and-owners),
[Ownership in patterns](09-classes.md#ownership-in-patterns), LR 7.2.

## E-OWN-050: a returned loan comes from the wrong parameter (LR 7.6)

A function that returns a loan names the one parameter it borrows from, as in `StringView from a`. The caller relies on
that: it keeps `a` lent while it uses the result, and is free to change or drop `b`. This path lends from `b`.

```fortis
// reject: E-OWN-050
class User {
  export name: String
}

pure func longer(a: User, b: User) StringView from a {
  if a.name.scalarCount() > b.name.scalarCount() {
    return alias a.name
  }
  return alias b.name             // reject: E-OWN-050
}

func main() {
}
```

A result has one origin, so a function that may pick either value returns one that the caller owns.

```fortis
// accept
class User {
  export name: String
}

pure func longer(a: User, b: User) String {
  if a.name.scalarCount() > b.name.scalarCount() {
    return copy a.name
  }
  return copy b.name
}

test "the caller owns the result" {
  expect longer(User(name: "Ada"), User(name: "Brian")) == "Brian"
}
```

*Read more:* [Parameters, receivers and returns](07-ownership.md#parameters-receivers-and-returns), LR 7.6. Lending
something that belongs to the function itself is `E-OWN-051`.

## E-OWN-051: a loan would outlive its owner (LR 7.6)

The line keeps or returns a loan of a value that is about to be destroyed. The owner is a local of the function, or a
temporary that nobody holds and that ends with the statement.

```fortis
// reject: E-OWN-051
func main() {
  let trimmed = (" tea " as String).trim()   // reject: E-OWN-051
}
```

`trim()` gives a view into the text, not new text. Here the text is a temporary, so the view would point at storage
that is gone on the next line. Give the owner a name that lives at least as long as the view.

```fortis
// accept
test "the owner outlives its view" {
  let text: String = " tea "
  let trimmed = text.trim()
  expect trimmed == "tea"
}
```

In a function, the same mistake is returning a view of a local. Return the owned value instead, and let the caller take
the view. A function whose result is declared `from` a parameter must lend on every path, or return `null` where the
result is optional: it cannot sometimes return a fresh value of its own.

*Read more:* [Parameters, receivers and returns](07-ownership.md#parameters-receivers-and-returns), LR 7.6, LR 7.9.
Storing a loan in a field or a collection is `E-OWN-053` (LR 7.7).

## E-OWN-052: a `defer` uses a loan that has already ended (LR 12.1)

A `defer` block runs when its block exits, and by then the loans that the block's bindings hold have ended. This one
uses such a binding, so it would read through a loan that no longer exists.

```fortis
// reject: E-OWN-052
func run(names: List[String]) Int {
  let first = alias names
  defer { discard first.count() } // reject: E-OWN-052
  return first.count()
}

func main() {
}
```

Name the owner in the `defer` instead of the loan. The owner is still there when the deferred work runs.

```fortis
// accept
func run(names: List[String]) Int {
  defer { discard names.count() }
  let first = alias names
  return first.count()
}

test "the owner is still there" {
  expect run(List.of("Ada")) == 1
}
```

*Read more:* [`defer`](12-async.md#defer), LR 12.1. A value that is moved away before the `defer` runs is `E-DEF-002`.

## E-OWN-053: a loan cannot be stored (LR 7.7)

A loan lives in a local binding, in a parameter, or in a result that names its origin. It is never kept in a field, a
collection, a `Shared` or a `Mutex`. The one exception is a view that is `from static`, such as a string literal, whose
text never goes away. `StringView`, `ListView` and the standard cursors are loans too, although they look like ordinary
values.

```fortis
// reject: E-OWN-053
class Line {                      // reject: E-OWN-053
  export number: Int
  export text: StringView
}

func main() {
}
```

A stored loan would make its owner's lifetime depend on every object that holds it, and a reader could no longer see
it in one function. Store the value itself.

```fortis
// accept
class Line {
  export number: Int
  export text: String
}

test "the line owns its text" {
  let source: String = " first "
  let line = Line(number: 1, text: source.trim() as String)
  expect line.text == "first"
}
```

`as String` turns a view into text of its own. Where the copy would cost too much, keep a position into the source, or
pass the source to each call that needs it.

A string literal is a view as well, and a list made from literals alone, where nothing states its type, has this error.
Give the binding its type, and the literals become owned text: `let names: List[String] = List.of("Ada", "Grace")`.

*Read more:* [Views, cursors and no stored loans](07-ownership.md#views-cursors-and-no-stored-loans), [Collections store
values](07-ownership.md#collections-store-values-lr-77), LR 7.7. A result that is a view must name its origin, as in
`StringView from a`: without it, the code is this one. Returning a loan of a local is `E-OWN-051`.

## E-OWN-090: a shape that has no safe form (LR 7.10)

Native Fortis compiles to safe Rust. A few combinations make sense one part at a time but have no safe Rust form, and
the checker refuses them rather than use `unsafe` code or add a hidden copy. The one you can meet is a closure that
changes its captures (`fn mut`) put into a `Shared`: every holder of the handle could then call it at the same time.
When the closure also borrows what it changes, as here, the loan it stores is reported too.

```fortis
// reject: E-OWN-090, E-OWN-053
func main() {
  let mut count = 0
  let mut bump = fn mut[editable count]() Void {
    count = Int.saturatingAdd(count, 1)
  }
  let shared = Shared.create(move bump)   // reject: E-OWN-090, E-OWN-053
}
```

Share the state, not the closure. An atomic or a `Mutex` is made for being changed by several holders.

```fortis
// accept
test "share the state" {
  let count = Shared.create(AtomicInt.create(0))
  let other = count.retain()
  discard other.fetchAdd(1)
  expect count.load() == 1
}
```

*Read more:* [The Rust-expressible subset](07-ownership.md#the-rust-expressible-subset),
[Sharing data between tasks](12-async.md#sharing-data-between-tasks), LR 7.10, LR C.2. A shape that an earlier rule
already excludes keeps that rule's code, most often `E-OWN-053`.

## E-FUN-010: the closure does more than its kind allows (LR 8.2)

There are three kinds of closure. `fn` may be called any number of times and changes nothing it captured, `fn mut` may
change its captures, and `fn once` may use them up and is called once. The body here needs a stronger kind than the one
written.

```fortis
// reject: E-FUN-010
func main() {
  let mut count = 0
  let bump = fn[editable count]() Void {
    count = Int.saturatingAdd(count, 1)   // reject: E-FUN-010
  }
}
```

Write the kind that the body needs. The closure itself then changes when it is called, so it is bound with `let mut`.

```fortis
// accept
test "a closure that counts" {
  let mut count = 0
  {
    let mut bump = fn mut[editable count]() Void {
      count = Int.saturatingAdd(count, 1)
    }
    bump()
    bump()
  }
  expect count == 2
}
```

*Read more:* [Three kinds of closure](08-functions.md#three-kinds-of-closure), LR 8.2. Calling a `fn mut` that is bound
with a plain `let` is `E-OWN-001` (LR 7.5).

## E-FUN-011: a closure uses a name it did not capture (LR 8.3)

A closure that is stored in a binding, returned or kept must list what it takes from the function around it, with a
marker for each: `[alias names]`, `[editable total]`, `[move file]` or `[copy title]`. A trivial value needs no marker:
`[limit]` copies it. A name in the body that is not in the list is refused, so a reader always sees what a closure
holds on to.

```fortis
// reject: E-FUN-011
func main() {
  let limit = 3
  let above = fn(n: Int) Bool => n > limit   // reject: E-FUN-011
}
```

Add the name to the capture list.

```fortis
// accept
test "the closure says what it holds" {
  let limit = 3
  let above = fn[limit](n: Int) Bool => n > limit
  expect above(5)
  expect !above(2)
}
```

A closure written directly as the argument of a plain function parameter is only lent for the call, so it may read the
names around it without a list: `numbers.countWhere(fn(n: Int) Bool => n > limit)`. A parameter that is `owned`, such as
the work given to `launchBlocking`, keeps the closure, so there the list is needed.

*Read more:* [Capture lists](08-functions.md#capture-lists), LR 8.3.
