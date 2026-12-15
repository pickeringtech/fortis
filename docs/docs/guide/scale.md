# Work at scale

<!-- covers: LR 4.1 -->
*Human mode. Agent mode: [Working at scale, by rule](../agent/scale.md). Source of truth: LR 4.1, LR 10.8 and
LR 11, and the [Platform Specification](../Fortis_Platform_Specification.md), section 11.4.*

A program that lives for years changes many times a week, often in more than one place at once, and some of the
changes are written by agents. Reading every changed line is slow, and it still leaves the important questions
open: does this function now need more authority, can it now fail, has it stopped promising to be `pure`? This
chapter shows the tools that answer those questions from the checker's own facts, and the ones that keep a
program and its specification in step:

- `fortis diff` and `fortis review` say what a change does to the program's guarantees before you read its lines.
- `fortis lsp` gives your editor the checker's records as you type, with their corrections as quick fixes.
- `fortis mcp` gives an agent the same check, view and explanations, over the Model Context Protocol.
- Feature tracing links the items of a specification to the code that implements them and the tests that verify
  them, and `fortis trace` lists what is missing.

None of them writes to your files: an editor applies a quick fix or a formatting only when you ask it to.
The [checkout example](../../examples/showcase/v0.9.0-checkout/) is used throughout: `checkout/` is a small
package, and `before/` is the same package before its last change. The commands below run in the example's
directory, `examples/showcase/v0.9.0-checkout`, with `fortis` on your `PATH` (from the repository root it is
`bin/fortis`). The example's `check.py` runs each of them and compares what it prints with this page.

## The example

The package prices a cart, takes a discount off and prints a receipt. Its manifest is an ordinary one (LR 4.1),
with two more keys:

```yaml
# file: showcase.checkout/project.yaml
schema: fortis.project/v1
name: showcase.checkout
version: 0.9.0
entry: main
exports: [orders]
dependencies:
  fortis: "1.0"
specs: [specs]
features:
  checkout: { spec: specs/checkout.md, modules: [orders] }
```

`specs: [specs]` names the directory whose Markdown files are the package's specifications. `features:` has one
line per feature: its name, its spec and the modules that implement it, by module name or prefix. `fortis check`
reads only the shape of these lines and refuses a malformed one as it refuses any malformed manifest; it never
reads the spec files (LR 4.1).

The spec is ordinary Markdown. A heading whose first word is an ID, such as `CHK-03`, is an **item**: something
the program must do, with a name that does not change when its wording does. Its text runs to the next heading of
the same level or higher (LR 4.1).

```markdown
<!-- file: showcase.checkout/specs/checkout.md -->
# Checkout

The checkout turns the lines of a cart into an order.

## CHK-01 Pricing a cart

A line costs its unit price, in pence, times its quantity. A cart costs the sum of its lines.

## CHK-02 Discount codes

A discount code takes a percentage of the total off, from none of it to all of it. The result is rounded down
to a whole penny.

## CHK-03 An empty cart

Placing an order from an empty cart fails with `checkout.empty-cart`.

## CHK-04 The receipt

Placing an order prints a receipt line with the amount due.
```

The code says which items it implements, in a line of its documentation comment that starts with `implements`.
One declaration may implement several items, and one item may need several declarations (LR 4.1):

```fortis
// accept
// file: showcase.checkout/src/orders.ft
import fortis.host { Console }

// A line of a cart: a unit price in pence, and a quantity.
// implements CHK-01
export class Line {
  export pence: Int<0..100000>
  export quantity: Int<1..100>
}

// A line's price, in pence.
// implements CHK-01
export pure func linePrice(line: Line) Int => line.pence * line.quantity

// The total of a cart's lines, in pence.
// implements CHK-01, CHK-03
export pure try func total(lines: List[Line]) Int {
  if lines.count() == 0 {
    fail EmptyCart()
  }
  let mut sum = 0
  for line in lines {
    sum = sum + linePrice(line) or fail
  }
  return sum
}

// A cart with no lines.
// implements CHK-03
export error EmptyCart {
  code: "checkout.empty-cart"
}

// The amount due on a total after a discount of `percent` percent, rounded down to a whole penny.
// implements CHK-02
export pure try func discounted(total: Int, percent: Int<0..100>) Int {
  return total * (100 - percent) / 100 or fail
}

// Places an order: prints its receipt, and returns the amount due.
// implements CHK-01, CHK-02, CHK-04
export try func place(console: Console, lines: List[Line], percent: Int<0..100>) Int {
  let sum = total(lines) or fail
  let due = discounted(sum, percent) or fail
  console.print("receipt: ${due} pence due")
  return due
}
```

