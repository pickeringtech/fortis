# Errors: types

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 5, LR 6, LR 9.*

Fortis works out the type of every expression before a program runs, and never converts one type into another unless
the line says so. The codes on this page are what the checker reports when a value is not what the place it goes to
expects, when a call or a declaration is incomplete, or when a type promises an interface it does not keep. The chapters
behind them are [Types](06-types.md), [Statements and expressions](05-statements.md) and
[Classes, interfaces, mixins and enums](09-classes.md) (LR 5, LR 6, LR 9). Ranges such as `Int<0..10>` have
[a page of their own](errors-refinements.md), and the other classes are in [the index of codes](errors.md).

## E-TYP-010: a condition is not a `Bool` (LR 5.2)

`if`, `while`, `when` and `expect` need a `Bool`. A number, some text or an optional value is not true or false by
itself.

```fortis
// reject: E-TYP-010
func describe(count: Int) String {
  if count {                      // reject: E-TYP-010
    return "some"
  }
  return "none"
}

func main() {
}
```

Languages that accept any value here each have their own list of which values count as false, and readers must know it.
Fortis has no such list. Write the comparison you mean: `!= 0` for a number, `!= null` for an optional, `text != ""` for
text.

```fortis
// accept
func describe(count: Int) String {
  if count != 0 {
    return "some"
  }
  return "none"
}

test "zero is none" {
  expect describe(0) == "none"
  expect describe(3) == "some"
}
```

