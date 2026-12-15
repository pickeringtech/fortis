# Errors: ranges and patterns

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 6.3, LR 6.4, LR 9.8.*

Two kinds of question are settled here before a program runs. The first is whether a number stays where it should: no
overflow, no division by zero, no index past the end. The second is whether a `match` has an answer for every value.
When the checker cannot say yes, it reports one of these codes and the program does not run. The chapters behind them are
[Proving arithmetic and indexing](06-proofs.md) and [Patterns and `match`](09-classes.md#patterns-and-match) (LR 6.3,
LR 9.8). The other classes are in [the index of codes](errors.md).

## E-REF-001: the value may be outside the allowed range (LR 6.3)

The target has a refined type, such as `Int<0..100>`, and the checker cannot show that the value fits. Either the value
is plainly outside, or it might be.

```fortis
// reject: E-REF-001
func main() {
  let score: Int<0..100> = 140    // reject: E-REF-001
}
```

A literal that does not fit is a mistake to correct. The other case is more usual: a plain `Int` goes to a place that
wants a smaller range.

```fortis
// reject: E-REF-001
class Result {
  export score: Int<0..100>
}

func graded(points: Int) Result => Result(score: points)   // reject: E-REF-001

func main() {
}
```

Convert with `as`, which checks the value while the program runs and fails if it is outside. Or test it first: inside
`if points >= 0 && points <= 100` the checker knows the range, and no conversion is needed.

```fortis
// accept
class Result {
  export score: Int<0..100>
}

try func graded(points: Int) Result => Result(score: points as Int<0..100> or fail)

pure func clamped(points: Int) Int<0..100> {
  if points >= 0 && points <= 100 {
    return points
  }
  return 0
}

test "checked once, then always true" {
  let result = graded(85)
  expect result.score == 85
  expect clamped(140) == 0
}
```

The check belongs where the value enters the program. After it the type carries the fact, and nothing needs to check
again.

