# Working at scale, by rule

<!-- covers: LR 4.1 -->
*Agent mode. Human mode: [Work at scale](../guide/scale.md). Source of truth: LR 4.1, LR 10.8 and LR 11.3, and the
[Platform Specification](../Fortis_Platform_Specification.md) 11.4. Records: [records.md](records.md). Codes:
[codes.md](codes.md).*

Reference package: [v0.9.0-checkout](../../examples/showcase/v0.9.0-checkout/): `checkout/` (a feature, its spec,
`implements` and `verifies` lines) and `before/` (the same package before one change). Its `check.py` compares
every output the human page shows with the tools' own. Every tool here is read-only and writes no file;
`fortis run --vm` runs a program, which writes only through its own capabilities.

## Commands

<!-- no-citation: the toolchain's commands, their streams and statuses; each rule they apply is cited in the sections below -->

Output on a pipe or with `--format json` is JSON lines; on a terminal or with `--format text`, text rendered from the
same records.

| Command | Output (JSON) | Exit status | Use |
|---|---|---|---|
| `fortis diff OLD NEW [--explain]` (two `.ft` files or two package directories) | one `guarantee` record per change, then `diff-summary`; a version that does not check: its diagnostic records | 0 both check (changed or not); 1 a version does not check; 2 invalid invocation | what a change does to authority, effects, failures, architecture, claims, refinements, visibility and API |
| `fortis review OLD NEW \| BASE [--explain]` | the diff's records, unchanged | 0; 1; 2; 4 the diff's output is unreadable | the review view: per declaration, authority first, then the summary, then unified hunks; BASE is a git revision, compared with the working tree's package holding the current directory |
| `fortis view --review FILE [--json]` | `line` records with `markers` | 0 | one file, markers classed `routine` (`copy`, `alias`, `move`) or `exceptional` (`editable`, `trusted`); text `MARK LINE TEXT`, `!` for exceptional |
| `fortis trace DIR [FEATURE...]` | `trace-feature` and `trace-item` rows, then `E-TRC` records | 0; 1 an error record, a refused manifest, or a module the syntax check refuses (then its records alone, as `check` gives them, and no rows); 2 invalid invocation | spec items with their code and tests; `DIR` contains `/` or `.`; other words name features (none: all) |
| `fortis view --spec ID [DIR] [--json]` | one `spec-item` record | 0; 1 `DIR` (the current directory when left out) holds no manifest that reads, or a module the syntax check refuses, with its records alone; 2 no such item | an item, its features, text, implementers and verifiers |
| `fortis view --why FILE:LINE [--json]` | one `why` record | 0; 1 the line is in no declaration, or a module of the package is one the syntax check refuses (its records alone); 2 the file is in no package or is not a module | the declaration holding a line, its features and its links |
| `fortis lsp` | LSP 3.17 over stdin/stdout | 0 after `shutdown` and `exit`, else 1 | editor diagnostics, quick fixes, formatting, outline |
| `fortis mcp [DIR]` | MCP over stdin/stdout, newline-delimited JSON-RPC 2.0 | 0 when its input ends; 2 when `DIR` (the current directory when left out) is a file or does not exist | `check`, `view`, `explain` for an agent host |
| `fortis run --vm PATH [--] ARGS` | the program's output on stdout; runtime records on stderr | the program's own (below) | run `main` on the development VM |

## Exit statuses

| Status | A program (`fortis run`, `fortis run --vm`, a native executable; LR 10.8) | A toolchain command |
|---|---|---|
| 0 | `main` returned | success |
| 1 | a failure escaped `main` (one `runtime-failure` record) | records with an error, or a failed test |
| 2 | a dynamic check the static checks should have excluded stopped it | invalid invocation |
| 3 | a defect ended it, after its `defect` record | infrastructure or a dependency unavailable, for example `fortisc` not built (Programme 9.2) |

A program's statuses are the same on every backend (LR 10.8). Do not read a command's status as the program's, or
the reverse.

## Diff and review

