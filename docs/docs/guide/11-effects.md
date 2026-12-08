# Effects and contracts

<!-- covers: LR 11 -->
*Human mode. Agent mode: [Effects and contracts, by rule](../agent/11-effects.md). Source of truth: LR 11.*

> Effect claims, authority paths, the observation plane and user-declared aspects ship now (LR 11). v0.5 adds aspects on class and enum methods; LR 11.8 states the remaining ownership and grammar restrictions.

A reader of a Fortis function wants to know what it may do besides compute its result: allocate, touch the
outside world, change something it was not handed, read the clock, wait, fail, or quietly swallow a failure. The
checker works this out for every function, from its body and everything it calls, and compares the answer with
what the function's head claims. This chapter covers that machinery: the eight effects, the modifiers that state
claims about them, contracts that name a set of claims, capabilities that carry the authority to do I/O, and
aspects, which add declared behaviour around a function.

## The eight effects

Every function has an **effect summary**: a subset of a closed set of eight effects, computed from its body and
its callees (LR 11.1). No package or configuration can add a ninth.

| Effect | Present when the function may… |
|---|---|
| `alloc` | allocate heap memory, including inside callees, failures, cleanup and the closures it creates |
| `io` | perform input or output through a capability, including `report` |
| `mutate` | write to storage that is neither fresh in this call nor reachable from one of its own `editable` parameters |
| `nondet` | read a non-deterministic source: a clock, randomness, the environment, an address |
| `suspend` | reach an `await` |
| `block` | block the calling thread, such as waiting for a lock synchronously |
| `fail` | return a failure |
| `recovers` | discharge a failure that was not reported |

When the summary contains something the function's modifiers do not admit, the function is rejected with
`E-EFF-001`, which names the effect and the statement that introduces it (LR 11.1). Here a function claims to be
`pure` and prints:

```fortis
// reject: E-EFF-001
import fortis.host { Console }

pure func greet(console: Console) {      // reject: E-EFF-001 (a pure function takes no capability)
  console.print("hello")              // reject: E-EFF-001
}

func main(console: Console) {
  greet(console)
}
```

### Fresh storage is not mutation

`mutate` means writing to something the caller can see. Writing to storage the function created itself, and has
not yet stored anywhere reachable from a parameter, a capture or `self`, is not `mutate` (LR 11.1). So building a
list locally and returning it is pure:

```fortis
// accept
import fortis.host { Console }

pure func squares(n: Int<0..10>) List[Int] {
  let mut out: List[Int] = List.default()
  for i in 1..n {
    out.push(i * i)
  }
  return out
}

func main(console: Console) {
  for s in squares(4) {
    console.print("${s}")
  }
}
```

```output
1
4
9
16
```

## Modifiers are claims

The function head carries five words that speak about effects (LR 11.2):

| Modifier | Claim the checker verifies |
|---|---|
| `pure` | none of `io`, `mutate`, `nondet`, `suspend`, `block` |
| `noalloc` | no `alloc` |
| `async` | `suspend` is permitted |
| `try` | `fail` is permitted |
| `recovers` | `recovers` is permitted |

`pure` and `noalloc` are independent: a `pure` function may allocate, and a `noalloc` function may do I/O
(LR 11.2). The two kinds of modifier are also treated differently. `async`, `try` and `recovers` change a
function's type, so a function must write them whenever its summary has the effect (LR 11.3). `pure` and
`noalloc` are guarantees a function *may* offer: leaving one off never breaks a caller, it only withholds a
promise (LR 11.3).

A function that silently swallows a failure must say so. `half(n) or recover 0` discharges the failure without
reporting it, which is the `recovers` effect, so the function needs the `recovers` modifier (LR 11.2):

```fortis
// reject: E-EFF-001
export error Odd {
  code: "demo.odd"
}

try func half(n: Int) Int {
  if n % 2 == 1 {
    fail Odd()
  }
  return n / 2
}

func halfOrZero(n: Int) Int => half(n) or recover 0   // reject: E-EFF-001

recovers func main() {
  discard halfOrZero(3)
}
```

```fortis
// accept
import fortis.host { Console }

export error Odd {
  code: "demo.odd"
}

try func half(n: Int) Int {
  if n % 2 == 1 {
    fail Odd()
  }
  return n / 2
}

recovers func halfOrZero(n: Int) Int => half(n) or recover 0

recovers func main(console: Console) {
  console.print("${halfOrZero(8)} ${halfOrZero(3)}")
}
```

```output
4 0
```

`recovers` is contagious in the same way as the other effects: `main` calls `halfOrZero`, so it inherits the
effect and writes the modifier too. A reviewer reading a signature diff can therefore see every function that
swallows a failure somewhere below it (LR 8.1).

## How summaries are computed

A function's summary is built from its statements and closed over recursion (LR 11.3). A call imports the
callee's summary, with two adjustments:

