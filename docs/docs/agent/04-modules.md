# Modules and packages (LR 4)

<!-- covers: LR 4 -->
*Agent mode. Human mode: [Modules and packages](../guide/04-modules.md). Source of truth: LR 4.*


## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-04-01 | A module is one file under `src/`; its path is its identity (`src/a/b.ft` is `a.b`, imported from another package as `PKG.a.b`). A module holds only declarations and `const` bindings with compile-time constant initialisers. | LR 4.2 |
| LANG-04-02 | Importing a module executes no code (there is no module initialisation). | LR 4.2 |
| LANG-04-03 | Across packages, only modules listed in the exporting package's `exports:` may be imported. | LR 4.3 |
| LANG-04-04 | Two versions of one package are two packages; a type's identity is its name, package, version and declaring module, so same-named types of two modules or versions never interchange. | LR 4.1 |
| LANG-04-05 | A `let` may not shadow a visible binding (`E-NAM-003`). | LR 4.5 |
| LANG-04-06 | The entry point is the `main` of the manifest's `entry` module, exported or not, with one of the four heads of LR 4.6, each optionally `recovers` (X-155); each parameter is `List[String]` or a capability type, each type once (`E-NAM-005`, `E-NAM-006`), supplied by the runtime by its type (X-345). | LR 4.6 |
| LANG-04-07 | An `architecture:` block opts into the hexagonal rules: inward imports, platform kits at the edge, and no authority inside domain or application declarations (`E-ARC-001` to `E-ARC-004`). Test-only modules sit outside the layers; a test declaration is exempt from the authority rule. | LR 4.7 |
| LANG-04-10 | A manifest is a readable UTF-8 `project.yaml` of `fortis.project/v1`'s keys, each written once and in its shape, with `name` and `version`, and each section's keys written once: `schema`, `name`, `version`, `entry` and `root` one value; `exports`, `kits` and `targets` a `[...]` list; `dependencies` a section of `NAME: VERSION` lines; `lint:`, `architecture:`, `specs:`, `features:` and `edition:` (LR 4.8) in their own shapes. The package tree has UTF-8 names and readable entries. Anything else is refused at load as `E-NAM-001` at the manifest, at the line of a repeated or mis-shaped key (`E-LIM-003` past the quota; X-1229). | LR 4.1 |
| LANG-04-11 | A manifest may state `edition: 1`; without the key the package is edition 1. An edition the toolchain does not know, or `edition` stated twice, is `E-NAM-001` at the manifest before checking, with the known editions in its message and `candidates`. A `#` outside quotes at a line's start or after a blank begins a comment (`edition: 1  # note` is edition 1). The test-only edition 2 is known to no release toolchain. Each module is checked under its own package's edition, so packages of different editions build together. | LR 4.8 |

## Package and import facts

