# Errors: names, modules and packages

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 4, LR 5.1.*

A name in Fortis has one meaning at every place it is used, and the file that gives it that meaning can always be
found. The codes on this page are what the checker reports when a name leads nowhere, when it leads somewhere it may
not, or when the files and manifests that names are looked up in do not fit together. The chapter behind them is
[Modules and packages](04-modules.md) (LR 4). The other classes are in [the index of codes](errors.md).

Some of these codes are about a manifest or a lockfile, not a line of a program. Their examples show the files and
what the toolchain printed for them, with the leading directories of each path, and sometimes a record's lesser fields,
left out. Those examples are shown, not checked; every `accept` and `reject` program is.

## E-NAM-001: a name leads nowhere (LR 4.5, 5.1)

The line uses a name that nothing in scope declares. Most often it is a spelling mistake, a missing import, or a first
assignment without `let`. The record's `candidates` list the names that would fit, when the checker knows them.

```fortis
// reject: E-NAM-001
func main() {
  count = 1                       // reject: E-NAM-001
}
```

A binding is always introduced by `let`, so an assignment can never create a variable by accident: a misspelt name is
an error, not a second variable.

```fortis
// accept
test "declare, then assign" {
  let mut count = 0
  count = 1
  expect count == 1
}
```

A member that the type does not have gives the same code. `List` counts its elements with `count()`, and the record
lists every method it does have.

```fortis
// reject: E-NAM-001
func main() {
  let prices = List.of(250, 300)
  discard prices.length()         // reject: E-NAM-001
}
```

So does an import that names no module. `fortis.http` is the family; its modules are `fortis.http.server` and
`fortis.http.client`.

```fortis
// reject: E-NAM-001
import fortis.http                // reject: E-NAM-001

func main() {
}
```

A constant that belongs to a class is read through the class, never through a value of it. Here the correction is in
the record: `Basket.limit`.

```fortis
// reject: E-NAM-001
class Basket {
  export items: Int
  const limit: Int = 10

  pure func full(self) Bool => self.items >= self.limit   // reject: E-NAM-001
}

func main() {
}
```

The code also covers a package that cannot be read at all: a manifest with a key written twice or in the wrong shape,
an edition this toolchain does not know, or a file outside `src/` and `tests/` that imports its own package. The record
then points at the manifest's line or at the import, and its message says which of these it is.

```text
shop/project.yaml:4:1: error E-NAM-001 [LANG-04-10] (Names and modules, violated): shop/project.yaml: duplicate key `name`; a manifest names each key once
```

