# Functions and closures

<!-- covers: LR 8 -->
*Human mode. Agent mode: [Functions and closures, by rule](../agent/08-functions.md). Source of truth: LR 8.*

Functions are where most Fortis code lives, and their heads carry more information than in most languages: what
the function may do (its modifiers), what it does with each argument (the parameter modes of
[Ownership](07-ownership.md)) and, for a lambda, exactly which outside values it can see and how. This chapter
covers named functions, lambdas and their three kinds, capture lists and function types.

## Named functions

A function head lists, in this order: the aspects applied to it (one per line above the head), `export`, any
named contracts, then the modifiers `pure`, `noalloc`, `async`, `try`, `recovers` and `coercion`, then `func`, the
name, type parameters, parameters, the success type and an optional `from` or `where` clause (LR 8.1):

```fortis
// illustrative
[@aspect(args) …]
[export] [Contract …] [pure] [noalloc] [async] [try] [recovers] [coercion] func name[TypeParams](params) ReturnType [from …] [where …] { body }
```

The modifiers always appear in that order (LR 8.1). Every parameter has a type, and the success type is written
unless it is `Void`: `func greet(console: Console) { … }` returns nothing (LR 8.1). Older code writes `Void` there
too; it is still accepted, and `fortis fmt` drops it. A function type keeps its result, `fn(Int) Void`, and so does
a lambda whose block returns a non-`Void` value; a `Void` block may omit it (LR 8.2, LR 8.4). What each modifier means:

- `try`: the function may fail; a caller receives an `Outcome` it must deal with (LR 8.1, LR 10.1).
- `async`: the function may suspend; a caller receives a `Future` (LR 8.1, LR 12.3).
- `recovers`: the function discharges a failure without reporting it (LR 8.1, LR 10.4).
- `pure` and `noalloc`: claims the checker verifies (LR 8.1, LR 11.2).
- `coercion`: a parameter may name the function to turn its arguments into what the body sees; it implies `pure`
  ([Parameter coercions](#parameter-coercions), LR 8.5).

`try`, `async` and `recovers` change what a caller gets, so a function must write them whenever its body has the
effect. `pure` and `noalloc` are promises a function may choose to make, and callers can rely on them only when
they are written (LR 11.3). [Effects and contracts](11-effects.md) covers all five in depth.

A body is a block, or `=> expression` for a function whose body is one expression (LR 8.1):

```fortis
// accept
import fortis.host { Console }

pure func square(n: Int<-1000..1000>) Int => n * n

pure func describe(n: Int<-1000..1000>) String {
  let s = square(n)
  return "${n} squared is ${s}"
}

func main(console: Console) {
  console.print(describe(12))
}
```

```output
12 squared is 144
```

A named function used as an expression becomes a non-capturing `fn` with its declared signature. You can bind
it with `let` or pass its name wherever a callable is expected (LR 8.1). Written owner arguments or a complete
expected function type fix generic parameters; if any remain unresolved, call it directly or wrap a typed lambda.

```fortis
// accept
import fortis.host { Console }

pure func increment(n: Int) Int => Int.saturatingAdd(n, 1)

pure func applyTwice(f: pure fn(Int) Int, x: Int) Int => f(f(x))

func main(console: Console) {
  console.print("${applyTwice(increment, 5)}")
}
```

```output
7
```

## Lambdas

A lambda is written `fn`, an optional capture list in brackets, the parameters, the return type and a body
(LR 8.2). It takes the same modifiers as a named function, in the same order, and must write `async`, `try` and
`recovers` when its body has those effects; `pure` and `noalloc` may be written and are otherwise inferred; the
formatter prints no inferred one back, and keeps one you wrote, because the function type the lambda is passed to
already says what it must be (LR 8.2). A block body writes its return type; an expression body may leave it out, `fn(t) => t.isOpen()`, and it
is then the result type of the function type the lambda is passed to, or the body's own type where that is a type
parameter (LR 8.2). Parameter types may be left out only when the lambda is passed directly to a parameter whose
function type supplies them (LR 8.2). Lambdas are not generic.

```fortis
// accept
import fortis.host { Console }

func main(console: Console) {
  let numbers = List.of(3, 8, 1, 6)
  let evens = numbers.filter(fn(n: Int) Bool => n % 2 == 0)
  let doubled = numbers.map(fn(n) Int => Int.saturatingMul(n, 2))
  console.print("${evens.count()} even, first doubled ${doubled.first() ?? 0}")
}
```

```output
2 even, first doubled 6
```

The second lambda leaves out its parameter's type, because `map`'s parameter already says what it receives.

### Three kinds of closure

Every lambda is one of three kinds. A literal written directly into a call can infer its kind; stored and
returned lambdas write it. The kind says how often the closure may run and whether it changes its captures
(LR 8.2):

| Kind | It may | Called | A call looks like |
|---|---|---|---|
| `fn` | read its captures | any number of times | `f(x)` |
| `fn mut` | also change what it captured | any number of times; the binding must be `let mut` | `f(x)` |
| `fn once` | also move a capture out | exactly once; the call consumes it | `move f(x)` |

Calling a `fn mut` takes an exclusive loan of the closure, and its `let mut` binding already says that it changes,
so the call is written `bump()`; calling a `fn once` consumes it, so it is written `move finish()` (LR 7.5,
LR 8.2). Older code writes `editable bump()`; it is still accepted, and `fortis fmt` rewrites it.

```fortis
// accept
import fortis.host { Console }

func main(console: Console) {
  let mut total = 0
  {
    let mut add = fn mut[editable total](n: Int) Void {
      total = Int.saturatingAdd(total, n)
    }
    add(4)
    add(6)
  }
  console.print("total ${total}")
  let name = "ada" as String
  let takeName = fn once[move name]() String {
    return move name
  }
  let taken = move takeName()
  console.print("took ${taken}")
}
```

```output
total 10
took ada
```

The inner block around `add` matters: `add` holds an exclusive loan of `total` for as long as `add` exists
(LR 8.3), so `total` can be read again only after the block that declares `add` has ended.

A lambda whose body needs a stronger kind than it declares is rejected with `E-FUN-010`, which names the capture
and the use (LR 8.2). Here a `fn` writes to its capture:

```fortis
// reject: E-FUN-010
func main() {
  let mut count = 0
  let bump = fn[editable count]() Void {
    count = Int.saturatingAdd(count, 1)     // reject: E-FUN-010
  }
}
```

Declaring `fn mut` fixes it. A `move` capture alone does not make a closure `fn once`; what matters is whether the
body moves the captured value out (LR 8.2). Declaring a stronger kind than the body needs is allowed (LR 8.2).

The binding that holds a `fn mut` must be `let mut`, because each call changes it. Through a `let mut` binding the
call needs no `editable`, since the declaration already says it (LR 7.5); through a `let` binding it is an
ownership error:

```fortis
// reject: E-OWN-001
func main() {
  let mut total = 0
  let add = fn mut[editable total](n: Int) Void {
    total = Int.saturatingAdd(total, n)
  }
  add(4)                                    // reject: E-OWN-001
}
```

And a `fn once` really runs once: after `move finish()` the closure is gone, and a second call is a use after move
(LR 7.4, LR 8.2):

```fortis
// reject: E-OWN-020
func main() {
  let name = "ada" as String
  let finish = fn once[move name]() String {
    return move name
  }
  let first = move finish()
  let second = move finish()                // reject: E-OWN-020
}
```

## Capture lists

A stored or returned lambda lists the outside locals and parameters it uses, each with a marker that says how: `copy x`, `alias x`,
`editable x` or `move x`. A trivial value such as an `Int` may be listed bare (`[threshold]`), which copies it
(LR 8.3). The list is written only when it is not empty: a lambda with no captures has no brackets (LR 8.2).

```fortis
// accept
import fortis.host { Console }

func main(console: Console) {
  let threshold = 4
  let prefix = "item" as String
  let numbers = List.of(1, 5, 2, 8)
  let above = numbers.countWhere(fn(n: Int) Bool => n > threshold)
  let labels = numbers.map(fn(n: Int) String => "${prefix} ${n}")
  console.print("${above} above ${threshold}; ${labels.first() ?? "none"}")
}
```

```output
2 above 4; item 1
```

These two lambdas are written directly as arguments to non-`owned` callback parameters, with no capture
list or `mut`/`once`, so their captures and kind are inferred (LR 8.2, LR 8.3). Reading a trivial local
copies it; reading another place takes an `alias`; assigning or passing it editable takes an `editable`
capture and infers `fn mut`. Parentheses around the literal make no difference. Field paths loan their
owner, and the ordinary loan, authority and region checks still apply. A move out is never inferred: write
`fn once[move value]`.

A stored, returned or field lambda, one passed to an `owned` parameter, or one with a written capture list
or kind still lists every capture. A missing name is `E-FUN-011`. Module-level constants, functions, types
and module aliases are never captures and need no entry (LR 8.3).

```fortis
// reject: E-FUN-011
func main() {
  let limit = 3
  let numbers = List.of(1, 5, 2, 8)
  let above = fn(n: Int) Bool => n > limit     // reject: E-FUN-011
  let over = numbers.countWhere(above)
}
```

Captures are evaluated, left to right, when the lambda expression is evaluated, not when it is called (LR 8.3).
Capturing a field path such as `alias self.lines` captures that path and takes the matching loan of its owner for
as long as the closure lives (LR 8.3). The loan rules of [Ownership](07-ownership.md) apply to captures as they do
everywhere: two captures of one owner where one of them is `editable` conflict (`E-OWN-010`, LR 8.3).

```fortis
// reject: E-OWN-010
func main() {
  let mut count = 0
  let mut both = fn mut[editable count, alias count]() Void {   // reject: E-OWN-010
    count = 1
  }
}
```

### Closures that hold loans

A closure that captures by `alias` or `editable` holds loans, and it cannot outlive them (LR 8.3). Passing such a
closure to an ordinary callback parameter, as above, needs nothing special: the callee only borrows the closure
for the call. Returning one, or passing it to an `owned fn` parameter, is different: the type must name the region
the closure lives in, with `from` (LR 8.3, LR 8.4).

```fortis
// accept
import fortis.host { Console }

class Limit {
  export value: Int
}

func above(limit: Limit) fn(Int) Bool from limit {
  return fn[alias limit](n: Int) Bool => n > limit.value
}

func countWhere(items: List[Int], keep: fn(Int) Bool) Int {
  let mut n = 0
  for item in items {
    if keep(item) {
      n = Int.saturatingAdd(n, 1)
    }
  }
  return n
}

func main(console: Console) {
  let limit = Limit(value: 3)
  let check = above(alias limit)
  console.print("${countWhere(List.of(1, 5, 2, 8), check)} above ${limit.value}")
}
```

```output
2 above 3
```

The caller writes `alias limit`, because the result keeps a loan of `limit` past the call (LR 7.6). Without
`from limit`, the closure's loan would have nowhere to live, and the checker rejects the function (LR 8.3).

A closure is never stored in a field together with a loan, because fields never store loans (LR 7.7, LR 8.3).

### Closures and linear values

A closure that captures a linear value by `move` (an `Outcome`, a `Future`, a `Task`) owns an obligation, so it
must run exactly once: it must be `fn once`, and a `fn` or `fn mut` that captures one is `E-OBL-006` (LR 8.3).
Here the closure is also never called, so the obligation it owns is dropped as well, which is `E-OBL-001` on the
same line (LR 6.12):

```fortis
// reject: E-OBL-006, E-OBL-001
export error Oops {
  code: "demo.oops"
}

pure try func risky() Int {
  fail Oops()
}

recovers func run() Int {
  let pending = risky()
  let mut later = fn mut[move pending]() Int {             // reject: E-OBL-006, E-OBL-001
    return 0
  }
  return 0
}

func main() {
}
```

The repair is `fn once`, called exactly once with `move later()`, with a body that consumes what it captured
(LR 8.3).

## Parameter coercions

A parameter can name the function that turns each argument into the value the body needs. The function is marked
`coercion`, and the parameter writes `coerced by` and its name after the type the body sees (LR 8.5):

```fortis
// accept
import fortis.host { Console }

// A width as the report helpers take it: any number, clamped.
coercion func clampWidth(n: Int) Int<0..1000> => Int.clamp(n, 0, 1000)

pure func rule(width: Int<0..1000> coerced by clampWidth) String => "+${"-".repeat(width)}+"

pure func indent(depth: Int<0..1000> coerced by clampWidth) String => " ".repeat(depth)

func main(console: Console) {
  console.print(rule(3))
  console.print("${indent(-2).scalarCount()}")
}
```

```output
+---+
0
```

Callers pass what the coercion takes, here any `Int`, and the body sees what it gives, an `Int<0..1000>`, so its
arithmetic is proved. Nothing is coerced by type: the head names the function that runs, so a reader, and an
editor's "go to definition", follows the name to its code. A coercion is an ordinary function, which tests call
directly, and it is `pure`: it computes from its one argument alone.

A coercion may turn a value into a different type altogether, and it may fail. One marked `try` makes the
function that names it `try`, and its failure is the call's, before the body runs:

```fortis
// accept
error UnknownItem {
  code: "orders.unknown_item"
}

// An order as partners send it.
class OrderForm {
  export sku: String
  export quantity: Int<1..100>
}

// An order as the shop works with it.
class OrderRequest {
  export item: String
  export quantity: Int<1..100>
}

// An order request from the form: the SKU must name an item the shop sells.
try coercion func orderRequest(form: OrderForm) OrderRequest {
  if form.sku != "TEA-01" {
    fail UnknownItem()
  }
  return OrderRequest(item: "tea", quantity: form.quantity)
}

pure try func summary(order: OrderRequest coerced by orderRequest) String => "${order.quantity} x ${order.item}"

test "a known SKU becomes an order" {
  expect summary(OrderForm(sku: "TEA-01", quantity: 2)) == "2 x tea"
}

test "an unknown SKU is refused before the body runs" {
  expect summary(OrderForm(sku: "XYZ-99", quantity: 2)) fails UnknownItem
}
```

The coercions run when the function is entered, in parameter order, before the hooks of its aspects, which see the
coerced values (LR 11.8). A function value, a call through an interface and a default all go through them: a
default has the type callers pass and is coerced like any argument.

Name a coercion where it says something the body should not have to: at a boundary, where a wire model becomes a
domain value (an HTTP handler's body, [From the wire to the domain](web-service.md#from-the-wire-to-the-domain)), or
where several functions share it, as `rule` and `indent` share `clampWidth`. A clamp or a default that one function
needs reads better in that function's body:

```fortis
// accept
pure func search(name: String<scalars: 1..20>, limit: Int<1..10>?) String {
  let n = limit ?? 1
  return "${n} of ${name}"
}

test "one result unless the caller asks for more" {
  expect search("tea", null) == "1 of tea"
  expect search("tea", 3) == "3 of tea"
}
```

The standard library marks `Text.lower`, `Text.upper`, `Text.nfc` and `Text.nfd` as coercions, so a parameter can
normalise text: `name: String coerced by Text.lower`. `Text.trim` is one too: it lends the body the argument without
its leading and trailing white space, allocating nothing, so a `noalloc` function may name it.

## Function types

A function type names the kind, the parameter types with their modes, the return type and the modifiers
(LR 8.4):

```fortis
// illustrative
fn(Int) Bool
pure fn(StringView) Int
fn mut(editable Buffer) Void
try fn once(owned Job) Void
async fn(Request) Response
```

A callable fits a function type when its kind is no more demanding (`fn` fits where `fn mut` or `fn once` is
asked for), its parameter modes match exactly, and its modifiers are at least as strong: a `pure` callable fits a
plain `fn`, and a callable that cannot fail fits a `try fn` (LR 8.4). The reverse is never allowed: function types
are nominal in their modifiers, so an ordinary callback cannot be passed where a `pure fn` is required (LR 8.4).

```fortis
// reject: E-TYP-040
import fortis.host { Console }

pure func applyPure(f: pure fn(Int) Int, x: Int) Int => f(x)

func noisy(console: Console, n: Int) Int {
  console.print("called")
  return n
}

func main(console: Console) {
  discard applyPure(fn[alias console](n: Int) Int => noisy(console, n), 1)   // reject: E-TYP-040
}
```

A lambda literal whose body has no effect that `pure` excludes is `pure` without saying so, which is why the
lambdas passed to `filter` and `map` above needed no modifier (LR 8.2, LR 11.3).

### Closures in collections: `dynamic fn`

Function values keep their `try` and `async` result types through arguments, returns, optional values and
storage. A callable in an anonymous record can be called directly; a class field uses `(holder.callback)(x)`.
Ordinary callable fields keep their concrete environment, and distinct return paths can keep an inline
choice of environments. Write `dynamic fn` where an owned boxed callable is intended (LR 8.1, LR 8.4,
X-790, X-791). This representation rule does not make a function value copyable.

Each lambda has its own concrete type, which is what lets the backend compile it without boxing (LR 8.4). A list
or map whose element type is a declared function type, `List[fn(Int) Int]`, holds different lambdas, given together
(`let steps: List[fn(Int) Int] = [inc, double]`) or one `push` or `set` at a time, with no box. With no such type
written, a list of different closures needs one common type: `dynamic fn(…) …`, a boxed, owned closure that
allocates when it is created (LR 8.4). Nothing is ever boxed unless you write `dynamic` (LR 8.4).

```fortis
// accept
import fortis.host { Console }

func applyAll(steps: List[dynamic fn(Int) Int], start: Int) Int {
  let mut value = start
  for step in steps {
    value = step(value)
  }
  return value
}

func main(console: Console) {
  let bonus = 10
  let double: dynamic fn(Int) Int = fn(n: Int) Int => Int.saturatingMul(n, 2)
  let addBonus: dynamic fn(Int) Int = fn[bonus](n: Int) Int => Int.saturatingAdd(n, bonus)
  let steps = List.of(move double, move addBonus)
  console.print("${applyAll(steps, 5)}")
}
```

```output
20
```

## Callback parameter modes (LR 8.4)

Callback modes match exactly, for a lambda, named function or stored callable (`E-TYP-040`).
An untyped lambda parameter inherits its type and mode from the expected function type; a written type
uses read mode unless it says `editable` or `owned`. Inferred captures do not change this rule.

```fortis
// reject: E-TYP-040
func apply(value: owned String, f: fn(owned String) Int) Int => f(move value)
func count() Int {
  return apply("tea", fn(s: String) => s.scalarCount())   // reject: E-TYP-040
}
```

```fortis
// accept
func apply(value: owned String, f: fn(owned String) Int) Int => f(move value)
func count() Int {
  return apply("tea", fn(s) => s.scalarCount())
}
test "the untyped parameter inherits owned mode" {
  expect count() == 3
}
```
