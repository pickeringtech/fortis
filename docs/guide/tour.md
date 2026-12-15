# A tour of Fortis

<!-- covers: LR 1, LR 2 -->
*Human mode. Agent mode: [Overview, by rule](../agent/01-overview.md). Source of truth: LR 1 and LR 2.*


This chapter says what Fortis is for, gets the tools running, and then walks through one whole program, a small
to-do list, pointing to the chapter that explains each piece. You do not need to understand every line on first
reading; the point is to see how the pieces fit before the later chapters take them one at a time.

## What Fortis is for

Fortis is a general-purpose, statically checked, compiled language designed so that software written mostly by
AI agents can be read, reviewed and trusted by people (LR 1). Its reader is someone looking at one file, or one
diff, who needs to answer a handful of questions without running anything:

- who owns this value, and can this call change it?
- can this call fail, and who handles the failure?
- what effects does this function have: does it allocate, do I/O, read the clock?
- when is this observation recorded?

Each of those questions has a visible answer in the source (LR 1). The answer for a *local* decision is always on
the page: whether a value is copied, lent or moved, whether a failure is propagated or recovered, which effects a
function claims. Facts that live elsewhere, such as what an imported function ultimately does, come from the
imported function's signature, and the language guarantees that a signature can never claim less than its body
does (LR 1).

Fortis is library-first. A program is a set of packages, a package is a set of modules, and a module is one file
(LR 1). HTTP servers, databases, web interfaces and telemetry are ordinary libraries, grouped into **kits**, that
an application imports; nothing in the core language depends on them (LR 1).

## Six design choices

Everything else in the language follows from a few decisions (LR 1).

- **Explicit ownership.** When you assign or pass an existing value that owns resources, you write `copy`,
  `alias` or `move`; lending a value for writing is a visible `editable`, and a value that changes is declared
  `let mut`. Nothing is cloned or reference-counted behind your back. See [Ownership](07-ownership.md).
- **Three distinct answers.** An optional value (`T?`), a `Bool` and a fallible outcome (`Outcome[T]`) are three
  different types with three different operators (`??`, `||`, `or`). Nothing is "truthy". See
  [Types](06-types.md).
- **Linear failures.** The result of a call that can fail must be dealt with exactly once: propagated with
  `or fail`, replaced with `or recover`, handled with `catch` or `match`, or reported with `report`. Ignoring it
  does not compile. See [Outcomes and failures](10-outcomes.md).
- **A closed set of effects.** `pure`, `noalloc`, `async` and `try` are checked facts about a function, computed
  from a fixed set of eight effects; a named contract is a combination of them and nothing else. See
  [Effects and contracts](11-effects.md).
- **Lexical loans and synchronous cleanup.** A borrow lasts until the end of the block that holds it; `defer`
  runs when a block exits; asynchronous code has one place where it can be suspended or cancelled (`await`) and
  structured `scope`s that never leak a task. See [Cleanup, async and concurrency](12-async.md).
- **Three executions, one meaning.** The same checked program runs on the definitional interpreter, on a development
  VM, and as a native executable that a production backend emits as safe Rust; the VM and native code run the same
  checked intermediate representation, and all three must agree (LR 1). Every example in this guide runs on all three.

What Fortis leaves out is as deliberate: there is no runtime reflection, no inheritance, no macros, no
exceptions and no implicit conversions (LR 1). A reader can work out every binding's type, ownership and effects
from the file and the signatures it imports.

## Notation that earns its place

Fortis puts more words on the page than most languages, so every symbol has to justify itself. The rule is that a
symbol or keyword exists only if it changes what a reader may conclude about ownership, mutation, failure,
effects or timing (LR 1.1). `@` only ever applies an aspect; `?` only ever means "optional", never "propagate the
error"; `=` only assigns, and `==` compares; `=>` is an expression body and nothing else (LR 1.1).

Keywords that might look like ceremony each carry a decision you would otherwise have to infer from somewhere you
cannot see (LR 1.1):

