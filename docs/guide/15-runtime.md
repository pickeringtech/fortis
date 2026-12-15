# The core runtime

<!-- covers: LR 15 -->
*Human mode. Agent mode: [Core runtime inventory, by rule](../agent/15-runtime.md). Source of truth: LR 15.*

Fortis is not only a compiler. A conforming implementation ships a small runtime with it, so that a program that
imports no kit at all can still start, run tasks, read files, print, fail cleanly and report what happened.
Kits add adapters and policy on top of these pieces; they never replace them (LR 15). This chapter walks through
the pieces: the executor, the task reporter, the authorities, the entry point, the standard modules and secrets.

## The executor

There is one cooperative executor per process. It runs the root task, which is `main` when `main` is `async`,
and every `scope` the program opens; beside it the core provides a parallel pool and a bounded blocking pool,
and the signalling for cancellation and deadlines (LR 15, LR 12.5).

```fortis
// accept
import fortis.host { Clock, Console }

async func pause(clock: Clock, console: Console) {
  console.print("sleeping")
  await clock.sleep(10ms)
  console.print("awake")
}

async func main(clock: Clock, console: Console) {
  await pause(clock, console)
  console.print("main done")
}
```

```output
sleeping
awake
main done
```

An `async` entry runs on the core cooperative executor as the root task, and its completion ends the process
(LR 4.6). A minimal synchronous program starts no executor it did not ask for.
[Cleanup, async and concurrency](12-async.md) covers scopes, launches and cancellation.

## The task reporter

Some output is not the program's: a failure that `report` writes, a failure raised during cleanup, a
`not_started` record for work cancelled before it began, and the frames that `capture` fills. All of it goes to
the *task reporter*, the sink of the diagnostic plane, which can never feed anything back into the program
(LR 15, LR 11.7).

By default the reporter writes reports, and each frame's schema identity, outcome class and duration, to
standard error. It never writes a captured field value: field values leave the process only through the
Telemetry kit's pipeline, after redaction, and without that kit they are kept in memory for the debugger and
then discarded (LR 15). While developing you can choose the plan `permit-all` by setting
`FORTIS_TELEMETRY=permit-all`, which puts every field on the record stream unchanged; it is an explicit choice,
like any plan (LR 15).

Every record is written as text on a terminal and as one JSON line otherwise, so a program run inside an agent
session is as easy to query as one run under an exporter (LR 4.6).

## Authorities and capabilities

Input and output need authority, and authority is a value. The core defines the marker interface `Authority` and
ten *capabilities*, which are process-wide authorities: `FileSystem`, `Network`, `Clock`, `Random`,
`Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess` and `RawSql` (LR 15, LR 11.6). The runtime
creates them once, at start, and supplies each one the entry `main` declares as a parameter (LR 4.6, LR 11.6).
From there they are passed, as ordinary parameters, to whatever needs them.

```fortis
// accept
import fortis.host { FileSystem, Path, Console, Network, Process, Clock, Random }

try func saveAndLoad(fs: FileSystem) String {
  let path = Path.parse("notes.txt") or fail
  fs.writeAll(path, "first line") or fail
  return fs.readText(path) or fail
}

try func main(fileSystem: FileSystem, console: Console, network: Network, process: Process, clock: Clock, random: Random) {
  let text = saveAndLoad(fileSystem) or fail
  console.print("read back: ${text}")
  let address = network.resolve("localhost") or fail
  console.print("localhost is ${address}")
  let status = process.run("true", List.of()) or fail
  console.print("true exits ${status}")
  let frozen = clock.frozen(Timestamp.epoch())
  console.print("a frozen clock reads ${frozen.now()}")
  let seeded = random.seeded(42)
  console.print("seeded draw: ${seeded.below(100)}")
}
```

```output
read back: first line
localhost is 127.0.0.1
true exits 0
a frozen clock reads 1970-01-01T00:00:00Z
seeded draw: 13
```

