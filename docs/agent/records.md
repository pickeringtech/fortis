# Records

<!-- covers: LR 0 -->
*Agent mode. Source of truth: the schema `reference/schemas/diagnostic.schema.json`, and LR 10.6, LR 10.8, LR 13
and LR 14 for the runtime records.*

Every finding, runtime failure report, test result and observation the toolchain produces is a record first: a
JSON object of a known kind, from which the text a person sees is rendered. Read the
record, not the text.

## Streams

| Situation | What is written |
|---|---|
| standard output is a pipe | one JSON object per line |
| standard output is a terminal | text rendered from the same record |
| `--format json` / `--format text` | forces that rendering |
| a running program's records (failure reports, defects, logs, observation frames and events) | standard error, same rule; the program's own output is standard output (LR 4.6) |

Where each command writes, as the toolchain does today:

| Command | Standard output | Standard error |
|---|---|---|
| `fortis check`, `fortisc check` | diagnostic records, a project.yaml's refusal included | — |
| `fortis run`, a native executable | the program's output | the diagnostic records of a program that does not check, a project.yaml's refusal included (D-906, D-2311); runtime records; a native executable takes no `--format`: text on a terminal, JSON lines otherwise (X-1365) |
| `fortis test` (interpreter) | the `test-summary` record, then any `coverage` records | `test-result` and other runtime records |
| `fortisc test` (VM) | the `test-summary` record, then any `coverage` records | `test-result` and other runtime records, as `fortis test` writes them |
| `fortis test --mutants`, `fortisc test --mutants` | one `mutant` record per mutant, then the `mutation-summary` record | why the unchanged tests do not pass, if they do not |
| `fortis build`, `fortisc build` | the `build` record (with `--emit-only`, the `emit` record), or the diagnostic records of a program that does not check, a project.yaml's refusal included (D-1878) | why a build stopped that no record says |
| `fortisc vm` | the conformance format: `=== FILE`, `observed: …` (output lines joined by `\|`), `trace: …`, `record: …`, `failure-record: …`, when the program ends | each `runtime-failure` record once: a hosted service's handler's when it reports it, as native code writes it (D-1860), every other when the program ends |
| `fortis effects`, `fortisc effects` | the diagnostic records of a rejected target, then one `effects` record per function and method: `file`, `line`, `column`, `name`, `exported`, `implements`, `inferred`, `written`, `could_be`, `adds` ([effects](11-effects.md)) | — |
| `fortis diff`, `fortisc diff` | the diagnostic records of a version that does not check; otherwise one `guarantee` record per change, then the `diff-summary` record ([below](#fortis-diff-records)) | an invalid invocation's usage |
| `fortis review OLD NEW`, `fortis review BASE` | on a pipe or with `--format json`, the diff's records unchanged; on a terminal, the review view ([scale](scale.md#diff-and-review)) | an invalid invocation's usage |
| `fortis run --vm` | the program's output | diagnostic and runtime records, as `fortis run` writes them, each when the program writes it (X-1296) |
| `fortis trace` | one `trace-feature` record per traced feature, each followed by a `trace-item` record per item of its spec, then the `E-TRC` diagnostic records ([below](#tracing-records)) | an invalid invocation's usage |
| `fortis doc [DIR]` | the `E-DOC` diagnostic records, then one `doc-summary` record (`pages`, `warnings`, `index`, `agent`); with `--model`, the documentation model ([below](#documentation-records)) and nothing is written | an invalid invocation's usage; a package that does not check prints its diagnostic records on standard output instead, and writes no page |
| `fortis agents [DIR]`, `--section NAME` | the generated part of `DIR/AGENTS.md` as the code stands, or one section, as Markdown; a package that does not check prints its diagnostic records instead | an invalid invocation's usage |
| `fortis agents [DIR] --check` | on a pipe or with `--format json` one `agents-check` record ([below](#briefing-records)), on a terminal its line and difference; a package that does not check prints its diagnostic records instead | an invalid invocation's usage; a file it cannot read (exit status 3) |
| `fortis agents [DIR] --write` | one line of text, whatever `--format`: `AGENTS.md: generated part written`, or `unchanged` | why nothing was written: a link, a file that is not regular or not UTF-8, or malformed markers (with the line) |
| `fortis view --spec ID`, `fortis view --why FILE:LINE` (`--json`) | one `spec-item` or `why` record ([below](#tracing-records)) | why there is none |
| `fortis lsp`, `fortis mcp` | the protocol's messages only (LSP's Content-Length framing; MCP's JSON-RPC lines) | an invalid invocation's usage, or why the server could not start |
| `fortis metrics --definitions [DIR\|FILE.ft]` | the diagnostic records of a program that does not check; otherwise its telemetry definition: on a pipe or with `--format json` one JSON document, not JSON lines ([below](#the-telemetry-definition)), on a terminal its text | an invalid invocation's usage; why there is no definition |
| `fortis metrics [DIR]` (`--once`, `--window S`, `--interval S`, `--url URL`, `--all`) | the diagnostic records of a package that does not check, or the record of one that serves no `/metrics`; otherwise, on a pipe or with `--format json`, one `metrics-snapshot` record per reading ([below](#the-metrics-snapshot)), on a terminal the screen, redrawn in place | an invalid invocation's usage; why the service's address cannot be told |

Every JSON line is compact: keys in sorted order, no space after `,` or `:`, one record a line, on every command of
both toolchains and every backend (since v1.1.0; the values are those of v1.0.0, whose lines had a space after each
`,` and `:`). Read a line as JSON and never match its text: whitespace is not part of a record. A diagnostic record
writes each character as itself; a runtime record's line is ASCII, each other character a `\uXXXX` escape.

A finding has one identity: `fortis check`, the daemon and the agent protocol produce byte-equal records for the
same snapshot. `fortis check` (the reference checker) and `fortisc check` (the
production checker) print records of this one schema, with the same codes at the same lines.

## Diagnostic records

Schema: `reference/schemas/diagnostic.schema.json`. Both validators use this schema and reject a malformed
record before deserialisation can repair its class or fields (LR 4.1; X-810). Existing kit classes and
additional fields remain accepted. A correction needs a kind and a non-empty array of complete typed edits.

| Field | Type | Meaning |
|---|---|---|
| `code` | string | stable diagnostic code, `E-XXX-NNN` |
| `class` | string | the diagnostic class (table below) |
| `rule` | string | the normative rule the record enforces (`LANG-`, `PROG-` or `PLAT-` ID) |
| `file`, `line`, `column` | string, integer, integer | primary location, the user's nearest responsible operation (1-based) |
| `severity` | `error` or `warning` | a warning does not fail the check |
| `status` | `violated`, `unproved` or `unknown` | a proved violation, an inability to prove, an unknown trust boundary |
| `message` | string | one-line explanation |
| `fields` | object | the class's mandatory fields |
| `correction` | object, optional | `{kind, edits: [{file, line, column, end_line, end_column, replacement}]}`, an applicable edit |

`unproved` means the checker could not prove a bound, not that the program is wrong: supply the proof or use the
checked alternative the message names (LR 6.3). A `correction`'s `kind` is a short
description of the edit (for example `add the marker`). A record carries a correction only where applying it fixes
the record and adds none: no `try `, `async ` or `recovers ` for a function that another use, an interface or
another module would then see change type (nor `recovers ` for a lambda passed where a plain `fn` is expected), no
`move ` of a local used again, in an interpolation hole too (`copy ` instead, where the type allows and the function
is not `noalloc`), no `editable ` on a root that cannot change, and no map `set` whose key or value the map's types refuse
(D-1893, D-2012, D-2052). An edit's text is spliced from the source as written, so a string literal inside it keeps its
text (D-2013). A fix preserves behaviour, changes it or weakens a
contract, but today's records do not carry that class, so judge it from the edit itself; the compiler never
removes `noalloc` or a security requirement to make code compile, and an agent never applies an edit that weakens
a claim.

### Classes and mandatory fields

| Class | Code prefix | Mandatory `fields` | Correction |
|---|---|---|---|
| Type | `E-TYP`, `E-FORM`, `E-MIX-001` (LR 6.10) | `expected_type`, `actual_type`, `primary_span` | behaviour-preserving or behaviour-changing fix |
| Ownership | `E-OWN` | `place`, `conflict`, `spans`, `loan_region` | marker, block restructuring, `copy` |
| Obligation | `E-OBL`, `E-ERR-001` (LR 5.4) | `obligation_origin`, `unconsumed_path` | `or fail`, `or recover`, `report`, `match` |
| Effect | `E-EFF` | `required_contract`, `violating_effect`, `witness_path` | contract-weakening or behaviour-changing fix |
| Refinement unproved | `E-REF` | `required_range`, `proved_interval`, `widening_point` | a checked operator (`a + b or fail`), `validate` |
| Unsupported shape | `E-OWN-090` (LR 7.10) | `lowering_row` | none (restructure) |
| Resource limit | `E-LIM` | `budget`, `operation` | none |
| Internal defect | `E-INT` | `reproduction` | none |
| Syntax | `E-SYN` | `expected_tokens`, `found_token` | where the grammar allows one |
| Names and modules | `E-NAM` | `name`, `candidates` | import, rename |
| Patterns | `E-MAT` | `missing_variants`, `arm_set` | add arms |
| Closures | `E-FUN` | `violation`, `capture_span`, `use_span` | capture entry, stronger kind |
| Defer and async | `E-DEF`, `E-ASY` | `offending_statement`, `rule_reference` | move the statement out of `defer`, add an `await` site |
| Observation | `E-OBS` | `frame_field`, `exit_path` | add or remove `capture` |
| Dependency injection (kit, Platform 3) | `E-DI` | `consumer`, `slot`, `candidates` | target, `replaces`, `lifetime:` |
| Testing | `E-TST` | `type`, `reason` | constructible domain or explicit cases |
| Telemetry (kit, Platform 6.4) | `E-TEL` | `plan_line`, `projection`, `field` | `bind_at`, a new metric name, a new schema version |
| HTTP (kit, Platform 4) | `E-HTTP`, `W-HTTP` | `endpoint`, `route`, `subject` | none (fix the route template, a parameter's type or name, or the aspect's arguments) |
| Tracing (`fortis trace` only, LR 4.1) | `E-TRC` | `item` (the item's ID, or empty), `subject` (the spec file or the declaration), `features` | none (fix the link, the item, or the manifest's `features:` line) |
| Documentation (`fortis doc` and the language server only, LR 3.7) | `E-DOC` | `reference` (the span's text, or the block's first line), `subject` (the declaration, as `fortis diff` names it), `candidates` | replace the span with the one close candidate; tag a block `text` |

Every code, its class, its rule and its correction pattern: [codes.md](codes.md).

### Short records

`fortis check --format json --short` and `fortisc check --format json --short` write each diagnostic record in its
short form: a field whose value is the `default` the schema publishes for it is left out (since v1.1.0). The schema
gives `severity` the default `error` and `status` the default `violated`, and gives some mandatory fields of a class
their empty value, `""` or `[]`, in the class's branch of `allOf` (`loan_region` of Ownership, `widening_point` and
`proved_interval` of Refinement unproved, `candidates` and `name` of Names and modules, `expected_tokens` and
`found_token` of Syntax, among others). To read a short record, put back each field it lacks from its default: the
result is the full record, the same values `--format json` writes. A record of any other kind (a runtime record,
`effects`, `guarantee`) and every other command's records are written whole. Without `--short` every record is whole:
the full records stay the default, since a field is never removed from them (LR 4.8).

The record of the [example above](#example-a-violation) in its short form:

```json
{"class":"Names and modules","code":"E-NAM-002","column":3,"fields":{"candidates":["let mut"],"name":"x"},"file":"example.ft","line":4,"message":"`x` is immutable","rule":"LANG-05-01"}
```

### Example: a violation

The record for an assignment to an immutable binding (LR 5.1):

```fortis
// reject: E-NAM-002
pure func next(n: Int<0..9>) Int {
  let x = n
  x = 1                     // reject: E-NAM-002
  return x
}

test "next" {
  expect next(1) == 1
}
```

```records
{"class":"Names and modules","code":"E-NAM-002","column":3,"fields":{"candidates":["let mut"],"name":"x"},"file":"example.ft","line":4,"message":"`x` is immutable","rule":"LANG-05-01","severity":"error","status":"violated"}
```

### Example: an unproved bound

An integer `+` the checker cannot prove in range is `E-REF-002` with status `unproved`; `proved_interval` is what
the checker established and `required_range` what the type needs (LR 6.4):

```fortis
// reject: E-REF-002
pure func sum(a: Int, b: Int) Int {
  return a + b              // reject: E-REF-002
}

test "sum" {
  expect sum(1, 2) == 3
}
```

```records
{"class":"Refinement unproved","code":"E-REF-002","column":12,"fields":{"proved_interval":"[-18446744073709551616, 18446744073709551614]","required_range":"[-9223372036854775808, 9223372036854775807]","widening_point":""},"file":"example.ft","line":3,"message":"`+` may overflow Int: operands [-9223372036854775808, 9223372036854775807] and [-9223372036854775808, 9223372036854775807] give [-18446744073709551616, 18446744073709551614]; use Int.add, or write the operator as the checked operation: `a + b or fail` (or `or recover`, `catch`)","rule":"LANG-06-02","severity":"error","status":"unproved"}
```

### Example: a record with a correction

The text rendering lists the fields, then the correction's `kind` and each edit as
`file:line:column-end_line:end_column -> "replacement"`. A missing ownership marker (LR 7.5):

```fortis
// reject: E-OWN-001
class Note {
  export text: String
}

test "note" {
  let a = Note(text: "x")
  let b = a                 // reject: E-OWN-001
  expect b.text == "x"
}
```

```output
example.ft:8:11: error E-OWN-001 [LANG-07-01] (Ownership, violated): `a` is an existing ownership-bearing place: write `copy a`, `alias a` or `move a`
    conflict: "marker required"
    loan_region: ""
    place: "a"
    spans: "a"
    correction: add the marker
      example.ft:8:11-8:11 -> "copy "
```

The edit inserts `copy ` (a behaviour-preserving choice); `move a` or `alias a` are the other repairs the message
names, chosen by what the code does with `a` afterwards (LR 7.5).

## Runtime records

Written while a program or its tests run (see Streams above for where each command writes them). The schemas are
`interpreter/records.py`; field values below are real records of the reference toolchain.

| `kind` | Written when | Fields | Source |
|---|---|---|---|
| `audit` | `reveal(secret, cap:)` returns a value | `event` (`secret.reveal`), `secret` (the fingerprint), `at` (`file:line` of the call) | Platform 8.1 |
| `runtime-failure` | `report f`, a failure reported during cleanup, a failure in a task result the scope abandoned or the host supervisor consumed, or a failing `try main` (exactly one report, exit status 1) | `code`, `message`, `payload`, `origin` (`file`, `function`, `line`, `module`: where the failure first appeared in the program), `cause`, `annotations`, `reported_by` (`report`, `main`, `cleanup`, `abandoned`, `supervisor`), `task` for a supervisor report, `rule` (`LANG-10-07`); text `failure CODE in FUNCTION at FILE:LINE (FIELD: VALUE): MESSAGE`, the fields in the order the `error` declares them, then a `  note:` line per annotation; in the text, a control character or a U+2028 or U+2029 of the code, the place, a value, the message or a note is escaped (`\n`, `\t`, `\r`, `\0`, else `\u{HEX}`); every runtime record's JSON line is ASCII, each other character a `\uXXXX` escape, the same bytes on every backend (X-1295) | LR 4.6, LR 10.3, LR 10.6, LR 12.1, LR 12.5, LR 12.6 |
| `defect` | a defect terminates a task | `class` (`stack_exhaustion`, …), `task`, `rule` | LR 10.8 |
| `observation-frame` | an observed activation completes | `schema`, `function`, `outcome`, `fields`, `truncated`, `start` (Unix nanoseconds), `duration` (monotonic nanoseconds), `rule` | LR 13 |
| `observation-event` | a `record` statement runs | `schema`, `fields`, `rule` | LR 13 |
| `log` | a `log.info`, `log.warn` or `log.error` statement runs; text `warn: a fallback was taken`, or with fields `info: order placed (id: 3, large: false)` | `level` (`info`, `warn`, `error`), `message`, `function`, `rule` (`LANG-13-04`), and `fields` (each named field's text) when the statement names any; written through a request's `Logger`, also `request` and `route`, text ending `[request <id> <route>]`; through a run's (`run.log`), `job` and `run`, text ending `[job <name> run <id>]`. The host's own records of a stop are `log` records of the job: `warn` `waiting runs dropped at shutdown` with `fields` `reason` `job.dropped` and `count`, one per job that had runs waiting; `error` `job still running at the shutdown deadline` with `job` and `run` (X-1410) | LR 13, Platform 5.5, 6.6 |
| `access` | the host has answered a request (one record per request); text `access: POST /orders 422 in 0.003s failed orders.too_many [request 01HZ]` | `request`, `method`, `route` (the template), `status`, `duration` (decimal seconds), `failure` (the failure code, when the request failed), `rule` (`PLAT-04-06`) | Platform 6.6 |
| `job` | a run of a job or schedule has ended an attempt, or an occurrence of a schedule was skipped (one record each, as `access` is per request); text `job: shop.orders.OrderBook.sendReceipt attempt 1 retrying in 2s after 0.004s failed network.unreachable [run 5f0c...]`, or `job: main.Book.purge skipped` | `job` (the module-qualified name), `trigger` (`queue`, `schedule`), `outcome` (`succeeded`, `retrying`, `failed`, `skipped`), `rule` (`PLAT-05-06`); for a run, `run` (32 hexadecimal digits, the same for every attempt), `attempt` (from 1) and `duration` (decimal seconds); `failure` (the code) when it failed; `retry` (decimal seconds until the next attempt) when retrying; `trace` when tracing is on. A skipped occurrence has no `run`, `attempt` or `duration`; a run that fails after a stop has begun is `failed`, since no retry starts then. A payload is never written (X-1410) | Platform 5.5 |
| `test-result` | each test, table row or aggregate property result | `test`, `case`, `status` (`pass`, `fail`, `error`), `evidence` (actual and expected displays, expectation line and column; a snapshot assertion adds `snapshot`, its file, and on a mismatch `diff`, its changed lines), `rule` | LR 14 |
| `property-failure` | a property or fuzz target fails | `test`, `mode`, `seed`, `case`, `original`, `minimal` (the shrunk input), `protocol`, `domain`, `inputs`, `shrinks`, `attempts`, `budget_ended`, `evidence`, `replay` (the command that replays it), `rule`; text `  minimal failing input (MODE seed SEED, N shrinks from ORIGINAL): MINIMAL` then `  replay: COMMAND`, each input's JSON in the order the property declares its parameters (D-1960) | LR 14 |
| `test-summary` | end of a test run | `passed`, `failed`, `rule` | LR 14 |
| `coverage` | after the `test-summary` of a `fortis test` or `fortisc test` run with `--coverage`, `--coverage-min` or `--coverage-out`, on standard output: one per module, then one with `module` `total` and an empty `file` (schema `reference/schemas/coverage.schema.json`) | `module`, `file`, `lines`, `branches`, `failures` (each `hit`, `total`), `line_hits` (`line`, `hit`), `branch_hits` (`line`, `column`, `kind`, `outcome`, `hit`), `failure_hits` (`function`, `failure`, `hit`), `rule` | LR 14 |
| `mutant` | each mutant of a `test --mutants` run, in order (file, line, column, operator) | `id` (`FILE:LINE:COLUMN:OPERATOR`), `file`, `line`, `column`, `operator`, `original`, `mutated`, `status` (`killed`, `survived`, `no-coverage`, `timeout`, `stillborn`), `hint` (a string for a survivor whose operator gives one, else null), `rule` | R29, X-852 to X-854 |
| `mutation-summary` | the end of a `test --mutants` run | `mutants`, `killed`, `survived`, `no_coverage`, `timeout`, `stillborn`, `score` (killed and timed out of all but the stillborn, one decimal place, as a string), `rule` | R29, X-854 |
| `task-lifecycle` | a never-polled future is discarded, or a task is cancelled before it starts (`state` `not_started`) | `function`, `state`, `rule` | LR 12.3, LR 13 |
| `task-completion` | a detached task completes, as its supervisor observes it | `task`, `outcome`, `rule` | LR 12.6 |
| `buffer-overflow` | the task reporter's buffer overflowed: one record, its `dropped` count growing | `bound`, `dropped`, `rule` | LR 15 |
| `executor-trace` | a native program run with `FORTIS_TRACE=1` | `events` (`launch`, `start`, `suspend`, `resume`, `complete`, `join`, `loans-end`) | LR 12.5 |
| `build` | `fortis build` / `fortisc build` finishes | `binary`, `manifest` | LR 1 |
| `emit` | `fortis build --emit-only` has written the generated crate, building nothing | `program`, `crate` | LR 1 |

All three backends use structured test evidence and count a property as one aggregate result. A failing
property retains its case index, typed inputs and replay data (LR 14, X-766, X-767). Other record differences
remain in D-57. Match on `kind`, `code`, `test` and `status`.

Captured field values leave the process only through the Telemetry kit's pipeline; with no telemetry plan the
task reporter writes a frame's schema, outcome class and duration but never a captured value (`fields` is empty),
and `FORTIS_TELEMETRY=permit-all` is the explicit development plan that writes them unchanged (LR 15).

A failure's `origin` is where it first appeared as the value of an expression written in the program: an error's
constructor, or the call, conversion or operator that received it from the runtime library. `line` is that
expression's line, `function` and `module` the function and module whose body holds it (a standalone file is module
`main`), and `file` that module's file. A failure that never reached such an expression names the function that
reported it, with `line` 0 and `module` empty (LR 10.3; D-57.3). `origin.file` is never an absolute path, on any
backend, so an executable does not depend on where it was built: a module of a package is named relative to the
package's directory (`src/pricing.ft`), and a standalone module relative to the current directory when it lies below
it, else by its file name. Links in the path are followed only to a file that exists: a program read from a stream
is named by the path it was given, so `/dev/stdin` behind a pipe is `stdin` on every backend and every run, never the
pipe's changing `pipe:[N]` (X-1332, for review; D-2134).

A `report` of a declared error, as written by the interpreter and the native executable (LR 10.6):

```json
{"annotations":[],"cause":[],"code":"demo.not_even","kind":"runtime-failure","message":"","origin":{"file":"examples/02_outcomes.ft","function":"half","line":13,"module":"main"},"payload":{"value":"9"},"reported_by":"report","rule":"LANG-10-07"}
```

A frame and an event under `FORTIS_TELEMETRY=permit-all` (LR 13, LR 15):

```json
{"fields":{"value":"5"},"kind":"observation-event","rule":"LANG-13-01","schema":"Line"}
{"duration":12345,"fields":{"items":"3","total":"23"},"function":"process","kind":"observation-frame","outcome":"success","rule":"LANG-13-02","schema":"OrderProcessing","start":1794787200000000000,"truncated":[]}
```

A failed `expect` (LR 14):

```json
{"case":"","evidence":{"actual":"4","expected":"== 5","line":4},"kind":"test-result","rule":"LANG-14-02","status":"fail","test":"deliberately wrong"}
```

## `fortis view --json` records

<!-- no-citation: the toolchain's source viewer, not a language rule -->

`fortis view` reads Fortis source as the compiler does and never writes; `--json` is its primary form.
One object per line, `kind` one of:

| `kind` | From | Fields |
|---|---|---|
| `line` | `fortis view FILE` | `path`, `line`, `text`, `spans` (`[column, length, class]`, class `keyword`, `name`, `type`, `punctuation`, `comment`, …); with `--review`, also `markers` (`[column, length, class]`, class `routine` or `exceptional`; an argument a coercion converts is `[column, length, "coerced", NAME]`, NAME the coercion as the parameter writes it, LR 8.5) |
| `declaration` | `--decls` | `path`, `line`, `column`, `name`, `declaration`, `head`, `modifiers`, `contracts`, `aspects`, `doc`, `exported`, `member_of` |
| `symbol` | `--symbol NAME` | `path`, `name`, `line`, `end_line`, `text` |
| `match` | `--query Q` | `path`, `line`, `column`, `query`, `text` |
| `query` | `--queries` | `name`, `description` |

```json
{"aspects":[],"column":10,"contracts":[],"declaration":"func","doc":"","exported":false,"head":"try func half(n: Int) Int","kind":"declaration","line":11,"member_of":null,"modifiers":["try"],"name":"half","path":"examples/02_outcomes.ft"}
{"column":21,"kind":"match","line":47,"path":"examples/02_outcomes.ft","query":"or-fail","text":"or"}
```

## `fortis diff` records

<!-- no-citation: the toolchain's guarantee diff (Programme PROG-PRD-03), not a language rule -->

`fortis diff OLD NEW` checks two versions of a module file or of a package directory and writes what the change
does to their guarantees. Schema: `reference/schemas/review.schema.json`. One `guarantee` record per change, in
group order (`authority`, `effects`, `failures`, `architecture`, `claims`, `coercions`, `refinements`, `visibility`, `api`),
then one `diff-summary` record. Declarations are matched by qualified name (`module.f`, `module.Type.m`), so a
rename is a removal and an addition.

| `kind` | Fields |
|---|---|
| `guarantee` | `group`; `change` (`added`, `removed`, `widened`, `narrowed`, `changed`); `declaration`; `file`, `line`, `column` (the declaration's name in the new version, or in the old one when the declaration was removed); `old` (its name's place in the old version, when it has one); `before`, `after` (the group's facts on each side); `exported`; `compatibility` (`compatible`, `breaking`, `none`); with `--explain`, `explain` (`[{file, line, column, reason}]`, one per fact added, then one per fact removed) |
| `diff-summary` | `old`, `new` (the arguments); `changed` (declarations with a change); `breaking` (declarations with a breaking change); `groups` (records per group) |

`compatibility` is `none` for a declaration exported in neither version (a member added to an exported type
aside) and for an architecture change. Otherwise it is `compatible` only for a change on LR 4.4's list: an exported
top-level declaration added, or a declaration, member or module (by `exports:`) made exported; for a function or a method of a class or an
enum, an authority, effect or failure its body uses removed or a default given to a parameter; for an instance
method, a parameter range widened, a result range narrowed or `pure` or `noalloc` added; a default given to a
field; an authority a type reaches removed. Every other change is `breaking`, among them `try`, `async` or
`recovers` written or removed, a function's or an associated function's parameter range widened, result range
narrowed or `pure` or `noalloc` added (a function value's type must match: 8.4, X-1273), any change to an interface member, a nested range (a type
argument, a tuple element, a function type's parameter or result) or a field range that changes, a default removed
or changed, and a member added to an exported type whatever its visibility. A type's members (methods, those a
mixin contributes included, fields, associated constants, conversions, its cleanup) are declarations of their own,
and a parameter's default, a field's initialiser and the aspects applied to it are part of the head. Authorities, failures, contracts, ports
and the types in a head are compared by identity (`Name@package/module`, the diffed package's own version left out),
so two of one name in two modules are two. Two files of one package's module give the package comparison's records
for that module.
Both versions must check: if either does not, its diagnostic records are written instead and the status is 1.
The status is 0 whether or not anything changed, and 2 for an invalid invocation.

```json
{"after":["Console"],"before":[],"change":"added","column":17,"compatibility":"breaking","declaration":"prices.linePrice","explain":[{"column":27,"file":"new/prices.ft","line":9,"reason":"the parameter `console: Console`"}],"exported":true,"file":"new/prices.ft","group":"authority","kind":"guarantee","line":9,"old":{"column":22,"file":"old/prices.ft","line":3}}
{"breaking":1,"changed":1,"groups":{"api":1,"authority":1,"claims":1,"effects":1,"failures":1},"kind":"diff-summary","new":"new/prices.ft","old":"old/prices.ft"}
```

## The telemetry definition

`fortis metrics --definitions` writes one document, `"schema": "fortis.telemetry/v1"`
(`reference/schemas/telemetry.schema.json`; Platform 6.8): two-space indentation, keys in the schema's order, the
same bytes for the same source and toolchain. Its keys, in order: `schema`, `toolchain`, `package` (`name`,
`version`, `entry`), `service` (`null` without an `application` head), `endpoints`, `metrics`, `traces` (`null`
without a head), `records`, `exit`, `settings`, `collect`. A reader ignores keys it does not know; within `v1` keys
are only added.

| Part | What it holds |
|---|---|
| a family in `metrics` | `name`, `type`, `unit`, `help` (the exact `# HELP` text), `present` (`always`, `once it has a series`, `when tracing is enabled`), `source` (`host`, `fortis.data`, `fortis.http.client`, `metrics: Name.vN`), `labels`; a histogram adds `buckets` (its `le` values as text, `+Inf` last) and `series`; a counted schema adds `schema`, `recorded_in` and `doc` |
| a label | `name` and either `values` with `exact` (`true`: every value can occur; `false`: a superset) or `open` (`bound`, `overflow`, `pattern`, `known`); a counted schema's label adds `field` and `type` (LR 13: its domain is finite) |
| a span in `traces.spans` | `kind`, `name` (a literal, or a template over its attributes: `{http.request.method} {http.route}`), `parent`, `status`, `attributes` (each `key`, `type`, values or `open`, and `when`) |
| a kind in `records` | `kind`, `fields` (a trailing `?` marks one that may be absent); `log` adds `statements` (`function` as the record names it, `level`, `message` with `{}` for each hole, `fields`, `request`, `at`, `declaration`); the observation kinds add `observations` |

A dashboard, an alert or a query names only families, labels and values the definition lists; the gate holds the
example services to their definitions on every backend (PLAT-06-13).

`fortis metrics --check` writes Telemetry records (E-TEL-008 to E-TEL-012; Platform 6.8, PLAT-06-14), as JSON lines
on a pipe: `line` and `column` where the query starts in its file, and in `fields` the class's `plan_line` (that
line), `projection` (the panel's title, the rule's name, or `variable NAME`) and `field` (the name it gives), then
`location` (a JSON Pointer such as `/panels/3/targets/0/expr`, or a YAML path such as `groups[0].rules[2].expr`),
`query`, `offset` (where in the query), one of `metric`, `label` or `value` (with `variable` when a dashboard variable
gave the value), and `candidates`. E-TEL-012 adds `correction`, the command that regenerates the file; E-TEL-013, at
the head or at `main`, adds `application` and `correction`. A summary line on standard error counts the files, the
queries checked and the targets on other datasources not checked.
## The metrics snapshot

`fortis metrics` reads a running service's `/metrics` (Platform 6.8; PROG-PRD-67) and writes one record per reading,
`"kind": "metrics-snapshot"`, published in `reference/schemas/telemetry.schema.json`. Counts are integers. Durations
are decimal seconds as text, rounded half to even to the microsecond; a quantile beyond the last finite bucket is `>`
and that bound (`">10"`). Rates (per second) and shares are decimal text rounded half to even to three places.
Trailing zeros are removed, so the same readings give the same bytes. A row has `since_start`, and `now` when there is
a window: the difference between two readings of one process over the time measured between them, never
extrapolated.

| Key | Holds |
|---|---|
| `package`, `version`, `head` | the folder's package and its application head; `null` with `--url` outside a package |
| `url`, `port_from` | what was read, and the layer that set the port: `literal`, `default`, `initialiser`, `config/base.yaml`, `config/<stage>.yaml`, `.env`, `environment`, or `--url` |
| `at`, `started`, `interval` | the reading's time and the process's start (UTC, to the second); the refresh period, `null` with `--once` |
| `up`, `reason`, `ready` | whether a Fortis `/metrics` answered, and why not; `service_ready` as `true`, `false`, or `null` when not served |
| `restarted`, `window` | whether the view saw the process change; the measured `seconds` and `scrapes` of the window, `null` without one |
| `routes` | per `method` and `route` with a request (`unmatched` once, method `any`): `requests`, `server_errors`, `server_error_share`, `p50`, `p95`; `/health`, `/ready` and `/metrics` only with `--all` |
| `operations` | the requests to `/health`, `/ready` and `/metrics`, summed |
| `failures` | per `route` and `code` (`http_request_failures_total`), the most frequent first |
| `database`, `outgoing` | per `operation` and `collection`, per `server_address`: `count`, `p50`, `p95`, and for outgoing requests `errors` and `error_share` |
| `mail` | with the `mail` group only (a service that imports `fortis.mail`): per `server_address`, `count`, `p50`, `p95`, `refused` and `refused_share` (the messages the server refused, `rejected` or `deferred`) |
| `counters`, `not_recorded` | per counted schema and label values: `since_start`, `now`; the counted schemas with no event yet |
| `tracing` | `enabled` and `spans_dropped` |
| `drift` | `unlisted` (each series the definition does not list) and `missing` (each family it marks `always` that was not served); `checked` is false with no definition |

The exit status of `--once` is 0 when the service answered and `drift` is empty, 1 otherwise: a running service that
does not match the folder's source is a finding, not a figure to build on.

## Documentation records

<!-- no-citation: the records of `fortis doc` (Programme PROG-PRD-24), tooling only; its rules are LR 3.7's, cited on the scale page -->

`fortisc doc --model [DIR|FILE] [--private] [--lint-level baseline|strict]` (and `fortis doc --model`, which runs it)
prints the documentation model that `fortis doc` makes its pages from, and writes nothing. Its contract is
[reference/schemas/doc.schema.json](../../reference/schemas/doc.schema.json); `fortis doc` copies it to the pages'
`model.jsonl`. A declaration is named as `fortis diff` names it (`orders.total`); paths are as the command was given
them.

| `kind` | Fields |
|---|---|
| `doc-package` | `name`, `version`, `edition`, `form` (`library`, `application` or `file`), `path`, `readme` (the package's `README.md`, or null), `modules`, `private`, `lint_level` |
| `doc-module` | `module` (`orders`), `qualified` (`checkout.orders`, which names its page), `file`, `exported`, `layer`, `doc` |
| `doc-entry` | `declaration`, `module`, `name`, `member_of`, `declaration_kind`, `file`, `line`, `column`, `start_line`, `end_line`, `exported`, `public` (in the documented API), `generated`, `head`, `aspects`, `doc`, `examples` (`[{title, line, end_line, text}]`), `implements` (spec item IDs), `card` |
| `card` | (also from `fortis view --card NAME --json`) `declaration`, `declaration_kind`, `file`, `line`, `column`, `head`, `authority` (`[{name, via, evidence}]`), `effects`, `claims`, `fails` (`{can_fail, identities, open, written, callers_see_open, evidence}`), `error` (`{code, payload}`), `cleanup`, `cost` (`{alloc, block, suspend, noalloc, stated}`), `examples`, `implements` |

A `doc` object is `{text, lines, summary, stated, references}`: the run's text exactly (LR 3.7), the source line of each
of its lines, its first sentence, the complexity it states (`O(n log n)`, or null) and each code span read as a
reference, `{text, span, line, column, name, claim, target}`. `span` counts the text's code spans from 0, fenced blocks
left out; `target` is null when the span names nothing, else `{kind, ...}` with `kind` one of `declaration` (with
`declaration`, and `entry` when it has an entry to link to), `parameter`, `type-parameter`, `self`, `module` or
`library`. A card's row with nothing to say is empty or null, never left out. The `E-DOC` diagnostic records follow
the entries, sorted by file, line and column.

## Briefing records

<!-- no-citation: the record of `fortis agents --check` (X-1416), tooling only; its rules are Platform 11.4's, cited on the scale page -->

`fortis agents [DIR] --check --format json` prints one record, whose contract is
[reference/schemas/agents.schema.json](../../reference/schemas/agents.schema.json):

| Field | Holds |
|---|---|
| `kind` | `agents-check` |
| `state` | `current` (exit status 0), `stale`, `absent` (no `AGENTS.md`, or one with no `BEGIN fortis agents` line) or `malformed` (markers it cannot read, or a file `--write` refuses: a link, not a regular file, not UTF-8; exit status 1) |
| `file` | `AGENTS.md` below the directory as the command line wrote it |
| `line` | the file's first line that differs (`stale`), or the line to blame (`malformed` markers, or not UTF-8); else null (a link, not a regular file) |
| `message` | what to do: `the generated part is out of date; run fortis agents --write` |
| `diff` | `stale`: a unified difference with no context lines, the file's part (`---`) against the part generated now (`+++`), at most 60 lines and then `and N more lines`; else empty |

```json
{"diff":"--- AGENTS.md\n+++ fortis agents\n@@ -56 +56 @@\n-- **Routes:** 2, none with `auth:`; …\n+- **Routes:** 3, none with `auth:`; …\n","file":"AGENTS.md","kind":"agents-check","line":56,"message":"the generated part is out of date; run fortis agents --write","state":"stale"}
```

## Tracing records

<!-- no-citation: the toolchain's feature tracing (Programme PROG-PRD-45), tooling only; its rules are LR 4.1's, cited on the scale page -->

`fortis trace`, `fortis view --spec` and `fortis view --why` write these records ([scale](scale.md#feature-tracing)).
Paths are relative to the working directory. A declaration is named by its module-qualified name in the package
(`orders.total`), and a test by its module and its quoted name.

| `kind` | From | Fields |
|---|---|---|
| `trace-feature` | `fortis trace` | `feature`, `spec` (the feature's spec file), `modules` (its module prefixes) |
| `trace-item` | `fortis trace`, after its feature | `feature`, `id`, `title`, `file`, `line` (the item's heading); `implemented_by` (`[{declaration, file, line, column}]`); `verified_by` (`[{test, module, file, line, column}]`); an empty list is "not implemented" or "not verified" |
| `spec-item` | `fortis view --spec ID --json` | `id`, `title`, `file`, `line`, `end_line`, `features`, `text` (the item's Markdown); `implemented_by` (as above, with `head`); `verified_by` |
| `why` | `fortis view --why FILE:LINE --json` | `declaration`, `declaration_kind`, `file`, `line`, `column`, `head`; `features` (`[{feature, spec}]`); `links` (`[{verb, id, title, file, line, through}]`: `verb` is `implements` or `verifies`; `through` names the owner whose links a member shows, else null; `title`, `file` and `line` are null for an ID no item has) |

The `E-TRC` records that follow the rows are diagnostic records of the Tracing class ([codes](codes.md)).
From the [checkout showcase](../../examples/showcase/v0.9.0-checkout/), `fortis trace checkout/` begins:

```json
{"feature":"checkout","kind":"trace-feature","modules":["orders"],"spec":"checkout/specs/checkout.md"}
{"feature":"checkout","file":"checkout/specs/checkout.md","id":"CHK-01","implemented_by":[{"column":14,"declaration":"orders.Line","file":"checkout/src/orders.ft","line":5},{"column":18,"declaration":"orders.linePrice","file":"checkout/src/orders.ft","line":12},{"column":22,"declaration":"orders.total","file":"checkout/src/orders.ft","line":16},{"column":17,"declaration":"orders.place","file":"checkout/src/orders.ft","line":41}],"kind":"trace-item","line":5,"title":"Pricing a cart","verified_by":[{"column":6,"file":"checkout/tests/orders.ft","line":4,"module":"tests.orders","test":"\"a line costs its price times its quantity\""},{"column":6,"file":"checkout/tests/orders.ft","line":9,"module":"tests.orders","test":"\"a cart costs the sum of its lines\""}]}
```