| You read | It tells you |
|---|---|
| `let` / `let mut` | a new name / a name that will change |
| `copy`, `alias`, `move`, `editable` | how this place is used: duplicated, lent, given away, lent for writing |
| `owned`, `editable` on a parameter | what the callee may do with the argument |
| `try`, `pure`, `noalloc`, `async`, `recovers` | what the function may do |
| `or fail`, `or recover`, `catch` | what happens to a failure |
| `give` | this block produces a value |
| `export` | visible outside the module |

Silence has exactly one meaning in each position (LR 1.1). An argument with no marker is a read-only loan that
ends when the call returns, or, for an `async` call, when the future the call produces completes (LR 7.3); a
`for` loop over a place borrows it read-only for the loop; an assignment or `return` with no marker is a fresh
value or a trivially copyable one. So a line with no markers neither changes nor transfers anything, and keeps
no loan beyond the call or the future it is in.

Two costs are accepted on purpose (LR 1.1). Because `or` binds loosest, `(f() or fail).amount` needs its
parentheses, and the idiom is to put the failure decision on its own line: `let v = f() or fail`. And an `async`
call looks like any call: it builds a future, and the `await` that runs it is the visible point.

Finally, the formatter prints every inferred fact back in canonical form, so a formatted file shows the closure
kinds, loan modes and modifiers the checker used (LR 1.1). You will see that in the program below.

## Getting started

<!-- no-citation: how to build and run the tools -->

On Linux (x86-64 or ARM64) and on a Mac with Apple silicon, from v1.1.0, this installs Fortis into `~/.fortis` and prints the
line that puts it on your `PATH`:

```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
```