| Fact | LR |
|---|---|
| Package = directory with `project.yaml`, optional lockfile `fortis.lock`, `src/`. Manifest keys: `schema: fortis.project/v1`, `name`, `version`, optional `edition: 1`, `exports: [modules]`, `dependencies: {name: "version"}`, optional `entry: module` (application), optional `root: module`. | LR 4.1, LR 4.8 |
| `fortis migrate [DIR] [--check] [--backends interpreter,vm,native]` (and `fortisc migrate`) moves a package to the next edition: no edition to 1, N to N + 1. It checks and tests a copy (interpreter for `fortis`, VM for `fortisc`, unless `--backends` names others), applies `fortis fmt` to `src/` and `tests/` and writes the `edition:` line, checks and tests again, and writes only if both runs pass and give the same test results. `--check` lists the edits and exits 1 if there are any. Exit 0 migrated or nothing to do, 1 refused, 2 invalid invocation (`--format` other than `json`/`text` included). Writes only regular files inside the package, never through a symbolic link or into a dependency's directory (refused, nothing written); works on fresh copies in a private, unpredictably named directory; every run has a deadline that ends its whole process group; an OS error is a refusal; both toolchains print the same lines. A lockfile's package pins must hold; the migrated package gets a lockfile for the toolchain in use (`fortis.lock: locked to this toolchain`). | LR 4.8 (X-1326, X-1327) |
| Stability: an edition 1 package that checks with Fortis 1.0 keeps checking and computing the same results with every 1.x toolchain, except soundness fixes, unspecified behaviour (interleaving timing, performance, message wording) and previews; codes, record schemas and `fortis.project/v1` only gain fields; core modules only grow in 1.x; kits follow semantic versioning within compatibility sets. Kept by the corpus, `fortis diff` (`breaking` records) and the gate's stability check against the release's baseline in `conformance/stability/` (no removal or change; additions allowed; a kit's change only with a new major version). | LR 4.8 |
| Previews in 1.1.0: the mail kit (`fortis.mail`), OIDC sign-in and bearer tokens (`fortis.security.issuers`) and the PostgreSQL client (`fortis.data.postgres`). A later 1.x release may change them; the stability check accepts each change only as an exception naming X-1426. The language forms 1.1.0 adds are stable. | LR 4.8 |
| Optional manifest section `lint: {level: baseline\|strict, enable: [no-local-mutation]}`; absent keys mean `baseline` and an empty list. It applies to every module of the package, `tests/` included, in `check`, `test`, `run`, `build` (both toolchains) and the editor; dependencies keep their own. `--lint-level` replaces `level` and `--lint` replaces `enable` for one run, leaving the file unchanged; no per-module settings. Unknown key or lint name, or wrong value type: `E-NAM-001` naming the setting. Strict makes `E-NAM-007` an error. | Platform 9.1, LR 4.3 (R27, X-825, X-826) |
| Feature tracing (tooling; `fortis check` reads only the shape): `specs: [DIR...]` names spec directories; `features:` has one line per feature, `name: { spec: FILE.md, modules: [PREFIX, ...] }`; paths stay inside the package; a malformed shape is `E-NAM-001`. A spec item is a Markdown heading whose first word is an ID (`SHOP-CHK-01`); a declaration's comment line `implements ID, ...` and a test's `verifies ID, ...` link to items. `fortis trace [DIR] [FEATURE...]` lists each item's code and tests; errors for the package: a link to no item `E-TRC-001`, a missing spec or `specs:` directory, an unmatched module prefix, a shared ID, `verifies` on a non-test or `implements` on a test `E-TRC-004`; warnings for traced features: an item nothing implements `E-TRC-002`, an exported top-level declaration with no `implements` line `E-TRC-003`. `fortis view --spec ID [DIR]` and `fortis view --why FILE:LINE` go both ways. | LR 4.1 |
| `fortisc check DIR` (and `fortisc test`, `fortisc build`, and the check of one module of a package) checks the package's modules on several threads: up to 8, at most the cores it may use and `FORTIS_JOBS` when set; `FORTIS_JOBS=1` checks them one after another. The records, their order, the JSON and the exit status are the one-thread check's, byte for byte. A package set whose modules hand each other something while checked (a closure field's lambda pinned in another module, LR 8.4; an exported mixin another module applies) is checked one module after another. `fortis check` (the reference checker) and the daemon (`fortisc daemon`) use one thread. | LR 4.2 |
| A standard dependency (`fortis`, `fortis.…`) names a package of the compatibility set (`library/fortis/compatibility.yaml`) at the set's version, else `E-NAM-031`. | LR 4.1 |
| Lockfile: when present, resolution uses only it and fetches nothing. Unpinned dependency, unused pin or unreadable lockfile: `E-NAM-020`. Digest mismatch (package, compiler, standard library, Rust toolchain): `E-NAM-021`. `fortis check` verifies package, compiler and standard-library pins; a native build also verifies the Rust toolchain: the default one, or `RUSTUP_TOOLCHAIN`'s; a project's `rust-toolchain.toml` and `.cargo/config.toml` are never read. Within the compatibility set (the lockfile's `stdlib: fortis 1.x …` pin; all of 1.x, v0.x locks of set 1.0 included) a compiler or standard-library mismatch is an `E-NAM-021` warning on `check`, `run` and `test` and an error for `lock --check` and `build`; another set's pin is an error everywhere. | LR 4.1 (X-1326) |
| `--target T`: an import of a standard module the target's feature set lacks is `E-NAM-030`, before any native step. A package shipping a Cargo build script is refused by a native build: `E-NAM-032`. | LR 4.1 |
| Limits: manifest over 1 MiB or 10,000 lines `E-LIM-003`; lockfile over 8 MiB or 100,000 lines `E-LIM-004`; toolchain JSON over 256 MiB or nested over 128 `E-LIM-005`. Toolchain failures are records, never crashes: `E-INT-001` (checker defect, with a minimised `reproduction`), `E-INT-002` (generated Rust does not compile), `E-INT-003` (a native tool missing or failing); the warning `E-INT-004` (both checkers and the native build) names a pool launch native code runs on the scheduler's thread, with the reason (X-1451). | LR 4.1 |
| A `tests/` folder beside `src/` holds test-only modules: `tests/price.ft` in package `shop` is `shop.tests.price`, also for nested folders. They import exported names, never reach another package and are left out of `run` and `build`; `check`, `fmt`, `view` and `test` include them. `src/tests/` and `tests/` together, or a test-only path that an ordinary module also has, is `E-NAM-011`. A `.ft` file outside `src/` and `tests/` is ignored with an `E-NAM-008` warning. Details and examples: [tests](14-tests.md#test-only-modules). | LR 4.2, LR 4.3 |
| Import forms: `import p.m` binds alias `m`; `import p.m as x` binds `x`; `import p.m { A, b }` binds exactly the listed members. Imports only at the top of a module, before any declaration. | LR 4.3 |
| Path split: the longest prefix naming the current package or a declared dependency is the package; the rest is the module path. Sibling modules therefore import each other by the full path (`import guide.shop.orders`). No matching prefix: an error naming the undeclared package. Ambiguous splits across the dependency set: `E-NAM-010`. | LR 4.3 |
| `root: m` in the manifest makes `import p { … }` mean module `m` of `p`; without it an empty module path is an error. | LR 4.3 |
| `fortis.prelude` is imported implicitly (core types, optional operators, built-in interfaces); `fortis.text`, `fortis.regex`, `fortis.collections`, `fortis.numeric`, `fortis.time`, `fortis.money`, `fortis.host` need imports. Standard kits are modules of `fortis`: declare `fortis: "1.0"`, then import `fortis.<kit>`. | LR 4.3 |
| Importing one name twice, or a name that collides with a local declaration, is an error. Unused import: warning at the baseline lint level, error at the strict one. | LR 4.3 |
| `export` is the only visibility modifier. Unexported: private to the module. Exported: visible to importers; outside the package only if the module is in `exports:`. Class fields, methods, associated functions: private unless `export`. Enum variants, interface members and mixin-required methods share their declaration's visibility. | LR 4.4 |
| Generated constructor `C(field: …)` is callable only where every field is visible. An exported field is readable through any loan and writable through an `editable` one. | LR 4.4 |
| Names resolve to the innermost enclosing block, then the module namespace. Qualified forms: `module.member`, `Type.associated`, `Enum.Variant`, `value.field`, `value.method(…)`. No `::`. A bare field name is not in scope inside a method: use `self.field`. | LR 4.5 |
| `func main(console: Console, args: List[String])` with modifiers `try`, `async` or `async try`; the result is `Void`, left out; `export` is implied. Each parameter is supplied by its type: `List[String]` gets the arguments, a capability type imported from `fortis.host` gets that capability; declare only what the body uses (`func main()` takes nothing). `main` owns its capabilities and may move one (`Shared.create(move console)`). Older code writes `export func main(args: List[String]) Void` and calls `Host.capabilities()` once in the body; that stays accepted in a `main` with no capability parameter, and `fortis fmt` rewrites it. A failing `try main` prints one failure record to standard error and exits 1. An `async main` is the root task on the core cooperative executor. | LR 4.6 |

Migration evidence: `examples/showcase/v1.0.0-prices/` holds a v0.x package (`before/`) and the byte-for-byte result
of `fortis migrate` on a copy of it (`prices/`, `edition: 1`); its `check.py` runs both `--check` forms and the
migration and compares them with `transcript.txt` (LR 4.8).

Dependencies resolve at exact versions in the root package's parent: `<name>@<version>` before `<name>`.
The found manifest must have that identity. No version ranges or fetching (LR 4.1, X-1077).
`fortis lock [DIR] [--check] [--search DIR]` and `fortisc lock` write identical bytes; default DIR is the current
directory, `--search` replaces the sibling search directory, and `--check` verifies without writing.
The reference command reads the built production compiler for its pin (X-1081).

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-NAM-003 | `let` shadows a visible binding | rename | LR 4.5 |
| E-NAM-001 | the manifest's `edition:` names an edition this toolchain does not know (`candidates` lists the known ones), is malformed (`01`, `1.0`, a word, a list), or is stated twice | state `edition: 1`, or leave the key out (edition 1) | LR 4.8 |
| E-NAM-004 | use of a declaration or member not visible at the use site | `export` it (and list its module in `exports:` for other packages), or use an exported API | LR 4.4 |
| E-TYP-030 | exported signature (function, method, field, constant) names a non-exported type | `export` the type, or keep the function private | LR 4.4 |
| E-NAM-010 | dependency set with names that make an import's package/module split ambiguous | rename or drop a dependency | LR 4.3 |
| E-NAM-020 | unreadable lock, unpinned dependency or unused pin | restore the lock, or review the manifest changes and run `fortis lock DIR` | LR 4.1 |
| E-NAM-021 | package or toolchain digest differs | restore pinned bytes, or review changed bytes and run `fortis lock DIR` | LR 4.1 |
| E-NAM-030 | import of a standard module the `--target` feature set lacks | remove the import or choose a target that has it | LR 4.1 |
| E-NAM-031 | standard dependency outside the compatibility set or at another version | use the set's version | LR 4.1 |
| E-NAM-032 | package ships a Cargo build script (native build) | remove the build script | LR 4.1 |
| E-LIM-003, E-LIM-004, E-LIM-005 | manifest, lockfile or toolchain JSON over its limit | reduce it | LR 4.1 |
| E-INT-001, E-INT-002, E-INT-003 | toolchain defect, generated Rust rejected, native tool missing | report it with the record's reproduction; not a source error | LR 4.1 |
| E-INT-004 (warning) | native code runs a pool launch's work on the scheduler's thread; both checkers and the native build say so, with the reason | nothing to correct; restructure the work only if it must run at once | LR 4.1, LR 12.5 |

LR 4.3 and 4.6 state some rules without naming a code: an import of an undeclared package or of a module the
exporting package does not list, an import that collides with a local declaration, and a missing or wrongly typed
`main` are rejected, but which code reports each is not yet settled (X-152). Read the record's `message` and
`fields.candidates` rather than relying on its code.

## Correction patterns

### A package (LR 4.2, LR 4.3)

```yaml
# file: agent.shop/project.yaml
schema: fortis.project/v1
name: agent.shop
version: 1.0.0
entry: main
exports: [prices]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: agent.shop/src/prices.ft
export pure func gross(net: Int<0..1000>) Int => net + net / 5

pure func margin() Int => 3

test "gross adds a fifth" {
  expect gross(100) == 120
}
```

```fortis
// accept
// file: agent.shop/src/main.ft
import fortis.host { Console }
import agent.shop.prices

func main(console: Console) {
  console.print("${prices.gross(100)}")
}
```

```output
120
```

### E-NAM-004: private member of another module (LR 4.4)

```yaml
# file: agent.till/project.yaml
schema: fortis.project/v1
name: agent.till
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: agent.till/src/prices.ft
export pure func gross(net: Int<0..1000>) Int => net + net / 5

pure func margin() Int => 3

test "gross adds a fifth" {
  expect gross(100) == 120
}
```

`agent.till` is a library. A package that another package depends on is a library: it has no `entry` and no `main`. Only the root program's entry `main` creates the capabilities, and a library's functions receive them as parameters (LR 11.6).

```yaml
# file: agent.tillmix/project.yaml
schema: fortis.project/v1
name: agent.tillmix
version: 1.0.0
entry: main
exports: []
dependencies:
  fortis: "1.0"
  agent.till: "1.0.0"
```

```fortis
// reject: E-NAM-004
// file: agent.tillmix/src/main.ft
import fortis.host { Console }
import agent.till.prices

func main(console: Console) {
  console.print("${prices.gross(100)}")
  discard prices.margin()               // reject: E-NAM-004
}
```

Correction: write `export pure func margin() Int => 3` in `prices`, or stop using it.

### E-TYP-030: exported signature names a private type (LR 4.4)

```fortis
// reject: E-TYP-030
class Hidden {
  export n: Int
}

export pure func make() Hidden => Hidden(n: 1)    // reject: E-TYP-030

test "make" {
  expect make().n == 1
}
```

```fortis
// accept
export class Shown {
  export n: Int
}

export pure func make() Shown => Shown(n: 1)

test "make" {
  expect make().n == 1
}
```

### Import placement and collisions (LR 4.3)

```fortis
// reject: E-SYN-000
pure func one() Int => 1

import fortis.text                // reject: E-SYN-000

test "one" {
  expect one() == 1
}
```

An imported name may not collide with a declaration of the module (`import fortis.money { Money }` beside a local
`class Money` is rejected); the LR names no code for it yet (X-152). Rename the local declaration:

```fortis
// accept
import fortis.money { Money, Currency }

class Price {
  export pennies: Int
}

test "money" {
  expect Price(pennies: 1).pennies == 1
  expect Money.zero(GBP).currency == GBP
}
```

### Entry point (LR 4.6)

`main` declares the capabilities it needs as parameters; the runtime supplies each by its type (X-345).

```fortis
// accept
import fortis.host { Console }

func main(console: Console, args: List[String]) {
  console.print("${args.count()} arguments")
}
```

```output
0 arguments
```

A failing `try main` exits with status 1 and one failure record on standard error; standard output keeps what was
printed before the failure.

```fortis
// accept (exit status 1)
import fortis.host { Path, Console, FileSystem }

try func main(console: Console, fileSystem: FileSystem) {
  console.print("start")
  let text = fileSystem.readText(Path.parse("missing.txt") or fail) or fail
  console.print(text)
}
```

```output
start
```

## Facts used when writing code

- No module initialisation: a module-level value is a `const` with a constant initialiser (LR 4.2, LR 5.1).
- Within a package, imports may be cyclic for type declarations (LR 4.2).
- Renaming an exported declaration or parameter, or moving a module out of `exports:`, breaks other packages
  (LR 4.4, LR 5.8).
- Reach the process's authority only through `main`'s capability parameters, and pass capabilities down as
  parameters (LR 4.6, LR 11.6).

An unused explicit import receives `E-NAM-007`, a baseline warning and a strict lint error (LR 4.3; X-809).
Remove the unused member from a braced import, or remove the whole import if no binding is used.
Type, contract and interpolation uses count by resolved identity.

## Checked architecture

`architecture:` opts into `hexagonal` (LR 4.7). Lists contain fully qualified module prefixes, including
dependency package names. Assign each source module once; leave the entry as root. No block: ordinary checking.

Correction pairs: rejected package, then accepted package. Both checkers judge each; accepted tests run on
the interpreter, VM and native backend.

### Dependencies point inward: E-ARC-001 (LR 4.7)

Trigger: domain imports application, adapter or root; application imports adapter or root.
Correction: put shared rules/types in the domain; import them inward.

```yaml
# file: agent.arc.outward/project.yaml
schema: fortis.project/v1
name: agent.arc.outward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [agent.arc.outward.domain]
  application: [agent.arc.outward.application]
  adapters: []
```

```fortis
// reject: E-ARC-001
// file: agent.arc.outward/src/domain.ft
import agent.arc.outward.application { price } // reject: E-ARC-001
export pure func total() Int => price()
```

```fortis
// reject: E-ARC-001
// file: agent.arc.outward/src/application.ft
export pure func price() Int => 7
```

```yaml
# file: agent.arc.inward/project.yaml
schema: fortis.project/v1
name: agent.arc.inward
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [agent.arc.inward.domain]
  application: [agent.arc.inward.application]
  adapters: []
```

```fortis
// accept
// file: agent.arc.inward/src/domain.ft
export pure func price() Int => 7
```

```fortis
// accept
// file: agent.arc.inward/src/application.ft
import agent.arc.inward.domain { price }
test "application uses domain price" {
  expect price() == 7
}
```

### Kits stay at the edge: E-ARC-002 (LR 4.7)

Trigger: domain or application imports a kit. Correction: move access into an adapter behind a domain port.
LR 4.7 lists allowed core modules, including `fortis.host`. Authority rules still apply.
The pair moves the storage module to the edge; a test declaration does not exempt imports.

```yaml
# file: agent.arc.innerkit/project.yaml
schema: fortis.project/v1
name: agent.arc.innerkit
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [agent.arc.innerkit.storage]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-002
// file: agent.arc.innerkit/src/storage.ft
import fortis.data.sqlite { Sqlite } // reject: E-ARC-002
import fortis.host { FileSystem }
test "database is reachable" (files: FileSystem) {
  let database = Sqlite.open(files, "architecture.db")
  expect database.reachable()
}
```

```yaml
# file: agent.arc.edgekit/project.yaml
schema: fortis.project/v1
name: agent.arc.edgekit
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: []
  application: []
  adapters: [agent.arc.edgekit.storage]
```

```fortis
// accept
// file: agent.arc.edgekit/src/storage.ft
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }
test "database is reachable" (files: FileSystem) {
  let database = Sqlite.open(files, "architecture.db")
  expect database.reachable()
}
```

### No authority inside: E-ARC-003 (LR 4.7)

Trigger: inner declaration takes, holds, returns or captures `Authority`, including nested fields, locals,
generic arguments and captures. `Console`, `Database`, `Db`, `Tx`, `RequestContext` count.
Correction: move access into an adapter; pass domain data through a port. Generic forwarding is no exemption.

```yaml
# file: agent.arc.innerauthority/project.yaml
schema: fortis.project/v1
name: agent.arc.innerauthority
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: [agent.arc.innerauthority.display]
  application: []
  adapters: []
```

```fortis
// reject: E-ARC-003
// file: agent.arc.innerauthority/src/display.ft
import fortis.host { Console }
export func show(console: Console) { // reject: E-ARC-003
  console.print("order placed")
}
```

```yaml
# file: agent.arc.edgeauthority/project.yaml
schema: fortis.project/v1
name: agent.arc.edgeauthority
version: 1.0.0
dependencies:
  fortis: "1.0"
architecture:
  style: hexagonal
  domain: []
  application: []
  adapters: [agent.arc.edgeauthority.display]
```

```fortis
// accept
// file: agent.arc.edgeauthority/src/display.ft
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

Reference: [orders showcase](../../examples/showcase/v0.6.0-orders/). Domain prefixes `orders.domain` and
`pricing`; port `OrderStore`; explicit wiring in `main`; fake in `tests/`; pinned lock and output.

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
