# Errors: limits, tracing and the toolchain

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 4.1, LR 3.1, LR 6.10.*

Most codes say that a program breaks a rule of the language. The ones on this page say something else. `E-TRC` codes
come from `fortis trace`, which compares a package with its written specification (LR 4.1). `E-DOC` codes come from
`fortis doc`, which compares a package's documentation with its code; they are warnings (LR 3.7). `E-LIM` codes say that an
input is larger than the toolchain agrees to read or build (LR 3.1, LR 4.1, LR 6.10). `E-INT` codes say that the
toolchain itself could not do its work (LR 4.1). The other classes are in [the index of codes](errors.md).

Few of these can be shown by a program that the checker refuses. Their examples show the input and what the toolchain
printed for it, with the leading directories of each path, and sometimes a record's lesser fields, left out. Those
examples are shown, not checked; every `accept` program is.

## E-TRC-001: a link names an item that does not exist (LR 4.1)

A package can keep its specification beside its code. In the specification, a heading that starts with an ID, such as
`PRC-01`, is an *item*. In the code, a comment line `implements PRC-01` above a declaration says which item it is
there for, and `verifies PRC-01` above a test says which item it tests. This code means that such a line names an ID
that no specification of the package has.

The four tracing entries on this page share one small package, whose specification is this file, `specs/pricing.md`:

```markdown
# Pricing

## PRC-01 Tea

A cup of tea costs 250 pence.
```

`fortis trace` prints a table of the items first, and may print other records too. Except under `E-TRC-002`, only the
record in question is shown here.

Here the comment above `tea` says `implements PRC-1`, with a figure missing. `PRC-01` is then reported as `E-TRC-002` as
well, because nothing names it:

```console
$ fortis trace shop/
shop/src/prices.ft:2:15: error E-TRC-001 [PROG-PRD-45] (Tracing, violated): `implements PRC-1`: no spec of the package has an item PRC-1
    features: ["pricing"]
    item: "PRC-1"
    subject: "prices.tea"
```

A wrong ID is worse than none, because it looks like an answer to "why is this here?". Correct the ID, or add the item
to the specification if the code is ahead of it.

```yaml
# file: err_traced/project.yaml
schema: fortis.project/v1
name: err_traced
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
specs: [specs]
features:
  pricing: { spec: specs/pricing.md, modules: [prices] }
```

```fortis
// accept
// file: err_traced/src/prices.ft
// The price of a cup of tea, in pence.
// implements PRC-01
export pure func tea() Int => 250

// verifies PRC-01
test "tea costs 250 pence" {
  expect tea() == 250
}
```

`fortis check` never reads these lines, so a broken link does not stop a build. To make it stop one, run `fortis trace`
in the build's script: its exit status is 1 when it reports an error.

