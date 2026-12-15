# Cleanup, async and concurrency (LR 12)

<!-- covers: LR 12 -->
*Agent mode. Human mode: [Cleanup, async and concurrency](../guide/12-async.md). Source of truth: LR 12.*


Creating a future evaluates its arguments now; polling and destruction carry their own effects through
bindings, joins and returns. See [Effects and contracts](11-effects.md) (LR 11.3, LR 11.5).

## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-12-01 | A `defer` body is checked as if written at every exit of its block (after the block's own loans end, before its locals drop); it cannot alter the outcome; the places it names are initialised at every exit. | LR 12.1 |
| LANG-12-02 | Failures produced inside a `defer` are consumed there (`or recover`, `catch … recover`, `report`) and never replace the primary outcome; cleanup reports are labelled as such. | LR 12.1 |
| LANG-12-03 | `Future` and `Task` are linear; a pending future is never destroyed; cancellation is observed only at cancellation points. | LR 12.3, 12.4 |
| LANG-12-04 | A scope joins or cancels every task it launched before its block exits. | LR 12.5 |
| LANG-12-05 | Only `Shareable` environments without loans cross `launchParallel`/`launchBlocking`; loans cross only cooperative `launch` within the owner's block. | LR 12.5, 12.7 |
| LANG-12-06 | A `MutexGuard` is never live across `await`. | LR 12.3, 12.7 |

## Exit and destruction order (LR 12.2, LR 5.1, LR 7.9)

At every block exit, including cancellation and `or fail`:

1. the block's loans end; tasks launched on a `scope` declared in the block are cancelled and joined (their
   carried loans end) (LR 12.4, LR 12.5);
2. deferred blocks run, last registered first (LR 12.1);
3. during an unwind (cancellation or `fail`), `abandon` runs on every live `Abandonable` local, reverse
   initialisation order (LR 12.4);
4. owned locals drop, reverse initialisation order; a class value runs its `cleanup`, then drops its fields in
   declaration order (LR 7.9).

## `defer` constraints (LR 12.1)

- Block form only; no `return`, `fail`, `give`, `break`, `continue`, `await` inside (`E-DEF-001`); `defer await` is
  not in v1.
- Places it names must be initialised at every exit: no `move` of them between the `defer` and an exit
  (`E-DEF-002`).
- It may not use a binding of its own block that holds a loan (`E-OWN-052`); loans of enclosing blocks still apply.
- Its effects join the function's summary; a silent recovery inside it adds `recovers`.

## Async model (LR 12.3, LR 12.4)

- `async func f(…) T` call: evaluates arguments, returns `Future[T]` (`Future[Outcome[T]]` with `try`); the body
  starts at the first `await` or at `launch`.
- `await e`: only directly in an `async` body (not in a non-async lambda, not in `defer`).
- `Future[T]` is linear: `await`, launch, or `discard`. `discard` only for a never-polled future whose environment
  holds no linear value and no exclusive loan, straight from a direct async call (not one a non-async function, a
  generic call or a lambda returns: X-877, D-987); it emits a `not_started` record.
- A value whose destruction may block (its `cleanup`, or a field's, has `block`) cannot become `dynamic I`, at any
  position (inside an optional, a tuple element, a record field too): `E-EFF-020` (LR 9.5, X-875; D-970). Nor can a
  closure whose environment's destruction may block become a `dynamic fn` (LR 11.3, X-881). Destroy it in
  synchronous code, or keep the concrete type. So an `async` function may own any `dynamic I` or `dynamic fn`.
- A future holds its arguments' loans (LR 7.3).
- A synchronous call that may reach `checkpoint()` is also checked as a cancellation point, transitively.
  Opaque callbacks and dynamic methods may cancel even when `pure`; a known target keeps its summary.
  Constructing a cold async future does not execute it (LR 12.4).
- Cancellation points: `await` (cooperative); `await` and `checkpoint()` (parallel and blocking pools). Cancellation
  is not a failure: not catchable, recoverable or matchable.
- Native `launchBlocking` work whose captures are owned (`copy`, `move`) and hold plain data, as does its result, runs
  on OS threads, one checkpoint to the next at its task's turn; output and traces keep the logical order. Work
  capturing a failure or a value with a `cleanup`, returning a `cleanup` or `Abandonable` value, or reaching an
  `@observe` function, is pooled but starts only at its turn (D-3161). Work holding a `Shared`, `Weak` or `Mutex` handle, a `dynamic` or a function value runs on
  the scheduler's thread, and the warning `E-INT-004` of both checkers and the build names it (LR 12.5; X-1451;
  D-1809, D-3048). Pooled work never holds a lock, so `lockBlocking` cycles fail `mutex.deadlock` as on the
  interpreter (LR 12.7; D-3049). Work run early while the scheduler waits on its sibling is speculative: cancelled at
  its turn, or never started, its output, records and ending are dropped and it ends as on the interpreter; its
  calls and file writes stay done. Work runs past a checkpoint before its turn only when the build proves it unwinds
  silently (no `defer`, failure, `cleanup` or `Abandonable` value, `dynamic`, generic or function value, or unfollowed
  call, in it or what it calls), so a cancellation there unwinds it as on the interpreter (LR 12.4, 12.5; X-1251 to
  X-1253, X-1321, D-1526, D-3096).