A test says which items it verifies, with a `verifies` line:

```fortis
// accept
// file: showcase.checkout/tests/orders.ft
import showcase.checkout.orders { Line, linePrice, total, discounted, EmptyCart }

// verifies CHK-01
test "a line costs its price times its quantity" {
  expect linePrice(Line(pence: 250, quantity: 2)) == 500
}

// verifies CHK-01
test "a cart costs the sum of its lines" {
  expect total(List.of(Line(pence: 250, quantity: 2), Line(pence: 120, quantity: 3))) == 860
}

// verifies CHK-02
test "a discount is rounded down, and can take everything" {
  expect discounted(860, 10) == 774
  expect discounted(999, 50) == 499
  expect discounted(860, 100) == 0
}

// verifies CHK-03
test "an empty cart cannot be totalled" {
  expect total(List.of()) fails EmptyCart
}
```

The entry module places one order:

```fortis
// accept
// file: showcase.checkout/src/main.ft
import fortis.host { Console }
import showcase.checkout.orders { Line, place }

try func main(console: Console) {
  let cart = List.of(Line(pence: 250, quantity: 2), Line(pence: 120, quantity: 3))
  let due = place(console, cart, 10) or fail
  console.print("paid ${due}")
}
```

```output
receipt: 774 pence due
paid 774
```

The links are comments, so they change nothing the checker or the program does. Check, test and run the package
as any other:

```sh
fortis check checkout
fortis test checkout
fortis run checkout
fortis run --vm checkout
fortis build checkout --out checkout-native
./checkout-native
```

`fortis run` runs `main` on the definitional interpreter, `fortis run --vm` on the development VM, and the
executable `fortis build` makes is native code. Each prints only the program's own output on standard output,
with any records on standard error, and each ends with the program's own exit status: 0 when `main` returns, 1
when a failure escapes it, 2 when the implementation stops it at a dynamic check the static checks should have
excluded, and 3 when a defect ends it (LR 10.8). The toolchain's commands have statuses of their own, given
below with each one.

## Review a change

A line diff tells you which text changed. It does not tell you that a function now needs the console, can now
fail, or no longer promises to be `pure`, nor what that means for its callers: you work that out yourself, for
every declaration the change touches. `fortis diff` and `fortis review` work it out from the checker's facts.
Both check the two versions first, and match declarations by their qualified names, so a renamed function is a
removal and an addition.

The change from `before/` to `checkout/` builds two items of the spec: an empty cart is now refused (`CHK-03`),
and placing an order prints a receipt (`CHK-04`). It also lets a discount take the whole price, as `CHK-02` asks.

### The guarantee records: `fortis diff`

`fortis diff OLD NEW` takes two module files or two package directories, and prints one line per change, then a
summary:

```console
$ fortis diff before checkout
checkout/src/orders.ft:41:17: authority added: orders.place: {} -> {Console} (breaking, exported)
checkout/src/main.ft:4:10: effects added: main.main: {alloc, io, fail} -> {alloc, io, mutate, nondet, block, fail} (none)
checkout/src/orders.ft:41:17: effects added: orders.place: {alloc, fail} -> {alloc, io, fail} (breaking, exported)
checkout/src/orders.ft:16:22: failures added: orders.total: {NumericOverflow, ...} -> {EmptyCart, NumericOverflow, ...} (breaking, exported)
checkout/src/orders.ft:41:17: failures added: orders.place: {NumericOverflow, ...} -> {EmptyCart, NumericOverflow, ...} (breaking, exported)
checkout/src/orders.ft:41:17: claims removed: orders.place: {pure, try} -> {try} (breaking, exported)
checkout/src/orders.ft:35:22: refinements widened: orders.discounted: {percent: Int<0..50>} -> {percent: Int<0..100>} (breaking, exported)
checkout/src/orders.ft:41:17: refinements widened: orders.place: {percent: Int<0..50>} -> {percent: Int<0..100>} (breaking, exported)
checkout/src/orders.ft:29:14: api added: orders.EmptyCart: {} -> {error EmptyCart { code: "checkout.empty-cart" }} (compatible, exported)
checkout/src/orders.ft:41:17: api changed: orders.place: {func place(lines: List[Line], percent: Int) Int} -> {func place(console: Console, lines: List[Line], percent: Int) Int} (breaking, exported)
diff before checkout: 5 declarations changed, 3 breaking; authority 1, effects 2, failures 2, claims 1, refinements 2, api 2
```