`saveAndLoad` can touch the file system because, and only because, it takes a `FileSystem`. A reader can see
from its signature everything it may reach; a function whose body reaches I/O through a capability without taking
an authority is rejected (`E-EFF-010`, LR 11.6), and so is a call to `Host.capabilities()`, the way older code
creates the capabilities in `main`, anywhere but `main`. `report` and the log statements are the exceptions: they
need the `io` effect but no capability, because they write only to the diagnostic plane (LR 11.6, LR 10.6,
LR 13).

```fortis
// reject: E-EFF-010
import fortis.host { Host }

func sneak() {
  let caps = Host.capabilities()     // reject: E-EFF-010
}

func main() {
  sneak()
}
```

The capability types and their core operations are part of the core runtime inventory (LR 15):

| Capability | Core operations |
|---|---|
| `FileSystem` | `readText`, `writeAll`, `readAll`, `open`, `create`, `subtree`, and the `File` that `open` and `create` return |
| `Network` | `resolve`, `allowHosts` |
| `Clock` | `now`, `frozen`, `sleep`, `elapsedSince` |
| `Random` | `below(bound: Int<1..>)`, `seeded` |
| `Environment` | `get` |
| `Process` | `run` |
| `Console` | `print` |
| `RawSql` | `execute` |
| `Supervisor`, `SecretAccess` | no operations of their own: they authorise `scope.detach` (LR 12.5) and `reveal` |

`fortis.host` also defines `Path`, built from text by `Path.parse`, which fails on invalid text (LR 15). Kits add
the remaining operations, attenuation helpers and the adapters behind them (LR 15).

*Per-activation authorities* are the other kind: `RequestContext`, `Identity`, `Db`, `Tx`, `TaskContext` and
`Mail`, each minted by its kit's adapter from a capability, for one unit of work, and handed to it as a parameter.
The core states only the rule; the kits define the types (LR 15, LR 11.6).

### The development adapters

The reference toolchain's adapters are built for development and tests, and each one's contract is written above
it in [`fortis.host`](../../library/fortis/host.ft): the file system is rooted in a fresh empty directory for each
run, which the run removes when it ends, or in the directory `FORTIS_DEV_ROOT` names (a path relative to where the
command runs), on every backend, so a program's input files live in a directory of their own, given with
`FORTIS_DEV_ROOT=data fortis run app`, and no file operation follows a symbolic link that another process swaps in
while it runs;
the network is offline except that `localhost` resolves, `Random` is a seeded
generator (`FORTIS_DEV_SEED`), `Process` only simulates `true` and `false`, and `RawSql` has no database. These
are the development adapters' behaviour, not rules of the language. The language's part is the pair of core
operations `Clock.frozen` and `Random.seeded` (LR 15); with them, the example above prints the same thing on
every run.

## The entry point

`main` comes in four forms: plain, `try`, `async` and `async try` (LR 4.6, LR 15). If a `try main` fails, the
runtime writes exactly one report of the failure to standard error and exits with status 1 (LR 4.6). Here the
development file system starts empty, so the file is not there:

```fortis
// accept (exit status 1)
import fortis.host { Path, Console, FileSystem }

try func main(console: Console, fileSystem: FileSystem) {
  console.print("reading config.txt")
  let path = Path.parse("config.txt") or fail
  let text = fileSystem.readText(path) or fail
  console.print(text)
}
```

```output
reading config.txt
```

The one report on standard error names the failure's code, `fs.not_found`, its payload (the path) and the
function it came from. There is no `or die`: a program that wants to stop on a failure propagates it to `main`
(LR 4.6).

## The standard modules

The core package `fortis` provides these modules; everything else under `fortis.…` belongs to a kit (LR 15,
LR 4.3). The [core library](library.md) lists every operation they export, with its contract. `String` and
`StringView` provide `lines`, `trim`, `split`, search, replacement, ASCII case mapping, `repeat` and
`String.join`, and parsing uses `as` (LR 6.6, LR 6.13). Lists support loops and functional callbacks, and the
prelude's collections are joined by `Deque` and `SortedSet`, by import (LR 6.7):