| Rule | Source |
|---|---|
| Both versions are checked first; a version that does not check gives its records and status 1. Declarations match by qualified name (`module.f`, `module.Type.m`); a rename is a removal and an addition. A type's members are declarations: methods (a mixin's included, placed in the mixin), fields, associated constants, conversions, its cleanup. A parameter's default, a field's initialiser and the aspects applied (`@ignorable`) are part of the head. A module of a package is its path, and a declaration of its own whose visibility is its listing in `exports:`; two files of one package give what the two packages give for that module. | LR 4.2, LR 4.4 |
| Groups, in this order: `authority` (capability-typed parameters and fields; LR 11.6), `effects` (inferred, `alloc` included; LR 11.1), `failures` (LR 10.1; `...` ends a set with no written `fails` bound, which a caller in another module sees open, LR 8.4), `architecture` (layer, ports, adapters; LR 4.7), `claims` (the modifiers and contracts a head writes; LR 11.2), `refinements` (a parameter's, result's or field's range, or one nested in its type: a type argument, a tuple element, a function type's parameter or result; LR 6.3), `visibility` (LR 4.4), `api` (exported declarations added, removed or with a new head). | LR 11.1, LR 11.2, LR 11.6 |
| `change`: `added`, `removed`, `widened`, `narrowed`, `changed`. `compatibility`: `none` for a declaration exported in neither version (except a member added to an exported type) and for architecture. Otherwise `compatible` only for LR 4.4's list: an exported top-level declaration added, or a declaration, member or module (by `exports:`) made exported; for a function or a method of a class or an enum, effects, failures or used authority removed, a default given to a parameter; for an instance method, a parameter range widened, a result range narrowed, `pure` or `noalloc` added; a default given to a field; authority a type reaches removed. Everything else is `breaking`: `try`, `async` or `recovers` written or removed, a function's or an associated function's parameter range widened, result range narrowed or `pure` or `noalloc` added (a function value's type must match: `let mut f = plain; f = move g`), any change to an interface member, a default removed or changed, a member added to an exported type whatever its visibility or default. | LR 4.4 |
| Across a module boundary a caller relies only on written claims: a callee that loses `pure` adds `mutate`, `nondet` and `block` to its callers in other modules (the reference package's `main.main`). Review those callers too. | LR 11.3 |
| `--explain` adds `explain: [{file, line, column, reason}]`, one entry per fact added, then per fact removed: the parameter or field that brings authority, the expression that brings an effect or failure, the head that lost a claim. | LR 11.3 |
| `fortis review BASE` reads BASE's files with git into a temporary directory, removed when it ends; its records name the working tree's files by their path in the package and BASE's as `BASE:path` (`git show` reads that form). | LR 4.1 |

## Feature tracing

| Rule | Source |
|---|---|
| Manifest: `specs: [DIR, ...]` (or one directory), `features:` with one flow line per feature, `name: { spec: FILE.md, modules: [PREFIX, ...] }`; paths inside the package. `fortis check` checks the shape only (`E-NAM-001`) and never reads specs or links. | LR 4.1 |
| Item: a Markdown heading outside fences whose first word is an ID (`[A-Z][A-Z0-9]*(-[A-Z0-9]+)+`, for example `CHK-03`); its text runs to the next heading of the same or a higher level. | LR 4.1 |
| Link: a documentation-comment line `implements ID, ...` on a declaration, `verifies ID, ...` on a test or property. A line whose first word after the verb is not an ID is prose. A member with no links shows its owner's (`through`). | LR 4.1 |
| `E-TRC-001` (error): a link names no item. `E-TRC-004` (error): a missing spec or `specs:` directory, an unmatched module prefix, a shared ID, `verifies` on a non-test, `implements` on a test, a link line no declaration's documentation holds (above a conversion, an `examples` test or a variant, in a body, or apart). `E-TRC-002` (warning): an item of a traced feature nothing implements. `E-TRC-003` (warning): an exported top-level declaration of a traced feature's modules with no `implements` line on it or a member. | LR 4.1 |
| "not verified" in the table is not a record: an item with code and no test is a gap to judge, not an error. | LR 4.1 |

Workflow: before implementing an item, `fortis view --spec ID DIR`; after, add the `implements` line, a test with
`verifies`, and run `fortis trace DIR/` until it reports no error and the item shows its code and its test.

## Language server

| Capability | Behaviour | Source |
|---|---|---|
| Package | the nearest `project.yaml` whose `src/` or `tests/` holds the file; a file outside every package is checked alone, as `fortis check FILE` | Platform 11.4 |
| Sync | full document; queued changes to a document are coalesced; a request is answered after every earlier change is checked | Platform 11.4 |
| Diagnostics | every record, ranged over the token at its position, published for the file it names, with the record itself as `data`; equal to `fortis check` on the same text | Platform 11.4 |
| Code actions | one `quickfix` per record `correction`, never preferred | Platform 11.4 |
| Formatting | whole document, `fortis fmt`'s output; a refusal is error -32803 with `fmt`'s message | Platform 11.4 |
| Outline | `fortis view --decls`, members under their owner | Platform 11.4 |
| Not offered | hover, definition, references, rename | Platform 11.4 |
| Positions | UTF-32 when the client offers it, else UTF-16 | Platform 11.4 |

Neovim 0.11+: `vim.filetype.add({ extension = { ft = "fortis" } })`, then
`vim.lsp.config("fortis", { cmd = { "fortis", "lsp" }, filetypes = { "fortis" }, root_markers = { "project.yaml" } })`
and `vim.lsp.enable("fortis")` (Platform 11.4).

## MCP subset

| Tool | Arguments | Result (`structuredContent`; the text content is the same JSON) | Source |
|---|---|---|---|
| `check` | `path` (optional): a file or the package | `records` (as `fortis check --format json`), `snapshot` | Platform 11.4 |
| `view` | `path`; at most one of `decls`, `symbol`, `query`, `queries` | `lines` (as `fortis view --json`), `snapshot` | Platform 11.4 |
| `explain` | `code`, or `function` (with an optional `path`) | `rows`: the code's rows of codes.md, or the function's `effects` rows; `records` for a rejected target; `snapshot` | Platform 11.4 |

- Every tool result carries `snapshot` (SHA-256 over the workspace's module paths and texts, manifests and
  lockfile included), taken after re-reading the files from disk; `initialize`, `ping` and `tools/list` carry
  none. Compare snapshots to know whether two answers describe the same text (Platform 11.4).
- Unknown tools and invalid arguments are JSON-RPC error -32602; a tool that cannot answer returns `isError: true`
  with `error` and the snapshot. A `path` is relative to the server's working directory, not to `DIR`, and must
  lie inside `DIR`: `fortis mcp checkout`, started in the reference package's directory, takes
  `checkout/src/orders.ft` (Platform 11.4).
- Revisions served: 2025-06-18, 2025-03-26, 2024-11-05. No write tool: edit files through the host (Platform 11.4).
- The `view` tool starts `fortis view` as a child process, so the server needs process creation (D-1727). For that
  reason the [skill](../../skills/fortis-code/SKILL.md) does not name `fortis mcp`; a host starts it from its own
  configuration, for example `{"mcpServers": {"fortis": {"command": "fortis", "args": ["mcp", "."]}}}`
  (Platform 11.4).
