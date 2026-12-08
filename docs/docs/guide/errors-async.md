# Errors: `defer`, async and tasks

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 12.*

A `defer` runs when its block ends, and a task runs beside the code that started it. Both happen at another time than the
line they are written on, so the checker asks what will still be there when they run. The codes on this page are its
answers. The chapter behind them is [Cleanup, async and concurrency](12-async.md) (LR 12). The other classes are in
[the index of codes](errors.md).

## E-DEF-001: a `defer` tries to leave the function (LR 12.1)

A deferred block runs because the block around it is already being left: by `return`, by a failure, or by reaching its
end. So it cannot choose another way out. `return`, `fail`, `or fail`, `give`, `break`, `continue` and `await` are
refused in it.

```fortis
// reject: E-DEF-001
error FlushFailed {
  code: "demo.flush"
}

try func flush() {
  fail FlushFailed()
}

try func work(n: Int) Int {
  defer {
    flush() or fail               // reject: E-DEF-001
  }
  return n
}

func main() {
}
```

If the block could fail while the function was already failing, one of the two failures would be lost. Deal with it inside
the block. Reporting it is usually right, since nobody is left to handle it.

```fortis
// accept
error FlushFailed {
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

test "the result stands" {
  expect work(1) == 1
}
```

If the failure must reach the caller, call `flush()` in the body, before the `return`, rather than in a `defer`.

*Read more:* [`defer`](12-async.md#defer), LR 12.1.

## E-DEF-002: a `defer` needs a value that is moved away (LR 12.1)

The deferred block names a value, and a later line moves that value out before the block has run. When the block runs,
there would be nothing to use.

```fortis
// reject: E-DEF-002
class Handle {
  export open: Bool
  export func close(editable self) {
    self.open = false
  }
}

func keep(handle: owned Handle) {
}

func main() {
  let mut input = Handle(open: true)
  defer { input.close() }
  keep(move input)                // reject: E-DEF-002
}
```

Who should close the handle? If this function should, it keeps the handle and only lends it. If `keep` takes it over, then
closing it is the job of `keep`, and the `defer` goes.

```fortis
// accept
class Handle {
  export open: Bool
  export func close(editable self) {
    self.open = false
  }
}

func inspect(handle: Handle) Bool => handle.open

func run() Bool {
  let mut input = Handle(open: true)
  defer { input.close() }
  return inspect(input)
}

test "it is closed on the way out" {
  expect run()
}
```

*Read more:* [`defer`](12-async.md#defer), [Moves](07-ownership.md#moves), LR 12.1, LR 7.4. An ordinary use after a move
is `E-OWN-020`. A `defer` that uses a loan is `E-OWN-052`.

## E-ASY-001: a task leaves the scope that started it (LR 12.3)

A `scope` promises that every task started in it has finished when its block ends. Returning a task, or storing it
outside, would let it live on without anyone waiting for it.

```fortis
// reject: E-ASY-001
async func work(n: Int) Int => n

async func run(n: Int) Task[Int] {
  scope tasks {
    let task = tasks.launch(work(n))
    return move task              // reject: E-ASY-001
  }
}

async func main() {
}
```

Await the task in the scope, and return its result.

```fortis
// accept
async func work(n: Int) Int => n

async func run(n: Int) Int {
  scope tasks {
    let task = tasks.launch(work(n))
    return await task
  }
}

async func main() {
  discard await run(2)
}
```

Work that really should go on after the function returns is *detached*, and needs a `Supervisor` from `main`, so the
program still knows who looks after it.

*Read more:* [Structured scopes and `launch`](12-async.md#structured-scopes-and-launch),
[Detaching a task](12-async.md#detaching-a-task), LR 12.3, LR 12.5. A task that is simply forgotten is `E-OBL-001`.

## E-ASY-002: a lock is held while the task waits (LR 12.3)

A `MutexGuard` is the proof that you hold a lock, and the lock is free again when the guard's block ends. This function
waits with `await` while the guard still exists.

```fortis
// reject: E-ASY-002
async func pause() {
}

async try func run(total: Mutex[Int]) {
  let guard = await total.lock() or fail
  await pause()                   // reject: E-ASY-002
}

async func main() {
}
```

While this task waits, another task that wants the lock waits as well. If the first is waiting for something that the
second should do, neither ever goes on. Close a block around the work that needs the lock, and wait after it.

```fortis
// accept
async func pause() {
}

async try func run(total: Mutex[Int]) {
  {
    let guard = await total.lock() or fail
  }
  await pause()
}

async try func main() {
  let total = Mutex.create(1)
  await run(total) or fail
}
```

*Read more:* [Sharing data between tasks](12-async.md#sharing-data-between-tasks), LR 12.3, LR 12.7. Blocking work in
`async` code is `E-EFF-020` (LR 11.1).

## E-ASY-003: a task takes something that is not safe to take (LR 12.7)

Work that is launched on a pool may run on another thread, and a detached task may outlive the function that started it.
Neither can hold a loan of that function's values, except that a detached task may borrow a capability of `main`. Work
on a pool also cannot hold a value that is not safe to use from two threads. This task breaks one of these rules,
possibly through a closure inside a closure.

```fortis
// reject: E-ASY-003
async func main() {
  let text = "tea" as String
  let read = fn[alias text]() => text.scalarCount()
  scope tasks {
    let task = tasks.launchBlocking(fn once[move read]() => read())   // reject: E-ASY-003
    discard await task
  }
}
```

Give the task values of its own: `move` what this function no longer needs, and `copy` the rest.

```fortis
// accept
async func main() {
  let text = "tea" as String
  let read = fn[copy text]() => text.scalarCount()
  scope tasks {
    let task = tasks.launchBlocking(fn once[move read]() => read())
    discard await task
  }
}
```

For data that several tasks use, pass each a handle: `Shared` for values that do not change, and a `Shared` of a `Mutex` or
an atomic for values that do. `tasks.launch`, which stays on the cooperative thread and inside the scope, may borrow.

*Read more:* [Sharing data between tasks](12-async.md#sharing-data-between-tasks),
[Three ways to launch](12-async.md#three-ways-to-launch), LR 12.5, LR 12.7.
