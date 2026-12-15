# Errors: effects and capabilities

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 11, LR 8.1.*

The head of a Fortis function says what a call can do. `pure` means that it only computes, `noalloc` that it takes no
memory from the heap, `try` that it can fail, `async` that it can wait, and a parameter such as `console: Console` that
it can print. The checker works out what each body really does, calls included, and compares. The codes on this page are
the differences. The chapter behind them is [Effects and contracts](11-effects.md) (LR 11). The other classes are in
[the index of codes](errors.md).

## E-EFF-001: the body does more than the head allows (LR 11.1)

The head claims something that the body does not keep, or leaves out a word that the body needs. The record's
`violating_effect` names the effect, and `witness_path` shows how the function reaches it, which is often through a call
of a call.

```fortis
// reject: E-EFF-001
import fortis.host { Console }

pure func addUp(console: Console, a: Int, b: Int) Int {   // reject: E-EFF-001
  let total = Int.saturatingAdd(a, b)
  console.print("total ${total}")   // reject: E-EFF-001
  return total
}

func main() {
}
```

A `pure` function prints nothing, so it has no use for a `Console` either, and both lines are reported. Decide which side
is right. If callers rely on `addUp` being pure, move the printing to the caller. If printing is part of its job, drop
`pure`.

```fortis
// accept
import fortis.host { Console }

pure func addUp(a: Int, b: Int) Int => Int.saturatingAdd(a, b)

func main(console: Console) {
  console.print("total ${addUp(2, 3)}")
}
```

```output
total 5
```

The other common cause is giving up on a failure. `or recover` throws a failure away without reporting it, and a head
must say so with `recovers`.

```fortis
// reject: E-EFF-001
pure func countOf(text: String) Int => text as Int or recover 0   // reject: E-EFF-001

func main() {
}
```

Add the word, so that callers know a failure may have been dropped on the way. Or pass the failure on with `try`. Or
report it, and drop `pure`, because reporting is an effect.

```fortis
// accept
pure recovers func countOf(text: String) Int => text as Int or recover 0

test "text that is no number counts as zero" {
  expect countOf("12") == 12
  expect countOf("twelve") == 0
}
```

`await` in a function that is not `async`, and making a list or some text in a `noalloc` one, give this code too.