Each line is a **guarantee** record: what changed (the group), how (`added`, `removed`, `widened`, `narrowed` or
`changed`), the declaration, its facts before and after, and what the change means for code that uses it. The
groups come in this order (LR 11):

| Group | What it compares |
|---|---|
| `authority` | the capabilities a declaration needs: its parameters and fields of a capability type, such as `Console` (LR 11.6) |
| `effects` | its inferred effects, `alloc` included (LR 11.1) |
| `failures` | the failures that can leave it (LR 10.1), ending in `...` when no `fails` bound is written, since a caller in another module then sees the set open (LR 8.4) |
| `architecture` | a module's layer, and its ports and adapters, in a package that declares an architecture (LR 4.7) |
| `claims` | the modifiers and contracts a head writes: `pure` and `noalloc`, `async`, `try` and `recovers` (LR 11.2) |
| `coercions` | the coercion each parameter names (`n: Int coerced by half`; LR 8.5), written, removed or named anew: the same argument then gives the body another value, so it is breaking for an exported function; a new accepted type is a new head |
| `refinements` | the range a parameter, result or field accepts, or a type inside one (a list's element, a tuple's, a function's parameter or result) accepts, widened or narrowed (LR 6.3) |
| `visibility` | a declaration exported or made internal (LR 4.4) |
| `api` | a declaration added or removed, or a new head: a parameter's default, a field's initialiser and the aspects applied to it (`@ignorable`) are part of it |

A declaration is a module's function, type, error, constant or other declaration, or a member of a type: a method
(one a mixin gives the type included), a field, an associated constant, a conversion or the cleanup. A change to
the exported surface is `compatible` only when no code that uses the old version can notice it, and LR 4.4 lists
exactly those changes:

- a declaration added at a module's top level and exported, or a declaration or member made exported, or a
  module added to the manifest's `exports:`;
- for a function, or a method of a class or an enum: effects, failures or authority its body uses removed; a
  default given to a parameter that had none;
- for an instance method: a parameter accepting a wider range, its result's range narrowed, and `pure` or
  `noalloc` added;
- a default given to a field that had none, and authority a type reaches removed.

Everything else is `breaking`, even where it looks harmless. Any change to an interface's member is breaking,
because every class that implements it must follow. A function whose parameter accepts a wider range is breaking,
because a caller may hold it as a value of the old function type, whose parameter must match; so is `pure` or
`noalloc` added to a function or an associated function, because `let mut f = plain` gives `f` that function's
type, and a later `f = move g` with a `g` that is not `pure` no longer checks. A function whose result's range
narrows breaks the same way: `f` keeps the narrower result in its type, so `f = move wide` no longer checks. Only an
instance method, which no caller can take as a value, is compatible in all three. Removing `try` or `async` breaks every call
written `or fail` or `await`. A member added to an exported type breaks its users even when it is private or has
a default: a class that implements an interface lacks the new member, a destructure names every field, and
another package's `implement` block may already declare a method of that name. A change to a declaration that is
exported in neither version, and an architecture change, have no compatibility (`none`): nothing outside its
module can use them. Each record places its declaration at its name, as `fortis view` does, and a type is the type
it names: two types of one name in two modules are two. Comparing two files of one package gives what comparing
the two packages gives for that module.

Through a pipe, `fortis diff` prints the same records as JSON lines, followed by one `diff-summary` record; the
[records page](../agent/records.md#fortis-diff-records) gives their fields. Its exit status is 0 when both
versions check, whether or not anything changed, so a script reads the records, not the status, to decide.
When either version does not check, it prints that version's check records instead and exits 1; a malformed
command line is 2.

### The review view: `fortis review`

`fortis review OLD NEW` shows the same records for a person to read: one block per declaration, in the order of
the first group each one changes, so a change of authority comes before everything else. `--explain` adds the
checker's reason for each change, with the line and column it comes from. After the summary come the changed
lines of each file:

```console
$ fortis review before checkout --explain
orders.place        src/orders.ft:41   exported, breaking
  authority    + Console                 the parameter `console: Console`                                                      41:23
  effects      + io                      `console.print("receipt: ${due} pence due")`                                          44:11
  failures     + EmptyCart               `let sum = total(lines) or fail`                                                      42:13
  claims       - pure                    the head no longer says `pure`                                                        41:17
  refinements  ~ widened percent: Int<0..50> → percent: Int<0..100>
                                         the parameter `percent: Int<0..100>`, before `percent: Int<0..50>`                    41:60
  api          ~ func place(lines: List[Line], percent: Int) Int → func place(console: Console, lines: List[Line], percent: Int) Int
                                         the head is now `func place(console: Console, lines: List[Line], percent: Int) Int`   41:17
main.main           src/main.ft:4
  effects      + mutate, nondet, block   `let due = place(console, cart, 10) or fail`                                          6:13
                                         `let due = place(console, cart, 10) or fail`                                          6:13
                                         `let due = place(console, cart, 10) or fail`                                          6:13
orders.total        src/orders.ft:16   exported, breaking
  failures     + EmptyCart               `fail EmptyCart()`                                                                    18:5
orders.discounted   src/orders.ft:35   exported, breaking
  refinements  ~ widened percent: Int<0..50> → percent: Int<0..100>
                                         the parameter `percent: Int<0..100>`, before `percent: Int<0..50>`                    35:45
orders.EmptyCart    src/orders.ft:29   exported, compatible
  api          + error EmptyCart { code: "checkout.empty-cart" }
                                         the declaration `error EmptyCart { code: "checkout.empty-cart" }`                     29:14

5 changed, 3 breaking: authority 1, effects 2, failures 2, claims 1, refinements 2, api 2

src/main.ft
@@ -3,6 +3,6 @@
 
 try func main(console: Console) {
   let cart = List.of(Line(pence: 250, quantity: 2), Line(pence: 120, quantity: 3))
-  let due = place(cart, 10) or fail
+  let due = place(console, cart, 10) or fail
   console.print("paid ${due}")
 }

src/orders.ft
@@ -1,3 +1,5 @@
+import fortis.host { Console }
+
 // A line of a cart: a unit price in pence, and a quantity.
 // implements CHK-01
 export class Line {
@@ -10,8 +12,11 @@
 export pure func linePrice(line: Line) Int => line.pence * line.quantity
 
 // The total of a cart's lines, in pence.
-// implements CHK-01
+// implements CHK-01, CHK-03
 export pure try func total(lines: List[Line]) Int {
+  if lines.count() == 0 {
+    fail EmptyCart()
+  }
   let mut sum = 0
   for line in lines {
     sum = sum + linePrice(line) or fail
@@ -19,15 +24,23 @@
   return sum
 }
 
+// A cart with no lines.
+// implements CHK-03
+export error EmptyCart {
+  code: "checkout.empty-cart"
+}
+
 // The amount due on a total after a discount of `percent` percent, rounded down to a whole penny.
 // implements CHK-02
-export pure try func discounted(total: Int, percent: Int<0..50>) Int {
+export pure try func discounted(total: Int, percent: Int<0..100>) Int {
   return total * (100 - percent) / 100 or fail
 }
 
-// Places an order, and returns the amount due.
-// implements CHK-01, CHK-02
-export pure try func place(lines: List[Line], percent: Int<0..50>) Int {
+// Places an order: prints its receipt, and returns the amount due.
+// implements CHK-01, CHK-02, CHK-04
+export try func place(console: Console, lines: List[Line], percent: Int<0..100>) Int {
   let sum = total(lines) or fail
-  return discounted(sum, percent) or fail
+  let due = discounted(sum, percent) or fail
+  console.print("receipt: ${due} pence due")
+  return due
 }

tests/orders.ft
@@ -1,4 +1,4 @@
-import showcase.checkout.orders { Line, linePrice, total, discounted }
+import showcase.checkout.orders { Line, linePrice, total, discounted, EmptyCart }
 
 // verifies CHK-01
 test "a line costs its price times its quantity" {
@@ -11,7 +11,13 @@
 }
 
 // verifies CHK-02
-test "a discount is rounded down" {
+test "a discount is rounded down, and can take everything" {
   expect discounted(860, 10) == 774
   expect discounted(999, 50) == 499
+  expect discounted(860, 100) == 0
+}
+
+// verifies CHK-03
+test "an empty cart cannot be totalled" {
+  expect total(List.of()) fails EmptyCart
 }
```

Read from the top, the review says what to look at:

- `orders.place` now takes the `Console`. That is new authority: it can write to standard output, which no
  caller could have expected from its old head (LR 11.6). With it come the `io` effect, the `EmptyCart` failure
  from `total`, and the loss of `pure`. Every one of these is breaking, and the reason column says which line
  brings each.
- `main.main` gains `mutate`, `nondet` and `block`, although its own change is one argument. Across a module
  boundary, a caller relies only on the claims a function writes in its head (LR 11.3). `place` no longer says
  `pure`, so `main` must allow for anything an unclaimed function may do. A change that loses a claim shows up in
  every caller in another module, and the review shows you where.
- `orders.total` can now fail with `EmptyCart`, which is what `CHK-03` asks for, and breaking for its callers.
- `orders.discounted` accepts a wider range. Every call that was valid still is, but a caller that keeps the
  function as a value of type `pure try fn(Int, Int<0..50>) Int` no longer type-checks, so this is breaking too.
  `orders.EmptyCart` is a new export, which is compatible.

Without `--explain`, the reason column is left out. On a terminal, the changed lines show their ownership
markers as the [marker view](#one-files-markers-fortis-view---review) does. Through a pipe, or with
`--format json`, `fortis review` prints the diff's records unchanged, for an agent or a script. It exits 0
when both versions check and 1 when one does not, as `fortis diff` does.

### Against a git revision: `fortis review BASE`

The earlier version is usually a commit rather than a directory. Given one argument, `fortis review` reads the
package holding the current directory as your working tree has it, and compares it with the same package at
that revision, which git reads into a temporary directory that the command removes when it ends:

```sh
cd checkout
fortis review HEAD --explain
fortis review main
```

Any revision git understands will do: a branch, a tag or a commit. In a repository whose last commit holds the
`before/` version and whose working tree holds `checkout/`, `fortis review HEAD` gives exactly the records above.

### One file's markers: `fortis view --review`

`fortis view --review FILE` shows one file with its ownership markers classified, with no base to compare
against. Routine markers, `copy`, `alias` and `move`, are dimmed; exceptional ones, `editable` and `trusted`,
are highlighted. In plain text a line with an exceptional marker starts with `!`. The text of the file is
unchanged, byte for byte ([Ownership](07-ownership.md) explains the markers, LR 7).

An argument that a coercion converts is marked too, since nothing at the call shows the code that runs on it
(LR 8.5). The view checks the file to find those arguments, underlines each one, and names its coercion on a line
of its own below, which starts with `~` and has no number:

```console
$ fortis view --review src/prices.ft
     7  func caller() String => shown(500)
~                                     ^^^ coerced by half
```

`fortis review` marks the coerced arguments of its changed lines in the same way.

## Trace features to their specs

A specification and the code that implements it drift apart over time: an item nobody built, a function nobody
remembers the reason for, a test that checks something the spec no longer asks. Feature tracing makes the links
explicit, so a tool can list what is missing. It is tooling only: `fortis check` never reads a spec or a link,
and a broken link never stops a build (LR 4.1).

### `fortis trace`

`fortis trace DIR` prints, for each feature, every item of its spec with the declarations that implement it and
the tests that verify it. `DIR` is written with a `/` or a `.` (`checkout/`, `.`), so that it is not read as
the name of a feature. Other words name the features to trace; with none, it traces them all. Before the
change, two items had no code (LR 4.1):

```console
$ fortis trace before/
checkout  (before/specs/checkout.md)
  CHK-01  Pricing a cart  implemented by orders.Line, orders.linePrice, orders.total, orders.place  verified by 2 tests
  CHK-02  Discount codes  implemented by orders.discounted, orders.place                            verified by 1 test
  CHK-03  An empty cart   not implemented                                                           not verified
  CHK-04  The receipt     not implemented                                                           not verified

before/specs/checkout.md:14:1: warning E-TRC-002 [PROG-PRD-45] (Tracing, violated): item CHK-03 has no `implements` line naming it
    features: ["checkout"]
    item: "CHK-03"
    subject: "before/specs/checkout.md"
before/specs/checkout.md:18:1: warning E-TRC-002 [PROG-PRD-45] (Tracing, violated): item CHK-04 has no `implements` line naming it
    features: ["checkout"]
    item: "CHK-04"
    subject: "before/specs/checkout.md"
```

An item that nothing implements is an `E-TRC-002` warning (LR 4.1). After the change, every item has code:

```console
$ fortis trace checkout/
checkout  (checkout/specs/checkout.md)
  CHK-01  Pricing a cart  implemented by orders.Line, orders.linePrice, orders.total, orders.place  verified by 2 tests
  CHK-02  Discount codes  implemented by orders.discounted, orders.place                            verified by 1 test
  CHK-03  An empty cart   implemented by orders.total, orders.EmptyCart                             verified by 1 test
  CHK-04  The receipt     implemented by orders.place                                               not verified
```

`CHK-04`, the receipt, is implemented but not verified: no test reads what `place` prints. The table shows the
gap, and leaves it to you to decide whether it matters; it is not a warning.

`fortis trace` reports four codes, and its exit status is 1 when it reports an error (LR 4.1):

| Code | Severity | When | LR |
|---|---|---|---|
| `E-TRC-001` | error | an `implements` or `verifies` line names an ID that no item of the package's specs has | LR 4.1 |
| `E-TRC-002` | warning | an item of a traced feature's spec that no `implements` line names | LR 4.1 |
| `E-TRC-003` | warning | an exported top-level declaration of a feature's modules that neither it nor one of its members names in an `implements` line | LR 4.1 |
| `E-TRC-004` | error | a missing spec file or `specs:` directory, a module prefix that matches no module, an ID two items share, `verifies` on a declaration that is not a test, `implements` on a test, or a link line no declaration's documentation holds (above a conversion, an `examples` test or an enum's variant, in an error's or a function's body, or apart from every declaration) | LR 4.1 |

A line that starts with `implements` or `verifies` is a link only when the word after it looks like an ID: an
upper-case letter, and at least one `-`. So prose such as "implements Display for money" in a comment is not
read as a link (LR 4.1). To make a broken link fail a build, run `fortis trace` in the build's script.

### From an item to its code, and back

`fortis view --spec ID DIR` shows an item, then the code that implements it and the tests that verify it:

```console
$ fortis view --spec CHK-03 checkout/
checkout/specs/checkout.md:14: CHK-03 An empty cart
  feature checkout

## CHK-03 An empty cart

Placing an order from an empty cart fails with `checkout.empty-cart`.

implemented by
  checkout/src/orders.ft:16:22: orders.total  pure try func total(lines: List[Line]) Int
  checkout/src/orders.ft:29:14: orders.EmptyCart  error EmptyCart
verified by
  checkout/tests/orders.ft:21:6: test "an empty cart cannot be totalled"  (in tests.orders)
```

`fortis view --why FILE:LINE` goes the other way: the declaration that holds a line, the feature its module
belongs to and the items it implements. A member with no links of its own shows its owner's (LR 4.1):

```console
$ fortis view --why checkout/src/orders.ft:44
checkout/src/orders.ft:41:17: func orders.place  try func place(console: Console, lines: List[Line], percent: Int<0..100>) Int
  feature checkout  (checkout/specs/checkout.md)
  implements CHK-01 Pricing a cart  (checkout/specs/checkout.md:5)
  implements CHK-02 Discount codes  (checkout/specs/checkout.md:9)
  implements CHK-04 The receipt  (checkout/specs/checkout.md:18)
```

## Editors: `fortis lsp`

`fortis lsp` is a language server: it speaks the Language Server Protocol over standard input and output, so
any editor with a client for it can show the checker's records while you type (Platform 11.4).
[Fortis in your editor](editors.md) sets up Visual Studio Code, Neovim, Helix and Vim. The server gives:

- **diagnostics**: every record of the check, at the token it names, for the file it names;
- **quick fixes**: each record's correction, offered as a code action, never applied without you;
- **formatting**: what `fortis fmt` prints for the whole file, or an error and no edit where `fortis fmt` would
  refuse;
- **an outline**: the file's declarations, with members under their class.

On a coerced parameter (LR 8.5) it gives a hover, which shows the type the body sees, the coercion, what callers pass
and how the coercion fails, and go-to-definition, which opens the coercion; elsewhere it does not yet offer either. It checks each file as part of its package, the directory of the
nearest `project.yaml` that holds it, with the text of your unsaved buffers; a file outside every package is
checked on its own. The answers are the batch check's: the records your editor shows are the ones
`fortis check` prints for the same text (Platform 11.4).

Open `checkout/src/orders.ft` and delete `try` from the head of `total`. Four records appear at once: two
`E-ERR-001`, at the `fail` and the `or fail` that now sit outside a `try` function (LR 5.4); one `E-TYP-040` in
`place`, whose `or fail` now has no outcome to pass on (LR 6.1); and one `E-TYP-040` in `tests/orders.ft`, whose
`expect total(List.of()) fails EmptyCart` now has no outcome to expect (LR 14). The server checks the whole package,
so the test file shows its record although it is not open. The code action at the first offers "make the function
`try` (E-ERR-001)", the record's own correction; apply it and all four go (LR 5.4).

## Agents: `fortis mcp`

An agent can run `fortis check` in a shell and read its JSON lines, and the
[agent skill](../../skills/fortis-code/SKILL.md) teaches it to. Many agent hosts would rather call tools through
the Model Context Protocol. `fortis mcp DIR` is an MCP server over one package: it speaks newline-delimited
JSON-RPC over standard input and output, and offers three tools, all read-only (Platform 11.4):

| Tool | What it answers |
|---|---|
| `check` | the package's records, exactly as `fortis check --format json` prints them; with `path`, one file's |
| `view` | source as `fortis view --json` reads it: a file's lines, its declarations (`decls`), one declaration (`symbol`) or a structural query (`query`) |
| `explain` | a diagnostic code's rule and correction, from the agent mode's [code table](../agent/codes.md), or a function's effects, as `fortis effects` reports them |

Every result carries a `snapshot`: the SHA-256 of the files it describes, so an agent can tell whether two answers
describe the same text. The server reads the files from disk at each request, so it sees the agent's edits at the
next call, and it never writes: an agent edits files through its host, as it would without the server.

Most hosts read the servers they start from a JSON file of this shape; where the file lives depends on the host:

```json
{
  "mcpServers": {
    "fortis": { "command": "fortis", "args": ["mcp", "checkout"] }
  }
}
```

A host then calls a tool with a request such as this one, which asks for the effects of `place`:

```json
{"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "explain", "arguments": {"function": "place"}}}
```

Its answer holds `place`'s row of the effect report: the effects the checker inferred, `alloc`, `io` and `fail`,
the claim it writes, `try`, and the snapshot. The server speaks the protocol's revisions of 2025-06-18,
2025-03-26 and 2024-11-05 (Platform 11.4).

## Where to go next

<!-- no-citation: a reading list -->

The agent-mode twin of this chapter, [Working at scale, by rule](../agent/scale.md), lists every command, record
and exit status in tables. The [records page](../agent/records.md) gives the fields of the guarantee and tracing
records, and the [code table](../agent/codes.md) the correction for each `E-TRC` code.