*Read more:* [Conditionals](05-statements.md#conditionals), [Optional values](06-types.md#optional-values), LR 5.2,
LR 6.8.

## E-TYP-020: this type cannot be refined that way (LR 6.3)

A refinement adds a rule to a type: `Int<0..100>` is an integer from 0 to 100, and `String<scalars: 1..20>` is text of
1 to 20 characters. Only integers, text, bytes and lists can be refined, each by its own measure, and the bounds must be
known when the program is checked. The refinement here has a base, a measure or a bound that the rule does not allow.

```fortis
// reject: E-TYP-020
type Ratio = Float<0..1>          // reject: E-TYP-020

func main() {
}
```

Checked ranges are for integers, whose arithmetic is exact, so a `Float` is refused. Other causes are an empty range (`Int<5..1>`), a bound that the base cannot hold (`UInt8<0..300>`), and a measure that belongs
to another type (`String<length: 1..5>`, where text is measured in `scalars`).

Use an integer in a smaller unit, or check the value by hand where it enters the program.

```fortis
// accept
type BasisPoints = Int<0..10000>

test "half, in basis points" {
  let half = BasisPoints(5000)
  expect half == 5000 as BasisPoints
}
```

*Read more:* [Refinements](06-types.md#refinements), LR 6.3. If the type is fine and the value does not fit it, that is
`E-REF-001`.

## E-TYP-030: an exported signature shows a type that others cannot name (LR 4.4)

Another module can call an exported function, so it must be able to name every type in the signature. A type that is not
exported has no name outside its module. Tuples, anonymous records and variant maps are refused in exported signatures
too: they are conveniences for use inside a module, with no declaration that a caller could look up.

```fortis
// reject: E-TYP-030
export pure func bounds() (Int, Int) => (1, 2)   // reject: E-TYP-030

func main() {
}
```

Give the result a name, and export it.

```fortis
// accept
export class Bounds {
  export low: Int
  export high: Int
}

export pure func bounds() Bounds => Bounds(low: 1, high: 2)

test "the parts have names" {
  expect bounds().high == 2
}
```

If nothing outside the module calls the function, remove its `export` instead.

*Read more:* [Visibility](04-modules.md#visibility),
[Tuples, records, variant maps and newtypes](06-types.md#tuples-records-variant-maps-and-newtypes), LR 4.4, LR 6.9.
Using a declaration that is not exported is `E-NAM-004`.

## E-TYP-040: the types do not match (LR 6.1)

The place expects one type and the value has another. This is the most general type error, and the record says both
types: read `expected_type` and `actual_type` first. Nothing is converted behind your back, so the fix is to change the value,
change the declared type, or write a conversion.

```fortis
// reject: E-TYP-040
func main() {
  let count: Int = "three"        // reject: E-TYP-040
}
```

Here the conversion can fail, since not every text is a number, so the line says what happens then.

```fortis
// accept
try func parse(text: String) Int => text as Int or fail

test "text becomes a number by name" {
  expect parse("3") == 3
}
```

A common cause is using the result of a call that can fail. `find` below gives an `Outcome[Int]`, which is an `Int` or a
failure, and the line treats it as an `Int`. The second code says the same thing from the other side: the failure is
never handled (`E-OBL-001`, LR 10.1).

```fortis
// reject: E-TYP-040, E-OBL-001
error NotFound {
  code: "demo.not_found"
}

try func find(id: Int) Int {
  if id == 0 {
    fail NotFound()
  }
  return id
}

try func main() {
  let found: Int = find(7)        // reject: E-TYP-040, E-OBL-001
}
```

Say what happens on failure, and the value is an `Int`:

```fortis
// accept
error NotFound {
  code: "demo.not_found"
}

try func find(id: Int) Int {
  if id == 0 {
    fail NotFound()
  }
  return id
}

try func main() {
  let found: Int = find(7) or fail
  discard found
}
```

Other causes that are easy to meet:

- A `List[Int<0..5>]` is not a `List[Int]`, and a `List[Circle]` is not a `List[dynamic Shape]`. The element type must be
  the same one, because a list that could be written through the wider type would end up holding the wrong values.
- Two newtypes over the same representation are different types: that is what a newtype is for. Build the one that is
  expected.
- `Decimal` arithmetic can overflow, so it is written `a + b or fail`, and a `Decimal` literal ends in `d`.
- A map has no `m[k]`. Read an entry with `m.get(k)` and write one with `m.set(k, v)`.
- A stored lambda's parameter types must be written, unless the place it goes to already states them.

*Read more:* [Nominal types](06-types.md#nominal-types), [Conversions](06-types.md#conversions),
[Consuming an outcome](10-outcomes.md#consuming-an-outcome), LR 6.1, LR 10.1. If the type is right and only its range is
wrong, that is `E-REF-001` (LR 6.3). If an `as` has no meaning for the pair, it is `E-TYP-180` (LR 6.13).

## E-TYP-050: something required was left out (LR 5.8)

A call did not give a value for a parameter that has no default, or a constructor left a field without one. A `cases`
table whose row lacks a field, and a variant map without an entry for one of the variants, give the same code.

```fortis
// reject: E-TYP-050
pure func area(width: Int<0..100>, height: Int<0..100>) Int => width * height

func main() {
  discard area(width: 2)          // reject: E-TYP-050
}
```

Pass it. If most callers would pass the same value, give the parameter a default in its declaration.

```fortis
// accept
pure func area(width: Int<0..100>, height: Int<0..100> = 1) Int => width * height

test "the default fills the gap" {
  expect area(width: 2, height: 3) == 6
  expect area(width: 2) == 2
}
```

*Read more:* [Calls, named arguments and defaults](05-statements.md#calls-named-arguments-and-defaults),
[Construction](09-classes.md#construction), LR 5.8, LR 9.2. An argument that should not be there is `E-TYP-130`.

## E-TYP-060: two interfaces require each other (LR 9.5)

`interface Left requires Right` says that everything that is a `Left` is also a `Right`. If `Right` requires `Left` in
turn, neither can be satisfied first, and the two names mean the same thing.

```fortis
// reject: E-TYP-060
interface Left requires Right {   // reject: E-TYP-060
}

interface Right requires Left {   // reject: E-TYP-060
}

func main() {
}
```

Decide which one is the more general, and let only the other require it. If they really are one idea, write one
interface.

```fortis
// accept
interface Named {
  pure func name(self) String
}

interface Greeter requires Named {
  pure func greet(self) String
}

class Host implements Named, Greeter {
  export pure func name(self) String => "Ada"
  export pure func greet(self) String => "Hello from ${self.name()}"
}

test "a greeter is named" {
  expect Host().greet() == "Hello from Ada"
}
```

*Read more:* [Requirements, bundles and markers](09-classes.md#requirements-bundles-and-markers), LR 9.5.

## E-TYP-070: a name is declared twice in one type (LR 9.1)

The fields, methods and constants of a class share one set of names, so a method cannot have the name of a field. A
variant map that names the same variant twice gives this code as well.

```fortis
// reject: E-TYP-070
class Account {
  balance: Int
  export pure func balance(self) Int => self.balance   // reject: E-TYP-070
}

func main() {
}
```

With two meanings, `account.balance` would depend on whether brackets follow it. Rename one. If the method only returns
the field, export the field instead.

```fortis
// accept
class Account {
  export balance: Int
}

test "an exported field can be read" {
  expect Account(balance: 5).balance == 5
}
```

*Read more:* [Classes](09-classes.md#classes), LR 9.1, LR 6.9. A local name declared twice is `E-NAM-003` (LR 4.5).

## E-TYP-080: a type does not keep its interface's promise (LR 9.5)

The class says `implements` and something is missing or different: a method is absent, its parameters or result differ,
or it promises less than the interface does. The record names the member and what was expected.

```fortis
// reject: E-TYP-080
interface Priced {
  pure func price(self) Int
}

class Pear implements Priced {    // reject: E-TYP-080
  export func price(self) Int => 4
}

func main() {
}
```

Here the method is there, but the interface promises that `price` is `pure`, so that callers may rely on it having no
effects. The class must promise at least as much.

```fortis
// accept
interface Priced {
  pure func price(self) Int
}

class Pear implements Priced {
  export pure func price(self) Int => 4
}

pure func double[T](item: T) Int where T implements Priced => Int.saturatingAdd(item.price(), item.price())

test "a pear has a price" {
  expect double(Pear()) == 8
}
```

A mixin's `requires` works the same way: the class that uses the mixin must have the method, with that signature.

*Read more:* [Interfaces](09-classes.md#interfaces), [Mixins](09-classes.md#mixins), LR 9.5, LR 9.6. A type argument that
lacks an interface is `E-TYP-090`.

## E-TYP-090: a type lacks an interface that this use needs (LR 6.10)

Some uses need a type that can do something. A map must be able to hash its keys and compare them, an `OrderedMap` must
be able to order them, and a generic function states its needs with `where`. The type you gave does not have the
interface, or a `derive` asks for one that a field cannot support.

```fortis
// reject: E-TYP-090
class Seat {
  export row: Int
}

func empty() Map[Seat, String] => Map.default()   // reject: E-TYP-090

func main() {
}
```

For a class whose fields all have the interface, one word is enough: `derive` writes the implementation.

```fortis
// accept
class Seat derive Equatable, Hashable {
  export row: Int
}

func empty() Map[Seat, String] => Map.default()

test "a seat can be a key" {
  let mut names = empty()
  discard names.set(Seat(row: 4), "Ada")
  expect names.count() == 1
}
```

In a generic function, add the bound instead: `where K implements Hashable`. The capacity of an `Array`, `FixedList` or
`FixedMap` gives this code too, when it is not a whole number from 0 to 65535 written in the type.

*Read more:* [The built-in interfaces and derive](06-types.md#the-built-in-interfaces-and-derive),
[Keys of maps and sets](06-types.md#keys-of-maps-and-sets), LR 6.10, LR 6.7. A class that says it implements an
interface and does not is `E-TYP-080` (LR 9.5).

## E-TYP-100: an implementation is in the wrong place, or there are two (LR 9.5)

A type implements an interface once. This line adds a second implementation, or adds one in a package that declares
neither the interface nor the type.

```fortis
// reject: E-TYP-100
interface Named {
  pure func name(self) String
}

class Fig implements Named {
  export pure func name(self) String => "fig"
}

implement Named for Fig {         // reject: E-TYP-100
  pure func name(self) String => "a fig"
}

func main() {
}
```

If any package could add one, two of your dependencies could disagree about what `fig.name()` does, and adding a
dependency could change the meaning of a program that never mentions it. Keep one implementation, in the class or beside
it.

```fortis
// accept
interface Named {
  pure func name(self) String
}

class Fig {
  export sweet: Bool
}

implement Named for Fig {
  pure func name(self) String => "fig"
}

pure func label[T](item: T) String where T implements Named => item.name()

test "one implementation" {
  expect label(Fig(sweet: true)) == "fig"
}
```

Where both the type and the interface belong to other packages, wrap the value in a class of your own and implement the
interface for that.

*Read more:* [Coherence](09-classes.md#coherence), LR 9.5. A target that can never be implemented this way, such as
`Int`, is `E-TYP-171`.

## E-TYP-110: the function can end without a result (LR 5.4)

The function declares a result, and one path reaches the closing brace without giving one. The code is reported at the
function, since the missing line has no place of its own. A branch of an `if` or `match` that is used as a value, and
does not `give` one, has the same error.

```fortis
// reject: E-TYP-110
pure func sign(n: Int) Int {      // reject: E-TYP-110
  if n < 0 {
    return -1
  }
}

func main() {
}
```

There is no default result such as zero or null. Say what the remaining path returns.

```fortis
// accept
pure func sign(n: Int) Int {
  if n < 0 {
    return -1
  }
  return 1
}

test "every path returns" {
  expect sign(-4) == -1
  expect sign(4) == 1
}
```

*Read more:*
[Leaving a block: `return`, `fail`, `give` and `recover`](05-statements.md#leaving-a-block-return-fail-give-and-recover),
LR 5.4. A `catch` block that ends without deciding is `E-OBL-002` (LR 10.4).

## E-TYP-120: a statement is outside the construct it belongs to (LR 5.4)

Some statements only have a meaning inside something: `break` and `continue` in a loop, `give` in a branch that makes a
value, `recover` in a `catch` block, and `expect` in a test. This one is somewhere else.

```fortis
// reject: E-TYP-120
pure func double(n: Int<0..100>) Int {
  expect n >= 0                   // reject: E-TYP-120
  return n * 2
}

func main() {
}
```

`expect` is for tests, and is not compiled into a program. Move it into one. A function that must check its input does
so with its parameter's type, as here, or with an `if` that fails.

```fortis
// accept
pure func double(n: Int<0..100>) Int => n * 2

test "doubling" {
  expect double(3) == 6
}
```

An ordinary module may import a module that exists only for tests, but using it outside a test or property gives this
code too (LR 4.3).

*Read more:*
[Leaving a block](05-statements.md#leaving-a-block-return-fail-give-and-recover),
[`expect` belongs in the test](14-tests.md#expect-belongs-in-the-test-lr-14), LR 5.4, LR 14. A `fail` in a function that
is not `try` is `E-ERR-001`.

## E-TYP-130: an argument does not belong to this call (LR 5.8)

The call has an argument that the declaration has no place for: a name that is no parameter, the same parameter twice,
more arguments than parameters, or a positional argument after a named one.

```fortis
// reject: E-TYP-130
pure func area(width: Int<0..100>, height: Int<0..100>) Int => width * height

func main() {
  discard area(width: 2, depth: 3, height: 4)   // reject: E-TYP-130
}
```

Compare the call with the declaration. The record names the argument and the function.

```fortis
// accept
pure func area(width: Int<0..100>, height: Int<0..100>) Int => width * height

test "positional first, then named" {
  expect area(2, height: 4) == 8
  expect area(height: 4, width: 2) == 8
}
```

*Read more:* [Calls, named arguments and defaults](05-statements.md#calls-named-arguments-and-defaults), LR 5.8. An
argument that is missing is `E-TYP-050`.

## E-TYP-140: a result is thrown away without saying so (LR 5.5)

The line calls something for its result and does nothing with the result. Usually that is a mistake: a method that
returns a new value was taken for one that changes its receiver, or an assignment was forgotten.

```fortis
// reject: E-TYP-140
pure func double(n: Int<0..1000>) Int => n * 2

func main() {
  double(4)                       // reject: E-TYP-140
}
```

Use the value. If you really want only the call, say so with `discard`.

```fortis
// accept
pure func double(n: Int<0..1000>) Int => n * 2

func main() {
  discard double(4)
}
```

When most callers will ignore a function's result, its author can declare it `@ignorable`, and no caller needs the
`discard`.

*Read more:* [Expression statements and `discard`](05-statements.md#expression-statements-and-discard), LR 5.5. A result
that must be handled, such as an outcome, cannot simply be ignored: that is `E-OBL-001`.

## E-TYP-150: an aspect does not fit what it is applied to (LR 11.8)

An aspect such as `@logged("count")` wraps a function, and states what it needs from it. This application does not match:
the aspect is unknown, an argument has the wrong type, or the function has no parameter of a type the aspect `needs`.
An aspect written above a class, an enum, a constant or a field applies to nothing, and is refused too: apply it to the
methods it is meant for.

```fortis
// reject: E-TYP-150
import fortis.host { Console }

aspect logged(label: StringView) {
  needs console: Console
  before {
    console.print("before ${label}")
  }
}

@logged("count")                  // reject: E-TYP-150
func count(n: Int) Int => n

func main() {
}
```

`logged` prints, so it needs a `Console`, and it can only use one that the function has. This keeps authority visible: an
aspect cannot give a function a power that its signature does not show.

```fortis
// accept
import fortis.host { Console }

aspect logged(label: StringView) {
  needs console: Console
  before {
    console.print("before ${label}")
  }
}

@logged("count")
func count(console: Console, n: Int) Int => n

func main(console: Console) {
  discard count(console, 3)
}
```

```output
before count
```

`@ignorable` on a function whose result must be handled (one that is `try` or `async`, for example) gives this code
too.

*Read more:* [Aspects](11-effects.md#aspects), LR 11.8, LR 5.5.

## E-TYP-160: the checker cannot tell which type you mean (LR 6.10)

A generic type or call has a type argument that nothing settles. `List.default()` is an empty list, and an empty list
says nothing about what it will hold. The empty list literal `[]` is the same call, `List.of()`, and gets the same error
where nothing expects a type of it (LR 6.2).

```fortis
// reject: E-TYP-160
func main() {
  let names = List.default()      // reject: E-TYP-160
}
```

The type is taken from the arguments and from the place the result goes to, never from what later lines do with it, so a
reader does not have to search forward for it either. Write it on the binding.

```fortis
// accept
test "an empty list of names" {
  let mut names: List[String] = List.default()
  names.push("Ada")
  expect names.count() == 1
}
```

A generic type written without its arguments (`func size(xs: List)`) has the same error: write `List[Int]`. So has a
decoder: write `List[Int].fromText(text)`.

*Read more:* [Generics](06-types.md#generics), LR 6.10.

## E-TYP-170: a type parameter has no functions of its own to call (LR 6.10)

Inside `func fresh[T]()`, the name `T` stands for a type that the caller chooses. `T.default()` asks that unknown type for
an associated function, and no bound can promise that it has one.

```fortis
// reject: E-TYP-170
pure func fresh[T]() T {
  return T.default()              // reject: E-TYP-170
}

func main() {
}
```

Let the caller, who knows the type, supply the function.

```fortis
// accept
func fresh[T](make: fn() T) T => make()

test "the caller says how to make one" {
  expect fresh(fn() Int => 7) == 7
}
```

Taking a value of `T` as a parameter works too. Methods called on a value (`x.describe()`) are different: a bound such as
`where T implements Describe` makes those available.

*Read more:* [A generic body must work for every permitted type](06-types.md#a-generic-body-must-work-for-every-permitted-type),
LR 6.10.

## E-TYP-171: an interface cannot be implemented for this type (LR 9.5)

An `implement` block adds an interface to a class or an enum that your program declares, and that is not generic. A
built-in type such as `Int`, a newtype, an optional or a generic class cannot be its target.

```fortis
// reject: E-TYP-171
interface Describe {
  pure func describe(self) String
}

implement Describe for Int {      // reject: E-TYP-171
  pure func describe(self) String => "a number"
}

func main() {
}
```

Wrap the value in a class that says what the number is. That is usually a better place for the method anyway.

```fortis
// accept
interface Describe {
  pure func describe(self) String
}

class Temperature {
  export celsius: Int
}

implement Describe for Temperature {
  pure func describe(self) String => "${self.celsius} C"
}

pure func show[T](item: T) String where T implements Describe => item.describe()

test "a temperature describes itself" {
  expect show(Temperature(celsius: 21)) == "21 C"
}
```

For a generic class of your own, list the interface in its declaration (`class Box[T] implements Describe`).

*Read more:* [Interfaces](09-classes.md#interfaces), LR 9.5. Two implementations for one type are `E-TYP-100`.

## E-TYP-172: this interface cannot be used with `dynamic` (LR 9.5)

`dynamic Shape` holds a value of any type that implements `Shape`, chosen while the program runs. That only works when
every method can be called without knowing the type behind it. An interface with a generic method, or with a method that
takes or returns another `Self`, cannot be used this way, and neither can something that is not an interface.

```fortis
// reject: E-TYP-172
func main() {
  let nothing: dynamic Equatable? = null   // reject: E-TYP-172
}
```

`Equatable` compares a value with another of the same type. Two `dynamic Equatable` values may have different types, so
there would be nothing to call. Use a type parameter, which stands for one type throughout.

```fortis
// accept
pure func same[T](a: T, b: T) Bool where T implements Equatable => a == b

test "both have one type" {
  expect same(2, 2)
  expect !same("tea", "milk")
}
```

*Read more:* [Dynamic dispatch](09-classes.md#dynamic-dispatch), LR 9.5.

## E-TYP-180: there is no conversion between these types (LR 6.13)

`x as T` converts where the language, or a `convert` member in the program, says how. For this pair nobody has. Often
there is more than one sensible answer and Fortis will not choose for you: turning a `Float` into an `Int` needs a
decision about rounding.

```fortis
// reject: E-TYP-180
func whole(price: Float) Int => price as Int   // reject: E-TYP-180

func main() {
}
```

Use the function that the message names, which makes the choice visible, or go in steps that each have a conversion.

```fortis
// accept
try func pence(price: Float) Decimal => Decimal.fromFloat(price, 2, HalfEven) or fail

test "the rounding is written down" {
  expect pence(2.5) == 2.50d
}
```

`as` never searches for a route through a third type, so a conversion in two steps is written as two.

*Read more:* [Conversions](06-types.md#conversions), [Floating point and Decimal](06-types.md#floating-point-and-decimal),
LR 6.13. An `as` to the type the value already has is `E-TYP-181`.

## E-TYP-181: the value already has this type (LR 6.13)

The `as` does nothing. A value's own type is one case. So is a refinement and its base: every `Int<0..9>` is already an
`Int`.

```fortis
// reject: E-TYP-181
func widen(digit: Int<0..9>) Int => digit as Int   // reject: E-TYP-181

func main() {
}
```

A reader takes `as` as a sign that something changes here, so one that changes nothing is refused rather than ignored.
Remove it.

```fortis
// accept
func widen(digit: Int<0..9>) Int => digit

test "a digit is an Int" {
  expect widen(7) == 7
}
```

*Read more:* [Conversions](06-types.md#conversions), LR 6.13. The other direction, from `Int` to `Int<0..9>`, needs an
`as`, because it can fail, unless an `if` has already shown the range (`E-REF-001`, LR 6.3). An `as` into a range the
checker has shown, rather than one the value was declared with, is the warning `E-REF-004`.

## E-TYP-182: one conversion is declared twice (LR 6.13)

A conversion between two types may be declared on either of them: `convert to Fahrenheit` in `Celsius`, or
`convert from Celsius` in `Fahrenheit`. Here both exist, so `c as Fahrenheit` would have to choose.

```fortis
// reject: E-TYP-182
class Celsius {
  export degrees: Int
  export convert to Fahrenheit {
    return Fahrenheit(degrees: self.degrees)
  }
}

class Fahrenheit {
  export degrees: Int
  export convert from Celsius(c) {   // reject: E-TYP-182
    return Fahrenheit(degrees: c.degrees)
  }
}

func main() {
}
```

Delete one of them. Keep the one in the type that knows more about the other.

```fortis
// accept
class Celsius {
  export degrees: Int<-100..1000>
  export convert to Fahrenheit {
    return Fahrenheit(degrees: self.degrees * 9 / 5 + 32)
  }
}

class Fahrenheit {
  export degrees: Int
}

test "water boils" {
  let boiling = Celsius(degrees: 100) as Fahrenheit
  expect boiling.degrees == 212
}
```

*Read more:* [Conversions](06-types.md#conversions), LR 6.13.

## E-TYP-183: this conversion already exists (LR 6.13)

The `convert` member is for a pair that the language itself decides: a type to itself, two names of one type, or one of
the built-in conversions.

```fortis
// reject: E-TYP-183
class Celsius {
  export degrees: Int
  export convert to Celsius {     // reject: E-TYP-183
    return Celsius(degrees: self.degrees)
  }
}

func main() {
}
```

A program cannot give a built-in conversion a second meaning. Delete the member. If you wanted an operation that returns
a changed value of the same type, write a method with a name that says what it does.

```fortis
// accept
class Celsius {
  export degrees: Int
  export pure func warmer(self) Celsius => Celsius(degrees: Int.saturatingAdd(self.degrees, 1))
}

test "a method has a name" {
  expect Celsius(degrees: 20).warmer().degrees == 21
}
```

*Read more:* [Conversions](06-types.md#conversions), LR 6.13.

## E-TYP-184: a conversion cannot be declared for this kind of type (LR 6.13)

A `convert` member joins two whole, named types. It cannot be declared in a generic class or enum, and its other side
cannot be a refinement such as `Int<0..10>`.

```fortis
// reject: E-TYP-184
class Score {
  export points: Int
  export convert to Int<0..10> {  // reject: E-TYP-184
    return 0
  }
}

func main() {
}
```

Converting to a refinement already has one meaning: check the value, and fail if it is outside the range. Convert to a
type with a name of its own.

```fortis
// accept
type Rating = Int<0..10>

class Score {
  export points: Int<0..100>
  export convert to Rating {
    return Rating(self.points / 10)
  }
}

test "a score becomes a rating" {
  expect Score(points: 75) as Rating == Rating(7)
}
```

For a generic class, declare an ordinary method.

*Read more:* [Conversions](06-types.md#conversions), [Newtypes](06-types.md#newtypes), LR 6.13.

## E-TYP-185: this function cannot be a coercion (LR 8.5)

A function marked `coercion` is one a parameter can name with `coerced by`. It takes exactly one parameter, read or
owned, without a default, and writes its result type; it is never generic, `async` or `recovers`, never a method with
a receiver, a lambda, or a member of an interface or a mixin. A coercion that can fail is `try`, and returns its success
value rather than an `Outcome`.

```fortis
// reject: E-TYP-185
coercion func within(n: Int, high: Int) Int => n   // reject: E-TYP-185

func main() {
}
```

A coercion sees one argument. A check that needs a second value stays in the body; a fixed bound goes into the
coercion itself:

```fortis
// accept
coercion func within(n: Int) Int<0..10> => Int.clamp(n, 0, 10)

pure func shown(n: Int<0..10> coerced by within) String => "${n}"

test "a value is brought within the range" {
  expect shown(25) == "10"
}
```

*Read more:* [Parameter coercions](08-functions.md#parameter-coercions), LR 8.5.

## E-TYP-186: this parameter cannot be coerced by that name (LR 8.5)

`coerced by` names a function marked `coercion`, a free function or an associated function, so that a reader can follow
the name to the code that runs. The name of an ordinary function, a method or a constant is refused, and so is
`coerced by` on an interface's, an aspect's or a test's parameter, on a parameter that writes `owned` or `editable`, or
an exported function's coercion that is not exported.

```fortis
// reject: E-TYP-186
pure func half(n: Int) Int => n / 2

pure func shown(n: Int coerced by half) String => "${n}"   // reject: E-TYP-186

func main() {
}
```

Mark the function `coercion`, if it takes one argument, or call it in the body:

```fortis
// accept
coercion func half(n: Int) Int => n / 2

pure func shown(n: Int coerced by half) String => "${n}"

test "the parameter is halved when the function is entered" {
  expect shown(10) == "5"
}
```

*Read more:* [Parameter coercions](08-functions.md#parameter-coercions), LR 8.5.

## E-TYP-190: this type cannot be extended (LR 9.9)

An `extend` block adds methods to a class, an enum, a newtype, a core type, a refinement of one, or a generic type
with concrete type arguments. An interface, a `dynamic` type, an optional, `Outcome`, a tuple, a record, a function
type, `Void` and an error are not such types.

```fortis
// reject: E-TYP-190
interface Priced {
  pure func pence(self) Int
}

extend Priced {  // reject: E-TYP-190
  pure func cost(self) Int => self.pence()
}
```

A method for everything that implements an interface is a function of a type parameter bounded by it.

```fortis
// accept
interface Priced {
  pure func pence(self) Int
}

pure func cost[T](item: T) Int where T implements Priced => item.pence()

class Bag implements Priced {
  export pure func pence(self) Int => 120
}

test "a bounded function reaches the interface's method" {
  expect cost(Bag()) == 120
}
```

*Read more:* [Adding methods to a type you did not declare](09-classes.md#adding-methods-to-a-type-you-did-not-declare), LR 9.9.

## E-TYP-191: an extension adds methods only (LR 9.9)

Every member of an `extend` block is a method whose first parameter is `self`, `editable self` or `owned self`. A
field, a constant, a conversion, a `cleanup` and a function with no `self` are refused.

```fortis
// reject: E-TYP-191
type Pence = Int<0..>

extend Pence {
  pure func zero() Pence => Pence(0)  // reject: E-TYP-191
}
```

A function with no receiver belongs at the module's top level, and a constant is a module constant.

```fortis
// accept
type Pence = Int<0..>

pure func zero() Pence => Pence(0)

extend Pence {
  pure func isZero(self) Bool => self == zero()
}

test "zero is zero" {
  expect zero().isZero()
}
```

*Read more:* [Adding methods to a type you did not declare](09-classes.md#adding-methods-to-a-type-you-did-not-declare), LR 9.9.

## E-MIX-001: two sources give one method (LR 9.6)

A class gets a method from two places, and neither has priority. Two mixins may both provide it, or the class derives an
interface that it also implements by hand.

```fortis
// reject: E-MIX-001
mixin English {
  export pure func hello(self) StringView from static => "hello"
}

mixin French {
  export pure func hello(self) StringView from static => "bonjour"
}

class Greeter with English, French {   // reject: E-MIX-001
  export id: Int
}

func main() {
}
```

The order of the mixins does not decide, because reordering a list should not change what a program does. Declare the
method in the class, which wins over both, or use only one of them. For a `derive`, remove either the `derive` or your
own method.

```fortis
// accept
mixin English {
  export pure func hello(self) StringView from static => "hello"
}

mixin French {
  export pure func hello(self) StringView from static => "bonjour"
}

class Greeter with English, French {
  export id: Int
  export pure func hello(self) StringView from static => "hello, bonjour"
}

test "the class decides" {
  expect Greeter(id: 1).hello() == "hello, bonjour"
}
```

*Read more:* [Mixins](09-classes.md#mixins), LR 9.6, LR 9.5.

## E-TYP-187: a program's function cannot be variadic (LR 6.2)

A variadic parameter, `...items: T`, is a form of the standard library's own signatures, such as `List.of`. A program's
function takes a list instead, and its callers write a list literal.

```fortis
// reject: E-TYP-187
func count(...items: Int) Int => 0    // reject: E-TYP-187

func main() {
}
```

Take a `List[T]`, and call with a list literal:

```fortis
// accept
func count(items: List[Int]) Int => items.count()

test "a list literal is the argument" {
  expect count([1, 2, 3]) == 3
}
```

*Read more:* [List literals](06-types.md#list-literals), LR 6.2.