- Native `launchParallel` work runs on the CPU worker pool when its future is a call, written at the launch, of a
  declared `async` function whose arguments (receiver included, before a `Shared` dereference) and result hold plain
  data (no `Shared`, `Weak` or `Mutex` handle, no host authority but a `Console`) and whose body, with the `async`
  functions it awaits, suspends only at `checkpoint()` and those awaits; it runs as pooled blocking work does, so
  sibling tasks run in parallel and the output and trace keep the logical order. The build pools only what it proves
  shares nothing (D-3048). Work that holds a handle or an authority, sleeps, awaits a lock, opens a `scope`, joins or
  awaits a future not followed runs on the scheduler's thread, and the
  warning `E-INT-004` of both checkers (this module's awaited functions) and the build names it with the reason
  (LR 12.5; X-1451; D-1810).
- The interpreter and the VM run pool work one task at a time, deterministically; only native code overlaps it.
  Evidence: `examples/showcase/v1.0.0-prices` (three blocking client calls; natively each scripted supplier answers
  only once all three requests are in flight) prints the same lines on every backend (LR 12.5).
- No linear value live across a cancellation point unless it implements `Abandonable`
  (`func abandon(owned self)`: synchronous, non-failing, non-suspending). An `Abandonable` local may also be
  live at `or fail` (the unwind abandons it); a normal exit must still consume it. `Task` implements it.
- The futures and tasks being awaited are not "live across" their own `await`.

## Launch forms (LR 12.5)

| Form | Executor | Environment |
|---|---|---|
| `s.launch(f)` → `Task[T]` | same cooperative executor and thread | may borrow any binding declared in or before the scope |
| `s.launchParallel(f)` → `Task[T]` | CPU worker pool: OS threads natively, as many as the cores (`FORTIS_PARALLEL_WORKERS`), the scheduler's thread on the interpreter and the VM (LR 12.5; D-1810) | `Shareable`, no loans; cancellation at `await` and `checkpoint()` |
| `s.launchBlocking(work)` → `Task[T]` | bounded blocking pool: OS threads natively, the scheduler's thread on the interpreter and the VM (LR 12.5; D-1526) | `work: fn once() T`, `Shareable` environment; the only place `block` is allowed in async code; cancellation at `checkpoint()` |
| `s.detach(move task, supervisor)` | — | moves the join obligation to a `Supervisor`; removes the task from the scope, so its future holds no loan but of a capability (`E-ASY-003`, D-1123); takes the task where it is launched: `s.launch(call(…))` or `s.launchBlocking(fn once[…] …)` written there, or `move t` of an immutable `let t` one initialised on `s`, else `E-ASY-003` (X-956) |
| `join(a, b)` → `(A, B)` | polled inside the parent | consumes both futures; loans allowed; never returns early; failures stay in the tuple |

A `Task` is awaited inside its scope, detached or abandoned. `fail` or cancellation may leave a scope holding a
`Task`; `return`, `break`, `continue` or the block's end must consume each one first (`E-OBL-001`). Any exit cancels and joins
the scope's running tasks before its deferred blocks run; results never awaited are consumed by the
scope (a failure inside one is reported, labelled as abandoned by the scope) (LR 12.5).

`TaskCompletion[T]` = `Completed(value: T)` | `Cancelled(reason: Cancellation)` | `Defect(info: TaskDefect)`;
observed only by the supervisor of a detached task; linear when `T` is; consumed with `match` (LR 12.6).

The first defect raised terminates its scope tree immediately up to its supervisor. No other task in that
tree resumes and remaining joins and cleanups do not run; the record keeps the originating task's name
(LR 10.8, LR 12.5). Cancellation instead unwinds. A cancelled `join` consumes completed results in operand
order, reports failures as abandoned and destroys owned results, including nested joins. `join(join(a, b), c)`
returns `((A, B), C)` on success (LR 12.5).

Task names follow the async function through returns and future fields. Async closures use `lambda`, blocking
work `work`, with `#` and the executor's launch number appended (LR 12.5).

## Shareable (LR 12.7)

- Shareable: trivial types; `String`, `Bytes`, `BigInt`; `List`, `Array`, `Map`, `OrderedMap`, `Set`,
  `FixedList`, `FixedMap` of shareables; classes, enums, tuples and records whose fields are all shareable;
  `Shared[T]`, `Weak[T]`, `Mutex[T]` with `T: Shareable`; `AtomicInt`, `AtomicBool`; `fn` / `fn once` closures
  capturing only `copy`/`move` of shareables; capability values.
- `Database` is shareable; `Db` and `Tx` are not. A `dynamic I` is shareable only when `I` requires
  `Shareable`, directly or transitively (LR 12.7).
- Not shareable: loans and views, `MutexGuard`, `fn mut` closures, `Future`, `Task`, thread-bound resources.

`List.of("a", "b")` would infer `List[StringView]`, a stored loan rejected with `E-OWN-053`; annotate
`let words: List[String] = …` to make owned, shareable strings (LR 3.5, LR 7.7, LR 12.7).

Mutation between tasks: `Mutex[T]`. Async: `await m.lock()`; sync: `m.lockBlocking()` (`block`). Both return
`Outcome[MutexGuard[T]] from mutex`; the guard is an exclusive loan of `T`, not `Shareable`, unlocks when
destroyed, and cannot cross `await`. Atomics: `AtomicInt`, `AtomicBool` (LR 12.7), with the operation-specific orderings below.

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-DEF-001 | `return`, `fail`, `give`, `break`, `continue`, `await` (including `or fail`) inside `defer` | consume failures with `catch … recover`, `or recover` or `report`; move control flow out of the `defer` | LR 12.1 |
| E-DEF-002 | a place the `defer` names is moved out before an exit | keep it owned until every exit (lend it instead of moving it), or do the deferred work before the move and drop the `defer`; registering the `defer` later does not help, since the place is still moved at the exit | LR 12.1 |
| E-OWN-052 | a `defer` uses a loan-holding binding of its own block | use the owner (or a parameter), or copy the value into a non-loan binding | LR 12.1 |
| E-OBL-001 | a future, task or outcome dropped at block exit; an outcome unconsumed inside `defer` | `await` it, launch it, or consume it | LR 6.12, 12.1, 12.3 |
| E-OBL-005 | a linear value live across `await`, `checkpoint()` or a synchronous call that may reach it, without `Abandonable` | consume it before the `await` (`let v = e or fail`), or pass it into the awaited call | LR 12.4 |
| E-ASY-001 | a `Task` leaves its scope block (`return`, `give`, assignment to an outer binding) | `await` it inside the scope, or `detach` it to a `Supervisor` | LR 12.3 |
| E-ASY-002 | a `MutexGuard`, or a tuple, record, optional, outcome or pattern binding holding one, live across `await` (D-1157) | end the guard's block before the `await` | LR 12.3 |
| E-ASY-003 | a pool launch whose whole environment, including a bound future or method receiver, includes a loan or a non-`Shareable` value, a detached task whose future holds a loan, or a detached task not taken where it is launched (X-956) | pass owned shareable data (`copy`/`move`, a `Shared` handle by `retain()`); use cooperative `launch` without `detach` for borrowed data | LR 12.5, LR 12.7 |
| E-EFF-020 | `block` inside an `async` function or anything it calls | `await m.lock()`, or `launchBlocking` | LR 11.1 |

## Correction patterns

### E-DEF-001: `or fail` inside `defer` (LR 12.1)

```fortis
// reject: E-DEF-001
export error FlushFailed {
  code: "demo.flush"
}

try func flush() {
  fail FlushFailed()
}

try func work(n: Int) Int {
  defer {
    flush() or fail                   // reject: E-DEF-001
  }
  return n
}

test "work" {
  expect work(1) == 1
}
```

```fortis
// accept
export error FlushFailed {
  code: "demo.flush"
}

try func flush() {
  fail FlushFailed()
}

func work(n: Int) Int {
  defer {
    flush() catch e {
      report e
      recover Void
    }
  }
  return n
}

test "work" {
  expect work(1) == 1
}
```

### E-DEF-002: a deferred place moved away (LR 12.1)

```fortis
// reject: E-DEF-002
export class Handle {
  export open: Bool
  export func close(editable self) {
    self.open = false
  }
}

func keep(h: owned Handle) {
}

func run() {
  let mut input = Handle(open: true)
  defer { input.close() }
  keep(move input)                    // reject: E-DEF-002
}

test "run" {
  run()
  expect true
}
```

```fortis
// accept
export class Handle {
  export open: Bool
  export func close(editable self) {
    self.open = false
  }
}

func keep(h: owned Handle) {
}

func run() {
  let mut input = Handle(open: true)
  input.close()
  keep(move input)
}

test "run" {
  run()
  expect true
}
```

### E-OWN-052: a loan binding used in `defer` (LR 12.1)

```fortis
// reject: E-OWN-052
export class Buffer {
  export used: Int
  export func peek(self) alias Buffer from self => alias self
}

func run(items: Buffer) Int {
  let seen = items.peek()
  defer { discard seen.used }         // reject: E-OWN-052
  return seen.used
}

test "run" {
  expect run(Buffer(used: 1)) == 1
}
```

```fortis
// accept
export class Buffer {
  export used: Int
  export func peek(self) alias Buffer from self => alias self
}

func run(items: Buffer) Int {
  defer { discard items.used }
  let seen = items.peek()
  return seen.used
}

test "run" {
  expect run(Buffer(used: 1)) == 1
}
```

### E-OBL-001: a future dropped (LR 6.12, LR 12.3)

```fortis
// reject: E-OBL-001
async func work(n: Int) Int => n

async func run(n: Int) Int {
  let pending = work(n)               // reject: E-OBL-001
  return n
}

async func main() {
  discard await run(1)
}
```

```fortis
// accept
async func work(n: Int) Int => n

async func run(n: Int) Int {
  let pending = work(n)
  return await pending
}

async func main() {
  discard await run(1)
}
```

### E-OBL-005: a linear value across `await` (LR 12.4)

```fortis
// reject: E-OBL-005
export error Negative {
  code: "demo.negative"
}

try func parse(n: Int) Int {
  if n < 0 {
    fail Negative()
  }
  return n
}

async func pause() {
}

async try func run(n: Int) Int {
  let pending = parse(n)
  await pause()                       // reject: E-OBL-005
  return pending or fail
}

async try func main() {
  discard await run(3) or fail
}
```

```fortis
// accept
export error Negative {
  code: "demo.negative"
}

try func parse(n: Int) Int {
  if n < 0 {
    fail Negative()
  }
  return n
}

async func pause() {
}

async try func run(n: Int) Int {
  let value = parse(n) or fail
  await pause()
  return value
}

async try func main() {
  discard await run(3) or fail
}
```

### E-ASY-001: a task escaping its scope (LR 12.3)

```fortis
// reject: E-ASY-001
async func work(n: Int) Int => n

async func run(n: Int) Task[Int] {
  scope tasks {
    let t = tasks.launch(work(n))
    return move t                     // reject: E-ASY-001
  }
}

async func main() {
}
```

```fortis
// accept
async func work(n: Int) Int => n

async func run(n: Int) Int {
  scope tasks {
    let t = tasks.launch(work(n))
    return await t
  }
}

async func main() {
  discard await run(2)
}
```

### E-ASY-002: a guard across `await` (LR 12.3)

```fortis
// reject: E-ASY-002
async func pause() {
}

async try func run(m: Mutex[Int]) Int {
  let g = await m.lock() or fail
  await pause()                       // reject: E-ASY-002
  return 0
}

async try func main() {
  let m = Mutex.create(1)
  discard await run(m) or fail
}
```

```fortis
// accept
async func pause() {
}

async try func run(m: Mutex[Int]) Int {
  {
    let g = await m.lock() or fail
  }
  await pause()
  return 0
}

async try func main() {
  let m = Mutex.create(1)
  discard await run(m) or fail
}
```

### E-ASY-003: a non-`Shareable` capture crossing a pool launch (LR 12.7)

```fortis
// reject: E-ASY-003
async func pools() Int {
  let words: StringView = "abc"
  scope tasks {
    let blocking = tasks.launchBlocking(fn once[move words]() Int => words.scalarCount())   // reject: E-ASY-003
    return await blocking
  }
}

async func main() {
  discard await pools()
}
```

```fortis
// accept
async func pools() Int {
  let words: List[String] = List.of("a", "b", "c")
  scope tasks {
    let blocking = tasks.launchBlocking(fn once[move words]() Int => words.count())
    return await blocking
  }
}

async func main() {
  discard await pools()
}
```


### Whole environments at pool and detach boundaries (LANG-12-05; LR 12.5, LR 12.7)

A bound future keeps the loans of the call that made it. Move the argument into the future, or use cooperative
`launch` and keep the task in its owner's scope (LR 12.5, LR 12.7).

```fortis
// reject: E-ASY-003
async func size(text: String) Int => text.scalarCount()
async func main() {
  let text = String.from("abc")
  scope tasks {
    let pending = size(text)
    let task = tasks.launchParallel(move pending) // reject: E-ASY-003
    discard await task
  }
}
```

```fortis
// accept
async func size(text: owned String) Int => text.scalarCount()
async func main() {
  let text = String.from("abc")
  scope tasks {
    let pending = size(move text)
    let task = tasks.launchParallel(move pending)
    discard await task
  }
}
```

A method's receiver is part of that environment. A read loan of `self` cannot cross a pool boundary; an owned,
shareable receiver can (LR 12.5).

```fortis
// reject: E-ASY-003
class Word {
  text: String
  async func size(self) Int => self.text.scalarCount()
}
async func main() {
  let word = Word(text: "abc")
  scope tasks {
    let task = tasks.launchParallel(word.size()) // reject: E-ASY-003
    discard await task
  }
}
```

```fortis
// accept
class Word {
  text: String
  async func size(owned self) Int => self.text.scalarCount()
}
async func main() {
  let word = Word(text: "abc")
  scope tasks {
    let task = tasks.launchParallel(move word.size())
    discard await task
  }
}
```

Moving a closure does not turn its captured loans into owned data. Copy the shareable value into the inner
closure too (LR 8.3, LR 12.7).

```fortis
// reject: E-ASY-003
async func main() {
  let text = String.from("abc")
  let read = fn[alias text]() => text.scalarCount()
  scope tasks {
    let task = tasks.launchBlocking(fn once[move read]() => read()) // reject: E-ASY-003
    discard await task
  }
}
```

```fortis
// accept
async func main() {
  let text = String.from("abc")
  let read = fn[copy text]() => text.scalarCount()
  scope tasks {
    let task = tasks.launchBlocking(fn once[move read]() => read())
    discard await task
  }
}
```

Cooperative tasks may borrow within a scope, but detaching removes that bound. Pass owned data, keep the direct
launch provenance and supply the `Supervisor` capability. Only capability loans have the exception described
above (LR 12.5).

```fortis
// reject: E-ASY-003
import fortis.host { Supervisor }
async func size(text: String) Int => text.scalarCount()
async func main(supervisor: Supervisor) {
  let text = String.from("abc")
  scope tasks {
    let task = tasks.launch(size(text))
    tasks.detach(move task, supervisor) // reject: E-ASY-003
  }
}
```

```fortis
// accept
import fortis.host { Supervisor }
async func size(text: owned String) Int => text.scalarCount()
async func main(supervisor: Supervisor) {
  let text = String.from("abc")
  scope tasks {
    let task = tasks.launch(size(move text))
    tasks.detach(move task, supervisor)
  }
}
```

### A linear value across `checkpoint()` (LR 12.4)

Consume the outcome before the cancellation point. This check also applies when a synchronous callee may
reach a checkpoint; `Abandonable` is the exception, as at `await`.

```fortis
// reject: E-OBL-005
try func main() {
  let pending = Outcome[Int].success(3)
  checkpoint() // reject: E-OBL-005
  discard pending or fail
}
```

```fortis
// accept
try func main() {
  let value = Outcome[Int].success(3) or fail
  checkpoint()
  discard value
}
```

## Facts used when writing code

- `main` may be `async func main` or `async try func main`; it runs as the root task on the core cooperative
  executor (LR 4.6).
- `await first or fail` leaving a scope cancels the other tasks of that scope; a task cancelled before its first
  poll never runs (LR 12.5).
- The v1 executor runs every cooperative task of one scope tree on one thread; `launch` never needs `Shareable`
  (LR 12.5).
- `Shared[T]` gives read access only; mutation goes through `Mutex[T]` or an atomic (LR 7.8, LR 12.7).
- No cross-backend agreement is claimed for interleaving timing; write output after `await`s in a fixed order
  (LR 12.7).

## Output from tasks (LR 15, X-813, X-814)

- `Console.print` and runtime output on standard error never block an executor thread. One ordered queue, written
  from another thread, carries both streams; every exit drains it before the exit status is set.
- `Console` keeps `io` and `alloc` and gains no `block`. Do not wrap a print in `launchBlocking`, and do not add
  `await`s to make it safe.
- An explicit `record` allocates its encoded bytes: in a `noalloc` function it is `E-EFF-001` (LR 11.1). Remove `noalloc`
  from the function, or move the `record` to a caller that may allocate.

```fortis
// reject: E-EFF-001
observation Event { n: Int required: none }

noalloc func work() {
  record Event(n: 1)           // reject: E-EFF-001
}
```

```fortis
// accept
observation Event { n: Int required: none }

func work() {
  record Event(n: 1)
}

func main() {
  work()
}
```


## Atomic orderings (LR 12.7)

Omitting `order:` means `SeqCst`. The parameter's enum rules out unsupported orderings, including through a
binding: a store cannot take `Acquire`, and a load cannot take `Release` (`E-TYP-040`).

| Operation | Ordering type | Values |
|---|---|---|
| `load(order:)` | `LoadOrder` | `SeqCst`, `Acquire` |
| `store(value, order:)` | `StoreOrder` | `SeqCst`, `Release` |
| `fetchAdd(delta, order:)`, `compareExchange(expected:, new:, order:)` | `UpdateOrder` | `SeqCst`, `Acquire`, `Release` |

`AtomicInt.fetchAdd` wraps and returns the previous value. Both atomics have `compareExchange`: it returns
`true` when the value matched `expected` and was replaced with `new`, otherwise `false` and leaves it unchanged.
A retry loop reloads with `load()`. The VM and native code use the corresponding Rust orderings; the interpreter
executes them sequentially consistently. On a failed compare-exchange the read ordering is `SeqCst`, `Acquire`
or `Relaxed` for the requested `SeqCst`, `Acquire` or `Release`; `Relaxed` is not a source option (LR 12.7).

```fortis
// accept
import fortis.host { Console }
func main(console: Console) {
  let count = AtomicInt.create(0)
  let previous = count.fetchAdd(2, order: SeqCst)
  let changed = count.compareExchange(expected: 2, new: 7, order: Acquire)
  let missed = count.compareExchange(expected: 2, new: 9, order: Release)
  let ready = AtomicBool.create(false)
  ready.store(true, order: Release)
  let seen = ready.load(order: Acquire)
  let reset = ready.compareExchange(expected: true, new: false)
  console.print("${previous}|${changed}|${missed}|${count.load()}|${seen}|${reset}")
}
```

```output
0|true|false|7|true|true
```

```fortis
// reject: E-TYP-040
func main() {
  let ready = AtomicBool.create(false)
  let order: StoreOrder = Release
  discard ready.load(order: order) // reject: E-TYP-040
}
```

```fortis
// accept
func main() {
  let ready = AtomicBool.create(false)
  let order: LoadOrder = Acquire
  discard ready.load(order: order)
}
```