It needs Python 3.12 or later. `fortis build` also needs Rust and a C compiler, because it makes the executable with them, and
[E-INT-003](errors-tools.md#e-int-003-the-native-build-cannot-find-a-tool-lr-41) says which is missing (LR 4.1). No other
command needs them.

`fortis doctor` checks what you need, without the network, and prints one line for each check: `ok`, or the problem and the
command that fixes it. It looks at Python, at `fortisc`, at whether `fortis` and `fortisc` on your `PATH` are one install of
one version (and, for an install of the script, at `~/.fortis/bin` on your `PATH`), and at Rust and the C linker for
`fortis build`, which it asks as `fortis build` does, so that `RUSTUP_TOOLCHAIN` chooses the Rust. In a package's folder it
also reads `project.yaml`, and when `code` is on your `PATH` it says whether Visual Studio Code has the Fortis extension. It
exits with status 1 if there is a problem; `--format json` gives one record for each check.

`fortis completions bash`, `zsh` or `fish` prints a script that completes `fortis`'s commands, their flags and file names in
that shell. The install script puts one where bash and fish find it. For zsh, or in a checkout, add this line to your shell's
start-up file (`~/.zshrc`, after `compinit`; `~/.bashrc` with `bash` in place of `zsh`):

```sh
eval "$(fortis completions zsh)"
```

`fortis upgrade` installs the newest release, for an install made by the script: it downloads and checks it as the script
does, puts it beside the version that you have, and switches `fortis` and `fortisc` to it. The version that you had stays,
and the command prints how to go back to it. If anything fails, nothing changes. `fortis upgrade --check` only says whether
there is a newer release. In a checkout, `git pull` and `make` do the same.

You can also [build Fortis from its source](../../README.md#build-it-from-source), with Git, Python and Rust: run `make` once
in a clone of the repository. The command is then `bin/fortis`.

With either, use the `fortis` command:

| Command | What it does |
|---|---|
| `fortis new NAME`, with `--cli`, `--web`, `--data` or `--app` | start a package in a new folder: a program, a command-line program, a web service, one that keeps its data in SQLite, or a web app with pages and sign-in |
| `fortis doctor` | check what Fortis needs on this computer, and say how to fix what is missing |
| `fortis completions bash` (or `zsh`, `fish`) | the script that completes `fortis`'s commands and flags in that shell |
| `fortis upgrade` or `fortis upgrade --check` | install the newest release beside yours, or only say whether there is one |
| `fortis check FILE.ft` or `fortis check DIR` | every static check: syntax, names, types, ownership, obligations, effects, contracts |
| `fortis run FILE.ft [ARGS…]` | check, then run `main` on the definitional interpreter, passing `ARGS` to it |
| `fortis run --vm FILE.ft [ARGS…]` | the same on the development VM |
| `fortis test FILE.ft` | check, then run the module's tests |
| `fortis check --watch DIR`, and `test` and `run` | the same again each time you save a change, until Ctrl+C |
| `fortis build FILE.ft` | check, then compile to a native executable through safe Rust, written to `build/bin/NAME` in the package's folder (or beside the file), or where `--out APP` says |
| `fortis view PATH` | read Fortis source as the compiler sees it (`--decls`, `--symbol NAME`, `--query Q`) |
| `fortis fmt --check PATH` / `--write PATH` | the canonical layout |
| `fortis diff`, `review`, `trace`, `lsp`, `mcp` | review a change, trace a feature to its spec, and serve editors and agents ([Work at scale](scale.md)) |

A directory with a `project.yaml` is a package, and every command accepts it in place of a file. The production
compiler `fortisc`, which `fortis build`, `view` and `fmt` run for you, also runs programs on the development VM:
`fortis run --vm FILE.ft` runs `main` there, with only the program's own output on standard output and its
records on standard error, each when the program writes it, as `fortis run` does; `fortisc test FILE.ft` runs the tests there. (`fortisc vm FILE.ft`
prints the program's output lines joined by `|`, in the form the conformance tools compare.)

Whichever backend runs it, a program ends with its own exit status, the same on all three: 0 when `main` returns,
1 when a failure escapes `main`, 2 when the implementation stops it at a dynamic check that the static checks
should have excluded, and 3 when a defect ends it (LR 10.8). The commands' own statuses are the toolchain's: a
check that finds an error exits 1, and a command line the tool cannot read exits 2.

`fortis build --emit-only FILE.ft` (or a package) stops once the compiler has generated the crate: it writes the
generated Rust crate where a build would compile it (under `build/native-build/`), prints where it wrote it, and
builds nothing, so no rustc runs and no executable appears. Use it to read exactly what the lowering produced.
The program is checked as for a full build first, and a program the checker refuses emits no crate; each emitted
program exits 0 and prints one `emit` record (`program`, `crate`) when the output is a pipe.

**Save a file, and Fortis does it again.** Leave `fortis check --watch .` or `fortis test --watch .` open beside your
editor. Each time you save a change to a file that the command reads (the package's manifest, lockfile, sources and
tests, and those of the packages beside it that it depends on), it runs again and ends with one line: what changed,
whether it passed, and how long it took. Saving a file without changing it does nothing. `fortis check --watch DIR`
remembers what it has checked, so after its first round it is much faster than the command itself. Ctrl+C ends it, with
status 0. `--watch` needs Linux or macOS (X-1370).

`fortis run --watch .`, with `--vm` too, checks the new text first. While that has a fault, the program you had runs on.
Once it passes, the old program is asked to stop as a service is (SIGTERM), is ended if it has not stopped in three
seconds, and the new one starts from the beginning. What the old one held in memory is gone, so this is not hot reload,
which is planned for a later version. A program that ends by itself starts again at your next change, never before.
Words after `--` are its arguments each time, and its standard input is empty. Write `--watch` before the path: after
it, `--watch` is an argument of your program. Ctrl+C ends the program too (X-1370).

Every finding and every runtime report is a record: text when the output is a terminal, one JSON object per
line when it is a pipe, and `--format json` or `--format text` chooses explicitly.

### Hello, world

```fortis
// accept
import fortis.host { Console }

func main(console: Console, args: List[String]) {
  console.print("hello, world")
  console.print("${args.count()} arguments")
}
```

```output
hello, world
0 arguments
```

Save it as `hello.ft` and run `fortis run hello.ft`, or `fortis build hello.ft --out hello` and then `./hello`.
Words after the file are `main`'s arguments: `fortis run hello.ft one two` prints `2 arguments`. An argument that
looks like an option goes after `--`, which is not passed on: `fortis run hello.ft -- --help` (D-924). A program's
files are read through the `FileSystem` capability, from a fresh empty directory for each run unless
`FORTIS_DEV_ROOT` names one (relative to where you run the command); a built executable reads the same variable.
Keep a program's input files in a
directory of their own and run it as `FORTIS_DEV_ROOT=data fortis run app` ([The core runtime](15-runtime.md)).
On the development VM, words after `--` are the program's arguments: `fortis run --vm app -- orders.txt`.
While you iterate on tests, `fortisc test` on the development VM is much faster than the interpreter's
`fortis test` ([Tests](14-tests.md)).
Three things already show the language's character:

- `main` is an ordinary function in the entry module (`export` is implied there). Its parameters say what it
  needs, and the runtime supplies each one by its type: here the `Console` and the command-line arguments
  (LR 4.6). A `main` that needs neither is `func main() { … }`.
- Printing is input/output, and input/output needs authority: the `Console` is the capability that writes to
  standard output, and only `main` receives it from the runtime, once (LR 11.6). A function that wants to print
  must be given a `Console`; it cannot reach for one.
- `"${args.count()} arguments"` is string interpolation; the interpolated value must be displayable (LR 3.6).

### A package of your own

One file is enough to try something. For a program you mean to keep, start a package:

```sh
fortis new hello
cd hello
fortis test .
fortis run .
```

`fortis new` makes the folder `hello` and writes a small program with a test (`src/main.ft`), the module that holds
the errors it exports (`src/errors.ft`), its manifest (`project.yaml`), a README and an `AGENTS.md`, which tells an AI
agent how to read, check and test the code. With
`--cli` the program is a command-line program: `src/commands.ft` holds commands that read their arguments and print
(`fortis run . hello Ada`, `fortis run . sum 2 3`), a command that fails ends the program with exit status 1 and one
report, and tests run the commands as the command line would. With `--web` the program is a web service: two JSON
endpoints that check what they are sent, health and metrics, tests that send it real requests, and a Dockerfile.
[Build a web service](web-service.md) explains its parts. With `--data` it is the command-line program grown into a
web service that keeps notes in a SQLite database: the model `Note` (`src/notes.ft`), a migration
(`migrations/0001_notes_by_text.sql`), JSON endpoints that read and write through the model, `/ready` that answers
503 while the database cannot be reached, and tests that each open a database of their own. It runs a command it is
given, such as `hello Ada`, and otherwise serves. `FORTIS_DEV_ROOT=. fortis run .` serves it with the package's folder
as its file system, so it reads `migrations/` there and keeps `notes.db` from one run to the next
([Keep a service's data](data.md)). With `--app` it is that package with its JSON endpoints made a web app that the
server renders: pages (`src/pages.ft`), a `Form[T]` that comes back with a message at each field that is wrong, and
password sign-in with cookie sessions and CSRF (`src/service.ft`), with accounts keyed by email and tests that act as a
browser ([Build web apps](web-apps.md)). It signs its cookies with a key from `.env`, which its README shows how to
make. Each README says what to run next.

It makes a new folder or stops: it never changes a file that exists, and it needs no network. The name is the
package's, so it follows the manifest's rule (LR 3.3): `my_app`, not `my-app`. It is also one that an import can write,
so it does not begin with a [keyword](appendix-a-keywords.md) (`test`) or `fortis.`. A name that cannot be used gives an
`E-NAM-001` record with the nearest one that can, and exit status 1.

A package that `--cli` started grows into the others, and one that `--data` started into the web app. Run
`fortis new --upgrade --data` in its folder, or `fortis new PATH --upgrade --data` from elsewhere, and it gains the
database and the JSON service; `--upgrade --app` then makes it the web app, or does both at once. It writes only what
that starter adds or changes, so the package is then the starter `fortis new` writes, byte for byte, with your own
files beside it. A module that the starters hold alike, such as `src/commands.ft`, stays as you wrote it. A file that
the layer changes (`src/main.ft`, the README, `AGENTS.md`, and for `--app` the service and its tests) is written only
while it is as `fortis new` wrote it: if you have changed one, nothing is written, and the command lists the files in
the way. `src/errors.ft`, where a package keeps the errors it exports, is the exception: once you have added your
errors to it, it is kept, and each error the layer adds that it lacks (the database's, for `--data`) is added at its
end. An error of yours with the name of one of the layer's, declared otherwise, stops the command, which names it.
Running it again changes nothing. (`fortis upgrade` is another command: it updates Fortis itself.)

## A whole program

Here is a complete module: a tiny to-do list with an identifier type, a state enum, a declared failure, an
interface, a mixin, a class, a closure, a deferred block, a fallible constructor and a test. It is the guide's
counterpart of the invoicing module in LR 2, written to run on its own.


```fortis
// accept
import fortis.host { Console }

// A nominal identifier: an Int that is never confused with any other Int.
export type TodoId = Int<1..>

// A closed set of states, two of them with payloads.
export enum Status derive Equatable {
  Open
  Done(by: String)
  Dropped(reason: String)
}

// A failure kind with a stable code and a typed payload.
export error EmptyTitle {
  code: "todo.empty_title"
  payload { id: TodoId }
  message: "to-do ${id} has an empty title"
}

// Anything that can describe itself in one line.
export interface Describable {
  pure func describe(self) String
}

// A mixin adds methods on top of methods the class provides.
export mixin Labelled {
  requires pure func title(self) String
  export pure func label(self) String => "[${self.title()}]"
}

export class Todo implements Describable with Labelled {
  export id: TodoId
  name: String
  status: Status

  export pure try func create(id: TodoId, name: owned String) Todo {
    if name.byteCount() == 0 {
      fail EmptyTitle(id: id)
    }
    return Todo(id, name: move name, status: Open)
  }

  export pure func title(self) String => copy self.name

  export pure func finish(editable self, by: StringView) {
    self.status = Done(by: by as String)
  }

  export pure func isOpen(self) Bool => self.status == Open

  export pure func describe(self) String {
    let phase = match self.status {
      Open => "open"
      Done(by: who) => "done by ${who}"
      Dropped(reason: why) => "dropped: ${why}"
    }
    return "${self.id} ${self.label()} ${phase}"
  }
}

export pure func countOpen(todos: List[Todo]) Int {
  let open = pure noalloc fn(t: Todo) Bool => t.isOpen()
  return todos.countWhere(open)
}

func show(console: Console, todos: List[Todo]) {
  defer {
    console.print("${countOpen(todos)} open")
  }
  for t in todos {
    console.print(t.describe())
  }
}

try func main(console: Console) {
  let mut first = Todo.create(id: TodoId(1), name: "write the guide") or fail
  let second = Todo.create(id: TodoId(2), name: "check the examples") or fail
  first.finish("ada")
  let todos = [move first, move second]
  show(console, todos)
  let fallback = Todo.create(id: TodoId(3), name: "") catch e {
    report e
    recover Todo.create(id: TodoId(3), name: "untitled") or fail
  }
  console.print(fallback.describe())
}

test "a new to-do is open" {
  let t = Todo.create(id: TodoId(9), name: "x")
  expect t.isOpen()
}
```

```output
1 [write the guide] done by ada
2 [check the examples] open
1 open
3 [untitled] open
```

The `report e` line also writes one failure record, with the code `todo.empty_title` and the payload `id: 3`, to
standard error; it is not part of the program's output (LR 10.6). Now the pieces, top to bottom.

**Imports.** `import fortis.host { Console }` binds a name from the standard module `fortis.host`. The
prelude (`Int`, `String`, `List`, `Bool`, …) needs no import (LR 4.3). See [Modules and packages](04-modules.md).

**A newtype.** `type TodoId = Int<1..>` declares a new nominal type whose values are integers of at least 1. A
`TodoId` never mixes with any other `Int`-based type. `TodoId(value)` takes a value proved in range,
such as `TodoId(1)`; `n as TodoId or fail` checks an unproved value at run time. The retired
`TodoId.validate(n)` remains accepted and the formatter rewrites it (LR 6.9, LR 6.13). See [Types](06-types.md).

**An enum with payloads.** `Status` has three variants, two of which carry data. `derive Equatable` generates `==`
for it (LR 6.10). A `match` over a `Status` must handle every variant, so adding a fourth variant later makes the
checker point at every `match` that needs updating (LR 9.7, LR 9.8). See
[Classes, interfaces, mixins and enums](09-classes.md).

**A declared failure.** `error EmptyTitle` defines a failure kind with a stable code, a typed payload and a message
template; `fail EmptyTitle(id: id)` creates one (LR 10.3). See [Outcomes and failures](10-outcomes.md).

**An interface and a mixin.** `Describable` declares a method a class promises to provide. `Labelled` provides a
method, `label`, on top of a method it requires the class to have, `title`; a mixin adds no fields and sees only
the class's exported members, so it never reads a private field (LR 9.5, LR 9.6).

**A class.** `Todo` has an exported `id` and two private fields. Its methods show the three receiver forms you will
meet everywhere: `self` borrows read-only, `editable self` borrows for writing, and `owned self` takes the value.
`first.finish("ada")` changes `first`, and its declaration, `let mut first`, already says that it will, so the call
needs no marker (LR 7.5, LR 9.3). Older code writes `editable first.finish("ada")`; `fortis fmt` rewrites it. The
generated constructor `Todo(id: …, name: …, status: …)` is usable only where every field is visible, which is
why other modules must go through `Todo.create` (LR 9.2). In `Todo(id, name: move name, status: Open)`, the bare
`id` stands for `id: id` (LR 9.2), and `Open` needs no `Status.` in front, because the field's type says which enum
it is (LR 9.7).

**A fallible constructor.** `pure try func create(…) Todo` may fail; its callers receive an outcome that they must
consume. `name: owned String` says the function takes ownership of the string, so it can store it with
`move name` (LR 7.6). `copy self.name` in `title` duplicates a string that `self` only lends (LR 7.6).

**A closure.** `pure noalloc fn(t: Todo) Bool => t.isOpen()` is a lambda with no captures. You may write it as
`fn(t: Todo) Bool => t.isOpen()`, or `fn(t) => t.isOpen()`, where `countWhere`'s parameter type gives the parameter
and the result; the checker infers `pure noalloc`, and `countWhere` accepts it because it is pure (LR 8.2, LR 6.7).
The formatter does not print the inferred claims back, because the parameter type already states them. See
[Functions and closures](08-functions.md).

**Effects and authority.** `countOpen` is `pure`: it does no I/O and changes nothing outside itself. `show` prints,
so it takes a `Console` parameter; that is how a reader knows, from the signature alone, that it does I/O
(LR 11.6). `main` has the `Console` because it declares it as a parameter (LR 4.6). See [Effects and contracts](11-effects.md).

**A deferred block.** The `defer` in `show` runs when the function's body exits, after the loop, by whatever route
it leaves (LR 12.1). See [Cleanup, async and concurrency](12-async.md).

**Failures, handled three ways.** In `main`, `Todo.create(…) or fail` propagates a failure to `main`'s caller,
which for a `try main` means one report and exit status 1 (LR 4.6). The `catch e { … }` block handles the empty
title: it reports the failure and recovers with a replacement value (LR 10.4). Nothing can be ignored: deleting
the `or fail` would leave an outcome unconsumed, which does not compile (LR 10.1).

**Ownership at the call site.** `[move first, move second]` (a list literal, the call `List.of(move first, move second)`
written shorter) moves both values into the list; after that,
`first` and `second` cannot be used (LR 7.4). `show(console, todos)` passes both arguments with no marker,
which means read-only loans that end when `show` returns (LR 7.5).

**A test.** `test "…" { … }` is a declaration like any other. In its body a failing call fails the test, so
`Todo.create(…)` needs no `or fail` there, and `expect` records a check (LR 14). `fortis test` runs it. See
[Tests](14-tests.md).

## Where to go next

<!-- no-citation: a reading list -->

Read the chapters in order, starting with [Lexical structure](03-lexical.md); each follows one section of the LR.
Some everyday words are keywords and cannot name a variable, a parameter or a field: `before`, `after`, `from`,
`once`, `owned`, `error`, `record`, `test`, `cases`, `view`, `model` and `action` among them, all
listed in [Keywords](appendix-a-keywords.md) (LR 3.4). The [core library](library.md) lists every
operation of the standard modules, generated from their declarations.
If you already know Rust, TypeScript or Python, the notes for readers coming from [Rust](from-rust.md),
[TypeScript](from-typescript.md) and [Python](from-python.md) map what you know onto Fortis. The
[agent mode](../agent/README.md) states the same rules densely, by rule ID.
