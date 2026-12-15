# Effects and contracts (LR 11)

<!-- covers: LR 11 -->
*Agent mode. Human mode: [Effects and contracts](../guide/11-effects.md). Source of truth: LR 11.*

> Effect claims, authority paths, the observation plane and user-declared aspects ship now (LR 11). v0.5 adds aspects on class and enum methods; LR 11.8 states the remaining ownership and grammar restrictions.

## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-11-01 | The effect set is exactly `alloc`, `io`, `mutate`, `nondet`, `suspend`, `block`, `fail`, `recovers`; summaries are computed transitively, closed under recursion by a least fixed point. | LR 11.1, 11.3 |
| LANG-11-02 | Writes to fresh storage, and writes through the function's own `editable` parameters (its write footprint), are not `mutate`; writes through captures, guards or atomics are. | LR 11.1, 11.3 |
| LANG-11-03 | `noalloc` is checked against the allocation-pattern whitelist for the actual target and telemetry plan, covering failures, cleanup, closures and every async phase; a conflicting telemetry policy is rejected at the policy. | LR 11.4 |
| LANG-11-04 | A trusted summary is labelled `trusted`, never `proved`; `trusted` is rejected outside the `fortis` package. | LR 11.3 |
| LANG-11-05 | `async`, `try` and `recovers` are written wherever the summary has the effect; across a module boundary only written `pure`/`noalloc` count; weakening an exported function's written modifiers is a reported API change. | LR 11.2, 11.3 |
| LANG-11-06 | A contract contains only modifiers, `forbids <effect>`, `requires capability A` and `excludes capability A`; configuration never adds predicates. | LR 11.5 |
| LANG-11-07 | `io` other than `report` and the `log` statements requires an `Authority` parameter, except in the entry `main`, which receives the capabilities as parameters (or, declaring none, creates them with one direct `Host.capabilities()`), and in an adapter's minting function, which itself requires the capability it derives the authority from, so every authority traces back to `main`; `Host.capabilities()` anywhere else, twice, or in a `main` that takes a capability parameter, is rejected. | LR 11.6 |
| LANG-11-08 | Contracts are applied in the modifier position, before single-word modifiers, without arguments; `@` applies aspects only. | LR 11.5 |
| LANG-11-09 | Aspects have only the parts `needs`, `before`, `after`, `on failure`, `metadata`; they elaborate before checking (`before` in application order, `after` reversed, `on failure` innermost first) and the elaborated function passes every ordinary check. | LR 11.8 |

## Modifier claims

| Modifier | Summary must not contain | Must be written when summary has |
|---|---|---|
| `pure` | `io`, `mutate`, `nondet`, `suspend`, `block` | (optional claim) |
| `noalloc` | `alloc` | (optional claim) |
| `async` | — | `suspend` |
| `try` | — | `fail` |
| `recovers` | — | `recovers` |

Source: LR 11.2. Order in a head: `[export] [Contract …] [pure] [noalloc] [async] [try] [recovers] func` (LR 8.1).

Both checker commands offer the same optional warnings (X-807):

- `check --api-baseline OLD PATH`: E-EFF-040 for removing written `pure`/`noalloc` or adding
  `async`/`try`/`recovers`; each version resolves its own named contracts (LR 11.3).
- `check --lint-level strict PATH`: E-EFF-070 for each supported but unwritten exported `pure` or `noalloc`
  claim. Bodyless, unknown and possible contributions are not inferred proof, and the class an `application`
  head generates is not linted (LR 11.3).
- `check --lint no-local-mutation PATH`: E-EFF-080 at every selected source `let mut`, including nested
  bodies and tests. A package selection excludes its dependencies (LR 11.2).

All three produce warning records, preserve typing and leave a successful check successful.

Two commands read the summaries without changing typing (LR 11.3, R30), the same in `fortis` and `fortisc`:

- `effects TARGET... [--format json]` (X-855): one row per function and method with a body, in source order.
  JSON keys: `kind` (`"effects"`), `file`, `line`, `column` (the `func` token), `name` (`f`, `Type.m`), `exported`
  (written `export`), `implements` (an interface member or a mixin requirement), `inferred` (the summary's effects
  in the effect set's order), `written` (contracts, then modifiers), `could_be` (`written` with `adds` among them), `adds`
  (`pure`/`noalloc` the body proves: the E-EFF-070 rule of LR 11.3; never `noalloc` under a core `@observe`, D-964). Not
  rows: lambdas, tests, `convert` members, cleanups, mixin members. A rejected target prints its error records,
  no rows, and exits 1; a missing one exits 2.
- `fmt --claims[=all] [--check|--write] PATH...` (X-856): writes each eligible row's `adds` in canonical order
  after any contract, and nothing else. Eligible: `adds` non-empty, `implements` false, `exported` false unless
  `--claims=all`. `--check` prints `FILE:LINE:COL: NAME: add CLAIMS` and exits 1 when any; `--write` prints
  `N claims added`. A claim with which the module would check differently (a `let mut` binding initialised from
  the function and later given an unclaimed one) is left out and named on stderr (X-857). A rejected module: exit 1.

## Summary transfer rules (LR 11.3)

Summaries grow to a least fixed point over effects, evidence, write footprints, authority requirements and
parametric terms. Long call chains and recursion are independent of declaration order. Module and interface
boundaries retain expanded written guarantees. Generic cleanup and bound operations are substituted and checked
at actual calls, including specialised function values and contracts (LR 11.3, X-755 to X-757).

- Call: imports the callee's summary at its actual type arguments and callback types.
- `fail` is imported only when the failure leaves the function: kept by `or fail` and `fail f`; removed by
  `or recover`, `catch … recover`, and a consuming `match`, which add `recovers` unless the failure was reported
  first (LR 10.4).
- Write footprint: per `editable` parameter (and `editable self`). At a call each footprint parameter is
  instantiated with the argument place: fresh in the caller → nothing; reachable from a caller `editable`
  parameter → joins the caller's footprint; otherwise (capture, `Mutex` guard, atomic) → `mutate`.
- Fresh: a `let mut` initialised from a constructor, a literal or an owned call result. A binding holding a loan
  result is a path to the loan's owner.
- Static `async` call: evaluates arguments now and carries the body's deferred effects in the future. `await`
  imports polling effects. Bindings, annotations, optional and branch joins, returns and generic forwarding
  retain the facts; joining with `null` does not erase present-value facts. A cold future's destruction charges
  owned arguments and receiver, not the unpolled body. A `noalloc async` claim covers construction, polling,
  completion and destruction (LR 11.3, LR 11.4, X-764).
- `launchParallel`/`launchBlocking` remove `block` only from the work executed in the pool. Argument evaluation
  remains in the caller. An async function's interface excludes `block` (LR 11.3, X-763).
- Callback parameter: contributes what its function type permits, irrespective of the particular argument.
  Non-`pure` permits `io`, `mutate`, `nondet` and, for synchronous callbacks, `block`. `noalloc` alone does
  not exclude blocking; lacking `noalloc` permits `alloc`, including `pure fn` (X-763).
  Thus `each`/`tryEach` prevent `pure`, and `map`/`fold`/`any` prevent `noalloc`; use a `for` loop when
  its body can meet the stronger claim (X-610, LR 11.3). A lambda with no `pure`-excluded effect has a `pure` type.
- `cleanup` effects join every function that may drop the type, including owned fields and container elements;
  a loan contributes none. Cleanup and bound operations of a type parameter remain parametric (X-757).
  Check written claims at each instantiation, including specialised function values, generic interface
  implementations and contracts. Generic callers carry the substituted terms and their claim obligations.
  An incompatible actual type is E-EFF-001 at the instantiation, naming the type and effect. Use a type whose
  operation has no such effect, or change the callee's claim as an explicit API decision.
- An `owned` parameter or a body binding is charged its cleanup only where the function may drop it: at an exit
  or unwind it may still own it at, or at any statement that may run code while it owns it (any call may reach
  `checkpoint()` and unwind). Moved out on every path before any code runs (into `return`, `give`, a binding,
  `present(...)` or a constructor that runs nothing else): not charged; the new owner is. Running no code: local
  names, plain literals, `move`, `if`, `return`, `give`, simple `let`, such constructors. Code: calls, operators,
  member access, interpolation, conversions, patterns, loops, lambdas, assignments, `fail`, `or fail`, `await`,
  an exit-time cleanup, an applied aspect. Still charged where made: `owned self`, temporaries, pattern bindings,
  lambda/defer/hook bindings. A fresh value that a destructuring `let`, `match` or `for` takes apart is charged
  whole, and so is a fresh operand not yet handed on when its statement unwinds (X-835, D-879, D-880, D-881).
  A future in a class field keeps opaque charges (LR 11.3, X-822, X-821, D-864).
- `report` and `log.info`/`log.warn`/`log.error` are `io` and `alloc` under the current target, but need no
  capability. Neither `pure` nor `noalloc` permits them (LR 11.6, LR 13, LR C.3, X-812).
- Instrumentation (`capture`, `record`, completion records) does not change a summary (LR 11.7).

## Callable creation and destruction (LR 11.3, LR C.3)

- Creating a `dynamic fn` from a concrete callable allocates, whether at a binding, assignment, argument,
  return or aggregate field. E-EFF-001 rejects `noalloc` there. Moving an already boxed callable adds no new
  allocation. Merely mentioning a dynamic return type in a callback signature creates nothing (X-761).
- Writing a reusable closure's owned captures, their fields or captured `self` is `mutate`, including writes
  through helper calls. `pure` is E-EFF-001. An owned `fn once` capture belongs to one activation; an editable
  capture still reaches external storage. Fresh locals inside a call remain fresh (X-762).
- `pure noalloc fn` describes invocation. Owned environment cleanup has its own effects and authority. They
  survive annotations, records, collections, optionals, returned values and generic wrappers. An owned callback
  parameter transfers destruction; a read parameter does not. Invoking `fn once` also drops its environment
  (X-811).
- An opaque owned environment may allocate, block, perform I/O, mutate, be nondeterministic and use authority.
  A known capture-free callable has an empty destruction summary. Local facts about a fresh class with no
  cleanup are lost when writes, editable escapes or joins make its environment unknown (X-811, X-812).

## Current target allocation charges (LR 11.1, LR 11.4, LR C.3)

E-EFF-001 refuses `noalloc` on decimal literals, parsing, arithmetic and comparison, `Array.filled`, failure
payload fields (bounded fields included), and operations that allocate a failure on an error path. This includes
integer parsing, checked integer arithmetic and fallible text access. Diagnostic output allocates too. A source
type's bound is insufficient evidence of inline storage. Use a suitable total operation or change the claim;
do not silently change arithmetic semantics. Atomic reads contribute `nondet`, so `pure` refuses them (X-812).

Core `@observe` needs an allocated frame even for an empty schema. A policy adding it to `noalloc`, including a
method or dependency function, is E-EFF-030. Instrumentation is never silently removed (LR 11.4, X-764).

## Contract elements (LR 11.5)

| Element | Effect on the target |
|---|---|
| `pure`, `noalloc`, … | the modifier's claim |
| `forbids recovers` (any of the eight effects) | that effect must be absent from the summary |
| `requires capability A` | the function takes a parameter of `Authority` type `A` |
| `excludes capability A` | the function neither takes `A` nor calls, transitively, a function that requires `A` |

Contracts compose by conjunction. Contradictions are `E-EFF-050`: `pure` with a required capability,
`try` with `forbids fail`, `async` with `forbids suspend`, `recovers` with `forbids recovers`, or one
authority both required and excluded. The record is at the contract for an internal contradiction, or
at the function for conflicting applied contracts or written modifiers; a broken claim is also
`E-EFF-001` (LR 11.5). A `capability` clause must name an `Authority` type (`E-TYP-040` otherwise).
An in-scope declaration is resolved by identity; an out-of-scope core capability such as `Network`
is recognised from LR 11.6, but a kit authority needs its import (LR 11.5). The formatter keeps the name
and prints the expansion after it: `export FastCalculation pure noalloc func square` (LR 11.5).

An `async` or `try` clause changes the checked calling convention exactly as the written modifier does. This
holds for named functions, methods, lambdas, imported contracts and specialised function values. Use `await`
for the future, and consume or propagate the outcome. Treating an async contract's function as a synchronous
function value is E-TYP-040 (LR 11.5, X-760).

## Authorities (LR 11.6)

- Capabilities (process-wide; created once, only for the entry `main`, which declares the ones it needs as
  parameters, `func main(console: Console, files: FileSystem)`, LR 4.6): `FileSystem`, `Network`, `Clock`,
  `Random`, `Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess`, `RawSql`. Other functions take them
  as ordinary parameters. Older code calls `Host.capabilities()` once in a `main` with no capability parameter;
  that stays accepted, and `fortis fmt` rewrites it.
- Per-activation authorities (`RequestContext`, `Identity`, `Db`, `Tx`, `TaskContext`, `Mail`): minted by a
  kit's adapter from a capability, passed as a parameter.
- `Shared[A]` of an authority `A` satisfies the rule like `A`; share one capability as
  `let c = Shared.create(move out)`, then `c.retain()` per owner (no field stores a loan, LR 7.7).
- Attenuation only narrows: `fs.subtree(path)`; `network.allowHosts(List.of("api.example.com")) or fail`, a `Network`
  that reaches only those hosts (Platform 2.2).
- Clock reads are `nondet` and need `Clock`; a `pure` function takes time as a plain parameter.

Authority paths use nominal identities. An unrelated authority parameter or an ordinary aggregate containing
capabilities grants no permission. Direct authority fields of a receiver and source fields of a nominal
authority parameter count; cleanup grants authority only to its own destruction (LR 11.6, X-804).

A source adapter has a private, non-defaulted field of its source capability or `Shared` of it. Only its module
mints it, through a function naming that source capability in its signature. Authority cannot be trivial,
Copyable, Encodable, Decodable, Codec or Default, and a capability has no source constructor (E-EFF-010;
an attempted copy is still E-OWN-002). `report` and `log` remain exempt (LR 11.6, X-803, X-804).

Callbacks, wrappers and interface methods retain authority permissions. An unrestricted callback can use any
authority; an exclusion must be written in the public contract, or `pure` must exclude its use. A known local
body contributes only the authorities it uses. Opaque environments, foreign cleanup and signature-only imports
are charged conservatively from public claims, including through generic consumers. A missing body is never
evidence of an empty summary; imported declarations resolve their own contracts by identity (LR 11.3, LR 11.6,
X-811, X-812).

## Aspect parts (LR 11.8)

| Part | Constraint |
|---|---|
| `needs name: Type` | target has exactly one parameter of `Type` (two: error); hooks use it with the target's mode |
| `needs Contract` | target carries the contract |
| `before { … }` | may `fail` on a non-`try` target only if an `on failure` of this or an outer aspect maps every failure |
| `after(result: R) { … }` | read loan of the result; may `fail` only when `R` is not linear |
| `on failure(f: Failure) R { … }` | owns `f`; must `return` an `R` or `fail` |
| `metadata` | arguments readable by libraries through the toolchain |

Arguments are compile-time constants: literals, record and variant-map literals, enum values, capture-free `fn`
literals, declaration names. First parameter may be positional, the rest named. Specialisation:
`aspect a(params, ...rest) = b(fixed: v, ...rest)`. No `around`, no body access. Core aspects (LR 11.8):
`observe(schema)` (LR 13), and `ignorable()`, applied as `@ignorable`, which lets a call statement drop the
function's non-linear result without `discard` (LR 5.5).

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-EFF-001 | summary exceeds the modifiers or contract: an effect `pure` excludes, `alloc` under `noalloc`, `suspend` without `async`, `fail` without `try`, `recovers` without `recovers`, a forbidden effect, a missing required or a present excluded authority | remove the effect; or, when the effect is intended, write the modifier its type needs (`async`, `try`, `recovers`). Dropping a written `pure`, `noalloc` or contract is an API change for whoever owns the claim, never a correction (LR 11.3) | LR 11.1, 11.3, 11.5 |
| E-EFF-050 | contradictory contract clauses or modifiers | keep a consistent contract and implement its claims | LR 11.5 |
| E-TYP-040 | a `capability` clause names a non-Authority type | name the intended Authority declaration and import it if needed | LR 11.5, LR 11.6 |
| E-EFF-010 | `io` reached through a capability without an `Authority` parameter (`report` and `log` need none); `Host.capabilities()` outside `main`, called twice, or in a `main` that takes a capability parameter | take the authority (`console: Console`) as a parameter; declare the capabilities `main` needs as its parameters and pass them down | LR 11.6 |
| E-EFF-020 | `block` inside an `async` function (or anything it calls), such as `lockBlocking` | `await m.lock()`, or move the blocking work into `launchBlocking` | LR 11.1 |
| E-EFF-030 | the application's telemetry policy attaches an allocating record to a `noalloc` function | change the policy at the reported site | LR 11.4 |
| E-EFF-040 (warning) | `--api-baseline OLD`: an exported function lost a written `pure`/`noalloc` or gained `async`/`try`/`recovers` | intended: bump the API; otherwise restore the modifier | LR 11.3 |
| E-EFF-070 (warning) | strict mode: exported body supports an unwritten claim | write it as an API guarantee, or keep it private | LR 11.3 |
| E-EFF-080 (warning) | opted-in no-local-mutation: a let mut binding | use an immutable binding or disable this lint for the module | LR 11.2 |
| E-TYP-150 | unknown aspect, arguments not matching the declaration, unmet or ambiguous `needs`, `...rest` outside an aspect's parameter list; an aspect written above a class, an enum, a constant, a field or another declaration that is not a function or a method (D-3028) | fix the application or the target's parameters; apply the aspect to the methods it is meant for | LR 11.8 |
| E-OBL-008 | an `after` hook that may fail on a linear result type | do not fail in `after`, or apply it to a non-linear result | LR 11.8 |
| E-OBL-001 | elaborated path leaves a linear `owned` parameter unconsumed (a failing `before`) | consume it on that path, or take it by loan | LR 11.8 |

## Correction patterns

### E-EFF-001: `pure` function performing I/O (LR 11.1)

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

```fortis
// accept
import fortis.host { Console }

func greet(console: Console) {
  console.print("hello")
}

func main(console: Console) {
  greet(console)
}
```

```output
hello
```

### E-EFF-001: missing `recovers` (LR 11.1, LR 11.2)

`main` inherits the effect from its callee and needs the modifier too.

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

test "half" {
  expect halfOrZero(4) == 2
}
```

```fortis
// accept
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

test "half" {
  expect halfOrZero(4) == 2
  expect halfOrZero(3) == 0
}
```

### E-EFF-001: `mutate` through a capture in a `pure` function (LR 11.1, LR 11.3)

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
  poke()                              // reject: E-EFF-001
  return 0
}

test "closure" {
  expect viaClosure() == 0
}
```

```fortis
// accept
class Cell {
  export value: Int
  pure func set(editable self, value: Int) {
    self.value = value
  }
}

pure func direct() Int {
  let mut cell = Cell(value: 0)
  cell.set(2)
  return cell.value
}

test "direct" {
  expect direct() == 2
}
```

### E-EFF-001: allocation under `noalloc` (LR 11.1, LR 11.4)

```fortis
// reject: E-EFF-001
noalloc func pair(a: Int, b: Int) List[Int] => List.of(a, b)   // reject: E-EFF-001

test "pair" {
  expect pair(1, 2).count() == 2
}
```

```fortis
// accept
pure noalloc func larger(a: Int, b: Int) Int {
  if a > b {
    return a
  }
  return b
}

test "larger" {
  expect larger(1, 2) == 2
}
```

### E-EFF-001: contract violation (LR 11.1, LR 11.5)

```fortis
// reject: E-EFF-001
import fortis.host { Network }

contract Offline {
  excludes capability Network
}

func lookup(net: Network, name: StringView) Int => name.scalarCount()

Offline func viaNetwork(net: Network) Int => lookup(net, "example")   // reject: E-EFF-001

test "offline" {
  expect true
}
```

```fortis
// accept
contract Offline {
  excludes capability Network
}

Offline pure func measure(name: StringView) Int => name.scalarCount()

test "offline" {
  expect measure("example") == 7
}
```

### E-EFF-010: `Host.capabilities()` outside `main` (LR 11.6)

Only the entry `main` receives capabilities; it declares them as parameters and lends them down.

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

```fortis
// accept
import fortis.host { Console }

func work(console: Console) {
  console.print("work")
}

func main(console: Console) {
  work(console)
}
```

```output
work
```

### E-EFF-010: I/O without an `Authority` parameter (LR 11.6)

Reported at the I/O statement.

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

```fortis
// accept
import fortis.host { Console }

func log(console: Console, text: StringView) {
  console.print(text)
}

func main(console: Console) {
  log(console, "hello")
}
```

```output
hello
```

### E-EFF-020: blocking inside `async` (LR 11.1)

The `block` effect is reported in every `async` function that reaches it, here `wait` and its caller `main`.

```fortis
// reject: E-EFF-020
async try func wait(m: Mutex[Int]) Int {
  let g = m.lockBlocking() or fail    // reject: E-EFF-020
  return 0
}

async try func main() {
  let m = Mutex.create(1)
  let v = await wait(m) or fail       // reject: E-EFF-020
}
```

```fortis
// accept
async try func wait(m: Mutex[Int]) Int {
  {
    let g = await m.lock() or fail
  }
  return 0
}

async try func main() {
  let m = Mutex.create(1)
  let v = await wait(m) or fail
}
```

### E-EFF-020: synchronous callback may block (LR 11.3)

`noalloc` does not promise that a callback will return without blocking:

```fortis
// reject: E-EFF-020
async func invoke(callback: noalloc fn() Int) Int => callback() // reject: E-EFF-020
```

Require a pure callback when that is the intended API. A particular pure argument cannot repair a weaker
parameter type:

```fortis
// accept
import fortis.host { Console }
async func invoke(callback: pure fn() Int) Int => callback()
async func main(console: Console) {
  let result = await invoke(pure fn() Int => 7)
  console.print("${result}")
}
```

```output
7
```

### E-EFF-001: creating a dynamic callable (LR 11.3, LR C.3)

The callable's body can be `pure noalloc` while boxing it still allocates:

```fortis
// reject: E-EFF-001
noalloc func make() dynamic pure noalloc fn(Int) Int => pure noalloc fn(x: Int) Int => x // reject: E-EFF-001
```

Keep a concrete function type when a common boxed representation is unnecessary:

```fortis
// accept
noalloc func make() pure noalloc fn(Int) Int => pure noalloc fn(x: Int) Int => x

test "concrete callable" {
  let identity = make()
  expect identity(7) == 7
}
```

### E-EFF-001: the callback owns cleanup (LR 11.3)

```fortis
// reject: E-EFF-001
class Resource {
  cleanup(editable self) { discard "cleanup" as String }
}
noalloc func consume(callback: owned pure noalloc fn() Void) {}
func use() {
  let item = Resource()
  consume(pure noalloc fn[move item]() {}) // reject: E-EFF-001
}
```

If only invocation is needed, borrow the callback; its owner remains responsible for destruction:

```fortis
// accept
class Resource {
  cleanup(editable self) { discard "cleanup" as String }
}
pure noalloc func invoke(callback: pure noalloc fn() Void) { callback() }

test "borrow a callable" {
  let item = Resource()
  let callback = pure noalloc fn[move item]() {}
  invoke(callback)
}
```

Do not remove an ownership requirement merely to suppress the diagnostic. A consumer that must own the value
must allow its destruction effects. The same rule applies to `fn once` invocation (X-811).

### E-EFF-001: code runs while an owned value is held (LR 11.3, X-822)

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

The member call may unwind while `r` is owned, so `r`'s `io` cleanup is charged to `wrap`. Move the value out
before any code runs; its new owner is charged:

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

### E-EFF-001: authority hidden behind a wrapper (LR 11.3, LR 11.6)

```fortis
// reject: E-EFF-001
import fortis.host { Console }
contract NoConsole { excludes capability Console }
func wrap(callback: fn() Void) { callback() }
NoConsole func invoke(callback: fn() Void) { wrap(callback) } // reject: E-EFF-001
```

Require a pure callback when authority is unnecessary:

```fortis
// accept
import fortis.host { Console }
contract NoConsole { excludes capability Console }
NoConsole func invoke(callback: pure fn() Void) { callback() }

test "no authority through callback" { invoke(pure fn() {}) }
```

For an interface that may use other authority, put the specific exclusion on its method instead. Exclusions
survive wrappers and generic calls; unrelated authority parameters grant no permission (X-812).

### E-TYP-150: unmet `needs` (LR 11.8)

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

```fortis
// accept
import fortis.host { Console }

export aspect logged(label: StringView) {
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

### E-TYP-150: an aspect above a class (LR 11.8)

An aspect applies to a function or a method. Written above a class, an enum, a constant or a field, it would apply to
nothing (D-3028):

```fortis
// reject: E-TYP-150
import fortis.host { Console }

export aspect traced(label: StringView) {
  needs console: Console
  before {
    console.print("enter ${label}")
  }
}

@traced("box")                        // reject: E-TYP-150
class Box {
  n: Int

  func size(self) Int => self.n
}

func main() {
  discard Box(n: 3).size()
}
```

```fortis
// accept
import fortis.host { Console }

export aspect traced(label: StringView) {
  needs console: Console
  before {
    console.print("enter ${label}")
  }
}

class Box {
  n: Int

  @traced("box")
  func size(self, console: Console) Int => self.n
}

func main(console: Console) {
  discard Box(n: 3).size(console)
}
```

```output
enter box
```

### E-OBL-008: failing `after` on a linear result (LR 11.8)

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

```fortis
// accept
export error Stop {
  code: "demo.stop"
}

export aspect positive() {
  after(result: Int) {
    if result < 0 {
      fail Stop()
    }
  }
}

@positive()
try func produce(n: Int) Int {
  return n
}

test "produce" {
  expect produce(3) == 3
}
```

## Facts used when writing code

- Elaboration order for `@a @b func f`: `a.before`, `b.before`, body, `b.after`, `a.after`; a failure goes to
  `b`'s `on failure` first, then `a`'s; a handler that returns completes the function with its value, which is a
  success exit for observation (LR 11.8).
- The hooks' effects join the summary; a hook that allocates under `noalloc`, reports under `pure` or calls
  `Host.capabilities()` is rejected by the ordinary rules (LR 11.8).
- A hook reaches its target only through `needs` and `self`; every other name it writes is its aspect module's,
  even where the target has a parameter of that name, on a function and on a method alike (LR 11.8; D-2368).
- `pure` and `noalloc` are independent (LR 11.2). There is no `nostate`; `no-local-mutation` is an opt-in lint
  (LR 11.2).
- `noalloc` on an `async` function covers construction, every poll, completion and destruction; the VM's own
  allocations do not count against the native claim (LR 11.4).
- Target feature sets (`core`, `alloc`, `host`, `async`, `web`, `browser`) are not effects and not capabilities
  (LR 11.6).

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