| Module | Provides |
|---|---|
| `fortis.prelude` | the core types, the optional and outcome operators, the built-in interfaces; imported into every module |
| `fortis.text` | `Builder`, `Scalar`, grapheme counts, `Text.words`, and Unicode case mapping and normalisation: `Text.upper`, `Text.lower`, `Text.nfc` and `Text.nfd` (LR 6.6) |
| `fortis.collections` | `sorted`, `Deque[T]` and `SortedSet[T]` (LR 6.7) |
| `fortis.numeric` | `abs`, `min` and `max` |
| `fortis.numeric.math` | mathematical functions over `Float`: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sinh`, `cosh`, `tanh`, `exp`, `ln`, `log2`, `log10`, `pow`, `hypot` and `cbrt` (LR 6.5) |
| `fortis.time` | `Duration` and `Timestamp` operations |
| `fortis.money` | `Money`: a `Decimal` amount with a run-time `Currency`; arithmetic fails on a currency mismatch |
| `fortis.host` | the capabilities, `Path`, `Secret[T]` and `reveal`, and `Host.capabilities()`, which older code calls in `main` |

`fortis.time` gives `Duration.days`, `hours`, `minutes`, `seconds` and `milliseconds`, which saturate at the
largest `Duration` (about 292 years) for a count too large to hold, the fallible
`Duration.add`, `sub` and `multiply`, comparison operators on `Duration`, and `Timestamp.epoch`, `add`, `after`
and `before`. A `Duration` displays in the largest unit that divides it exactly (LR 15):

```fortis
// accept
import fortis.host { Console }

try func main(console: Console) {
  let half = Duration.milliseconds(500)
  let total = Duration.add(half, Duration.seconds(1)) or fail
  console.print("${Duration.minutes(90)} ${total} ${half}")
  let later = Timestamp.add(Timestamp.epoch(), Duration.days(1)) or fail
  console.print("${Timestamp.after(later, Timestamp.epoch())}")
}
```

```output
90min 1500ms 500ms
true
```

`fortis.numeric.math` has the functions that science and finance need over `Float`: growth, distances, angles and
logarithms. Each is pure and total: outside its domain it gives NaN, as `Float.sqrt(-1.0)` does, and on overflow
an infinity, never a failure (LR 6.5, X-1171). Angles are radians, and the natural logarithm is `ln`, because
`log` names the logging statement (LR 13). Unlike `+` and `Float.sqrt`, these functions are not bit-exact across
backends: each result is within 4 units in the last place of the correctly rounded value, so two backends may
differ in the last few bits (X-1170). Round a result before you compare or print it:

```fortis
// accept
import fortis.host { Console }
import fortis.numeric.math { hypot, ln, pow }

try func main(console: Console) {
  let growth = Decimal.fromFloat(pow(1.05, 10.0), 6, HalfEven) or fail
  let distance = Decimal.fromFloat(hypot(3.0, 4.0), 6, HalfEven) or fail
  let years = Decimal.fromFloat(ln(2.0) / ln(1.05), 2, HalfEven) or fail
  console.print("ten years at 5% multiply by ${growth}")
  console.print("the diagonal of 3 by 4 is ${distance}")
  console.print("money doubles in ${years} years")
}
```

```output
ten years at 5% multiply by 1.628895
the diagonal of 3 by 4 is 5.000000
money doubles in 14.21 years
```

`Float32` versions and named constants such as `pi` are not provided: compute in `Float`, and write a constant as
a literal (LR 6.5).

## Secrets

`Environment.get` does not return a `String`: it returns a `Secret[String]?`, because environment variables are
where credentials live (LR 15). A `Secret[T]` has no codec, cannot be captured into an observation frame, and
displays as a per-process keyed fingerprint, never its value. Reading the value is `reveal(secret, cap)`, which
needs the `SecretAccess` capability, so every place a secret is opened is visible in a signature (LR 15).

```fortis
// accept
import fortis.host { reveal, Environment, SecretAccess, Console }

func main(environment: Environment, secretAccess: SecretAccess, console: Console) {
  let home = environment.get("HOME")
  if home != null {
    let value = reveal(home, secretAccess)
    console.print("HOME is set: ${value.byteCount() > 0}")
  }
}
```

```output
HOME is set: true
```

Declassifying, sanitising and authentication adapters belong to the Security kit (LR 15).