*Read more:* [Names and resolution](04-modules.md#names-and-resolution), [Imports](04-modules.md#imports), [Packages and
their manifest](04-modules.md#packages-and-their-manifest), LR 4.1, LR 4.3, LR 4.5, LR 9.3. If the name exists but is
private, using it through its module or a value is `E-NAM-004` (LR 4.4), while naming it in a braced import is this
code, with the message `exports no …`. A name that a closure's body uses but its capture list leaves out is `E-FUN-011`
(LR 8.3).

## E-NAM-002: this binding cannot be assigned (LR 5.1)

`let` gives a name to a value once. Assigning to it later, or to a parameter, is refused, so a reader who sees a plain
`let` knows that it means the same thing to the end of its block.

```fortis
// reject: E-NAM-002
func main() {
  let total = 0
  total = 5                       // reject: E-NAM-002
}
```

Say at the declaration that the binding will change.

```fortis
// accept
test "a binding that changes" {
  let mut total = 0
  total = 5
  expect total == 5
}
```

A parameter can never be reassigned. Copy it into a `let mut` of your own, or bind the new value to a new name, which
is often clearer. To change the caller's value, take the parameter as `editable` and change what it holds.

*Read more:* [Bindings and assignment](05-statements.md#bindings-and-assignment), LR 5.1. Calling a method that
changes its receiver on a plain `let` is `E-OWN-001` (LR 7.5). Assigning to a name that was never declared is
`E-NAM-001`.

## E-NAM-003: the name is already in use here (LR 4.5)

A `let`, or a name bound by a pattern, has the same name as a binding that is still visible. Other languages let the
inner one hide the outer one. Fortis refuses that for a `let` or a pattern, so a line moved out of a block cannot
quietly change which value it reads. A parameter is not covered: a lambda's parameter may have the name of a binding
outside it, and then hides it.

```fortis
// reject: E-NAM-003
func main() {
  let total = 1
  {
    let total = 2                 // reject: E-NAM-003
  }
}
```

Choose a name that says how the second value differs.

```fortis
// accept
test "two values, two names" {
  let total = 1
  {
    let withTax = 2
    expect withTax > total
  }
}
```

If you meant to change the first value, declare it `let mut` and assign to it without a second `let`. Two blocks that
stand side by side may each declare the same name, because neither is visible in the other.

*Read more:* [Names and resolution](04-modules.md#names-and-resolution),
[Bindings and assignment](05-statements.md#bindings-and-assignment), LR 4.5. A name declared twice in one class is
`E-TYP-070` (LR 9.1).

## E-NAM-004: the name exists, but it is private (LR 4.4)

A declaration without `export` belongs to its module, and a field, method or constant without `export` belongs to the
module of its class. This line uses one from outside. A class's constructor counts too: it can be called only where
every field of the class is visible. A factory-only class keeps a field private so that only its factory makes one:
the record's correction writes that factory, and the kits' handles are such classes, so `Sqlite()` and `Client()`
are this error, with `Sqlite.open(files, path)` and `Client.create(network)` as their corrections (LR 9.2).

Here `prices` keeps the member discount to itself:

```yaml
# file: err_private/project.yaml
schema: fortis.project/v1
name: err_private
version: 1.0.0
entry: app
dependencies:
  fortis: "1.0"
```

```fortis
// reject: E-NAM-004
// file: err_private/src/prices.ft
pure func discount() Int => 25
```

```fortis
// reject: E-NAM-004
// file: err_private/src/app.ft
import err_private.prices

func main() {
  discard prices.discount()       // reject: E-NAM-004
}
```

What is private can change without breaking anyone, which is why the default is private. Use what the module does
export. If other modules really need the declaration, write `export` in front of it.

```yaml
# file: err_exported/project.yaml
schema: fortis.project/v1
name: err_exported
version: 1.0.0
entry: app
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: err_exported/src/prices.ft
pure func discount() Int<0..100> => 25

export pure func memberPrice() Int => 250 - discount()
```

```fortis
// accept
// file: err_exported/src/app.ft
import err_exported.prices
import fortis.host { Console }

func main(console: Console) {
  console.print("${prices.memberPrice()} pence")
}
```

```output
225 pence
```

A class with private fields is built through an associated function that it exports, and a newtype is unwrapped only in
the module that declares it.

*Read more:* [Visibility](04-modules.md#visibility), [Construction](09-classes.md#construction),
[Newtypes](06-types.md#newtypes), LR 4.4, LR 9.2. A name that exists nowhere, or a private one named in a braced import,
is `E-NAM-001` (LR 4.3). An exported function whose signature shows a private type is `E-TYP-030`.

## E-NAM-005: `main` asks for something the runtime cannot give (LR 4.6)

Nobody in the program calls the entry `main`. The runtime does, and it fills each parameter in by its type: a
`List[String]` gets the command-line arguments, and a capability imported from `fortis.host`, such as `Console`, gets
that capability. Nothing else can be supplied, and a parameter of `main` takes no default and no mode such as `owned`.

```fortis
// reject: E-NAM-005
func main(name: String) {         // reject: E-NAM-005
}
```

Take what the runtime has, and work out the rest from it.

```fortis
// accept
import fortis.host { Console }

func main(console: Console, args: List[String]) {
  let name = args.get(0) ?? "world"
  console.print("Hello, ${name}")
}
```

```output
Hello, world
```

A class of your own called `Console` is not the host's, and is refused in the same way: import the capability.

*Read more:* [The entry point](04-modules.md#the-entry-point), [Capabilities](11-effects.md#capabilities), LR 4.6. Two
parameters of the same type are `E-NAM-006`.

## E-NAM-006: `main` asks for the same thing twice (LR 4.6)

The runtime gives `main` one value for each type, so two parameters of one type cannot both be filled. There is one
console and one list of arguments.

```fortis
// reject: E-NAM-006
import fortis.host { Console }

func main(out: Console, log: Console) {   // reject: E-NAM-006
  out.print("ready")
}
```

Take it once. `main` owns the capability and lends it to every function that needs it.

```fortis
// accept
import fortis.host { Console }

func greet(out: Console) {
  out.print("hello")
}

func warn(out: Console) {
  out.print("running low")
}

func main(console: Console) {
  greet(console)
  warn(console)
}
```

```output
hello
running low
```

*Read more:* [The entry point](04-modules.md#the-entry-point),
[Sharing one capability between owners](11-effects.md#sharing-one-capability-between-owners), LR 4.6. A type that the
runtime cannot supply at all is `E-NAM-005`.

## E-NAM-007: an import is not used (LR 4.3)

The import binds a name that nothing in the module uses. By default this is a warning, and the program still checks and
runs. Under strict linting it is an error, as in this package, whose manifest says `level: strict`.

```yaml
# file: err_unused/project.yaml
schema: fortis.project/v1
name: err_unused
version: 1.0.0
exports: [sizes]
dependencies:
  fortis: "1.0"
lint:
  level: strict
```

```fortis
// reject: E-NAM-007
// file: err_unused/src/sizes.ft
import fortis.host { Clock }      // reject: E-NAM-007

export pure func size(values: List[Int]) Int => values.count()
```

An import tells a reader what a module depends on, and an unused one tells them something false. Remove it. Where a
braced import binds several names and only one is unused, remove that one.

```yaml
# file: err_used/project.yaml
schema: fortis.project/v1
name: err_used
version: 1.0.0
exports: [sizes]
dependencies:
  fortis: "1.0"
lint:
  level: strict
```

```fortis
// accept
// file: err_used/src/sizes.ft
export pure func size(values: List[Int]) Int => values.count()

test "two values" {
  expect size(List.of(1, 2)) == 2
}
```

A name that appears only in a comment or in the text of a string is not a use.

*Read more:* [Imports](04-modules.md#imports), [Lint settings](04-modules.md#lint-settings), LR 4.3. The opposite
mistake, a name that is used but not imported, is `E-NAM-001`.

## E-NAM-008: a source file is ignored (LR 4.2)

A package's program code lives under `src/`, and its separate tests under `tests/`. A `.ft` file anywhere else in the
package's directory is not one of its modules: nothing imports it, and no build contains it. This is a warning, because
such a file does no harm, but it is often a module that was saved in the wrong place.

In this example, `pricing.ft` sits beside the manifest instead of under `src/`:

```text
shop/
  project.yaml
  pricing.ft
  src/
    app.ft
```

```console
$ fortis check shop
shop/pricing.ft:1:1: warning E-NAM-008 [LANG-04-02] (Names and modules, violated): ignored source file outside src/ and tests/
    candidates: ["src/", "tests/"]
    name: "pricing.ft"
```

Move the file into `src/`, where its path becomes its module's name: `src/pricing.ft` is the module `pricing`.

```yaml
# file: err_placed/project.yaml
schema: fortis.project/v1
name: err_placed
version: 1.0.0
entry: app
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: err_placed/src/pricing.ft
export pure func tea() Int => 250
```

```fortis
// accept
// file: err_placed/src/app.ft
import err_placed.pricing
import fortis.host { Console }

func main(console: Console) {
  console.print("tea ${pricing.tea()}")
}
```

```output
tea 250
```

A directory inside the package that has a `project.yaml` of its own is a separate package, and is not warned about.

*Read more:* [Modules](04-modules.md#modules), [Tests in their own files](14-tests.md#tests-in-their-own-files),
LR 4.2. If the ignored file imports its own package and you check it by itself, that import is `E-NAM-001`.

## E-NAM-010: an import path could mean two packages (LR 4.3)

An import path is a package's name followed by a module's path, with dots all the way: nothing in
`acme.billing.invoices` shows where the package ends. Here two dependencies make both readings possible. `acme` has a
module `billing.invoices`, and there is also a package called `acme.billing` with a module `invoices`.

```yaml
# illustrative
dependencies:
  fortis: "1.0"
  acme: "1.0.0"
  acme.billing: "1.0.0"
```

```console
$ fortis check app
app/project.yaml:1:1: error E-NAM-010 [LANG-04-03] (Names and modules, violated): package acme.billing is also module path billing of package acme: the import split is ambiguous
    candidates: ["acme", "acme.billing"]
    name: "acme.billing"
```

Fortis refuses the pair, even if no import uses the path yet, because adding a dependency must never change what an
existing import means. Rename the package or the module, so that only one reading is left. A package may share the first
part of its name with another, as long as no module path of that other package is the rest or begins with it.

*Read more:* [Imports](04-modules.md#imports), [A package's root module](04-modules.md#a-packages-root-module), LR 4.3.
Two files of one package that give the same module path are `E-NAM-011` (LR 4.2).

## E-NAM-011: two files are the same module (LR 4.2)

A module's name comes from its file's path, so one path must lead to one file. There are two ways to break that. A
directory separator and a dot in a file's name give the same module path, so `src/a/b.ft` and `src/a.b.ft` are both
the module `a.b`. And `tests/` has the module path `tests`, which is also what a directory `src/tests/` would have.

```console
$ fortis check shop
shop/project.yaml:1:1: error E-NAM-011 [LANG-04-03] (Names and modules, violated): shop/project.yaml: `tests/` and `src/tests/` cannot coexist: both use the package's tests module path
$ fortis check dup
dup/project.yaml:1:1: error E-NAM-011 [LANG-04-03] (Names and modules, violated): dup/project.yaml: module path a.b is given by two files, src/a.b.ft and src/a/b.ft; a module path names one file
```

If the toolchain picked one of the files, the other would be code that everyone can see and nobody runs. Keep test-only
files in `tests/` beside `src/`, and give every other file a path of its own.

```yaml
# file: err_tested/project.yaml
schema: fortis.project/v1
name: err_tested
version: 1.0.0
exports: [price]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: err_tested/src/price.ft
export pure func tea() Int => 250
```

```fortis
// accept
// file: err_tested/tests/price.ft
import err_tested.price { tea }

test "tea costs 250 pence" {
  expect tea() == 250
}
```

These two files share a name and do not collide: the first is `err_tested.price`, the second `err_tested.tests.price`.

*Read more:* [Modules](04-modules.md#modules), [Tests in their own files](14-tests.md#tests-in-their-own-files),
LR 4.2. Two packages, rather than two files, that share a path are `E-NAM-010` (LR 4.3).

## E-NAM-012: two errors have the same code (LR 10.3)

An error's `code` is the stable name that logs, HTTP answers and callers match on. Two errors of one package have the
same one here, so a reader who finds `shop.closed` in a log cannot tell which of them it was. This is a warning: the
program checks and runs as it did, and the command's exit status is the same.

In this package, the modules `orders` and `stock` each declare an error like this:

```text
export error Closed {
  code: "shop.closed"
}
```

```console
$ fortis check shop
shop/src/stock.ft:2:9: warning E-NAM-012 [LANG-10-07] (Names and modules, violated): error `Closed` has the code `shop.closed`, which error `Closed` of module `orders` already has: a code is unique in its package, so that logs, HTTP answers and callers can tell the two apart; give one of them another (10.3)
    candidates: ["orders.Closed"]
    name: "shop.closed"
```

Give one of them a code of its own. The module's name and the error's always make a code that no other module has:

```fortis
// accept
// file: stock.ft
export error Closed {
  code: "stock.closed"
}

export pure try func take(hour: Int) Int {
  if hour > 17 { fail Closed() }
  return hour
}

test "closed in the evening" {
  expect take(18) fails Closed
}
```

The record has no correction, because callers may already match on the code. If one of the errors is in a version you
have released, keep its code and change the other's. An error of another package may have the same code: a program tells
the two apart by the error, not by its code alone.

*Read more:* [Declaring failures](10-outcomes.md#declaring-failures), [Matching on
failures](10-outcomes.md#matching-on-failures), LR 10.3. A code that is left out is `E-SYN-000`, and one that is empty is
`E-NAM-013`.

## E-NAM-013: an error's code is empty (LR 10.3)

The error has a `code`, and there is nothing in it. A log line, an HTTP answer or a caller that looks for this failure has
no name to look for. This is a warning: the program checks and runs as it did.

In `orders.ft`:

```text
error TooMany {
  code: ""
}
```

```console
$ fortis check orders.ft
orders.ft:2:9: warning E-NAM-013 [LANG-10-07] (Names and modules, violated): the `code` of error `TooMany` is empty; it is the stable name that logs, HTTP answers and callers match on: write one, such as `"orders.too_many"` (10.3)
    candidates: ["orders.too_many"]
    name: "TooMany"
    correction: give the error a code
      orders.ft:2:9-2:11 -> "\"orders.too_many\""
```

Write a code. The correction writes the suggested one, the module's name and the error's in snake case:

```fortis
// accept
// file: orders.ft
error TooMany {
  code: "orders.too_many"
}

pure try func reserve(count: Int) Int {
  if count > 10 { fail TooMany() }
  return count
}

test "a large order is refused" {
  expect reserve(11) fails TooMany
}
```

*Read more:* [Declaring failures](10-outcomes.md#declaring-failures), LR 10.3. Two errors with the same code are
`E-NAM-012`.

## E-NAM-014: a backslash that is not an escape (LR 3.6)

A string has seven escapes: `\\`, `\"`, `\$`, `\n`, `\t`, `\r` and `\0`. A backslash before any other character is not an
escape, and the character stands for itself, so `"C:\data"` is the text `C:data` and `"\u{1b}"` is `u{1b}`. This is a
warning: the program checks and runs as it did, and Edition 2 will refuse it.

```fortis
// reject: E-NAM-014
pure func folder() String => "C:\data"   // reject: E-NAM-014

test "the backslash is gone" {
  expect folder() == "C:data"
}
```

Write `\\` for a backslash. The record's correction writes the character alone, which is what the program means now.

```fortis
// accept
pure func folder() String => "C:\\data"

test "the backslash is kept" {
  expect folder().scalarCount() == 7
}
```

*Read more:* [Strings](03-lexical.md), LR 3.6.

## E-NAM-020: the lockfile and the manifests disagree (LR 4.1)

A lockfile, `fortis.lock`, lists every package that a build uses, at its exact version. When a package has one, only
the packages it lists are used. This code means that the list is wrong or cannot be read: a manifest names a dependency
that the lockfile does not pin, the lockfile pins one that no manifest reaches any more, or its text is damaged.

The usual cause is a manifest that was edited after the lockfile was written. Here `vat` was added to the dependencies
of `till`:

```console
$ fortis check till
till/fortis.lock:1:1: error E-NAM-020 [PROG-ARC-04] (Names and modules, violated): the lockfile disagrees with the manifests: dependency vat of till@1.0.0 is vat@1.0.0, the lockfile pins nothing
    candidates: ["nothing", "vat@1.0.0"]
    name: "dependency vat of till@1.0.0"
```

The check stops rather than use the new package silently, because a lockfile is there so that everybody builds the same
thing. If you meant the change, write the lockfile again and commit it together with the manifest:

```sh
fortis lock till
```

If you did not, restore the manifest. Never repair a lockfile by hand: `fortis lock` writes each line once and in
order.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), LR 4.1. If the lockfile lists
the right packages but their contents have changed, the code is `E-NAM-021`. A lockfile that is too large to read is
`E-LIM-004`.

## E-NAM-021: something the lockfile pins has changed (LR 4.1)

For each package that yours depends on, and for the compiler, the standard library and the Rust toolchain, the lockfile
records a digest: a short number worked out from every byte. This code means that the digest no longer matches, so what
is on your disk is not what was locked. A package whose version has stayed the same while its files have not is the case
to look at with care.

```console
$ fortis check till
till/fortis.lock:1:1: error E-NAM-021 [PROG-ARC-04] (Names and modules, violated): the digest of package prices@1.0.0 differs from the lockfile: found sha256:3196b305…, pinned sha256:8012f31e…
```

(The digests are shortened here.) Look at what changed. If the change is one you made or have reviewed, pin the new
contents. If it is not, restore the package from where it came.

```sh
fortis lock till
fortis lock till --check
```

`--check` verifies every pin without writing anything, which makes it a good step for a build script.

After an upgrade of Fortis itself, the same code appears as a warning at the compiler's or the standard library's pin.
Within 1.x, `check`, `run` and `test` go on, and only `fortis build` and `fortis lock --check` refuse. Run `fortis lock`
before the next release build. The same goes for the Rust toolchain's pin, after an upgrade of Rust, and once in v1.1.0 if
your project has a `rust-toolchain.toml`, which Fortis no longer reads.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest),
[The stability promise](04-modules.md#the-stability-promise), LR 4.1, LR 4.8. A package that is missing from the
lockfile, rather than changed, is `E-NAM-020`.

## E-NAM-030: the target does not have this module (LR 4.1)

Not every standard module exists on every machine that Fortis can name as a target. A browser has no file system, and a
small device has no threads. When you check or build for a target with `--target`, each import of a standard module
that the target cannot offer is refused, before any native code is made.

This program is correct on a desktop or a server:

```fortis
// accept
import fortis.host { Console }

func main(console: Console) {
  console.print("hello")
}
```

```output
hello
```

WebAssembly with WASI, as this toolchain describes it, has the language and its library but no `fortis.host`:

```console
$ fortisc check --target wasm32-wasip1 hello.ft
hello.ft:1:1: error E-NAM-030 [PLAT-01-03] (Names and modules, violated): `fortis.host` does not exist on target wasm32-wasip1: it needs the `host` feature set, and the target has alloc, core
    candidates: ["alloc", "core"]
    feature_set: "host"
    name: "fortis.host"
    target: "wasm32-wasip1"
```

Keep the code that every target shares in a package without such imports, and put the rest in a package that only the
larger targets build. A module of the same package is checked for the target even if nothing imports it. If the target
itself is wrong or misspelt, choose another: an unknown one gives this code too, with the list of those that are known.

*Read more:* [The standard modules](15-runtime.md#the-standard-modules), LR 4.1, Platform 1.5. A standard module that
exists on no target is `E-NAM-001` (LR 4.3).

## E-NAM-031: a standard package at a version that does not exist (LR 4.1)

The standard library and its kits are tested together, as a set, and a toolchain has one such set. A manifest that
names a standard package that is not in the set, or at another version, asks for a combination nobody has tried.

```yaml
# illustrative
dependencies:
  fortis: "2.0"
```

```console
$ fortis check shop
shop/project.yaml:1:1: error E-NAM-031 [PLAT-01-01] (Names and modules, violated): fortis 2.0 is not in the compatibility set 1.0, which has fortis 1.0: standard packages are tested only together within a set
    candidates: ["fortis: \"1.0\""]
    name: "fortis"
```

For a wrong version, write the line that the record's `candidates` give. For an unknown package, they list the names
that exist. `fortis` is normally the only standard dependency you need: the kits that ship with the toolchain, such as
`fortis.http.server` and `fortis.data`, are imported with no line of their own.

```yaml
# illustrative
dependencies:
  fortis: "1.0"
```

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), LR 4.1, Platform 1.3.

## E-NAM-032: a package brings a build script (LR 4.1)

A native build compiles through Rust, and a Rust package may carry a `build.rs`, a program that runs on your machine
while the package is being built. Fortis never runs one that a Fortis package brings. (The only build scripts a native
build runs belong to a few reviewed Rust crates that ship with the toolchain.) If it ran a package's own, adding a
dependency would be enough to let a stranger's code run on your computer, before you had built or started anything. A
package that ships such a script is refused by `fortis build`; `fortis check` does not look for it.

```console
$ fortisc build --format text shop
shop/project.yaml:1:1: error E-NAM-032 [PROG-CMP-06] (Names and modules, violated): package shop ships a build script (shop/build.rs): native builds execute no package build scripts; vendor a prebuilt crate instead
    candidates: []
    name: "shop/build.rs"
```

Remove the script, and any `build =` line of a `Cargo.toml` in the package. If the script generated Fortis source, run
it yourself and keep what it wrote under `src/`, where it can be read and reviewed.

*Read more:* [Packages and their manifest](04-modules.md#packages-and-their-manifest), LR 4.1.

## E-NAM-034: a declaration needs a kit that is not installed (LR 16)

Words such as `application`, `model`, `view` and `component` begin declarations that a kit defines. The language
reserves all of them from the start, so that a later kit can never clash with a name in your program. This one belongs
to a kit that this toolchain does not have, so nothing could check the declaration or run it.

```fortis
// reject: E-NAM-034
view Greeting(name: String) {     // reject: E-NAM-034
  <p>Hello ${name}</p>
}
```

Use what is installed. For a page, that is an `html` block, which `fortis.web.ssr` provides: its tags are checked, and
the values put into it are escaped.

````fortis
// accept
import fortis.web.ssr { Html, Flow }

pure func greeting(name: String) Html[Flow] {
  return ```html <p>Hello, ${name}</p>```
}

func main() {
  let message = greeting("Ada")
}
````

Where you only wanted a type with that kind of name, declare a `class`.

*Read more:* [Declaration heads](16-kits.md#declaration-heads),
[Head words are reserved](16-kits.md#head-words-are-reserved), [Embedded languages](embedded-languages.md), LR 16. A
head word used as an ordinary name is `E-SYN-002` (LR 3.4).

## E-ARC-001: an inner layer imports an outer one (LR 4.7)

This package has asked for its architecture to be checked. Its manifest sorts the modules into layers: the `domain`
holds the rules of the business, the `application` what the program does with them, and the `adapters` everything that
touches the outside world. Imports point inwards only. Here a domain module imports one from the application.

```yaml
# file: err_outward/project.yaml
schema: fortis.project/v1
name: err_outward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_outward.prices]
  application: [err_outward.orders]
  adapters: []
```

```fortis
// reject: E-ARC-001
// file: err_outward/src/prices.ft
import err_outward.orders { quantity }   // reject: E-ARC-001

export pure func total() Int => 250 * quantity()
```

```fortis
// reject: E-ARC-001
// file: err_outward/src/orders.ft
export pure func quantity() Int<0..100> => 2
```

The rule keeps the core of the program free of the parts that change most: if prices knew about orders, no change to
orders could be made without reading the prices again. Let the outer module do the calling, and hand the inner one what
it needs.

```yaml
# file: err_inward/project.yaml
schema: fortis.project/v1
name: err_inward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_inward.prices]
  application: [err_inward.orders]
  adapters: []
```

```fortis
// accept
// file: err_inward/src/prices.ft
export pure func total(quantity: Int<0..100>) Int => 250 * quantity
```

```fortis
// accept
// file: err_inward/src/orders.ft
import err_inward.prices { total }

test "the application calls the domain" {
  expect total(2) == 500
}
```

When the inner layer has to start something that happens outside, declare an interface in the domain and implement it
in an adapter. Going through a dependency that is in no layer gives no way round the rule: what its modules import counts
for the layer that imports them.

*Read more:* [Dependencies point inward](04-modules.md#dependencies-point-inward-e-arc-001-lr-47), LR 4.7. Importing a
kit, rather than a module of an outer layer, is `E-ARC-002`.

## E-ARC-002: an inner layer imports a platform kit (LR 4.7)

The database, the web server and the other platform kits belong to the outside world, so in a package whose
architecture is checked only an adapter, or the entry module, may import them. The basic modules, such as
`fortis.text`, `fortis.time` and `fortis.money`, are allowed in every layer.

```yaml
# file: err_innerkit/project.yaml
schema: fortis.project/v1
name: err_innerkit
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_innerkit.store]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-002
// file: err_innerkit/src/store.ft
import fortis.data.sqlite { Sqlite }   // reject: E-ARC-002
import fortis.host { FileSystem }

test "the database answers" (files: FileSystem) {
  let database = Sqlite.open(files, "shop.db")
  expect database.reachable()
}
```

Business rules that know their database cannot be tested without it, and cannot outlive it. Say in the domain what you
need, as an interface (a *port*), and meet it in an adapter. This domain asks for a price, and does not care where it is
kept; here the adapter holds it in memory, and one that reads a database would take its place without a change to the
domain.

```yaml
# file: err_port/project.yaml
schema: fortis.project/v1
name: err_port
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_port.prices]
  application: []
  adapters: [err_port.store]
```

```fortis
// accept
// file: err_port/src/prices.ft
export interface PriceStore {
  func price(self, item: String) Int<0..100000>
}

export func withDelivery(store: dynamic PriceStore, item: String) Int => store.price(item) + 100
```

```fortis
// accept
// file: err_port/src/store.ft
import err_port.prices { PriceStore, withDelivery }

export class FixedPrices implements PriceStore {
  export tea: Int<0..100000>
  export func price(self, item: String) Int<0..100000> => self.tea
}

test "the domain uses the port" {
  expect withDelivery(FixedPrices(tea: 250), "tea") == 350
}
```

*Read more:* [Kits stay at the edge](04-modules.md#kits-stay-at-the-edge-e-arc-002-lr-47), LR 4.7. A `test` does not
exempt its module's imports: put a test that needs a kit in `tests/`. If the kit's import is gone but one of its values
is still passed in, see `E-ARC-003`.

## E-ARC-003: an inner layer holds authority (LR 4.7)

Authority is the right to do something in the real world: a `Console` can print, a `FileSystem` can write, an open
database can change its rows. In a package whose architecture is checked, no declaration of the domain or the
application, except a `test`, may take, keep, return or capture such a value, however deep inside another type it is.

```yaml
# file: err_innerpower/project.yaml
schema: fortis.project/v1
name: err_innerpower
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_innerpower.receipt]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-003
// file: err_innerpower/src/receipt.ft
import fortis.host { Console }

export func show(console: Console, pence: Int) {   // reject: E-ARC-003
  console.print("total ${pence}")
}
```

A domain without authority can only compute, so a reviewer knows that nothing in it sends, deletes or prints. Let the
domain work out *what* to say, and let an adapter say it.

```yaml
# file: err_edgepower/project.yaml
schema: fortis.project/v1
name: err_edgepower
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_edgepower.receipt]
  application: []
  adapters: [err_edgepower.screen]
```

```fortis
// accept
// file: err_edgepower/src/receipt.ft
export pure func line(pence: Int) String => "total ${pence}"

test "the text needs no console" {
  expect line(250) == "total 250"
}
```

```fortis
// accept
// file: err_edgepower/src/screen.ft
import err_edgepower.receipt { line }
import fortis.host { Console }

export func show(console: Console, pence: Int) {
  console.print(line(pence))
}

test "an adapter may print" (console: Console) {
  show(console, 250)
}
```

*Read more:* [No authority inside](04-modules.md#no-authority-inside-e-arc-003-lr-47),
[Capabilities](11-effects.md#capabilities), LR 4.7, LR 11.6. The same wish in any package, checked architecture or not,
to use authority that the signature does not show is `E-EFF-010` (LR 11.6).

## E-ARC-004: the architecture itself is not right (LR 4.7)

The `architecture:` block of the manifest does not describe this package. Every source module belongs to exactly one
layer, except the entry module, which connects them and belongs to none. The record says which part is wrong: a style
other than `hexagonal`, an unknown key, a list that is malformed, a prefix that matches no module, a module in two
layers or in none, or the entry module in a layer.

A new module is the usual cause. Here `src/orders.ft` was added, and the block was not:

```yaml
# illustrative
architecture:
  style: hexagonal
  domain: [shop.prices]
  application: []
  adapters: []
```

```console
$ fortis check shop
shop/project.yaml:1:1: error E-ARC-004 [LANG-04-07] (Architecture, violated): shop.orders (architecture): source module is in no layer. Use the hexagonal style and assign each source module to exactly one layer, leaving the entry as the root and tests outside the layers.
    layer: "architecture"
    module: "shop.orders"
    rule: "E-ARC-004"
    subject: "source module is in no layer"
```

A module in no layer would follow no rule, so the checker asks where it belongs instead of leaving it out. Add its full
name, the package's name included, to one of the lists.

```yaml
# file: err_layers/project.yaml
schema: fortis.project/v1
name: err_layers
version: 1.0.0
entry: app
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [err_layers.prices]
  application: [err_layers.orders]
  adapters: []
```

```fortis
// accept
// file: err_layers/src/prices.ft
export pure func tea() Int<0..1000> => 250
```

```fortis
// accept
// file: err_layers/src/orders.ft
import err_layers.prices { tea }

export pure func twoTeas() Int => tea() * 2
```

```fortis
// accept
// file: err_layers/src/app.ft
import err_layers.orders { twoTeas }
import fortis.host { Console }

func main(console: Console) {
  console.print("${twoTeas()} pence")
}
```

```output
500 pence
```

A name in a list covers the modules below it as well: `shop.domain` covers `shop.domain.orders` and
`shop.domain.prices`, so a package that keeps each layer in a directory of its own needs no new line for a new file.

*Read more:* [Checked architecture](04-modules.md#checked-architecture), LR 4.7. A key written twice in the block is a
malformed manifest, `E-NAM-001` (LR 4.1).
