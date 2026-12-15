# Generated differential conformance

R21 tests the language implementation by generating source, separately from the user-facing property runner.
The construction oracle in `tools/soundness_gen.py` does not consult either checker. Each recursive integer
expression carries its type, interval and value. Ten productions establish the remaining premises:

| Production | Construction and interactions | Broken premise |
|---|---|---|
| Generics | An owned unbounded parameter is returned at its own type and instantiated with text. | Return it as a concrete integer instead, the D-754 class. |
| Refinements | A branch proves both bounds before a refined return. | Remove the proof condition. |
| Optionals | Present injection or null, followed by a narrowing branch. | Remove the null test. |
| Outcomes | A successful or failing call has its outcome consumed by recovery or propagation. | Leave the outcome binding unconsumed. |
| Ownership | A lexical read loan ends before an owned move; cleanup prints through explicit retained authority. | Omit the owned-argument marker, or introduce a conflicting editable loan. |
| Function values | A captured pure lambda is passed through a callback signature. | Give the callback an incompatible parameter type. |
| Effects | A pure builder allocates a list; a variable-depth call chain reaches it. | Claim the allocating builder is noalloc. |
| Collections | A typed list is built, mutated, mapped by a pure callback and iterated. | Insert a Boolean into the integer list. |
| Inferred element | A list, a list literal, a map, a nested list, a record's list field or a record, its type written on its binding, is built from an integer literal inside a record, a tuple or both; it is written with another value (`push`, `set`, `add`, a field assignment through an editable parameter or loan), then each integer is read as an `Int`, or narrowed with a checked conversion to the literal's value, which fails at the written one. One to four aggregates in a row. | Leave the type to the literal, and trust the read: bind it, or pass it, at the literal's value without the check (D-2570). |
| Total duration | `Duration.days`, `hours`, `minutes`, `seconds` or `milliseconds` of a count at, just below or past the unit's largest (106751 days and so on), each printing its nanoseconds: past it, the largest `Duration`, 2^63 - 1 nanoseconds (LR 15; D-1684). | Make a count negative, outside its `Int<0..>`. |

Each variant keeps the valid construction's other premises. A single broken premise can produce several
consequential diagnostics. The nominated code must be present, and both checkers' error-code sets must agree.

## The construction is the spec

The interpreter, the VM and native code agreeing with each other proves that they agree, not that what they agree
on is the language: three identical wrong answers would pass a comparison of backends alone. So each valid program
also has `Program.expected()`, the observation its construction entails, derived in `soundness_gen.py` from the
expression's value and the derivation's parameters, by hand for each production (its exit status, its standard
output, and each failure's code with the payload the construction fixes), never by running Fortis or reading a
checker. Every backend that ran must match it, or the program is an `oracle-mismatch`, a finding of its own beside
`backend-disagreement`: a matching trio is not a pass unless the trio matches `expected()`. A variant's spec is a
rejection, so a backend that runs it to exit status 0 is an `oracle-mismatch` too, beside `invalid-accepted`.
A failure record's other fields (its kind, message and origin) are the runtime's own, compared between the
backends as before. When `expected()` and all three backends disagree, the finding stands: read the construction
again before changing `expected()`, and never change it to match a backend. A finding's signature carries
`oracle` (every backend that ran matched) and the backends that ran, so a reduction keeps an oracle mismatch an
oracle mismatch and cannot trade it for another class of finding.
The current generator is a bounded subset, not exhaustive coverage of sections 6 to 14. It deliberately avoids
unbounded recursion, external services and nondeterministic scheduling. Expression shape, values, branch cases
and call-chain depth vary with a private seeded stream; an index is replayable without generating its prefix.

A concurrent generated family, if one is added, must split its observation as LR 12.7 allows: its result matches
the construction exactly, and its schedule is held only to the partial order of its scope tree (each task's own
output in order, each cleanup once, no line lost), never to byte-identical output or traces across backends, since
native code runs pool work at once with its siblings. Whether pool work runs in parallel natively is held by the
hand-written fixtures of `tests/fixtures/parallel` (`parallel_check.py`, in the native step), not by a family here.

Every source goes through both check commands. If either accepts, the interpreter and the VM run it, even when
another checker refuses. Native code is built and run when the checkers disagree, when the interpreter's and the
VM's results are already a finding (an oracle mismatch among them), and for one derivation in eight (its index a
multiple of `NATIVE_EVERY` in `soundness_check.py`): a native build is the campaign's costliest step. A skipped
build is `native-skipped`, counted in the report and written on the case: it is neither agreement nor
disagreement, and the comparison is of the backends that ran. A native build refused against a successful run is
still `backend-disagreement`. The tag's campaign runs with `--thorough`, which builds native code for every
program a checker accepts, and a replay, of a saved finding or of one `--case`, always builds it, so a reduced
finding stays reproducible on all three backends. The hand-written conformance corpus still runs every program
on all three backends in the gate. The VM runs in its program mode (`vm --program`, as `fortis run --vm`), which writes the
program's own output bytes on stdout and every record, a defect's too, as JSON on stderr, as the interpreter and
native code do (D-3040), and native uses `build` followed by the actual executable so its exit status is not lost
in the conformance envelope. The comparison includes all
JSON failure fields except envelope source-location metadata; user payload fields with those names are retained.
Boolean, integer and floating-point payload values remain distinct; object key order does not affect agreement.
Malformed JSON and unrecognised standard-error output are findings; valid JSON may have surrounding whitespace.
Internal errors, signals, malformed execution, loud refusals and child timeouts remain explicit findings even
when two implementations have the same problem. Both accepting a named violation is itself a finding.