- `fail` is imported only if the call's failure leaves the function. `or fail` keeps it; `or recover`, a `catch`
  that ends in `recover`, and a `match` that consumes the failure remove it and add `recovers` where the failure
  was not reported (LR 11.3).
- `mutate` is imported through the callee's **write footprint**, described next.

The checker continues until effects, write footprints, authority requirements and generic obligations stop
changing. A long call chain or mutual recursion therefore has the same answer in any declaration order.
Across an interface or module boundary, callers rely on the expanded written guarantees, not a particular
implementation's inferred purity (LR 11.3, X-755, X-756).

An unbounded generic body may remain parametric: dropping an owned `T` contributes that type's cleanup,
including its owned fields and container elements. At an actual call, the checker substitutes the concrete
type and checks the caller's claims. A generic helper cannot hide an effect by placing it further down the
call chain. Borrowing a value does not destroy it (LR 11.3, X-757).

### Optional warnings for API claims and local mutation

Both checker commands provide the same warning options (LR 11.2, LR 11.3, X-807):

| Option | What it reports |
|---|---|
| `check --api-baseline OLD PATH` | E-EFF-040 when an existing exported function loses a written guarantee or gains a runtime modifier (LR 11.3) |
| `check --lint-level strict PATH` | E-EFF-070 for supported but unwritten exported `pure` or `noalloc` claims (LR 11.3) |
| `check --lint no-local-mutation PATH` | E-EFF-080 at selected source `let mut` bindings, including tests and nested bodies (LR 11.2) |

