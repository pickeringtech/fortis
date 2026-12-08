---
name: fortis-code
description: Read, check, fix, format and review Fortis source (.ft files) through the language's own tools and its agent-mode documentation. Use whenever a task involves reading, searching, reviewing, writing or changing Fortis code - `fortis view` replaces cat, sed, head and grep on .ft files, `fortis check --format json` replaces guessing at errors, `docs/agent/codes.md` gives the correction for each record's code, `fortis fmt` lays the code out, `fortis diff` says what a change does to the guarantees, and `fortis trace` links code to its spec items.
---

# Working with Fortis code

Fortis source is read through the language's tools, never through text tools. `fortis view` sees the code as the
compiler does: it knows which `{` opens a body, which word is a keyword used as a name, and where a statement ends.
`grep` and `cat` do not, and they miss what matters in Fortis (parameter modes, effects, failure disposition).

## Read: `fortis view`

Run from the repository root (`bin/fortis`, or `fortis` when installed). It never writes.

| To | Run |
|---|---|
| read a file, a directory or a glob | `fortis view src/orders.ft`, `fortis view src`, `fortis view 'src/**/*.ft'` |
| list declarations (kind, name, modifiers, contracts, aspects, documentation, head) | `fortis view --decls src` |
| read one declaration whole | `fortis view --symbol process src` or `--symbol Order.total` |
| answer a structural question | `fortis view --query async-try src` |
| list the queries | `fortis view --queries` |

The queries answer what text search cannot: `async`, `try`, `async-try`, `pure`, `noalloc`, `trusted`,
`recovers`, `editable-params`, `owned-params`, `or-fail`, `or-recover`, `catch`, `fail`, `return`, `defer`,
`scope`, `capture`, `expect`, `move`, `lambda`, `tests`, `errors`, `classes`, and `aspect:NAME` (`aspect:get` finds
every `@get` route). Each answer is `file:line:column: name`.

Add `--json` for machine-readable output: one JSON object per line, with `kind` one of `line`, `declaration`,
`symbol`, `match` or `query`. JSON is the primary form, and the terminal highlighting is derived from it.

## Check: `fortis check --format json`

`fortis check FILE.ft` or `fortis check DIR` runs every static check: syntax, names, types, ownership,
obligations, effects, contracts and aspects. With `--format json`, each finding is one record per line. A record
has `code` (for example `E-OWN-001`, LR 7.5), `class`, `rule` (the Language Reference rule it enforces), `file`, `line`,
`column`, `message`, `status` (`violated`, `unproved` or `unknown`) and class-specific `fields`; the schema is
`reference/schemas/diagnostic.schema.json`. A record with a `correction` carries the exact edit that fixes it.
Read the record before changing code: `unproved` means the checker could not prove a refinement, not that the
code is wrong. Run `fortis test FILE.ft` or `fortis test DIR` for the tests.

## Format: `fortis fmt`

`fortis fmt --check PATH` lists the files that are not in their canonical form, and `fortis fmt --write PATH` writes
it. That is more than whitespace: it puts modifiers in their order (`try pure` becomes `pure try`), prints back the
facts the checker inferred, and rewrites old forms into the reading forms that mean the same (a named argument that
repeats its local becomes a pun, `Box(n: n)` becomes `Box(n)`), counting those rewrites on standard error. Every
change keeps the program's meaning: it refuses, and writes nothing, if a result would not be the same program.
`fortis fmt --layout` changes only whitespace.

## Review a change: `fortis diff`

`fortis diff OLD NEW` checks two versions of a file or a package and writes one `guarantee` record per change,
then a `diff-summary`: authority, effects, failures, architecture, claims, refinements, visibility and API, each
change `breaking`, `compatible` or `none` (not exported). Only the changes LR 4.4 lists are `compatible`; removing
`try` or `async`, widening a function's parameter range or adding `pure` to it, or adding any member to an exported type is `breaking`. Keep the old version as a copy of the file or the package
directory before you edit, and run it after: a `breaking` record, or new authority or effects you did not intend, is
a change to explain or undo. Add `--explain` for the line that brings each change. The status is 0 whenever both
versions check, so read the records, not the status; the fields are in `docs/agent/records.md`.

## Trace a feature: `fortis trace`

A package whose `project.yaml` has `specs:` and `features:` links code to its spec items: a declaration's
documentation comment has a line `implements CHK-01`, a test's has `verifies CHK-01`. Before implementing an item,
read it with `fortis view --spec CHK-01 DIR/`; after, add the `implements` and `verifies` lines and run
`fortis trace DIR/` (the directory is written with a `/`). It lists each item's code and tests, and its `E-TRC`
records give a broken link or a missing item; `fortis view --why FILE:LINE` names the items a line serves.
`docs/agent/scale.md` states the rules.

## Rules, codes and corrections: the agent mode

The documentation's agent mode, `docs/agent/` (start at `docs/agent/README.md`), states every rule of the Language
Reference by ID, one page per section, with the diagnostic codes of that section and a rejected-then-accepted
pair of programs for each correction. Every example there is checked and run by the real toolchain.

| To | Read |
|---|---|
| fix a record | `docs/agent/codes.md`: the code's class, rule, Language Reference section, trigger and correction, with a link to its correction pair |
| read a record's fields | `docs/agent/records.md`: the diagnostic record and every runtime record (failures, tests, observation, builds) |
| know the rules of a construct | `docs/agent/NN-*.md`: the rules of Language Reference section NN by ID |
| check a rule's exact words | `docs/Fortis_Language_Reference.md`, the source of truth: `LR 7.3` is its section 7.3 |

A correction pattern shows the smallest change that satisfies the rule. Apply the one whose trigger matches the
record's `code` and `fields`; when the record has a `correction`, apply that edit. Never apply a pattern that
weakens a claim (`pure`, `noalloc`, a contract) or discards an outcome to silence a record.

## Web services

A service is one package whose entry module declares an `application` head; `docs/agent/web-service.md` states its
forms by rule, and `examples/showcase/v0.3.0-orders-service` is the reference program.

| To | Run or read |
|---|---|
| list the routes | `fortis view --query aspect:get src` (and `aspect:post`, `aspect:put`, `aspect:patch`, `aspect:delete`) |
| see what the head becomes | `fortisc elaborate src/main.ft`: the class with `run` and `start` |
| test it over loopback | `fortis test DIR`, `fortisc test DIR`, `fortisc native DIR --tests`: each test starts it with `App.start(network, ...)` |
| read what it wrote | the access record and every `request.log` record, JSON lines on standard error, carry the request's ID |

Follow the connections, not names: the head's `routes:` lists every endpoint, `state:` is the type whose methods
they are, `caller:` the type of `who`, and `main` builds the configuration, the authenticator and the state with
calls. Never put a secret in a log field, a metric label or a response; a `Secret` field is set only from `.env` or
the environment.

## Prohibitions

- Do not read `.ft` files with `cat`, `head`, `tail`, `sed -n` or `less`, and do not search them with `grep` or
  `rg`. Use `fortis view`.
- Do not weaken a contract, remove an `expect`, or change an expected output to make a check or test pass.
- Do not hand-format Fortis code; run `fortis fmt --write`.