Run from the repository root after building the release compiler:

```bash
timeout 5m python3 -I conformance/tools/soundness_check.py --seconds 270
timeout 32m python3 -I conformance/tools/soundness_check.py --seconds 1800 --seed 775 --thorough --out build/soundness-30m
timeout 2m python3 -I conformance/tools/soundness_check.py --seed 775 --case 3 --seconds 110
```

Two derivations of every production, each run on all three backends and judged against its construction, is
one command; it passes with no `oracle-mismatch` and no `backend-disagreement`:

```bash
timeout 15m python3 -I conformance/tools/soundness_check.py --seed 749 --cases 20 --thorough --seconds 800 --out build/soundness-families
```

The internal deadline includes reduction; each checker/runtime process also has a twenty-second limit and a
native build has sixty seconds. Child processes run in groups created by the harness and a timed-out group is
terminated by its recorded PID. The campaign reports its last unfinished case if its total budget expires;
that is distinct from a child exceeding its own limit. Reports are written after each completed program.

`build/soundness/report.json` summarises the campaign. `cases.jsonl` contains every completed source, derivation,
command and observation. Each distinct finding has original and reduced source plus `finding.json` with a replay
command. Reduction tries smaller derivations, keeping the production and broken premise and reproducing the
same checker codes, backend error/status classes and pairwise agreement. It has a twenty-second deadline and a
finite attempt limit, and reports exhaustion with the attempted count and last verified smaller program, including
when a child reaches the reduction deadline. Its result is only locally minimal within those simplifications.

CI uploads the report directory as a `soundness-*` artefact; unpack it into `build/soundness` in a checkout of
the recorded revision and run the saved replay command. Seeds also replay directly through `--seed` and `--case`.
`conformance/soundness-known.json` records narrowly scoped existing defects. Matching findings are still executed
and reported, with their defect IDs; changed symptoms fail. `--strict` makes known findings fail too. This file
does not change the typing oracle or remove programs from a campaign. Fixing an expected defect needs no skip:
the corresponding invalid program starts being rejected and stops producing a finding.
An allowance also pins the affected checker-source hashes and requires the internal defect record, when present,
to remain open. Changed sources or a fixed record expire it; the public tree uses the source hashes.
The initial D-754 entry was removed after stream G fixed it. There are currently no expected findings.

## No concurrent production under identical traces

The generator builds no concurrent program, on purpose. LR 12.7 leaves the timing of interleavings unspecified, so
a byte-identical comparison of a concurrent program's output either flakes or makes every backend copy the
interpreter's schedule; and a schedule all three backends run serially (D-1810) compares equal however wrong it
is. D-1809 and D-1810 are checked by hand-written fixtures instead. A concurrent production added later splits its
observation: the result matches `expected()` exactly, and the schedule is a partial order taken from the scope
tree (each task's own output in its order, each cleanup run once, no line lost), inside which native code may
interleave. No concurrent production may require identical traces.

The gate's quick tier uses 270 seconds, leaving time for shutdown and the final report within five minutes.
Its full/tag form uses 1,800 seconds and `--thorough`. The step has exactly one owning CI shard. Coverage is a separate published
workload, documented in [tests/README.md](../tests/README.md); it never supplies a percentage gate.
