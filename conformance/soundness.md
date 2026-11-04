# Generated differential conformance

R21 tests the language implementation by generating source, separately from the user-facing property runner.
The construction oracle in `tools/soundness_gen.py` does not consult either checker. Each recursive integer
expression carries its type, interval and value. Eight productions establish the remaining premises:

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

Each variant keeps the valid construction's other premises. A single broken premise can produce several
consequential diagnostics. The nominated code must be present, and both checkers' error-code sets must agree.
The current generator is a bounded subset, not exhaustive coverage of sections 6 to 14. It deliberately avoids
unbounded recursion, external services and nondeterministic scheduling. Expression shape, values, branch cases
and call-chain depth vary with a private seeded stream; an index is replayable without generating its prefix.

Every source goes through both check commands. If either accepts, all three backends are attempted, even when
another checker refuses. The VM uses `--stdout` to preserve output bytes, and native uses `build` followed by
the actual executable so its exit status is not lost in the conformance envelope. The comparison includes all
JSON failure fields except envelope source-location metadata; user payload fields with those names are retained.
Boolean, integer and floating-point payload values remain distinct; object key order does not affect agreement.
Malformed JSON and unrecognised standard-error output are findings; valid JSON may have surrounding whitespace.
Internal errors, signals, malformed execution, loud refusals and child timeouts remain explicit findings even
when two implementations have the same problem. Both accepting a named violation is itself a finding.

Run from the repository root after building the release compiler:

```bash
timeout 5m python3 -I conformance/tools/soundness_check.py --seconds 270
timeout 32m python3 -I conformance/tools/soundness_check.py --seconds 1800 --seed 775 --out build/soundness-30m
timeout 2m python3 -I conformance/tools/soundness_check.py --seed 775 --case 3 --seconds 110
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

The gate's quick tier uses 270 seconds, leaving time for shutdown and the final report within five minutes.
Its full/tag form uses 1,800 seconds. The step has exactly one owning CI shard. Coverage is a separate published
workload, documented in [tests/README.md](../tests/README.md); it never supplies a percentage gate.