*Read more:* [Refinements](06-types.md#refinements),
[Where the checker learns a range](06-proofs.md#where-the-checker-learns-a-range), LR 6.3. If the operator itself is
refused, that is `E-REF-002` (LR 6.4). If the type cannot have a range at all, it is `E-TYP-020`.

## E-REF-002: the checker cannot show that this is safe (LR 6.4)

Integer arithmetic in Fortis never wraps round and never divides by zero by accident. The checker follows the range of
every integer, and accepts an operator only where the ranges show that it cannot go wrong. Here two plain `Int` values
could be as large as an `Int` can be, and their sum would not fit.

```fortis
// reject: E-REF-002
pure func total(a: Int, b: Int) Int => a + b   // reject: E-REF-002

func main() {
}
```

There are three good answers. Give the parameters the ranges they really have, and the sum is proved. Or keep them wide
and let the operation fail, with `or fail`. Or name the behaviour you want at the edge, such as `Int.saturatingAdd`.

```fortis
// accept
pure func proved(a: Int<0..1000000>, b: Int<0..1000000>) Int => a + b

pure try func checked(a: Int, b: Int) Int => a + b or fail

pure func saturating(a: Int, b: Int) Int => Int.saturatingAdd(a, b)

test "three ways to add" {
  expect proved(2, 3) == 5
  expect checked(2, 3) == 5
  expect saturating(2, 3) == 5
}
```

An index is judged the same way: `items[i]` needs a proof that `i` is not negative and is below the count.

```fortis
// reject: E-REF-002
pure func first(items: List[Int]) Int => items[0]   // reject: E-REF-002

func main() {
}
```

The list may be empty. Test its count, or use `get`, which gives an optional.

```fortis
// accept
pure func first(items: List[Int]) Int {
  if 0 < items.count() {
    return items[0]
  }
  return 0
}

test "an empty list has no first item" {
  expect first(List.of(7, 8)) == 7
  expect first(List.default()) == 0
}
```

*Read more:* [Why integer operators need a proof](06-proofs.md#why-integer-operators-need-a-proof),
[Indexing](06-proofs.md#indexing), LR 6.4, LR 6.7. `E-REF-002` is about the operation. `E-REF-001` is about where its
result goes.

## E-REF-003: a list with a promised length cannot be changed (LR 6.3)

`List[Int]<length: 0..3>` promises that the list never has more than three items. Adding one could break the promise
while other code still relies on it, so a list of such a type cannot be edited at all.

```fortis
// reject: E-REF-003
pure func grow(start: List[Int]<length: 0..3>) Int {
  let mut items = copy start
  items.push(1)                   // reject: E-REF-003
  return items.count()
}

func main() {
}
```

Build the list without the refinement, then convert it once, when it is finished.

```fortis
// accept
pure try func upToThree(count: Int<0..10>) List[Int]<length: 0..3> {
  let mut items: List[Int] = List.default()
  for n in 0..<count {
    items.push(n)
  }
  return move items as List[Int]<length: 0..3> or fail
}

test "checked when it is complete" {
  let items = upToThree(2)
  expect items.count() == 2
}
```

*Read more:* [Refinements](06-types.md#refinements), LR 6.3, LR 6.7.

## E-REF-004: the checker already proves this cannot fail (LR 6.4)

The arithmetic under `or fail` cannot overflow: the checker proves it from the types and the tests around it. The
handler can never run. This is a warning: the program checks and runs as it did.

In `steps.ft`:

```text
try func next(step: Int<0..10>) Int {
  return step + 1 or fail
}
```

```console
$ fortis check steps.ft
steps.ft:2:19: warning E-REF-004 [LANG-06-02] (Refinement unproved, violated): `or fail` handles nothing: this arithmetic is proved safe (Int<1..11>) and cannot fail; drop `or fail` (6.4)
    proved_interval: "Int<1..11>"
    required_range: "an outcome to handle"
    widening_point: ""
    correction: drop the proved handler
      steps.ft:2:18-2:26 -> ""
```

Drop the handler. The correction does it, and so does `fortis fmt`:

```fortis
// accept
// file: steps.ft
try func next(step: Int<0..10>) Int {
  return step + 1
}

test "the next step" {
  expect next(4) == 5
}
```

The same warning marks an `as` into a range the checker already proves the value is in, such as `x as Int<0..100>`
right after `if x >= 0 && x <= 10`, and its correction removes the `as` with its handler. A checker that proves more
in a later release turns a handler into this warning, never into an error, so a program that checks today keeps
checking. `try` stays until you remove it, because removing it changes what callers see.

*Read more:* [Proving arithmetic and indexing](06-proofs.md), LR 6.4, LR 6.13. A value written with a range that
already fits is `E-TYP-181`.

## E-MAT-001: the `match` does not cover every case (LR 9.8)

A `match` over an enum must say what happens for every variant, and the record names the ones that are missing. A
`match` over an optional must handle `null`, and one over a closed set of failures must name each error or end with
`otherwise`.

```fortis
// reject: E-MAT-001
enum Light {
  Red
  Amber
  Green
}

pure func wait(light: Light) Int {
  return match light {            // reject: E-MAT-001
    Red => 30
    Amber => 5
  }
}

func main() {
}
```

This is the error you want when an enum grows: each place that must learn about the new variant is listed for you. Add
the arms.

```fortis
// accept
enum Light {
  Red
  Amber
  Green
}

pure func wait(light: Light) Int {
  return match light {
    Red => 30
    Amber => 5
    Green => 0
  }
}

test "every light has a wait" {
  expect wait(Green) == 0
}
```

Variants with the same answer can share an arm: `Amber | Green => 0`.

*Read more:* [Exhaustiveness](09-classes.md#exhaustiveness), LR 9.8, LR 10.5. Using `_` to silence this code gives
`E-MAT-002`.

## E-MAT-002: a catch-all hides cases that can be listed (LR 9.8)

`otherwise`, `_` or a bare name as the last arm would match every variant that is not written out, including ones added
next year. Over a closed type, where all the cases are known, that is refused.

```fortis
// reject: E-MAT-002
enum Light {
  Red
  Amber
  Green
}

pure func mustStop(light: Light) Bool {
  return match light {
    Red => true
    _ => false                    // reject: E-MAT-002
  }
}

func main() {
}
```

Imagine a fourth variant, `FlashingRed`. With the catch-all the function would compile and answer `false`. Without it, the
checker points at this `match`. List the variants, joined with `|` where they share an answer.

```fortis
// accept
enum Light {
  Red
  Amber
  Green
}

pure func mustStop(light: Light) Bool {
  return match light {
    Red => true
    Amber | Green => false
  }
}

test "only red stops" {
  expect mustStop(Red)
  expect !mustStop(Amber)
}
```

Integers and text cannot be listed, so `otherwise` is right there. It is also allowed for failures, even where the set
is closed.

*Read more:* [Exhaustiveness](09-classes.md#exhaustiveness), LR 9.8. A missing case is `E-MAT-001`.

## E-MAT-003: alternatives in one arm bind a name or have a guard (LR 9.8)

`A | B => …` runs the same code for either case. The code must therefore mean the same thing whichever one matched, so the
alternatives bind no names, the arm has no `when`, and `otherwise` is not one of them.

```fortis
// reject: E-MAT-003
enum Shape {
  Circle(radius: Int)
  Square(side: Int)
}

pure func size(shape: Shape) Int {
  return match shape {
    Circle(radius: r) | Square(side: r) => r   // reject: E-MAT-003
  }
}

func main() {
}
```

Give each case that needs its payload an arm of its own.

```fortis
// accept
enum Shape {
  Circle(radius: Int)
  Square(side: Int)
}

pure func size(shape: Shape) Int {
  return match shape {
    Circle(radius: r) => r
    Square(side: s) => s
  }
}

test "each case names its own payload" {
  expect size(Circle(radius: 2)) == 2
  expect size(Square(side: 3)) == 3
}
```

When the payload does not matter, write `_` for it: `Circle(radius: _) | Square(side: _) => true`.

*Read more:* [Patterns and `match`](09-classes.md#patterns-and-match), LR 9.8.

## E-MAT-004: a `let` pattern might not match (LR 5.1)

A `let` can take apart a class, a tuple or a record, because those always have the same parts. A pattern that some values
do not fit, such as one variant of an enum, a literal, `null` or a range, leaves nothing to do for the other values.

```fortis
// reject: E-MAT-004
enum Payment {
  Card(last4: Int)
  Cash
}

func digits(payment: owned Payment) Int {
  let Card(last4: last4) = move payment   // reject: E-MAT-004
  return last4
}

func main() {
}
```

Use `match`, which has a place for the other cases.

```fortis
// accept
enum Payment {
  Card(last4: Int)
  Cash
}

func digits(payment: Payment) Int? {
  return match payment {
    Card(last4: last4) => last4
    Cash => null
  }
}

test "cash has no digits" {
  expect digits(Card(last4: 4242)) == 4242
  expect digits(Cash) == null
}
```

*Read more:* [Bindings and assignment](05-statements.md#bindings-and-assignment), LR 5.1, LR 9.8.

## E-MAT-005: a range pattern has no valid range (LR 9.8)

A pattern such as `70..100` matches the integers from 70 to 100. This one matches nothing, because it runs backwards or is
empty, or its bound is not known when the program is checked, or the type being matched cannot hold it.

```fortis
// reject: E-MAT-005
pure func band(mark: Int) Int {
  return match mark {
    100..70 => 1                  // reject: E-MAT-005
    otherwise => 0
  }
}

func main() {
}
```

Write the smaller bound first. Bounds are literals or `const` names: for a bound that is only known while the program
runs, use `if`.

```fortis
// accept
pure func band(mark: Int) Int {
  return match mark {
    70..100 => 1
    otherwise => 0
  }
}

test "both ends count" {
  expect band(70) == 1
  expect band(100) == 1
  expect band(69) == 0
}
```

`70..<100` leaves the upper bound out.

*Read more:* [Range patterns](09-classes.md#range-patterns), LR 9.8. An empty range in a type is `E-TYP-020` (LR 6.3).

## E-MAT-006: an `if let` pattern is not `present(name)` (LR 5.2)

`if let` tests an optional, and its pattern names the value it holds: `present(name)`. Swift's `if let name = e`, a
variant, an outcome's `success(…)` or `failure(…)`, `null` or `present(_)` is refused.

```fortis
// reject: E-MAT-006
pure func label(names: Map[Int, String], id: Int) String {
  if let name = names.get(id) {          // reject: E-MAT-006
    return copy name
  }
  return "unknown"
}

func main() {
}
```

Write `present(name)`; the record carries that edit. For `present(_)`, which names nothing, test `e != null`; for
an enum, an outcome or a failure, use `match`, whose arms name every case.

```fortis
// accept
pure func label(names: Map[Int, String], id: Int) String {
  if let present(name) = names.get(id) {
    return copy name
  }
  return "unknown"
}

test "a missing id has no name" {
  let mut names: Map[Int, String] = Map.default()
  names.set(1, "ada")
  expect label(names, 1) == "ada"
  expect label(names, 2) == "unknown"
}
```

*Read more:* [Testing an optional: `if let`](05-statements.md#testing-an-optional-if-let), LR 5.2.
