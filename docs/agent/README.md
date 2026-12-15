# Fortis for agents

<!-- covers: LR 0 -->
*Agent mode. Human mode: [the Fortis guide](../guide/README.md). Source of truth: the
[Language Reference](../Fortis_Language_Reference.md) (LR).*

Fortis is a statically checked, compiled, library-first language built so that code written mostly by agents can
be reviewed and trusted by people: every ownership operation, mutation permission, failure disposition, effect
claim and observation point is written in the source (LR 1). This mode states the rules densely, by rule ID, with
the records the tools print and the corrections that fix them. It restates the LR; it never extends it.

## Precedence of sources

1. The Language Reference (`LANG-` rules) is normative for the core; where its prose and the grammar
   `reference/grammar/fortis.ebnf` disagree on syntax, the grammar wins; where a rule and an example disagree, the
   rule wins (LR 0).
2. The Platform Specification (`PLAT-` rules) defines the kits. A `PROG-` ID, in a record's `rule`, names a
   requirement on the toolchain itself: its tools, records and process.
3. This agent mode and the human guide are derived from them. A page that contradicts them is a defect in the page.

Decisions are logged as register rows `X-nnn`, and known toolchain defects as `D-nn`, in the maintainers'
planning records; pages cite them by ID. The v0.4 scope is documented in the [web-apps page](web-apps.md),
[v0.4.0 notes](../releases/v0.4.0.md) and generated [known limitations](known-limitations.md).
The release check remains the integrator's work.

## Tools

Installed (from v1.1.0; Linux x86-64 and ARM64, macOS ARM64): `curl -fsSL https://fortis.picktech.co.uk/install.sh | sh`, then
`~/.fortis/bin/fortis` (Python 3.12 or later) and `~/.fortis/bin/fortisc`; these pages are in `~/.fortis/VERSION/lib/fortis/docs/agent`.
In a checkout: `make` (`cargo build --release --manifest-path compiler/Cargo.toml`), then `bin/fortis` from the repository root.
`fortis build` needs `cargo`, `rustc` and `cc` in both cases. Without `--out` it writes `build/bin/NAME` in the package's folder, or
beside a module file in no package, and creates the folders; its `build` record's `binary` names the file.