*Read more:* [Modifiers are claims](11-effects.md#modifiers-are-claims),
[`recovers`](10-outcomes.md#recovers-discarding-a-failure-is-visible), [`noalloc`](11-effects.md#noalloc), LR 11.1,
LR 11.2, LR 11.3. A `fail` without `try` is `E-ERR-001` (LR 5.4), and a class whose method promises less than its
interface is `E-TYP-080` (LR 9.5).

## E-EFF-010: the function has no right to do this (LR 11.6)

Printing, reading files, opening connections and asking the time all need a *capability*: a value such as a `Console`
or a `Clock` that the runtime gives to `main`, and that each function passes on to the functions it trusts. There is no
global way to get one. This function uses an authority that its signature does not show, or tries to make one.

```fortis
// reject: E-EFF-010
import fortis.host { Host }

func log(text: String) {
  let host = Host.capabilities()  // reject: E-EFF-010
}

func main() {
}
```

Take the capability as a parameter. Anyone who reads the head can then see that this function prints, and that it does not
touch the network.

```fortis
// accept
import fortis.host { Console }

func log(console: Console, text: String) {
  console.print(text)
}

func main(console: Console) {
  log(console, "ready")
}
```

```output
ready
```

*Read more:* [Capabilities](11-effects.md#capabilities), [The entry point](04-modules.md#the-entry-point), LR 11.6,
LR 4.6. A capability is never copied: trying to is `E-OWN-002`.

## E-EFF-020: this would block the thread that everything waits on (LR 11.1)

All cooperative `async` code shares one thread. A call that blocks it, such as file or database work, stops every other
task until it returns. The checker therefore refuses blocking work in an `async` function, and in anything the function
calls.

```fortis
// reject: E-EFF-020
import fortis.host { FileSystem, Path }

async try func load(files: FileSystem, path: Path) String {
  return files.readText(path) or fail   // reject: E-EFF-020
}

func main() {
}
```

Hand the blocking part to the blocking pool with `launchBlocking`. The function waits for its answer, and the other tasks
keep running meanwhile.

```fortis
// accept
pure func slowCount(words: List[String]) Int => words.count()

async func count(words: owned List[String]) Int {
  scope tasks {
    let work = tasks.launchBlocking(fn once[move words]() Int => slowCount(words))
    return await work
  }
}

async func main() {
  let words: List[String] = List.of("tea", "milk")
  discard await count(move words)
}
```

A callback parameter whose type does not rule blocking out has the same error: write `pure fn() Int` where the callback
only computes. A transaction is opened, used and committed inside the one blocking closure.

*Read more:* [Three ways to launch](12-async.md#three-ways-to-launch), [A callback may block](11-effects.md#a-callback-may-block),
LR 11.1, LR 12.5. Holding a lock across an `await` is `E-ASY-002` (LR 12.3).

## E-EFF-030: observing the function would break its `noalloc` (LR 11.4)

`noalloc` promises that a call takes nothing from the heap. `@observe` records what the call did, and the record needs
memory. Both cannot be true. How a record is stored belongs to the build, not to the language, so `fortis check` accepts
such a program, and `run`, `test` and `build` refuse it at the `@observe`:

```fortis
// illustrative
@observe(Timing)
noalloc func tick(n: Int) Int { … }
```

The toolchain will not drop the record quietly, nor let the promise become false. Choose one: observe a caller that is not
`noalloc`, or give up the claim.

```fortis
// accept
observation Timing {
}

noalloc func tick(n: Int) Int => n

@observe(Timing)
func run(n: Int) Int => tick(n)

test "the caller is observed" {
  expect run(3) == 3
}
```

*Read more:* [`noalloc`](11-effects.md#noalloc),
[What the target actually allocates](11-effects.md#what-the-target-actually-allocates), LR 11.4. An allocation written in
the body itself is `E-EFF-001` (LR 11.1).

## E-EFF-040: a change takes a promise away from callers (LR 11.3)

This is a warning, and you only see it when you compare two versions with `fortis check --api-baseline OLD`. An exported
function has lost a `pure` or `noalloc` that it used to write, or has gained `async`, `try` or `recovers`. Code in other
modules may rely on the old head.

Say that the last release had `export pure func price(pence: Int) Int => pence`, and the new file leaves out `pure`. The
two files, checked together, give this (shown from a real run, with the file named `price.ft`):

```text
price.ft:1:8: warning E-EFF-040 [LANG-11-05] (Effect, violated): API change: exported `price` removes `pure`; callers that relied on its previous signature may break
```

Put the claim back if it still holds. If it does not, the change is a breaking one: say so in your release notes, and
change the version number to match.

*Read more:* [What crosses a module boundary](11-effects.md#what-crosses-a-module-boundary),
[Review a change](scale.md#review-a-change), LR 11.3.

## E-EFF-050: a contract contradicts itself (LR 11.5)

A contract is a named set of claims. This one both allows and forbids the same thing, or it requires a capability while
claiming to be `pure`, so no function could ever satisfy it. The same code appears when a function's own words contradict
the contract it carries.

```fortis
// reject: E-EFF-050
contract Impossible {             // reject: E-EFF-050
  try
  forbids fail
}

func main() {
}
```

Remove one side.

```fortis
// accept
contract Infallible {
  forbids fail
}

Infallible pure func identity(n: Int) Int => n

test "it cannot fail" {
  expect identity(7) == 7
}
```

*Read more:* [Contracts](11-effects.md#contracts), LR 11.5. A body that does not keep a contract that makes sense is
`E-EFF-001`.

## E-EFF-060: a failure escapes that the `fails` list does not name (LR 8.1)

`fails NotFound` in a head is a closed list: these failures, and no others. The body can fail with one that is missing
from the list. The record points at the place where the missing one enters the function: a `fail`, or a call that passes it
on. The message gives both sets.

```fortis
// reject: E-EFF-060
error NotFound {
  code: "demo.not_found"
}

error Expired {
  code: "demo.expired"
}

try func find(id: Int) Int fails NotFound {
  if id == 0 {
    fail NotFound()
  }
  if id == 1 {
    fail Expired()                // reject: E-EFF-060
  }
  return id
}

func main() {
}
```

Add it to the list, or handle it inside the function. A caller that matches on the failures now learns about the new one,
because its `match` is no longer complete.

```fortis
// accept
error NotFound {
  code: "demo.not_found"
}

error Expired {
  code: "demo.expired"
}

try func find(id: Int) Int fails NotFound, Expired {
  if id == 0 {
    fail NotFound()
  }
  if id == 1 {
    fail Expired()
  }
  return id
}

test "both failures are named" {
  expect find(0) fails NotFound
  expect find(1) fails Expired
}
```

Where the message shows `...` in the set, the body also passes on an open set of failures, which no list can name in
full, such as a decoder's (`fromJson`) or a `tryMap` callback's. Leave `fails` out, or `catch` those and fail with an
error of your own.

*Read more:* [Fallible functions](10-outcomes.md#fallible-functions), LR 8.1, LR 10.1. The incomplete `match` is
`E-MAT-001` (LR 10.5).

## E-EFF-070: an exported function could promise more (LR 11.3)

This is a warning of the strict lint level. Across modules only the written claims count, so a caller elsewhere cannot use
this function in `pure` code, although its body would allow it.

```yaml
# file: err_claims/project.yaml
schema: fortis.project/v1
name: err_claims
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
lint:
  level: strict
```

```fortis
// reject: E-EFF-070
// file: err_claims/src/prices.ft
export func withFee(pence: Int) Int => Int.saturatingAdd(pence, 50)   // reject: E-EFF-070
```

If the promise is one you want to keep, write it: `export pure noalloc func withFee(…)`. If a later version may need to
do more, leave it out, since removing a claim later breaks callers (`E-EFF-040`). `fortis fmt --claims` writes the claims
of functions that are not exported.

```yaml
# file: err_claims_written/project.yaml
schema: fortis.project/v1
name: err_claims_written
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
lint:
  level: strict
```

```fortis
// accept
// file: err_claims_written/src/prices.ft
export pure noalloc func withFee(pence: Int) Int => Int.saturatingAdd(pence, 50)

test "the fee is added" {
  expect withFee(100) == 150
}
```

*Read more:* [Optional warnings for API claims](11-effects.md#optional-warnings-for-api-claims-and-local-mutation),
[Lint settings](04-modules.md#lint-settings), LR 11.3.

## E-EFF-080: a `let mut`, where a team has chosen to avoid them (LR 11.2)

This is a warning of the opt-in lint `no-local-mutation`, which some teams turn on for a package. It is a convention, not
a rule of the language: a local `let mut` does not stop a function from being `pure`.

```yaml
# file: err_mutation/project.yaml
schema: fortis.project/v1
name: err_mutation
version: 1.0.0
exports: [totals]
dependencies:
  fortis: "1.0"
lint:
  enable: [no-local-mutation]
```

```fortis
// reject: E-EFF-080
// file: err_mutation/src/totals.ft
export pure func total(prices: List[Int]) Int {
  let mut sum = 0                 // reject: E-EFF-080
  for price in prices {
    sum = Int.saturatingAdd(sum, price)
  }
  return sum
}
```

Use a method that keeps the running value for you, such as `fold`. Or leave the lint off, if the loop reads better.

```yaml
# file: err_mutation_fold/project.yaml
schema: fortis.project/v1
name: err_mutation_fold
version: 1.0.0
exports: [totals]
dependencies:
  fortis: "1.0"
lint:
  enable: [no-local-mutation]
```

```fortis
// accept
// file: err_mutation_fold/src/totals.ft
export pure func total(prices: List[Int]) Int =>
  prices.fold(0, fn(sum, price) => Int.saturatingAdd(sum, price))

test "a fold has no mutable binding" {
  expect total(List.of(1, 2, 3)) == 6
}
```

*Read more:* [Fresh storage is not mutation](11-effects.md#fresh-storage-is-not-mutation),
[Collections in both styles](06-types.md#collections-in-both-styles), LR 11.2.
