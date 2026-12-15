# Modules and packages

<!-- covers: LR 4 -->
*Human mode. Agent mode: [Modules and packages, by rule](../agent/04-modules.md). Source of truth: LR 4.*


A Fortis program is a set of packages; a package is a set of modules; a module is one file (LR 1). This chapter
covers how those three fit together: the manifest that names a package, how a file's path becomes its module's
name, how imports find things, who can see what, and where a program starts.

## Packages and their manifest

A **package** is the unit of distribution, versioning and visibility: a directory holding a manifest,
`project.yaml`, an optional lockfile and a `src/` directory (LR 4.1). The manifest names the package, its version, its
dependencies, which of its modules other packages may import (`exports:`) and, for an application, the module
where it starts (`entry:`):

```yaml
# file: guide.billing/project.yaml
schema: fortis.project/v1
name: guide.billing
version: 1.4.0
exports: [invoices]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.billing/src/invoices.ft
export pure func due() Int => 700

test "invoice amount" {
  expect due() == 700
}
```

A manifest names each key once, and each dependency once. Each key has one shape: `name`, `version` and `entry`
are one value, `exports` is a `[...]` list, and `dependencies` is a section of `NAME: VERSION` lines. A manifest
that repeats a key, or writes one in another shape (`dependencies: [lib]`), is refused with `E-NAM-001` at that
line (LR 4.1).

Packages are nominal: two versions of one package in the same build are two different packages, and their types
never interchange (LR 4.1). Dependencies name exact versions. Resolution looks in the root package's parent for `<name>@<version>` first,
then `<name>`; the directory's manifest must name that exact package and version. For example, put
`guide.units/` (or `guide.units@2.1.0/`) beside `guide.convert/` in the example below. Nothing is downloaded.
Version ranges wait for the registry in v1.4 (LR 4.1, X-1077).

Standard kits remain modules of `fortis`: declare `fortis: "1.0"` and import `fortis.data` or `fortis.http`.
A standard dependency must belong to `library/fortis/compatibility.yaml` at its listed version (`E-NAM-031`, LR 4.1).

The optional lockfile, `fortis.lock`, written by `fortis lock`, pins everything a build depends on: the root package, the
digests of the compiler, standard library and Rust toolchain, and the identity and content digest of every
package the manifests reach. When a package has a lockfile, resolution uses only it and fetches nothing. A
dependency the lockfile does not pin, a pin nothing uses, or an unreadable lockfile is `E-NAM-020`; a digest that
differs from the pinned one is `E-NAM-021` (LR 4.1).

The toolchain's own pins are held within a compatibility set. When the lockfile's standard-library pin names set
1.x (`stdlib: fortis 1.0 sha256:…`), a compiler or standard-library digest that differs is an `E-NAM-021` *warning*
on `check`, `run` and `test`: a package locked by an earlier toolchain of the set, a v0.x one included, keeps
checking, and the warning says to run `fortis lock`. `fortis lock --check` and a release build (`fortis build`) still
refuse it, so a reproducible build names the toolchain that made it (LR 4.1, 4.8).

The Rust that the lockfile pins is the one that `fortis build` runs: your default one. From v1.1.0 a `rust-toolchain.toml` in
your project has no effect on either command, nor has a `.cargo/config.toml`, because such a file can name a program to run and a
project that you have just cloned must not run one (LR 4.1). To choose another Rust, set rustup's own variable for both
commands, `RUSTUP_TOOLCHAIN=1.100.1 fortis lock`, and the same for `fortis build`. If you had such a file, run `fortis lock` once.

Both `fortis lock [DIR] [--check] [--search DIR]` and `fortisc lock` write the same file. `DIR` defaults to the current directory; dependencies are found at exact versions in sibling directories, or in `--search DIR`. Add `--check` to verify without writing. The reference command reads the built production compiler to compute its compiler pin.

After changing a dependency, review its source and manifest before refreshing the lock. The corrections are:

| Code | Correction |
|---|---|
| `E-NAM-020` | Restore a readable lockfile with exactly the dependencies the manifests reach, or run `fortis lock DIR` after reviewing the manifest change (LR 4.1). |
| `E-NAM-021` | Restore the pinned package or toolchain, or review the changed bytes and run `fortis lock DIR` to pin them (LR 4.1). A warning at the compiler or standard-library pin asks only for `fortis lock DIR`, before a release build. |
| `E-NAM-031` | Use the compatibility set's package name and exact version; standard kits normally need only `fortis: "1.0"` (LR 4.1). |

```sh
fortis lock guide.convert
fortis lock guide.convert --check
fortisc lock guide.convert --check
```

A few more checks guard the edges of a build (LR 4.1):