| Command | Output (pipe, or `--format json`) | Use |
|---|---|---|
| `fortis new NAME [--cli\|--web\|--data\|--app]` | the three commands to run next; a refused NAME: one `E-NAM-001` record with the nearest usable name in `candidates` | start a package in a new folder NAME: a program with a test; with `--cli`, a command-line program whose commands (`src/commands.ft`) read their arguments, print, and fail with exit status 1, with tests; with `--web`, a web service with tests and a Dockerfile; with `--data`, the `--cli` program grown into a web service that keeps notes in SQLite (`src/notes.ft`'s model, `migrations/0001_notes_by_text.sql`, `src/service.ft`'s endpoints and `/ready` on the database, tests), served by `FORTIS_DEV_ROOT=. fortis run .`; with `--app`, that package with its endpoints made a server-rendered web app (`src/pages.ft`, `Form[T]`, password sign-in with cookie sessions and CSRF, accounts keyed by email, tests that act as a browser), which needs `APP__SESSION_KEY` in a private `.env`; each has an `AGENTS.md`. NAME is a package name (LR 3.3), not a path, and begins with no keyword or `fortis.`. Exit status 1: NAME is refused or exists; nothing that exists is changed |
| `fortis new [PATH] --upgrade --data\|--app` | each file it wrote, `new`, `changed` or `kept` (`src/errors.ft`, with the errors it added), then the commands to run next; a file in the way, or an error declared otherwise: their paths, or the error's name and line, on standard error, exit status 1, nothing written | grow the package in the working directory, or at PATH, that `--cli` started into that starter: it writes what the starter adds or changes, so the package is then that starter byte for byte. A file the starters hold alike (`src/commands.ft`) and a file of the person's own are never touched; a file the layer changes (`src/main.ft`, the README, `AGENTS.md`, and for `--app` `src/service.ft` and `tests/service.ft`) is written only while it is as `fortis new` wrote it. `src/errors.ft`, where the package keeps its errors, is kept when the person has changed it: the layer's errors it lacks are added at its end, by name, and one it declares otherwise under such a name stops the command. Running it again changes nothing. It writes files of its own, so ask the person to run it; the package's `AGENTS.md` says which layers it can still add. `fortis upgrade` is another command, which updates Fortis itself |
| `fortis doctor --format json` | one `doctor` record per check: `check`, `status` (`ok`, `problem` or `info`), `message`, `fix` | whether this computer has what Fortis needs (Python, `fortisc`, both commands on `PATH` from one install, Rust and `cc` for `fortis build`, a package's `project.yaml`); run each `fix`. No network. Exit status 1: a problem |
| `fortis view PATH` / `--decls` / `--symbol NAME` / `--query Q` / `--json` | JSON lines, `kind` one of `line`, `declaration`, `symbol`, `match`, `query` | read `.ft` source; never `cat`/`grep` |
| `fortis check FILE.ft\|DIR --format json` | one diagnostic record per line; none means clean; `--short` leaves out the fields at their schema defaults ([short records](records.md#short-records)) | all static checks |
| `fortis run FILE.ft\|DIR [ARGS…]` | the program's standard output; runtime records on standard error | run `main` on the definitional interpreter with `ARGS` as its arguments; files from `FORTIS_DEV_ROOT` (relative to the working directory), else a fresh empty directory; exit status 0, 1 a failure escaped `main`, 2 a dynamic check, 3 a defect, the same on every backend (LR 10.8) |
| `fortis run --vm FILE.ft\|DIR [--] [ARGS…]` | the same streams and exit status | run `main` on the development VM |
| `fortis test FILE.ft\|DIR --format json` | `test-result` records on standard error, then one `test-summary` on standard output | run tests and properties on the interpreter |
| `fortisc test FILE.ft\|DIR --format json` | the same records, on the same streams | run tests on the development VM |
| `fortisc test --mutants FILE.ft\|DIR --format json` | one `mutant` record per mutant, then one `mutation-summary`, on standard output (`fortis test --mutants` gives the same) | mutation testing: which changes to the program no test notices ([tests](14-tests.md#commands)) |
| `fortisc vm FILE.ft\|DIR` | `observed: line\|line\|…` (the conformance form) | run `main` on the development VM |
| `fortis build FILE.ft\|DIR [--out APP] [--emit-only]` | one `build` record (`binary`, `manifest`); `--emit-only`: one `emit` record (`program`, `crate`) | native executable through safe Rust; `--emit-only` writes the generated crate where the build would compile it (`build/native-build/`) and builds nothing |
| `fortis openapi FILE.ft\|DIR [--out FILE \| --check FILE]` | the OpenAPI 3.1.1 document (JSON) on standard output or in FILE; records on standard error | the service's API, from the route table the backends serve; `--check` exits 1 when a committed document has fallen behind ([web services](web-service.md#the-openapi-document-v11)) |
| `fortis fmt --check PATH` / `--write PATH` | files not in canonical layout / rewritten | canonical layout, after rewriting older forms into the forms these pages teach where the module checks and the meaning is unchanged (`--layout`: whitespace only) |
| `fortis effects FILE.ft\|DIR --format json` | one `effects` record per function and method | the inferred effects, the written claims and the `pure`/`noalloc` claims that would also hold ([effects](11-effects.md)) |
| `fortis fmt --claims[=all] --check PATH` / `--write PATH` | `FILE:LINE:COL: NAME: add CLAIMS` / `N claims added` | write those claims, and nothing else, on non-exported functions and methods (`=all`: exported too) |
| `fortis diff OLD NEW [--explain]` | one `guarantee` record per change, then `diff-summary` | what a change does to authority, effects, failures, architecture, claims, coercions, refinements, visibility and API, each `breaking` or `compatible` ([scale](scale.md)) |
| `fortis review OLD NEW\|BASE [--explain]` | the diff's records (a terminal shows the review view) | the same, against a directory or a git revision |
| `fortis trace DIR/ [FEATURE…]` | `trace-feature` and `trace-item` records, then `E-TRC` records | spec items with the code that implements them and the tests that verify them; `fortis view --spec ID DIR` and `--why FILE:LINE` go from one to the other ([scale](scale.md#feature-tracing)) |
| `fortis doc [DIR]` | `E-DOC` records, then `doc-summary`; `--model` prints the documentation model | the package's reference pages and `agent.md`, each declaration with its summary card; checks its documentation's references, failure claims and code ([scale](scale.md#document-a-package)) |
| `fortis agents [DIR]` / `--section NAME` / `--check` | the generated part of `DIR/AGENTS.md` (Markdown); `--check`: one `agents-check` record | the package's briefing, from its checked code: read it before a change, check it after one; when it is out of date, ask the person to write it, since it rewrites the file that instructs you ([scale](scale.md#brief-an-agent)) |
| `fortis lsp`, `fortis mcp [DIR]` | the protocols, over standard input and output | a language server for editors, and a read-only MCP server (`check`, `view`, `explain`, `agents`) for agent hosts ([scale](scale.md)) |

Do not use `--watch` (`fortis check|test|run --watch`; X-1370). It is for a person at a terminal: it runs the command again
at each saved change and never ends by itself, so a tool call that waits for it never returns; and its JSON lines are
the rounds' records with nothing between them, so a round without findings prints nothing and you cannot tell it from
one still running. Run the plain command after each change: it ends, and its exit status is the answer.

Every finding and runtime report is a record first; text is rendered from it, and the stream chooses the form
(JSON lines on a pipe) unless `--format` says otherwise. A JSON line is compact, no space after `,` or `:`: parse it,
never match its text. Schemas and record kinds are in [records](records.md).

A diagnostic record (`reference/schemas/diagnostic.schema.json`), here for a use after a move
(LR 7.4):

```fortis
// reject: E-OWN-020
pure func size(items: owned List[Int]) Int {
  let kept = move items
  return items.count()                // reject: E-OWN-020
}

test "size" {
  expect size(List.of(1, 2)) == 2
}
```

```records
{"class":"Ownership","code":"E-OWN-020","column":10,"fields":{"conflict":"use after move","loan_region":"","place":"items","spans":"items"},"file":"example.ft","line":4,"message":"`items` was moved and is used again (read)","rule":"LANG-07-04","severity":"error","status":"violated"}
```

- `code`: stable; look it up in [codes](codes.md). `rule`: the `LANG-`/`PLAT-`/`PROG-` ID it enforces.
- `status`: `violated` (a proved violation), `unproved` (the checker could not prove a refinement or claim; not
  proof of a bug), `unknown` (a trust boundary).
- `fields`: the class's mandatory fields. `correction`, when present, is an applicable edit:
  `{"kind": …, "edits": [{"file", "line", "column", "end_line", "end_column", "replacement"}]}`.

A runtime failure is written to standard error once, by `report`, by a cleanup, by a scope abandoning a task's
result, or by a failing `try main` (LR 4.6, LR 10.6, LR 12.1, LR 12.5), as
a record with `kind: "runtime-failure"`, the failure's `code` and `payload`, its `origin` (`file`, `function`),
`cause` and `annotations` (the `annotate` trail), `reported_by` (`report`, `main`, `cleanup` or `abandoned`) and
`rule`. Tests write
`test-result` records (`test`, `case`, `status`, `evidence`) and one `test-summary` (`passed`, `failed`).

## The loop

1. Inspect: `fortis view --decls DIR`, `fortis view --symbol NAME DIR`, `fortis view --query Q DIR` (queries:
   `async`, `try`, `async-try`, `pure`, `noalloc`, `trusted`, `recovers`, `editable-params`, `owned-params`,
   `or-fail`, `or-recover`, `catch`, `fail`, `return`, `defer`, `scope`, `capture`, `expect`, `move`, `lambda`,
   `tests`, `errors`, `classes`, `aspect:NAME`).
2. Edit.
3. Check: `fortis check DIR --format json`; the package's `lint:` settings in `project.yaml` apply
   ([modules](04-modules.md#package-and-import-facts)). For each record: read `code`, `rule`, `fields`; apply `correction`
   when present; otherwise use the correction pattern of the code's page.
4. Test: `fortis test DIR --format json`; a failing test is evidence, not an obstacle.
5. Format: `fortis fmt --write DIR`, so inferred facts are printed back and old forms take their reading forms where
   they mean the same: unmarked `editable self` receivers and `fn mut` calls, `return local`, heads without `Void`,
   `main`'s capability parameters, implied `or fail` in tests, `Map.get` keys without `copy`, puns, or-pattern arms,
   checked operators, bare variants (LR 1.1, X-345).
6. Repeat until `check` prints nothing and every test passes.

## Prohibitions

- Do not read `.ft` files with `cat`, `head`, `tail`, `sed -n` or `less`, or search them with `grep` or `rg`; use
  `fortis view`.
- Do not weaken a contract, remove an `expect`, or change an expected output to make a check or test pass.
- Do not lower a threshold or delete an assertion without a visible, approved policy change. That includes
  `lint:` in `project.yaml` and `--coverage-min`: a `--lint-level` or `--lint` flag overrides the file for one
  run only, so pass it to see a baseline result, never to make a strict package pass.
- Do not hand-format Fortis code; run `fortis fmt --write`.
- Do not treat `unproved` as a bug or as safe: add the explicit proof or checked alternative the record names.

## Example notation on these pages

Every `fortis` block is checked by `python3 -I conformance/tools/docset_check.py` on the real toolchain.
First line: `// accept` (both checkers report nothing; it runs: `main` on the interpreter, the VM
and native code with exactly the `output` block shown, or its tests pass on all three; `(exit status N)` when
`main` fails on purpose), `// reject: CODE` (exactly that code on each line carrying the same marker, nothing
else), `// illustrative` (not a program). A `records` block is the exact JSON the checker prints for the block
above it, with the file named `example.ft` (LR 0).

## Pages

| Page | LR |
|---|---|
| [Overview: invariants and notation](01-overview.md) | 1, 2 |
| [Lexical structure](03-lexical.md) | 3 |
| [Modules and packages](04-modules.md) | 4 |
| [Statements and expressions](05-statements.md) | 5 |
| [Types](06-types.md) | 6 |
| [Proving arithmetic and indexing](06-proofs.md) | 6.3, 6.4, 6.7 |
| [Ownership](07-ownership.md) | 7 |
| [Functions and closures](08-functions.md) | 8 |
| [Classes, interfaces, mixins and enums](09-classes.md) | 9 |
| [Outcomes and failures](10-outcomes.md) | 10 |
| [Effects and contracts](11-effects.md) | 11 |
| [Cleanup, async and concurrency](12-async.md) | 12 |
| [Observation](13-observation.md) | 13 |
| [Tests](14-tests.md) | 14 |
| [Core runtime](15-runtime.md) | 15 |
| [Kits and declaration heads](16-kits.md) | 16 |
| [Embedded languages](embedded-languages.md): fenced blocks, the html binding and reserved template regions | 3, 16 |
| [Keywords](appendix-a-keywords.md), [closed decisions](appendix-b-decisions.md), [lowering](appendix-c-lowering.md), [rule index](appendix-d-rules.md) | A, B, C, D |
| [Records](records.md): diagnostic, runtime, test, view and build records | 0 |
| [Codes](codes.md): every diagnostic code with its class, rule, section and correction | all |
| [Glossary](glossary.md): kit, package, toolchain component, head, binding, verifier | E |
| [Coffee shop worked example](worked-example.md): construction order, rules and backend checks | LR 6, LR 8, LR 9, LR 10, LR 11.5, LR 14 |
| [Web services](web-service.md): the `application` head, endpoints, state, configuration and secrets, authentication, logs, metrics and tests over loopback, by rule | LR 4.3, LR 11.8, LR 14, LR 16 |
| [Web apps](web-apps.md): HTML categories, pages, forms, sessions, CSRF, passwords and migrations | LR 3.8, LR 6.13, LR 11.8, LR 14, LR 16 |
| [Production](production.md): tracing, metrics, readiness, limits, proxies, audit and method aspects | LR 11.6, LR 11.8, LR 13, LR 14, LR 16 |
| [Data](data.md): model rules and generated signatures, connection authorities, linear transactions, schema and failures | LR 6.12, LR 11.6, LR 12.4, LR 16 |
| [Working at scale](scale.md): `fortis diff` and `review`, feature tracing, `fortis doc`, a package's briefing (`fortis agents`), the language server and the MCP subset, exit statuses | LR 3.7, LR 4.1, LR 10.8, LR 11.3 |
| [Core library](library.md): every exported operation of the core modules and of the kits that ship with the toolchain, with its effects and contract (generated; human mode: [The core library](../guide/library.md)) | LR 15 |

The skill `skills/fortis-code` (installed with `fortis skill install`) points agents here.