*Read more:* [Trace features to their specs](scale.md#trace-features-to-their-specs),
[Specs and features](04-modules.md#specs-and-features), LR 4.1. An item that no code names is `E-TRC-002`. A link in a
place where it cannot count is `E-TRC-004`.

## E-TRC-002: nothing implements this item (LR 4.1)

The specification of a feature has an item, and no declaration has an `implements` line that names it. Either the work
has not been done, or it has and the code does not say so. This is a warning: an item is often written before its code.

Here the specification has gained an item `PRC-02`, about cake:

```console
$ fortis trace shop/
pricing  (shop/specs/pricing.md)
  PRC-01  Tea   implemented by prices.tea  not verified
  PRC-02  Cake  not implemented            not verified

shop/specs/pricing.md:7:1: warning E-TRC-002 [PROG-PRD-45] (Tracing, violated): item PRC-02 has no `implements` line naming it
    features: ["pricing"]
    item: "PRC-02"
    subject: "shop/specs/pricing.md"
```

Write the code and name the item above it. If the code is there already, only the line is missing. If nobody wants the
item any more, remove it from the specification.

```yaml
# file: err_tracedcake/project.yaml
schema: fortis.project/v1
name: err_tracedcake
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
specs: [specs]
features:
  pricing: { spec: specs/pricing.md, modules: [prices] }
```

```fortis
// accept
// file: err_tracedcake/src/prices.ft
// The price of a cup of tea, in pence.
// implements PRC-01
export pure func tea() Int => 250

// The price of a slice of cake, in pence.
// implements PRC-02
export pure func cake() Int => 300

// verifies PRC-01, PRC-02
test "the menu" {
  expect tea() == 250
  expect cake() == 300
}
```

An item that is implemented but not verified is not a warning. The table shows it, and leaves it to you to decide
whether it needs a test.

*Read more:* [`fortis trace`](scale.md#fortis-trace), LR 4.1. The same gap seen from the other side, code that no item
asks for, is `E-TRC-003`.

## E-TRC-003: this exported declaration implements nothing (LR 4.1)

A module that belongs to a feature exports a declaration, and neither it nor any of its members has an `implements`
line. Nothing in the specification explains why it is there. This is a warning, for the features you trace.

Here `cake` is exported, and the specification still has only its item about tea:

```console
$ fortis trace shop/
shop/src/prices.ft:5:18: warning E-TRC-003 [PROG-PRD-45] (Tracing, violated): exported func prices.cake has no `implements` line
    features: ["pricing"]
    item: ""
    subject: "prices.cake"
```

There are three honest answers. If an item asks for the declaration, name it in an `implements` line. If the feature
has outgrown its specification, write the item first. If the declaration is only a helper, do not export it: a private
declaration needs no line.

```yaml
# file: err_tracedhelper/project.yaml
schema: fortis.project/v1
name: err_tracedhelper
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
specs: [specs]
features:
  pricing: { spec: specs/pricing.md, modules: [prices] }
```

```fortis
// accept
// file: err_tracedhelper/src/prices.ft
pure func pounds(n: Int<0..100>) Int => n * 100

// The price of a cup of tea, in pence.
// implements PRC-01
export pure func tea() Int => Int.saturatingAdd(pounds(2), 50)

// verifies PRC-01
test "tea costs 250 pence" {
  expect tea() == 250
}
```

*Read more:* [`fortis trace`](scale.md#fortis-trace), LR 4.1. An item without code is `E-TRC-002`.

## E-TRC-004: a link or a feature is in the wrong place (LR 4.1)

The parts of the trace do not fit together, so a link cannot be counted. In the code, a test has an `implements` line
(a test verifies, it does not implement), something that is not a test has a `verifies` line, or a link stands where no
declaration's comment holds it, for instance with a blank line between the two. In the manifest, a feature names a
specification or a module that is not there. In the specification, two items have the same ID.

```console
$ fortis trace shop/
shop/src/prices.ft:5:4: error E-TRC-004 [PROG-PRD-45] (Tracing, violated): `implements` on test "tea": a test verifies items and implements none
    features: ["pricing"]
    item: "PRC-01"
    subject: "prices.\"tea\""
```

Put each line directly above the declaration it is about, with `implements` on code and `verifies` on tests.

```yaml
# file: err_tracedtest/project.yaml
schema: fortis.project/v1
name: err_tracedtest
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
specs: [specs]
features:
  pricing: { spec: specs/pricing.md, modules: [prices] }
```

```fortis
// accept
// file: err_tracedtest/src/prices.ft
// The price of a cup of tea, in pence.
// implements PRC-01
export pure func tea() Int => 250

// verifies PRC-01
test "tea" {
  expect tea() == 250
}
```

A comment such as `// implements the menu` is not a link and is never reported: a link is followed by an ID, which
starts with an upper-case letter and has a `-` in it.

*Read more:* [Trace features to their specs](scale.md#trace-features-to-their-specs), LR 4.1. A `features:` line whose
shape is wrong is refused earlier, by every command, as `E-NAM-001`. A link that is in the right place but names no
item is `E-TRC-001`.

## E-DOC-001: a name in the documentation names nothing (LR 3.7)

In a comment, a name in backticks is a reference, and `fortis doc` looks it up as the checker would look up the same
name in the code. This warning means that a span which can only be meant as a name, because it starts with a capital
letter, or because it goes through a type or a parameter to a member, names nothing. A rename is the usual cause: here
`Name.parse` became `Name.from`, and the comment above `Name` still says `` `Name.parse` ``.

```console
$ fortis doc shop/
shop/src/names.ft:1:37: warning E-DOC-001 [PROG-PRD-24] (Documentation, violated): `Name.parse` in the documentation of `names.Name` names no member of `Name`; its members are `text` and `from`
    candidates: ["text", "from"]
    reference: "Name.parse"
    subject: "names.Name"
fortis doc: 3 pages and agent.md for shop, 1 warning; open shop/build/doc/index.html
```

The pages are still written, and the status is 0: a stale comment is a warning, never an error. When one candidate is
close to the old name, the record's correction replaces the span with it. Name what exists:

```yaml
# file: err_doc/project.yaml
schema: fortis.project/v1
name: err_doc
version: 1.0.0
exports: [names, lines, offers, receipt]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: err_doc/src/names.ft
// A validated name. Built only by `Name.from`, so every value is well formed.
export class Name derive Equatable {
  text: String

  // A name from its text: one or more lower-case letters.
  export pure try func from(text: StringView) Name {
    if text.scalarCount() == 0 {
      fail BadName()
    }
    return Name(text: text as String)
  }
}

// A name is malformed.
export error BadName {
  code: "err_doc.bad_name"
}
```

A span that is not plainly a name, such as `` `assets:bank:current` `` or a lower-case word, is code text and is never
reported at the baseline level.

*Read more:* [Names in backticks](documenting.md#names-in-backticks), LR 3.7. A lower-case word that names nothing is
`E-DOC-004`, at `--lint-level strict` only.

## E-DOC-002: the documentation claims a failure the function cannot have (LR 3.7)

A code span after the word `fails` is a failure claim, the form the standard library's comments use (`` fails
`fs.not_found` ``). `fortis doc` holds it to the failures the checker inferred for the function. This warning means
that the function is not `try`, so it cannot fail at all, or that the claim names an error that its failure set,
being closed, does not hold. Here `linePrice`'s comment still says it fails `EmptyCart`, which it never did:

```console
$ fortis doc shop/
shop/src/orders.ft:27:37: warning E-DOC-002 [PROG-PRD-24] (Documentation, violated): `orders.linePrice` cannot fail, but its documentation says it fails `EmptyCart`
    candidates: []
    reference: "EmptyCart"
    subject: "orders.linePrice"
```

Remove the claim, or name a failure the function has (`candidates`). A comment never has to list failures: the
entry's summary card shows the set.

```fortis
// accept
// file: err_doc/src/lines.ft
// A line of a cart: a unit price in pence, and a quantity.
export class Line {
  export pence: Int<0..100000>
  export quantity: Int<1..100>
}

// A line's price, in pence.
export pure func linePrice(line: Line) Int => line.pence * line.quantity
examples {
  test "a line costs its price times its quantity" {
    expect linePrice(Line(pence: 120, quantity: 2)) == 240
  }
}
```

*Read more:* [Failures](documenting.md#failures), LR 3.7 and LR 8.1. A claim that names nothing at all is `E-DOC-001`.

## E-DOC-003: a `fortis` block in the documentation does not parse (LR 3.7)

A fenced block in a comment is shown on the page and never run. A block tagged `fortis` must still be Fortis: a module
or statements that parse. This one has an outline in it, `…`, which is no token:

```console
$ fortis doc shop/
shop/src/orders.ft:37:4: warning E-DOC-003 [PROG-PRD-24] (Documentation, violated): the `fortis` block in the documentation of `orders.cheapestLine` does not parse (line 3: `…` starts no token); tag it `text`, or write the example as an `examples` test
    candidates: []
    reference: "```fortis"
    subject: "orders.cheapestLine"
    correction: tag the block `text`
      shop/src/orders.ft:37:7-37:13 -> "text"
```

The correction tags the block `text`, which is right for an outline. An example that must stay true is better as an
`examples` test, which `fortis test` runs on every backend and the page shows under the function:

```fortis
// accept
// file: err_doc/src/offers.ft
// An offer, at a price in pence.
export class Offer {
  export pence: Int<0..100000>
}

// The cheapest offer; fails `NoOffers` when there is none.
export pure try func cheapest(offers: ListView[Offer]) Offer {
  let first = offers.get(0) ?? fail NoOffers()
  let mut best = copy first
  for offer in offers {
    if offer.pence < best.pence {
      best = copy offer
    }
  }
  return best
}
examples {
  test "the cheaper of two offers" {
    let mut offers: List[Offer] = List.of()
    offers.push(Offer(pence: 300))
    offers.push(Offer(pence: 120))
    expect cheapest(offers).pence == 120
  }
}

// There are no offers to choose from.
export error NoOffers {
  code: "err_doc.no_offers"
}
```

*Read more:* [Examples](documenting.md#examples), LR 3.7 and LR 14.

## E-DOC-004: a word in backticks names nothing (LR 3.7)

With `--lint-level strict`, `fortis doc` also looks up a single lower-case word in backticks in a function's comment.
Most such words are just words, which is why the baseline level never reports them, but one that names nothing in
the function's scope is often a parameter that was renamed. Here `out` became `console`:

```console
$ fortis doc --lint-level strict shop/
shop/src/orders.ft:53:32: warning E-DOC-004 [PROG-PRD-24] (Documentation, violated): `out` in the documentation of `orders.receipt` names nothing in its scope; its parameters are `console` and `due`
    candidates: ["console", "due"]
    reference: "out"
    subject: "orders.receipt"
```

Name the parameter, or write a word that is only a word without backticks:

```fortis
// accept
// file: err_doc/src/receipt.ft
import fortis.host { Console }

// Prints the receipt through `console`.
export func receipt(console: Console, due: Int) {
  console.print("receipt: ${due} pence due")
}
```

*Read more:* [Names in backticks](documenting.md#names-in-backticks), LR 3.7.

## E-LIM-001: a generic function never stops growing (LR 6.10)

A native build makes one copy of a generic function for each type it is used with. This function calls itself with a
larger type each time, so the list of copies has no end, and the build stops after 32 steps. The record shows the
start of the chain. The program is not wrong in itself: the checker accepts it, and the interpreter and the VM, which
make no copies, run it.

```text
class Box[T] {
  export value: T
}

pure func wrap[T](x: T, times: Int<0..100>) Int where T implements Copyable {
  if times == 0 {
    return 0
  }
  return wrap(Box(value: copy x), times - 1)
}

func main() {
  discard wrap(1, 5)
}
```

```console
$ fortisc build --format text wrap.ft
wrap.ft:9:1: error E-LIM-001 [PROG-SEC-01] (Resource limit, violated): the build's budget of instantiation depth 32 is exhausted in function wrap: a generic function instantiates itself at an ever larger type, so it has no last instantiation; recurse through a non-generic helper over the concrete type, or pass a `dynamic` interface value
    budget: "instantiation depth 32"
    operation: "instantiating main -> wrap[Int] -> wrap[Box[Int]] -> wrap[Box[Box[Int]]] -> … -> wrap with type arguments 33 deep"
```

`times` says that five calls are enough, but types are settled before the program runs, and they do not depend on the
value of a number. Give every level the same type. A `dynamic` interface value does that: it stands for anything that
implements the interface.

```fortis
// accept
interface Nested {
  pure func depth(self) Int
}

class Leaf implements Nested {
  export pure func depth(self) Int => 0
}

class Box implements Nested {
  export inner: dynamic Nested
  export pure func depth(self) Int => Int.saturatingAdd(self.inner.depth(), 1)
}

func wrap(x: owned dynamic Nested, times: Int<0..100>) Int {
  if times == 0 {
    return x.depth()
  }
  return wrap(Box(inner: move x), times - 1)
}

test "one type, any depth" {
  expect wrap(Leaf(), 5) == 5
}
```

*Read more:* [Generics](06-types.md#generics), [Dynamic dispatch](09-classes.md#dynamic-dispatch), LR 6.10.

## E-LIM-002: a source file is too large or too deeply nested (LR 3.1)

A source file may hold 16 MiB of text and 2,000,000 tokens, and its brackets, blocks, prefix operators and string holes
may stand inside one another 256 deep. A file past any of these is refused before it is parsed. Source is an input like
any other, and a tool that other people's code is fed to must not be brought down by one strange file.

No one writes such a file by hand, so the usual cause is a program that writes programs. This is what 300 brackets
around one number give:

```console
$ fortisc check --format text nest.ft
nest.ft:2:266: error E-LIM-002 [PROG-SEC-01] (Resource limit, violated): nesting 257 deep exceeds the budget of nesting depth 256: the input is not parsed
    budget: "nesting depth 256"
    operation: "nesting 257 deep"
```

Change what the generator writes. Give each inner part a name of its own and refer to it, or add one item at a time.
Large tables are better kept as data that the program reads than as source, and source that is merely long can be split
into several modules.

```fortis
// accept
test "one step at a time" {
  let mut total = 0
  for part in List.of(1, 2, 3, 4) {
    total = Int.saturatingAdd(total, part)
  }
  expect total == 10
}
```

*Read more:* [Source text](03-lexical.md#source-text), [Modules](04-modules.md#modules), LR 3.1. The limits for a
manifest and a lockfile are `E-LIM-003` and `E-LIM-004` (LR 4.1).

## E-LIM-003: the manifest is too large (LR 4.1)

A `project.yaml` may be 1 MiB long and have 10,000 lines. It is the first file that every command reads, and a package
past the limit is not loaded at all. This manifest had 10,000 lines of comments added to it:

```console
$ fortis check big
big/project.yaml:1:1: error E-LIM-003 [PROG-SEC-01] (Resource limit, violated): big/project.yaml: a manifest of 70099 bytes and 10007 lines exceeds the budget of 1048576 bytes and 10000 lines
    budget: "1048576 bytes and 10000 lines"
    operation: "big/project.yaml: a manifest of 70099 bytes and 10007 lines"
```

A manifest that large nearly always has something in it that belongs elsewhere, or was written by a script that ran too
often. Restore it from version control and look at what was added. Where the length is real, the `features:` section is
the part to shorten: a module prefix such as `orders`, written without the package's name, covers every module below it,
so a feature needs few names.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), LR 4.1. A manifest of ordinary
size that cannot be understood is `E-NAM-001`.

## E-LIM-004: the lockfile is too large (LR 4.1)

A `fortis.lock` may be 8 MiB long and have 100,000 lines. It has one line for each package of the build, so a real one
stays far below that, and a larger file has most likely been damaged or is not a lockfile.

```console
$ fortis check lk
lk/fortis.lock:1:1: error E-LIM-004 [PROG-SEC-01] (Resource limit, violated): a lockfile of 700030 bytes and 100002 lines exceeds the budget of 8388608 bytes and 100000 lines
    budget: "8388608 bytes and 100000 lines"
    operation: "a lockfile of 700030 bytes and 100002 lines"
```

Restore the last good lockfile from version control. If there is none, delete the file and write it again with
`fortis lock`, then compare the packages it lists with the ones you expect.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), LR 4.1. A lockfile of ordinary
size that cannot be read, or that disagrees with the manifests, is `E-NAM-020`.

## E-LIM-005: a JSON file for the toolchain is too large (LR 4.1)

The toolchain reads some JSON of its own: its caches, and the inputs that a failing property saves so that the failure
can be played again. Such a file may be 256 MiB long (a saved input 1 MiB) and nest 128 levels deep. This is about
files that the *toolchain* reads, not JSON that your program reads while it runs.

You can meet it when you replay a saved input that has been changed by hand or that came from somewhere else. The code
then stands in the test runner's answer, and the property is not run:

```console
$ fortis test --format text --replay saved.json small.ft
ERROR runner / selection: expected a valid property input, actual E-LIM-005: saved input exceeds reader budget (1048576 bytes, 128 nesting levels) (line 0)
0 passed, 1 failed
```

Run the property again without `--replay`, and it saves a new input if it still fails. If the file is one of the
toolchain's caches, delete it: the next command makes another.

*Read more:* [Properties](14-tests.md#properties), [Running tests](14-tests.md#running-tests), LR 4.1, LR 14.

## E-INT-001: the toolchain met a defect of its own (LR 4.1)

Something went wrong inside Fortis, and it says so instead of crashing. Your program may be perfectly good. There are
two forms, and the message tells them apart.

In the first, the checker failed while it was checking. The record's `reproduction` names a directory with a copy of
your file cut down to the few lines that still cause the failure, and the command that shows it again.

In the second, the program checks, and a native build has no way yet to express one of its parts. The message names the
function, the part and usually a way round it. The list of these shapes is short, and is in LR C.2. Here a closure is
kept inside an enum's variant:

```text
enum Step {
  Run(work: fn(Int) Int)
  Skip
}

func apply(step: Step, n: Int) Int {
  return match step {
    Run(work: work) => work(n)
    Skip => n
  }
}

func main() {
  discard apply(Run(work: fn(n: Int) Int => Int.saturatingAdd(n, 1)), 4)
}
```

```console
$ fortisc build --format text steps.ft
steps.ft:6:1: error E-INT-001 [PROG-CMP-05] (Internal defect, violated): internal compiler defect: the lowering has no shape for main::function apply (`function apply` uses `Step`, whose variant `Run` has a payload `work` that holds a closure: native code has no type for a closure there without boxing it (D-1608); hold the closure in a class field of its own)
```

The interpreter and the VM run this program as it stands. For native code, do as the message says, and give the closure
a class of its own:

```fortis
// accept
class Step {
  export work: fn(Int) Int
}

func apply(step: Step, n: Int) Int {
  let work = alias step.work
  return work(n)
}

test "a closure in a class field" {
  expect apply(Step(work: fn(n: Int) Int => Int.saturatingAdd(n, 1)), 4) == 5
}
```

If the message offers no way round, or it was the checker that failed, please report it: open an issue with the whole
record and, for a checker failure, the two files in the directory it names. Read them first, because they hold part of
your source.

*Read more:* [Known limitations](known-limitations.md), [Lowering to Rust](appendix-c-lowering.md), LR 4.1, LR C.2. A
shape that the language itself rules out, on every backend, is `E-OWN-090` (LR 7.10). Generated code that does not
compile is `E-INT-002`.

## E-INT-002: the generated Rust does not compile (LR 4.1)

A native build turns a checked program into Rust and compiles that. This code means that the Rust compiler refused what
Fortis wrote. It is a defect of Fortis, not a mistake in your program, whatever Rust's message seems to say about types
or borrowing. There is one exception: if the message says `linking with … failed` and the `rustc` field says `cannot run
linker`, the C linker is missing. Install it, as `E-INT-003` describes. The record stands at the Fortis statement that
the code came from (at its function's first line when the fault is in the function's head), its message names the
function, and its `rustc` field holds the whole of Rust's first error.

There is no program to show for this, since one that gave it would have been mended. The record below was made with a
fault that the toolchain's own tests can switch on, in a program that prints one line:

```console
$ fortisc build --format text hello.ft
hello.ft:3:1: error E-INT-002 [PROG-CMP-05] (Internal defect, violated): internal compiler defect: the Rust generated for main::function main does not compile (error[E0308]: mismatched types)
```

Please report it, with the record and the function that it names. Until it is mended, the program runs on the
interpreter (`fortis run`) and on the VM (`fortisc vm`), which use no generated Rust. Often a small change to the named
function avoids the fault as well: give a long expression's parts names of their own, and build again.

*Read more:* [Known limitations](known-limitations.md), [Lowering to Rust](appendix-c-lowering.md), LR 4.1. If the
compiler could not be started at all, the code is `E-INT-003`.

## E-INT-003: the native build cannot find a tool (LR 4.1)

`fortis build` uses Rust's `cargo` and `rustc`, and the system's C linker. One of them is not installed, is not on the
`PATH`, or failed before it had compiled anything. Your program has already passed the checker, and is not the cause.

```console
$ fortisc build --format text hello.ft
hello.ft:1:1: error E-INT-003 [PROG-CMP-05] (Internal defect, violated): the native toolchain could not run (cargo metadata: No such file or directory (os error 2)): `fortisc build` needs cargo and rustc of the supported Rust release, and the C linker driver, on PATH (https://rustup.rs installs the first two)
    reproduction: "cargo metadata: No such file or directory (os error 2)"
```

The brackets in the message name the tool. Ask each one for its version, in the same terminal or build job that failed,
and install the one that does not answer:

```sh
cargo --version
rustc --version
cc --version
```

A build that works in your terminal and fails in an editor or on a build server nearly always has a different `PATH`
there. You need none of these tools to check a program, or to run it on the interpreter or the VM.

A missing C linker can also appear as `E-INT-002`, with `linking with … failed` in its message. The answer is the same:
install it.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), [A tour of Fortis](tour.md),
LR 4.1. If the tools run but the code does not compile, the code is `E-INT-002`.

## E-INT-004: pool work runs on the scheduler's thread (LR 4.1, 12.5)

A warning, never an error: the program builds and runs correctly. In native code, `launchParallel` work runs on the
CPU worker pool and `launchBlocking` work on the blocking pool, at the same time as their sibling tasks (LR 12.5). Some
work cannot leave the thread that runs the scheduler, and runs there instead, one task at a time with the others, as it
does on the interpreter and the VM. `fortis check` names each such launch and says why, so that nothing runs one at a
time without your knowing, and a native build names any the check could not see (an awaited function of another
module). Here the parallel task is given a `Clock`, so that it can sleep: a host authority, whose effects tasks running
at once would make out of the interpreter's order, so the check names it before the sleep:

```console
$ fortis check --format text nap.ft
nap.ft:10:19: warning E-INT-004 [LANG-12-05] (Internal defect, violated): `launchParallel` runs this future on the scheduler's thread natively, not on the CPU worker pool: its argument `clock` holds a host authority other than a `Console` (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an `Outbox` and the like), whose effects tasks running at once would make out of the interpreter's order; it runs correctly, one task at a time with the scheduler's other tasks
    pool: "parallel"
    reproduction: "`launchParallel` runs this future on the scheduler's thread natively, not on the CPU worker pool: its argument `clock` holds a host authority other than a `Console` (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an `Outbox` and the like), whose effects tasks running at once would make out of the interpreter's order"
```

The `reproduction` says what keeps the work there: for `launchParallel`, a future that sleeps, awaits a lock, opens a
`scope`, joins futures or awaits a future the build does not follow to its function, or arguments that hold a function
value, a `dynamic` value, a `Shared`, `Weak` or `Mutex` handle, whose shared value tasks running at once would change
in another order than the interpreter's, or a host authority other than a `Console`, whose effects they would make out
of order; for `launchBlocking`, work that is not a lambda written at the launch, or
captures of those kinds. When the work must run at the same time as its siblings, give the pool what it can take: a
call of a declared `async` function that does its work on owned data and passes `checkpoint()`, returning its result
rather than writing it to a shared value, or a lambda whose captures are owned data. Otherwise there is nothing to
change.

*Read more:* [Async and concurrency](12-async.md), [Lowering to Rust](appendix-c-lowering.md), LR 4.1, LR 12.5 (X-1451).