| Code | When | LR |
|---|---|---|
| `E-NAM-030` | `fortis check --target T` or `fortis build --target T` finds an import of a standard module the target's feature set lacks | LR 4.1 |
| `E-NAM-031` | a dependency names a standard package outside the compatibility set, or at another version | LR 4.1 |
| `E-NAM-032` | a native build meets a package that ships a Cargo build script | LR 4.1 |
| `E-LIM-003`, `E-LIM-004`, `E-LIM-005` | a manifest over 1 MiB or 10,000 lines, a lockfile over 8 MiB or 100,000 lines, or JSON the toolchain reads over 256 MiB or nested more than 128 deep | LR 4.1 |
| `E-INT-001`, `E-INT-002`, `E-INT-003` | the toolchain itself failed: a checker defect (its record names a minimised reproduction), generated Rust that does not compile, or a native tool that is missing or fails | LR 4.1 |
| `E-INT-004` | a warning from `fortis check` and the native build: native code runs a pool launch's work on the scheduler's thread, not on the pool's threads, and the record says why | LR 4.1, LR 12.5 |

None of these is a crash: a failure inside the toolchain is always a record (LR 4.1).

### Specs and features

A manifest may also name the package's specifications and its features, for feature tracing. `specs:` names
the directories that hold its Markdown specs, and `features:` has one line per feature, naming its spec file and
the module prefixes that implement it. `fortis check` reads only the shape of these two keys and refuses a
malformed one with `E-NAM-001`; the specs themselves, and the `implements` and `verifies` lines that link code
and tests to their items, are read by `fortis trace`. [Work at scale](scale.md#trace-features-to-their-specs)
shows them in use (LR 4.1).

### Lint settings

A team can record its lint policy once, in the manifest's `lint:` section, instead of on every command
(Platform 9.1, R27). Here `level: strict` turns an unused import into an error, and `enable` switches on the
opt-in `no-local-mutation` lint, which warns about `let mut`:

```yaml
# file: guide.tidy/project.yaml
schema: fortis.project/v1
name: guide.tidy
version: 1.0.0
exports: [count]
dependencies:
  fortis: "1.0"
lint:
  level: strict
  enable: [no-local-mutation]
```

```fortis
// reject: E-NAM-007
// file: guide.tidy/src/count.ft
import fortis.host { Clock }   // reject: E-NAM-007

export pure func size(values: List[Int]) Int => values.count()
```

`fortis check guide.tidy` reports `error E-NAM-007` for the unused import `Clock`, and the check fails (LR 4.3).
Without the `lint:` section, or with `--lint-level baseline`, the same record is a warning. What the settings do:

- `level` is `baseline` (the default) or `strict`. `enable` lists opt-in lints; v0.2 has one,
  `no-local-mutation`. An unknown key or lint name, or a value of the wrong type, refuses the manifest with
  `E-NAM-001`, naming the setting (Platform 9.1).
- `check`, `test`, `run` and `build`, in both `fortis` and `fortisc`, and the editor use the settings for every
  module of the package, including its `tests/`. Each dependency keeps its own settings. There are no
  per-module settings in v0.2 (X-826).
- A flag overrides the file for one run and leaves it unchanged: `--lint-level baseline` replaces the level, and
  `--lint NAME` replaces the whole `enable` list (X-825).
- The editor reads the settings when it opens the package; reopen the package after you change them.

## Modules

A **module** is one source file under `src/`. Its name is its path relative to `src/`, with `/` replaced by `.`
and the extension dropped: `src/orders.ft` is `orders` and `src/pricing/tax.ft` is `pricing.tax`. A directory is
not itself a module, and a module has no header line declaring its name (LR 4.2). Other packages import it as the
package name followed by the module path: `guide.shop.pricing.tax`.

A package may also have a `tests/` folder beside `src/`. Its files are test-only modules: `tests/price.ft` in
`guide.shop` is `guide.shop.tests.price`. They are checked, formatted and tested with the package and left out of
every build. [Testing](14-tests.md#tests-in-their-own-files) shows how to write them (LR 4.2).

A module contains only declarations and `const` bindings whose initialisers are compile-time constants (LR 4.2).
There is no module initialisation code, so importing a module never runs anything, and the order in which modules
load can never change what a program does. A statement at the top level is therefore a syntax error:

```fortis
// reject: E-SYN-000
func main() {
}

let counter = 0                 // reject: E-SYN-000
```

## A package, file by file

Here is a small application package, `guide.shop`, with three modules, `app`, `orders` and `pricing.tax`,
named by their paths under `src/` (LR 4.2). Each block is one file:

```yaml
# file: guide.shop/project.yaml
schema: fortis.project/v1
name: guide.shop
version: 1.0.0
entry: app
exports: [orders]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.shop/src/pricing/tax.ft
// Tax at 20%, in whole pennies, rounded down.
export pure func withTax(pennies: Int<0..100000>) Int => pennies + pennies / 5
```

```fortis
// accept
// file: guide.shop/src/orders.ft
import guide.shop.pricing.tax { withTax }

// An order line. Every field is exported, so other modules may build one.
export class Line {
  export item: String
  export pennies: Int<0..100000>
}

export pure func total(lines: List[Line]) Int {
  let mut sum = 0
  for line in lines {
    sum = Int.saturatingAdd(sum, withTax(line.pennies))
  }
  return sum
}
```

```fortis
// accept
// file: guide.shop/src/app.ft
import fortis.host { Console }
import guide.shop.orders { Line, total }
import guide.shop.pricing.tax as tax

func main(console: Console) {
  let lines = List.of(Line(item: "tea", pennies: 250), Line(item: "cake", pennies: 300))
  console.print("total ${total(lines)} pennies")
  console.print("one cake ${tax.withTax(300)}")
}
```

```output
total 660 pennies
one cake 360
```

Run it with `fortis run guide.shop` (the package's directory), or build it with `fortis build guide.shop`.

The production checker, `fortisc check guide.shop`, checks a package's modules at the same time, on up to eight
threads: never more than the cores it may use, nor than the number in the environment variable `FORTIS_JOBS` when
you set one. Its records, their order and its exit status are exactly those of checking the modules one after
another, which `FORTIS_JOBS=1` does. `fortisc test` and `fortisc build` check a package the same way; the daemon
(`fortisc daemon`) and `fortis check` use one thread. A package whose modules hand each other something while they
are checked, a lambda that a closure field of another module's class holds (LR 8.4) or an exported mixin that
another module applies, is checked one module after another.

## Imports

An `import` names a module by its full path, and imports appear only at the top of a module, before any
declaration (LR 4.3). There are three forms:

| Form | Binds |
|---|---|
| `import guide.shop.orders` | the alias `orders`; members are used as `orders.total(…)` |
| `import guide.shop.pricing.tax as tax` | the alias `tax` |
| `import guide.shop.orders { Line, total }` | the listed members, directly, and nothing else |

The path is split into a package and a module by the manifest: the longest prefix that names the current package
or one of its declared dependencies is the package, and the rest is the module path (LR 4.3). That is why the
modules of `guide.shop` import each other as `guide.shop.orders` and not as `orders`: a bare `orders` names no
package. Inside a package, any module may import any of its siblings (LR 4.3), unless its checked architecture restricts the dependency (LR 4.7).

The standard package is `fortis`. Its module `fortis.prelude` is imported into every module automatically and
provides the core types (`Int`, `String`, `List`, `Map`, `Outcome`, …) and the built-in interfaces; every other
standard module (`fortis.text`, `fortis.collections`, `fortis.numeric`, `fortis.time`, `fortis.money`,
`fortis.host`) needs an import (LR 4.3).

An import after a declaration is a syntax error (LR 4.3):

```fortis
// reject: E-SYN-000
import fortis.host { Host }

func main() {
}

import fortis.text                // reject: E-SYN-000
```

A name imported into a module must not collide with a declaration of that module (LR 4.3). The LR names no
code for this yet, so read the record's message (X-152).

Importing the same name twice is an error. Each unused explicit import binding receives E-NAM-007: a warning
at the baseline lint level and an error under `--lint-level strict`. Both checkers count resolved uses in types,
expressions, contracts and interpolation, without confusing unrelated names (LR 4.3, X-809).

### A package's root module

A package may name a **root module** in its manifest (`root: core`); an import of the bare package name then
denotes that module (LR 4.3). Here `guide.units` is a library whose root module is `core`, and `guide.convert`
depends on it:

```yaml
# file: guide.units/project.yaml
schema: fortis.project/v1
name: guide.units
version: 2.1.0
root: core
exports: [core]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.units/src/core.ft
export pure func metres(feet: Int<0..10000>) Int => feet * 3048 / 10000

test "ten feet is three metres, rounded down" {
  expect metres(10) == 3
}
```

```yaml
# file: guide.convert/project.yaml
schema: fortis.project/v1
name: guide.convert
version: 1.0.0
entry: main
exports: []
dependencies:
  fortis: "1.0"
  guide.units: "2.1.0"
```

```fortis
// accept
// file: guide.convert/src/main.ft
import fortis.host { Console }
import guide.units { metres }

func main(console: Console) {
  console.print("100 feet is ${metres(100)} metres")
}
```

```output
100 feet is 30 metres
```

Without a root module, an import of the bare package name is an error, and a set of dependencies whose names
could split an import path two ways is rejected as a whole (`E-NAM-010`, LR 4.3).

## Visibility

There is one visibility modifier, `export` (LR 4.4). A declaration without it is private to its module. An
exported declaration is visible to every module that imports its module, but whether it is visible *outside the
package* is decided by the manifest: only the modules listed in `exports:` can be imported by another package, so
an `export` in an unlisted module reaches its siblings only (LR 4.3, LR 4.4).

In `guide.shop` above, `orders` is listed and `pricing.tax` is not, so another package may import `orders` but
not `pricing.tax`; the import is refused, with a record naming the modules that are exported. The LR names no
code for this refusal yet (LR 4.3, X-152).

Members follow the same rule. Fields, methods and associated functions of a class are private unless marked
`export`, and using a declaration or member that is not visible is `E-NAM-004`, reported where it is used
(LR 4.4). A package that another package depends on is a library: it has no `entry` and no `main`. Only the root program's entry `main` creates the capabilities, and a library's functions receive them as parameters (LR 11.6). Here a small library, `guide.menu`, keeps `discountCode` private:

```yaml
# file: guide.menu/project.yaml
schema: fortis.project/v1
name: guide.menu
version: 1.0.0
exports: [dishes]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.menu/src/dishes.ft
export pure func teaPennies() Int => 250

pure func discountCode() StringView from static => "SPRING"

test "tea costs 250 pennies" {
  expect teaPennies() == 250
}
```

An application that depends on it cannot reach the private member:

```yaml
# file: guide.till/project.yaml
schema: fortis.project/v1
name: guide.till
version: 1.0.0
entry: main
exports: []
dependencies:
  fortis: "1.0"
  guide.menu: "1.0.0"
```

```fortis
// reject: E-NAM-004
// file: guide.till/src/main.ft
import fortis.host { Console }
import guide.menu.dishes

func main(console: Console) {
  console.print(dishes.discountCode())        // reject: E-NAM-004
}
```

An exported signature may name only exported types. An exported function returning a private class would hand
callers a value whose type they cannot name, so it is rejected with `E-TYP-030` (LR 4.4):

```fortis
// reject: E-TYP-030
class Hidden {
  export n: Int
}

export pure func make() Hidden => Hidden(n: 1)    // reject: E-TYP-030

func main() {
}
```

Two more visibility rules shape how classes are used across modules (LR 4.4). An exported field can be read
through any loan and written through an `editable` one. And a class's generated constructor,
`Line(item: …, pennies: …)`, is available only where every field is visible, which is how a class with private
fields forces every other module through its own associated functions (LR 4.4, LR 9.2).

## Names and resolution

Each module has one namespace: its declarations, its imported aliases and its imported members. A name resolves to
the innermost enclosing block that declares it, then to the module (LR 4.5). Qualified names take four forms:
`module.member`, `Type.associated`, `Enum.Variant` and `value.field` or `value.method(…)`. There is no `::`.

Two rules keep a name's meaning obvious at every use (LR 4.5). A `let` that would shadow a visible binding is
`E-NAM-003` (see [Statements and expressions](05-statements.md)). And a field is always reached through a
receiver, `self.lines` or `order.lines`; inside a method, a bare field name is not in scope.

A type's identity is its name, its declaring package and version, and its declaring module (LR 4.1). Two modules
may each declare a `Point`, and they are two different types, even with identical fields. Passing one where the
other is expected is a type mismatch, `E-TYP-040` (LR 6.1), and the record names both modules. Here is a library
whose two modules each declare a `Point`, and a test that uses both correctly:

```yaml
# file: guide.geo/project.yaml
schema: fortis.project/v1
name: guide.geo
version: 1.0.0
exports: [flat, screen]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.geo/src/flat.ft
export trivial class Point {
  export x: Int
  export y: Int
}
```

```fortis
// accept
// file: guide.geo/src/screen.ft
export trivial class Point {
  export x: Int
  export y: Int
}

export pure func column(p: Point) Int => p.x
```

```fortis
// accept
// file: guide.geo/src/both.ft
import guide.geo.flat
import guide.geo.screen

test "each module's Point is its own type" {
  let onScreen = screen.Point(x: 3, y: 4)
  let onPaper = flat.Point(x: 1, y: 2)
  expect screen.column(onScreen) == 3
  expect onPaper.x == 1
}
```

A module that passes a `flat.Point` where a `screen.Point` is expected is rejected, here in an application that
uses the library:

```yaml
# file: guide.geomix/project.yaml
schema: fortis.project/v1
name: guide.geomix
version: 1.0.0
entry: app
exports: []
dependencies:
  fortis: "1.0"
  guide.geo: "1.0.0"
```

```fortis
// reject: E-TYP-040
// file: guide.geomix/src/app.ft
import guide.geo.flat
import guide.geo.screen

func main() {
  let onPaper = flat.Point(x: 1, y: 2)
  discard screen.column(onPaper)        // reject: E-TYP-040
}
```

This is what lets two versions of one package, or two packages that happen to use the same names, live in one
program: each version's functions and types run where they are named (LR 4.1, LR 4.4).

## The entry point

An application names its entry module in the manifest (`entry: app`), and that module declares a function called
`main` with one of four heads (LR 4.6):

| Head | Use it when `main` |
|---|---|
| `func main(…)` | cannot fail and does not suspend |
| `try func main(…)` | may fail |
| `async func main(…)` | awaits asynchronous work |
| `async try func main(…)` | both |

`main` asks for what it needs as parameters, and the runtime supplies each one by its type: `List[String]` gets the
command-line arguments, and each capability type of `fortis.host` (`Console`, `FileSystem`, `Clock` and the rest)
gets that capability. Names and order are yours, each type appears once, and a `main` that needs nothing takes no
parameters. `export` is implied on the entry `main` (LR 4.6):

```fortis
// accept
import fortis.host { Console, FileSystem, Path }

try func main(console: Console, files: FileSystem, args: List[String]) {
  let path = Path.parse("note.txt") or fail
  files.writeAll(path, "${args.count()} arguments") or fail
  console.print(files.readText(path) or fail)
}
```

```output
0 arguments
```

A parameter of any other type is rejected (`E-NAM-005`), and so is a second parameter of a type already taken
(`E-NAM-006`, LR 4.6). `main` owns the capabilities it receives: it lends them to the functions it calls, and it
may move one, for example into a `Shared` that several owners hold (LR 4.6, LR 7.8). Older code writes
`export func main(args: List[String]) Void` and creates its capabilities with `Host.capabilities()` in the body;
that form is still accepted, and `fortis fmt` rewrites it to this one.

Any of the four may also carry `recovers`, written like any function whose summary has that effect: a `main` that
reaches a function that recovers a failure writes `try recovers func main`. This works in a package
as well as a single file (LR 4.6, LR 11.2).

`main` gets I/O authority through its capability parameters, and no other function receives capabilities from
the runtime or creates them, which is why every function that does I/O through a capability must be handed one;
`report` and the log statements are the `io` operations that need none (LR 4.6, LR 11.6, LR 10.6, LR 13). A
package whose entry module has no `main` with one of these heads is rejected (LR 4.6); the LR names no code for
that yet (X-152).

If a `try main` fails, the runtime writes exactly one report of the failure to standard error and the process
exits with status 1 (LR 4.6). Nothing else is needed, and there is no `or die`:

```fortis
// accept (exit status 1)
import fortis.host { Path, Console, FileSystem }

try func main(console: Console, fileSystem: FileSystem) {
  console.print("reading settings")
  let path = Path.parse("settings.txt") or fail
  let text = fileSystem.readText(path) or fail
  console.print(text)
}
```

```output
reading settings
```

The file does not exist, so `readText` fails with `fs.not_found`, `or fail` passes the failure to `main`'s caller,
and the runtime reports it once: as text on a terminal, and as one JSON record on a pipe (LR 4.6). The report is a
record like every other finding.

An `async main` runs on the core cooperative executor as the root task, and the process ends when it completes
(LR 4.6):

```fortis
// accept
import fortis.host { Clock, Console }

async func greet(console: Console, clock: Clock) {
  await clock.sleep(10ms)
  console.print("after a short sleep")
}

async func main(console: Console, clock: Clock) {
  console.print("starting")
  await greet(console, clock)
}
```

```output
starting
after a short sleep
```

[Cleanup, async and concurrency](12-async.md) explains `async` and `await`.


## Checked architecture

The optional `architecture:` block selects `hexagonal` (LR 4.7). Its three lists hold **fully qualified
module-name prefixes**, including a whole dependency such as `pricing`. Every source module of this package
belongs to exactly one layer, except the entry module, which is the root. Without the block, ordinary package
checking is unchanged.

The three rules are inward imports (`E-ARC-001`), platform kits at the edge (`E-ARC-002`), and no authority
inside (`E-ARC-003`, LR 4.7). Each pair below is a complete package: the first is rejected, the second runs its test.

### Dependencies point inward: E-ARC-001 (LR 4.7)

A domain module imports no application, adapter or root module. An application module imports no adapter or
root module. Put shared types and rules in the domain, and let the application import them.

```yaml
# file: guide.arc.outward/project.yaml
schema: fortis.project/v1
name: guide.arc.outward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [guide.arc.outward.domain]
  application: [guide.arc.outward.application]
  adapters: []
```

```fortis
// reject: E-ARC-001
// file: guide.arc.outward/src/domain.ft
import guide.arc.outward.application { price } // reject: E-ARC-001
export pure func total() Int => price()
```

```fortis
// reject: E-ARC-001
// file: guide.arc.outward/src/application.ft
export pure func price() Int => 7
```

```yaml
# file: guide.arc.inward/project.yaml
schema: fortis.project/v1
name: guide.arc.inward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [guide.arc.inward.domain]
  application: [guide.arc.inward.application]
  adapters: []
```

```fortis
// accept
// file: guide.arc.inward/src/domain.ft
export pure func price() Int => 7
```

```fortis
// accept
// file: guide.arc.inward/src/application.ft
import guide.arc.inward.domain { price }
test "application uses domain price" {
  expect price() == 7
}
```

### Kits stay at the edge: E-ARC-002 (LR 4.7)

Domain and application modules import no platform kit. Move database access into an adapter and reach it
through a domain interface. Core modules, including `fortis.host`, are allowed imports; their authority values
still obey the next rule. LR 4.7 lists the core modules exactly.

Here changing the module's layer makes its database test legal. A test declaration does not exempt its imports.

```yaml
# file: guide.arc.innerkit/project.yaml
schema: fortis.project/v1
name: guide.arc.innerkit
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [guide.arc.innerkit.storage]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-002
// file: guide.arc.innerkit/src/storage.ft
import fortis.data.sqlite { Sqlite } // reject: E-ARC-002
import fortis.host { FileSystem }
test "database is reachable" (files: FileSystem) {
  let database = Sqlite.open(files, "architecture.db")
  expect database.reachable()
}
```

```yaml
# file: guide.arc.edgekit/project.yaml
schema: fortis.project/v1
name: guide.arc.edgekit
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: []
  application: []
  adapters: [guide.arc.edgekit.storage]
```

```fortis
// accept
// file: guide.arc.edgekit/src/storage.ft
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }
test "database is reachable" (files: FileSystem) {
  let database = Sqlite.open(files, "architecture.db")
  expect database.reachable()
}
```

### No authority inside: E-ARC-003 (LR 4.7)

Domain and application declarations cannot take, hold, return or capture a type implementing `Authority`,
at any depth of a type. That includes fields, locals, generic arguments and closure captures, and authorities
such as `Console`, `Database`, `Db`, `Tx` and `RequestContext`. An unconstrained generic parameter cannot carry
a capability into an inner layer. Move the operation to an adapter; pass domain data through a port.

```yaml
# file: guide.arc.innerauthority/project.yaml
schema: fortis.project/v1
name: guide.arc.innerauthority
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [guide.arc.innerauthority.display]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-003
// file: guide.arc.innerauthority/src/display.ft
import fortis.host { Console }
export func show(console: Console) { // reject: E-ARC-003
  console.print("order placed")
}
```

```yaml
# file: guide.arc.edgeauthority/project.yaml
schema: fortis.project/v1
name: guide.arc.edgeauthority
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: []
  application: []
  adapters: [guide.arc.edgeauthority.display]
```

```fortis
// accept
// file: guide.arc.edgeauthority/src/display.ft
import fortis.host { Console }
export func show(console: Console) {
  console.print("order placed")
}
test "display at the edge" (console: Console) {
  show(console)
}
```

### Exemptions and the architecture view (LR 4.7)

- Files under `tests/` sit outside the layers: they may import any layer and implement a fake port. A file
  called `src/tests.ft` is an ordinary source module, so it is not exempt.
- A `test` declaration is exempt from the authority rule and obtains capabilities from the test runner.
  Its source module's imports still obey the first two rules; put cross-layer tests in `tests/`.
- Types used by every layer live in the domain. A layer prefix may name a dependency package; dependency modules
  not named by any prefix need no assignment.
- `E-ARC-004` means an unknown style or key, malformed list, unmatched prefix, overlapping layers, unassigned
  source module, or the entry inside a layer. Use `hexagonal`, assign each source module once, and leave the
  entry and test-only modules outside the lists.

The [orders showcase](../../examples/showcase/v0.6.0-orders/) has two sibling packages, a lockfile, a domain
`OrderStore` port, an application use case, a database adapter and a fake in `tests/`. Its domain prefixes are
`orders.domain` and `pricing`; `main` constructs the database and adapter and passes the port to the use case.

```sh
fortis view --architecture examples/showcase/v0.6.0-orders/orders
fortisc view --architecture examples/showcase/v0.6.0-orders/orders
```

Both print:

```text
orders  (hexagonal, checked)
  domain       domain                       no authority
    port OrderStore <- adapters.DatabaseOrders (holds Database, Db)
  domain       pricing.prices               no authority
  application  application                  no authority
  adapters     adapters                     holds Database, Db
  root         main
```

The view lists explicit interface implementations and the authority types found in each adapter; it does not
infer runtime bindings from `main`. Root-only wiring and complete port binding checks (rules 4 and 5), other
presets and custom layers wait for full dependency injection in v1.2 (X-1079, X-1085).

## Editions, migration and stability

An **edition** is a version of the language's rules (LR 4.8). Fortis 1.0 fixes edition 1. A package states its
edition in its manifest, `edition: 1`. The key is optional, and a manifest without it is edition 1, so every package
written for v0.x is already an edition 1 package and checks, runs and tests unchanged:

```yaml
# file: guide.stamped/project.yaml
schema: fortis.project/v1
name: guide.stamped
version: 1.0.0
edition: 1
entry: main
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: guide.stamped/src/main.ft
import fortis.host { Console }

// The program means the same whichever edition its package states: an edition never changes what an
// accepted program does.
pure func pence(pounds: Int<0..1000>) Int => pounds * 100

func main(console: Console) {
  console.print("${pence(12)} pence")
}

test "pounds to pence" {
  expect pence(12) == 1200
}
```

```output
1200 pence
```

A v0.x package with a lockfile gets an `E-NAM-021` warning at its compiler and standard-library pins, and goes on;
`fortis lock --check` and `fortis build` refuse it until `fortis lock` pins the toolchain in use
([Packages and their manifest](#packages-and-their-manifest), LR 4.1).

Each module is checked under its own package's edition, so a package builds with dependencies of other editions.
A later edition may retire a form, and then refuses it with a diagnostic and a correction, but only in the packages
that state that edition: the modules of a package that states an earlier one keep it. An edition never disables a
check and never changes what an accepted program means, so the interpreter, the VM and native code do not read it.
Edition 1 retires nothing (LR 4.8).

An edition the toolchain does not know is refused before anything is checked, with `E-NAM-001` at the manifest's
`edition` line, quoting the value as written. Its record names the editions the toolchain knows, in its message and in
`candidates` (LR 4.8). With `edition: 2` on the fourth line of a manifest of a package `guide.later`,
`fortis check guide.later --format text` and `fortisc check --format text guide.later` both print this record (its
path is where the manifest is):

```text
guide.later/project.yaml:4:1: error E-NAM-001 [LANG-04-11] (Names and modules, violated): guide.later/project.yaml: `edition: 2` is not an edition this toolchain knows; it knows edition 1: state one of them, or leave `edition` out for edition 1
    candidates: ["1"]
    name: "edition"
```

State `edition: 1`, or leave the key out. Stating `edition` twice is refused the same way, at the second line, naming
the editions in its message and in `candidates`. A comment may follow a value after a blank, as in YAML:
`edition: 1  # may be left out` states edition 1 (LR 4.1).

### Moving a package to the next edition: `fortis migrate`

`fortis migrate [DIR] [--check] [--backends LIST]`, and `fortisc migrate`, move a package to the next edition
mechanically (LR 4.8). At v1.0 there is one step: from a package that states no edition to edition 1. It applies the
release migrations that `fortis fmt` makes (the older forms rewritten into the reading forms that mean the same) to
the package's `src/` and `tests/` modules, and writes the `edition: 1` line. Migrating is a choice, not a
requirement: a v0.x package is edition 1 already, and its older forms stay accepted.

The command never trusts a rewrite on its word. It works on a copy: it checks the copy and runs its tests, rewrites
it, then checks it and runs its tests again, and writes the rewritten files only when the check passes and every
test passes both times with the same results; otherwise it writes nothing and says why. The tests run on the
interpreter for `fortis` and on the VM for `fortisc`; `--backends interpreter,vm,native` runs them on each of those,
and builds an application natively too. Dependencies are never rewritten: each keeps its own edition. `--check` lists
the edits, writes nothing, and exits with status 1 if there are any. The status is 0 when the package was migrated or
there was nothing to do, 1 when the command refused, and 2 for an invalid invocation.

What it writes is held to one rule (LR 4.8). It writes only regular files inside the package, never through a
symbolic link and never into a dependency's directory: a module that is a link to another package's file is refused,
naming it, and nothing is written. It works in a private working directory with an unpredictable name, from copies
that are the user's own files whatever the originals' modes. Every run it makes has a deadline that ends everything
the run started. An operating-system error, such as a manifest it may not write, is a refusal that names it, and
`fortis migrate` and `fortisc migrate` print the same lines. A package with a lockfile keeps its package pins, which
must hold, and gets a lockfile for the toolchain in use, listed as `fortis.lock: locked to this toolchain`.

The [prices showcase](../../examples/showcase/v1.0.0-prices/) keeps a v0.x package, `before/`, beside what
`fortis migrate` makes of it, `prices/`. `before/`'s entry module exports `main` and takes its capabilities from
`Host.capabilities()`, three of its calls name an argument that repeats its local, and its tests end failing calls
with `or fail`. For a copy of it named `prices`, `fortis migrate prices --check` and `fortisc migrate prices --check`
both print:

```text
prices: no edition stated; migrating to edition 1
  src/main.ft: rewritten by fmt
  src/quotes.ft: rewritten by fmt
  tests/quotes.ft: rewritten by fmt
  project.yaml: edition: 1
prices: 4 edits; nothing written
```

and `fortis migrate prices` prints:

```text
prices: no edition stated; migrating to edition 1
  before: check passed; 2 tests passed (interpreter)
  src/main.ft: rewritten by fmt
  src/quotes.ft: rewritten by fmt
  tests/quotes.ft: rewritten by fmt
  project.yaml: edition: 1
  after: check passed; 2 tests passed (interpreter)
prices: migrated to edition 1
```

Afterwards `main` takes `network: Network` and `console: Console` as parameters, `Quote(supplier: copy supplier,
pence: pence)` reads `Quote(supplier: copy supplier, pence)`, the tests' calls lose their `or fail`, and the manifest
states `edition: 1`. Run again, on a package that states edition 1, the command prints
`prices: edition 1 is the latest; nothing to do` and exits 0.

### The stability promise

Fortis 1.0 makes this promise, in the words of LR 4.8:

> A package that states edition 1 and checks with Fortis 1.0 keeps checking, and keeps computing the same results on
> the interpreter, the VM and native code, with every later 1.x toolchain. There are four exceptions. A soundness
> fix may refuse a program the Language Reference always rejected, with a diagnostic and a correction. A method that
> a later 1.x toolchain adds to a core type refuses an extension method of that name (LR 9.9), with a correction
> that renames it, and each release lists the core members it adds. What the Language Reference leaves unspecified
> may change: the timing of interleavings (LR 12.7), performance and the wording of messages. Anything marked as a
> preview may change. Incompatible changes come only in a new edition, which `fortis migrate` reaches mechanically,
> and every 1.x and 2.x toolchain builds edition 1 packages together with packages of later editions. Diagnostic
> codes, the record schemas and `fortis.project/v1` keep their meaning: fields may be added, never removed or
> changed. The core modules (LR 15) only grow within 1.x. Kits (`fortis.http`, `fortis.data`, `fortis.security` and
> the rest) follow semantic versioning within published compatibility sets (Platform Specification 1.3).

Each promise is kept by a check that exists (LR 4.8):

| Promise | The check that keeps it |
|---|---|
| Programs keep checking and computing the same results | The conformance corpus is the compatibility suite: every program it accepts keeps its verdict and its output on every backend, at every release, and the stability check refuses a corpus program whose verdict or expected output changes, or that is removed. |
| A module's exported interface only grows | `fortis diff OLD NEW` says which changes to a package's exported surface are `breaking` (LR 4.4). For the core modules, the gate's stability check compares each one's exported surface with the release's baseline (`conformance/stability/`) and refuses any removal or change (LR 4.8). `fortis check --api-baseline OLD` reports only an effect claim an exported function gives up (LR 11.3). |
| Kits follow semantic versioning | `library/fortis/compatibility.yaml` names the published set of kits, and a dependency outside it is `E-NAM-031` (LR 4.1). The stability check refuses a change to a kit's exported surface unless the kit's major version moved. |
| Codes, records and the manifest keep their meaning | The stability check refuses a code removed or moved to another class, and a schema's field removed, retyped or made optional; the schema checks hold every record to `reference/schemas/`, and both manifest readers hold `fortis.project/v1`'s keys, none of which may be removed. |

**Previews in 1.1.0.** The mail kit (`fortis.mail`), OIDC sign-in and bearer tokens (`fortis.security.issuers`) and the PostgreSQL client (`fortis.data.postgres`) are previews until they
have had real use and a security review, and anything marked as a preview may change (LR 4.8): a later 1.x release may
change them without waiting for a new edition, the stability check accepts each such change only as an exception that
names X-1426, and the release notes say what changed. Every language form that 1.1.0 adds is stable.

The [agent mode](../agent/04-modules.md) states the same rules by ID, and the
[v1.0.0 release notes](../releases/v1.0.0.md) say what the promise covers in this release.