A package can record `--lint-level` and `--lint` choices in its `project.yaml` instead
([Lint settings](04-modules.md#lint-settings)); a flag then overrides the file for one run (X-825).

These are warnings. They leave typing and a successful exit status unchanged. A baseline resolves each
version's contracts in that version's package. Selecting a package lints its own modules, not its dependencies.
The local-mutation lint is a team convention about bindings, not a new restriction on `editable` parameters
or a different definition of `pure` (LR 11.2, LR 11.3).

### Seeing what the checker inferred

`fortis effects` shows each function's summary beside what its head claims (LR 11.3, X-855). Take this module:

```fortis
// accept
import fortis.host { Console }

export error BadLine {
  code: "demo.bad_line"
  payload { value: Int }
}

try func parseLine(n: Int) Int {
  if n < 0 {
    fail BadLine(value: n)
  }
  return n
}

func total(a: Int, b: Int) Int => Int.wrappingAdd(a, b)

try func save(console: Console, n: Int) {
  let v = parseLine(n) or fail
  console.print("${v}")
}

try func main(console: Console) {
  save(console, total(1, 2)) or fail
}
```

```output
3
```

`fortis effects model.ft` prints one row per function and method, in source order:

```text
parseLine   inferred {alloc, fail}       written try   could be: pure try
total       inferred {}                  written -     could be: pure noalloc
save        inferred {alloc, io, fail}   written try   (as written)
main        inferred {alloc, io, fail}   written try   (as written)
```

`inferred` is the summary the checker computed; `written` is what the head says, contracts first; `could be` adds
the `pure` and `noalloc` claims the body proves, by the rule the strict lint uses. `parseLine` builds its error
value, so it allocates and cannot be `noalloc`, but nothing stops it being `pure`. `save` prints, so it can be
neither. `--format json` gives one record per row, with its file, line and column; `fortisc effects` gives the
same records. A module the checker rejects has no rows: its records are shown instead, and the command exits 1.

`fortis fmt --claims --write model.ft` writes those claims, reporting `3 claims added` here, and changes nothing
else (X-856). By default it writes only on functions and methods not written `export`, because a claim on an
exported one is a promise to every caller; `--claims=all` includes those. It never writes on a method that
implements an interface member or a mixin's requirement, whose callers rely on the interface's claims. It never
adds or removes `try`, `async` or `recovers`. `--check` lists what it would add and exits 1 if there is anything.

The formatter checks the result before it writes it: the module must check as before, with the same inferred
effects in every row. One use can refuse a claim the body proves. A `let mut f = inc` binding takes the type of
`inc`, so if `inc` became `pure`, a later `f = move other` with an impure `other` would no longer check. The
formatter leaves such a claim out and names it on standard error (X-857).

### Write footprints

A method with `editable self`, or a function with an `editable` parameter, writes through a loan its caller
handed it. Inside the function that write is not `mutate`; it is recorded in the function's write footprint
(LR 11.3). At each call the footprint is matched against the actual argument: if the caller's place is fresh,
nothing is imported; if it is reachable from the caller's own `editable` parameter, it joins the caller's
footprint; anything else, such as a mutable capture, makes the caller `mutate` (LR 11.3). This is what lets a
`pure` function build an object with mutating methods:

```fortis
// accept
import fortis.host { Console }

class Cell {
  export value: Int
  pure func set(editable self, value: Int) {
    self.value = value
  }
}

pure func build() Cell {
  let mut cell = Cell(value: 0)
  cell.set(1)          // cell is fresh here, so the footprint imports nothing
  return cell
}

func main(console: Console) {
  let cell = build()
  console.print("${cell.value}")
}
```

```output
1
```

The same call through a closure that captured the cell `editable` writes storage the closure's caller can see,
so it is `mutate`, and a `pure` function cannot do it (LR 11.3):

```fortis
// reject: E-EFF-001
class Cell {
  export value: Int
  pure func set(editable self, value: Int) {
    self.value = value
  }
}

pure func viaClosure() Int {
  let mut cell = Cell(value: 0)
  let mut poke = fn mut[editable cell]() Void {
    cell.set(2)
  }
  poke()                        // reject: E-EFF-001
  return 0
}

func main() {
  discard viaClosure()
}
```

### Callbacks and lambdas

A callback parameter contributes the effects its function type permits, not those of whatever argument is
passed. A lambda literal whose inferred summary has none of the effects `pure` excludes is itself `pure`, so it
can be passed where a `pure fn` is required without writing the modifier (LR 11.3). `countWhere` takes a
`pure fn` (LR 6.7):

```fortis
// accept
import fortis.host { Console }

pure func countAbove(items: List[Int], threshold: Int) Int {
  return items.countWhere(fn[threshold](n: Int) Bool => n > threshold)
}

func main(console: Console) {
  console.print("${countAbove(List.of(3, 8, 1, 9), 5)}")
}
```

```output
2
```

### A callback may block

Write `pure fn` when a callback must be safe to call from an `async` body. An ordinary synchronous `fn` may
block, even if its type says `noalloc`: allocation and blocking are separate effects. The checker reports
`E-EFF-020` at an async caller that invokes such a callback. Passing a particular pure lambda does not strengthen
the parameter's declared type. Wrappers and interface methods keep the same restriction (LR 11.3, X-763).

```fortis
// reject: E-EFF-020
async func apply(callback: noalloc fn() Int) Int => callback() // reject: E-EFF-020
```

```fortis
// accept
import fortis.host { Console }

async func apply(callback: pure fn() Int) Int => callback()

async func main(console: Console) {
  let result = await apply(pure fn() Int => 7)
  console.print("${result}")
}
```

```output
7
```

For work that really blocks, use a blocking pool as described in [Concurrency](12-async.md). Only work executed
by the pool loses `block` from the caller's summary. Evaluating the arguments still happens in the caller
(LR 11.3, LR 12.7). The wider concurrency API remains a v0.7 preview.

### Captures outlive a call

A reusable closure that updates an owned capture changes state kept for its next call. That is `mutate`, so
claiming `pure` is rejected with `E-EFF-001`, even when the capture was moved into the closure. The same rule
covers a capture's fields, helper calls that write through it, and captured `self` (LR 11.3, X-762).

```fortis
// reject: E-EFF-001
func make() {
  let mut count = 0
  let update = pure noalloc fn mut[move count]() { count = 1 } // reject: E-EFF-001
}
```

Remove the false `pure` claim when persistent state is intended. If the closure really runs only once, write
`fn once`: its owned capture belongs to that one activation, like an owned parameter. An `editable` capture
still reaches someone else's state and still contributes `mutate`. A fresh local created inside each call
can be changed without `mutate` (LR 11.3).

### Destroying a callable

A `pure noalloc fn` promises that calling it is pure and allocation-free. Its owned captures may still do work
when destroyed. Passing it to an `owned` parameter transfers that cleanup obligation; an ordinary read
parameter only borrows it. The checker follows the obligation through returned values, optionals, collections
and generic wrappers (LR 11.3, X-811).

Here the closure's empty body meets its claim, but destroying its captured `Resource` allocates. The `noalloc`
consumer is therefore refused with `E-EFF-001` when called with that closure (LR 11.1, LR 11.3):

```fortis
// reject: E-EFF-001
class Resource {
  cleanup(editable self) { discard "cleanup" as String }
}
noalloc func consume(callback: owned pure noalloc fn() Void) {}
func use() {
  let item = Resource()
  let callback = pure noalloc fn[move item]() {}
  consume(move callback) // reject: E-EFF-001
}
```

Borrow the callback if the operation only needs to call it. Otherwise allow its actual destruction effects in
the consumer's contract. Calling a `fn once` also destroys its environment, so that route cannot avoid cleanup
charges. When the environment is opaque, the checker conservatively permits allocation, I/O, mutation,
nondeterminism, blocking and authority use during destruction. A known capture-free function has no such
cleanup effects (LR 11.3, X-811, X-812).

### Handing an owned value on

A function that only passes an owned value on does not destroy it, so it is not charged for its cleanup. Here
`Resource`'s cleanup prints, which is `io`, yet `wrap` can still be `pure`: it moves `r` into the `Holder`
before anything else runs. The cleanup runs later, when `main` drops `held`, and `main` is charged for it
(LR 11.3, X-822):

```fortis
// accept
import fortis.host { Console }

class Resource {
  label: String
  console: Shared[Console]
  cleanup(editable self) { self.console.print("closed ${self.label}") }
}

class Holder {
  r: Resource
}

pure func wrap(r: owned Resource) Holder => Holder(r: move r)

func main(out: Console) {
  let console = Shared.create(move out)
  let held = wrap(Resource(label: "report", console: console.retain()))
  console.print("wrapped")
}
```

```output
wrapped
closed report
```

v0.1 refused this `pure` claim. The rule is narrow on purpose. If the function runs any code while it still owns
the value, the charge stays, because any call may reach `checkpoint()` and unwind, and the unwind destroys the
value there. Reading the label first is such code:

```fortis
// reject: E-EFF-001
import fortis.host { Console }

class Resource {
  label: String
  console: Shared[Console]
  cleanup(editable self) { self.console.print("closed ${self.label}") }
}

class Holder {
  r: Resource
  size: Int
}

pure func wrap(r: owned Resource) Holder {     // reject: E-EFF-001
  let size = r.label.byteCount()
  return Holder(r: move r, size: size)
}
```

The record reads: function wrap is declared `pure` but its body has the `io` effect. Move the value first, or
drop the `pure` claim. Only local names, plain literals, `move`, `if`, `return`, `give`, a simple `let` and a
constructor that runs nothing else count as running no code. A call, an operator, a field read, an
interpolation, a loop, `fail`, `or fail` and `await` all count. Some values are still charged where they are
made: `owned self`, temporaries, pattern bindings, and bindings in lambdas, deferred blocks and hooks. A future
stored in a class field keeps its conservative charges too (X-821), and a class with a `Future[T]` field does
not build natively yet (D-864).

### What crosses a module boundary

Inside a module, callers see each function's inferred summary. Across a module boundary only the written claims
count: a caller in another module may rely on `pure` or `noalloc` only when the callee writes it (LR 11.3).
Removing a written `pure` or `noalloc` from an exported function, or adding `async`, `try` or `recovers`, is a
change to its public API; `fortis check --api-baseline OLD` reports it as the warning `E-EFF-040` at the
declaration (LR 11.3).

Both checker commands support that comparison, resolving contracts in each version's own package. To review
missing public claims, use `check --lint-level strict PATH`: E-EFF-070 names each `pure` or `noalloc` claim the
exported body supports but does not write. To discourage mutable local bindings, use
`check --lint no-local-mutation PATH`: E-EFF-080 names each `let mut`, including those in nested bodies and tests.
Selecting a package selects its modules, not its dependencies. These are warnings: they neither alter typing
nor make a successful check fail (LR 11.2, LR 11.3; X-807).


A few functions in the `fortis` package have no Fortis body: they are declared `trusted` and the backend supplies
their implementation. A trusted claim is reported as `trusted` evidence, never as `proved`, and `trusted` is
rejected outside the `fortis` package (LR 11.3).

## `noalloc`

`noalloc` claims that a function never allocates (LR 11.4). The checker decides it by matching what the function
lowers to against a whitelist of allocation-free patterns (LR C.3), not by inspecting optimised code: integer
comparisons, field access and optional list lookup with `get` are allocation-free. Building a list or a string
allocates. A checked arithmetic or parsing operation may allocate on its failure path even when success does
not (LR C.3, X-812).

```fortis
// accept
import fortis.host { Console }

pure noalloc func clamp(v: Int, lo: Int, hi: Int) Int {
  if v < lo {
    return lo
  }
  if v > hi {
    return hi
  }
  return v
}

pure noalloc func firstOrZero(xs: List[Int]) Int => xs.get(0) ?? 0

func main(console: Console) {
  console.print("${clamp(150, 0, 100)} ${firstOrZero(List.of(7, 8))}")
}
```

```output
100 7
```

```fortis
// reject: E-EFF-001
noalloc func pair(a: Int, b: Int) List[Int] => List.of(a, b)   // reject: E-EFF-001

func main() {
  discard pair(1, 2)
}
```

`noalloc` is a property under a target plan and a telemetry plan: a library is checked with its own plan, and the
build checks the claim again against the application's. If the application's telemetry policy would attach an
allocating record to a `noalloc` function, the build is rejected at the policy (`E-EFF-030`), rather than the
instrumentation being dropped quietly (LR 11.4). For an `async` function, `noalloc` covers creating the future,
every poll, completion and destruction (LR 11.4).

### What the target actually allocates

A bounded type does not by itself promise inline storage. The current target charges `alloc` for decimal
literals, decimal parsing, arithmetic and comparison, `Array.filled`, and failure payload fields, including
bounded fields. Integer parsing and checked arithmetic can allocate a failure. Diagnostic output (`report`
and `log`) also allocates. A `noalloc` claim covering any of these is refused with `E-EFF-001`; removing that
claim is an API change, not a formatter rewrite (LR 11.1, LR 11.4, LR C.3, X-812).

```fortis
// reject: E-EFF-001
noalloc try func number(text: StringView) Int => (text as Int) or fail // reject: E-EFF-001
```

Use optional lookup or an operation proved total where that is the behaviour you need. Do not replace a checked
operation by wrapping or saturating arithmetic merely to retain `noalloc`: that changes its result. All three
backends use the same source-level target charges. Runtime allocation measurements are recorded in the
[intrinsic audit](../../reference/library/intrinsic-audit.json) (LR C.3, X-812).

Core `@observe` also needs an allocated frame under the current plan, including an empty schema. Applying a
telemetry policy that would add it to a `noalloc` function gives `E-EFF-030`; the same check applies to methods
and dependency functions. Observation does not silently disappear (LR 11.4, X-764).

## Contracts

A **contract** names a set of claims so that it can be applied by name (LR 11.5). It may contain only modifiers,
forbidden effects (`forbids recovers`), required authorities (`requires capability Clock`) and excluded
authorities (`excludes capability Network`). Because a contract is a set of modifiers, it is written where
modifiers are written, before the single-word modifiers, and never with `@` (LR 11.5).

```fortis
// accept
import fortis.host { Console }

export contract FastCalculation {
  pure
  noalloc
}

export FastCalculation pure noalloc func square(value: Int<-1000000..1000000>) Int => value * value

func main(console: Console) {
  console.print("${square(-12)}")
}
```

```output
144
```

The formatter keeps the contract's name and prints the modifiers it expands to after it, so a reader of
formatted code sees both (LR 11.5).

An effect restriction in a contract makes the checker reject a body that does something the contract rules
out. A contract supplying `async` or `try` also gives the function that calling convention, exactly as if the
modifier were written directly (LR 11.5, X-760). The `NoSilentRecovery` contract below forbids the
`recovers` effect, and the function breaks it twice over: its written `recovers` modifier contradicts the
contract it carries, which is reported at the function (`E-EFF-050`, LR 11.5, X-526), and its body's `or
recover` discards a failure without reporting it, the very effect the contract forbids (`E-EFF-001`). A
function under this contract must handle the failure some other way: pass it on with `or fail` from a `try`
function, or `catch` it and `report` it:

```fortis
// reject: E-EFF-001, E-EFF-050
export error Odd {
  code: "demo.odd"
}

try func half(n: Int) Int {
  if n % 2 == 1 {
    fail Odd()
  }
  return n / 2
}

contract NoSilentRecovery {
  forbids recovers
}

NoSilentRecovery recovers func quiet(n: Int) Int => half(n) or recover 0   // reject: E-EFF-001, E-EFF-050

recovers func main() {
  discard quiet(4)
}
```

An `excludes capability` clause is transitive: the function may not take the excluded authority, and may not
call, directly or through any callee, a function that requires it (LR 11.5).

```fortis
// reject: E-EFF-001
import fortis.host { Network }

contract Offline {
  excludes capability Network
}

func lookup(net: Network, name: StringView) Int => name.scalarCount()

Offline func viaNetwork(net: Network) Int => lookup(net, "example")   // reject: E-EFF-001

func main(network: Network) {
  discard viaNetwork(network)
}
```

Contracts compose by conjunction, and contradictory contracts are rejected (`E-EFF-050`, LR 11.5, X-526): a
`pure` function may not take a capability parameter at all, so `pure` with `requires capability` is a
contradiction, and so is a modifier that permits an effect beside `forbids` of that effect (`async` with
`forbids suspend`, `try` with `forbids fail`, `recovers` with `forbids recovers`), and one authority both
required and excluded. A contradiction within one contract is reported at the contract; one between a
function's written modifiers and a contract it carries, or between two contracts it carries, at the function,
with the side the function then breaks (`E-EFF-001`).

The type a `capability` clause names must be an Authority type, or the clause is `E-TYP-040`: a name in scope
by its declaration, and a name not in scope by being one of the capabilities LR 11.6 lists, exactly as the type
of an authority parameter is judged. So `excludes capability Network` needs no import, and `excludes
capability Netwrok` is refused (LR 11.5, LR 11.6). The origin of every obligation — a modifier, a contract, an
interface, a mixin, an aspect — is recorded for diagnostics, and project configuration never attaches or
selects a contract: a contract applies to a function only by appearing in its head (LR 11.5).

### A contract can supply `async`

Calling a function with an `async` contract returns a `Future`; use `await` to get its result. Returning that
call directly from a synchronous function claiming to return `Int` gives `E-TYP-040`. This applies to named
functions, methods and lambdas, including imported contracts and specialised function values. A contract
supplying `try` similarly makes the call return an outcome (LR 11.5, X-760).

```fortis
// accept
import fortis.host { Console }

contract Later { async }
// the contract supplies `async`: `fortis fmt` writes it out, and the shorter form is still accepted
Later func answer() Int => 42

async func main(console: Console) {
  let work = answer
  let result = await work()
  console.print("${result}")
}
```

```output
42
```

### A future keeps the effects of its work

A statically dispatched async call evaluates its arguments now and defers its body until polling. Binding the
future, writing `Future[Int]`, returning it through a helper or choosing between two futures does not erase
that work's effects. At a branch join the checker keeps every possible effect; a `null` alternative does not
clear the facts of a present optional future (LR 11.3, X-764).

```fortis
// reject: E-EFF-001
async func work() Int {
  discard String.from("work")
  return 7
}
func prepare() Future[Int] => work()
noalloc async func run() Int {
  let pending: Future[Int] = prepare()
  return await move pending // reject: E-EFF-001
}
```

`prepare` only forwards a future. `run` polls it and must account for its allocation. Generic forwarding,
polling and destruction preserve the corresponding obligations too. Discarding a never-polled future does not
run its body, but it does destroy its owned arguments and receiver. Their cleanup can allocate or use authority.
A `noalloc async` function must meet its claim during construction, every poll, completion and destruction;
a dynamically dispatched async call can allocate its boxed future at construction (LR 11.3, LR 11.4, X-764).

## Capabilities

I/O needs authority, and authority is a value. A function with the `io` effect must take an **authority value**
as a parameter: a nominal, non-copyable value implementing the marker interface `Authority` (LR 11.6). The
process-wide authorities are the **capabilities** `FileSystem`, `Network`, `Clock`, `Random`, `Environment`,
`Process`, `Supervisor`, `Console`, `SecretAccess` and `RawSql`. The runtime creates them once and hands them to the
entry `main`, which declares the ones it needs as parameters: `func main(console: Console, files: FileSystem)`
(LR 4.6, LR 11.6). No other function receives them from the runtime, and none can create them. Older code creates
them in `main` with `Host.capabilities()`, which `fortis fmt` rewrites into parameters; anywhere else that call is
rejected (LR 11.6):

```fortis
// reject: E-EFF-010
import fortis.host { Host }

func sneak() {
  let caps = Host.capabilities()      // reject: E-EFF-010
}

func main() {
  sneak()
}
```

From `main` the authorities are passed down explicitly, so a function's signature names every authority it
uses. A function that reaches I/O without taking an `Authority` value, for example by reaching into the
`Capabilities` record `Host.capabilities()` returns, is rejected with the same code, at the statement that performs
the I/O (LR 11.6):

```fortis
// reject: E-EFF-010
import fortis.host { Capabilities, Host }

func write(caps: Capabilities, text: StringView) {
  caps.console.print(text)            // reject: E-EFF-010
}

func main() {
  let caps = Host.capabilities()
  write(caps, "hello")
}
```

Pass the `Console` itself; the parameter is the visible statement that this function writes to the console:

```fortis
// accept
import fortis.host { Console }

func say(console: Console, text: StringView) {
  console.print(text)
}

func main(console: Console) {
  say(console, "hello")
}
```

```output
hello
```

Capabilities are attenuated by their own methods, never widened: `fs.subtree(path)` gives a `FileSystem`
confined below `path` (LR 11.6), and `network.allowHosts(hosts)` a `Network` that reaches only the hosts it names
([Reach only the hosts you name](web-service.md#reach-only-the-hosts-you-name)). The static rule is only that the
authority's type is in the signature; which directory or host a value reaches is decided by the value and enforced by
the runtime adapter (LR 11.6).

### Authority cannot be hidden in a callback

A callback may use authority captured by its environment. Wrapping it in another function or calling it through
an interface does not remove that permission from its summary. A contract excluding `Console`, for example,
cannot invoke an unrestricted `fn`: the callback might print (LR 11.3, LR 11.6, X-812).

```fortis
// reject: E-EFF-001
import fortis.host { Console }
contract NoConsole { excludes capability Console }
func invoke(callback: fn() Void) { callback() }
NoConsole func run(callback: fn() Void) { invoke(callback) } // reject: E-EFF-001
```

Require `pure fn` if the operation needs no authority. For an interface, put the exclusion on the method's
contract so callers can rely on it. A private body known in the current module contributes the authority it
actually uses; an opaque callback or a signature without a body permits everything its public claims leave
open. The same conservative rule covers foreign cleanup and owned callable environments. A loan does not
transfer destruction of its referent (LR 11.3, LR 11.6, X-811, X-812).

### Sharing one capability between owners

A capability is not copyable, and no field stores a loan (LR 7.7). When several values each need the console,
hold it through an explicit `Shared[Console]`: a `Shared[A]` of an authority carries `A`'s authority, so a
parameter of that type satisfies the rule exactly as an `A` parameter does (LR 11.6). Each `retain()` is visible
where a new owner takes a handle (LR 7.8).

```fortis
// accept
import fortis.host { Console }

func announce(console: Shared[Console], who: StringView) {
  console.print("hello from ${who}")
}

func main(out: Console) {
  let console = Shared.create(move out)
  announce(console.retain(), "one")
  announce(console, "two")
}
```

```output
hello from one
hello from two
```

**Per-activation authorities** such as `RequestContext`, `Db` or `TaskContext` are minted by a kit's adapter
from a capability for one unit of work and passed to it as a parameter, so every authority still traces back to
`main` (LR 11.6).

Authority is nominal: a parameter holding one capability never authorises an unrelated capability. An ordinary
record containing a console is not itself authority. A receiver's direct authority field, or a nominal
authority's source field, does provide the path the checker requires. Cleanup uses its own value's authority
without giving unrelated operations permission to use it (LR 11.6, X-804).

Source adapters name their minting capability in a private, non-defaulted owning field, either the capability
or `Shared` of it. Construction belongs to that module, and the minting function names the source capability
in its signature. Authority cannot be made trivial, copyable, serialisable or default-constructed; a capability
has no ordinary source constructor. Violations are E-EFF-010, while an attempted copy remains E-OWN-002.
`report` and `log` retain their diagnostic-plane exemption (LR 11.6, X-803, X-804).

Reading a clock is `nondet` and requires a `Clock`; a `pure` function receives the time as an ordinary
parameter instead (LR 11.6). Capabilities, effects and **target feature sets** are three different things: a
feature set (`core`, `alloc`, `host`, `async`, `web`, `browser`) decides which standard modules exist on a
compilation target, an effect is a fact about a function, and a capability is a run-time value (LR 11.6).

## The observation plane

Observation is the one place where a function may "do" something without its summary changing. The records the
compiler generates for `capture`, `record` and completion events go to a **diagnostic plane** that can never feed
a value back into the program, so instrumenting a `pure` function leaves it `pure` (LR 11.7). Optimisation must
preserve a program's results and application effects always, and the records an observation schema declares
required as well (LR 11.7). Observation schemas and the two statements are the subject of
[Observation](13-observation.md).

`report` sits on the same plane. It is `io`, so a `pure` function cannot report, but it is the one I/O operation
that needs no capability value (LR 10.6, LR 11.6):

```fortis
// accept
import fortis.host { Console }

export error Odd {
  code: "demo.odd"
}

try func half(n: Int) Int {
  if n % 2 == 1 {
    fail Odd()
  }
  return n / 2
}

func halfOrReport(n: Int) Int {
  return half(n) catch e {
    report e
    recover 0
  }
}

func main(console: Console) {
  console.print("${halfOrReport(10)} ${halfOrReport(3)}")
}
```

```output
5 0
```

`halfOrReport` does not need `recovers`: the failure was reported before `recover`, so nothing was swallowed
(LR 10.4). The report itself is a structured record on standard error, not part of the program's output.

## Aspects

An **aspect** adds: code that runs before a function's body, code that runs after it
succeeds, a handler for failures the body leaves unhandled, and metadata a library can read (LR 11.8). Aspects
are how kits attach routes, authorisation and limits to ordinary functions, and how a team writes its own
conventions. They are ordinary declarations, typed, checked and lowered like any other code (LR 11.8).

### Declaring an aspect

`aspect name(params) { parts }` declares one, optionally with a type parameter `R` after the name. The name is
lowercase, `R` is bound at each application to the target function's success type, and the parts come from a
closed set (LR 11.8):

| Part | Meaning |
|---|---|
| `needs name: Type` | the target must have exactly one parameter of this type; the hooks use it by this name |
| `needs Contract` | the target must carry this contract |
| `before { … }` | runs before the body |
| `after(result: R) { … }` | runs after a successful body, with a read loan of the result |
| `on failure(f: Failure) R { … }` | receives any failure left unhandled, and must `return` an `R` or `fail` |
| `metadata` | marks the arguments as data a library reads through the toolchain |

There is no `around` hook and no access to the body: an aspect can never change what a line inside the function
means, and cannot run the body twice (LR 11.8).

### Applying aspects, and in which order they run

`@name(args)` goes on the lines directly above a function head (LR 11.8). Several aspects elaborate, before any
ownership or effect checking, into one wrapper around the body: the `before` hooks run in application order
(first line first), the `after` hooks in reverse, and the `on failure` handlers innermost first, so the first
line is the outermost wrapper (LR 11.8).

```fortis
// accept
import fortis.host { Console }

export error TooBig {
  code: "demo.too_big"
  payload { value: Int }
}

export aspect logged(label: StringView) {
  needs console: Console
  before {
    console.print("before ${label}")
  }
  after(result: Int) {
    console.print("after ${label}: ${result}")
  }
}

export aspect capped(limit: Int) {
  needs console: Console
  on failure(f: Failure) Int {
    console.print("capped handles ${f.code}")
    report f
    return limit
  }
}

@logged("outer")
@logged("inner")
func square(console: Console, n: Int<0..1000>) Int {
  console.print("body")
  return n * n
}

@capped(limit: 100)
try func checked(console: Console, n: Int) Int {
  if n > 100 {
    fail TooBig(value: n)
  }
  return n
}

try func main(console: Console) {
  console.print("square: ${square(console, 7)}")
  let small = checked(console, 5) or fail
  let big = checked(console, 500) or fail
  console.print("${small} ${big}")
}
```

```output
before outer
before inner
body
after inner: 49
after outer: 49
square: 49
capped handles demo.too_big
5 100
```

The handler reports the failure once and completes the function with `limit`, so for an observer the call
succeeded (LR 11.8). The hooks' effects join the function's summary, and the elaborated function is checked as a
whole: a hook that allocates under `noalloc`, reports under `pure`, or calls `Host.capabilities()` is rejected by
the ordinary rules (LR 11.8). Nothing of an aspect remains at run time.

An application that names an unknown aspect, passes arguments that do not match its declaration, or leaves a
`needs` unmet or ambiguous is `E-TYP-150` (LR 11.8):

```fortis
// reject: E-TYP-150
import fortis.host { Console }

export aspect logged(label: StringView) {
  needs console: Console
  before {
    console.print("before ${label}")
  }
}

@logged("count")                      // reject: E-TYP-150
func count(n: Int) Int => n

func main() {
  discard count(3)
}
```

An `after` hook may fail only when the result type is not linear, because a failing `after` would leave a linear
result with no consumer: `E-OBL-008` (LR 11.8).

```fortis
// reject: E-OBL-008
export error Stop {
  code: "demo.stop"
}

export aspect strict[R]() {
  after(result: R) {
    fail Stop()                       // reject: E-OBL-008
  }
}

@strict()
try func produce(n: Int) Outcome[Int] {
  return Outcome.success(n)
}

func main() {
}
```

### Specialisations and the core aspect

`aspect name(params, ...rest) = other(fixed: value, ...rest)` declares one aspect as another with some arguments
fixed; `...rest` forwards every remaining named argument (LR 11.8). The core declares exactly one aspect,
`observe(schema)`, which attaches an observation schema to a function; every other aspect is a library
(LR 11.8, LR 13).

```fortis
// accept
import fortis.host { Console }

export aspect traced(label: StringView, depth: Int = 1) {
  needs console: Console
  before {
    console.print("enter ${label} at depth ${depth}")
  }
}

export aspect topLevel(label: StringView, ...rest) = traced(label: label, depth: 0, ...rest)

@topLevel("work")
func work(console: Console, n: Int) Int => n

func main(console: Console) {
  console.print("${work(console, 3)}")
}
```

```output
enter work at depth 0
3
```

## Contract clauses and callback effects in v0.1

A contract's clauses must agree before a body is checked (LR 11.5). A clause naming a capability must
resolve to an Authority type, not merely a class with a plausible name (LR 11.6).

```fortis
// reject: E-EFF-050
contract Impossible {                      // reject: E-EFF-050
  try
  forbids fail
}
```

A calculation that promises not to fail can name that promise consistently:

```fortis
// accept
contract Infallible {
  forbids fail
}
Infallible pure func identity(n: Int) Int => n

test "identity" {
  expect identity(7) == 7
}
```

```fortis
// reject: E-TYP-040
class Configuration {}
contract Configured {
  requires capability Configuration       // reject: E-TYP-040
}
```

Name the authority used by the operation:

```fortis
// accept
import fortis.host { Console }
contract WritesConsole {
  requires capability Console
}
WritesConsole func write(console: Console) {
  console.print("ready")
}
func main(console: Console) {
  write(console)
}
```

```output
ready
```

Callback effects come from the parameter's function type (LR 11.3, X-610). `pure fn` still permits
allocation; only `pure noalloc fn` excludes it as well as I/O, mutation and nondeterminism. A particular
argument with fewer effects does not narrow that signature. Consequently `countWhere`, `any` and `fold`
prevent a caller from claiming `noalloc`, even when their callback does not allocate. Use a loop whose
body's inferred effects meet the claim:

```fortis
// reject: E-EFF-001
pure noalloc func countPositive(items: List[Int]) Int {
  return items.countWhere(fn(n) => n > 0)  // reject: E-EFF-001
}
```

```fortis
// accept
pure noalloc func countPositive(items: List[Int]) Int {
  let mut total = 0
  for n in items {
    if n > 0 {
      total = Int.saturatingAdd(total, 1)
    }
  }
  return total
}

test "two positive values" {
  expect countPositive(List.of(1, -2, 3)) == 2
}
```
