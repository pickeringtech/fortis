# Testing Fortis

Unit tests form the base of the testing pyramid. Every change adds unit tests for the functions it changes,
in both languages where both implement them. Run these first: they should take seconds. Test a checker rule
through a shared case table so Python and Rust judge the same inputs and expected results. Use seeded property
tests where the logic is algebraic. Corpus programs belong above these tests, for end-to-end behaviour and
interactions between components.

The owner chose to build this foundation alongside the v0.1 release candidate on 30 October 2026. The follow-on
streams U1 (front end), U2 (ownership and obligations) and U3 (back ends and runtime) target about **1,500 Python
and 2,500 Rust unit tests**, with each language's unit suite taking **under a minute on a laptop**, after building.
These are targets, not current counts. Python units use the standard library, and the Rust tests use no external
crate (the vendored HTTP stack is only under `fortis-runtime`'s `http` feature, which no test build turns on).
Optional coverage tools produce the reports described below.

## Layout and commands

- Python: `tests/python/<area>/test_*.py`, using `unittest`. Give each area an `__init__.py` for discovery.
  Import `support` first; it derives the repository root from its own file and makes the reference modules
  importable even under `python3 -I`. Use area names distinct from production modules, such as `lexing`.
- Rust: `#[cfg(test)] mod tests` beside the function, or `compiler/crates/<crate>/tests/` for public functions.
  Add `fortis-testkit = { path = "../fortis-testkit" }` under `[dev-dependencies]` when using the helpers.
  A Rust test that starts another program uses `fortis_testkit::process`, so it runs on every tier-1 host: Python
  through `python()`, a deadline through `output_within` or `status_within` (never coreutils `timeout`), and a
  served program's graceful stop through `served` and `stop` (never `kill`).
- Shared data: `tests/cases/<component>/<name>.json`. See [the case schema](cases/README.md).

Run from the repository root:

```bash
python3 -I conformance/tools/unit_check.py
python3 -I conformance/tools/unit_check.py --json
cargo test --manifest-path compiler/Cargo.toml
cargo test --manifest-path compiler/Cargo.toml -p fortis-types --test intervals
```

The Python runner discovers every `test_*.py` under `tests/python` and runs it in-process. It prints the test
count and elapsed time, and fails for a failing test, import error or empty discovery. `--json` writes one summary
object to stdout; unittest's progress and failure details go to stderr. Cargo remains the Rust runner, including
its normal test filters. The gate's `unit` step has a three-minute deadline and runs before builds or corpus checks;
a failure stops that gate run. CI runs it once before builds and shards start, whenever the change plan selects
units. Shards do not repeat it. The combined gate requires its passing report from the same commit and tier
(X-808, amending X-778). The separate coverage workload still runs the instrumented suite. The quick tier includes
`cargo-test`, run by CI's Rust test job. The allowance covers runner variation: the expanded 4,529-test suite
reached the former sixty-second deadline on CI (X-778). It is separate from the target runtime and from the
generator's five-minute quick-tier budget.

For whole programs, run `python3 -I conformance/tools/gate.py --tier quick`. Checker agreement is
`python3 -I conformance/tools/frontend_check.py --binary compiler/target/release/fortisc` after a release build.
The full gate belongs to the release candidate, not an individual PR. See [CONTRIBUTING.md](../CONTRIBUTING.md).

An execute fixture that pins record order adds `// records: ordered` beside its `// reports:` marker.
All three runners then compare the listed records in order, including log messages and fields, on success
and defect exits. The native executor trace is checked separately and is not part of that record list.

## Copying the first tests

The interval, lexer and text suites call the existing functions directly, without building a Fortis program.
`table_tests(TestClass, path, check)` installs one Python test method per named row. Rust's
`case_tests!(path, check; name_one, name_two)` creates normal named Cargo tests; its extra registration test fails
if a row is missing from that list. Add the expected result once, in JSON, and register its name in Rust.

U0 supplies 66 shared rows: 22 interval arithmetic, containment and refinement-subtyping cases, 24 lexer cases,
and 20 text cases. Both languages also run three interval properties. Python checks both text receiver types in
each row. Foundation tests check discovery, failure exits, gate order, shard coverage, replay and table reading.

Python's `@forall(generator, cases=200, seed=None)` decorates a check taking a generated value, including a
`unittest` method taking `self, value`. The generator receives a private `random.Random`. Rust's
`forall(generator, cases, seed, check)` supplies a small SplitMix64 `Rng`, with `next_u64()` and inclusive
`between(lo, hi)`. Both default to seed 0; `FORTIS_TEST_SEED` overrides an explicit seed. Seeds are unsigned
64-bit decimal integers. Failures report the seed, case index and failing value, with the original assertion.

```bash
FORTIS_TEST_SEED=123 python3 -I conformance/tools/unit_check.py
FORTIS_TEST_SEED=123 cargo test --manifest-path compiler/Cargo.toml -p fortis-types --test intervals
```

Replay is within each language: Python and Rust use different generators. Shared tables provide identical
cross-language cases. The interval properties generate 200 pairs of small intervals per operation and exhaust
every concrete operand pair within each interval, checking that its result lies within the computed interval.
These helpers deliberately provide no shrinking framework or external dependencies.

The v0.2 examples and failure assertions use `parser/examples_failures.json` and
`testing/examples_failures.json` in both frontends. `testing/assertion_runtime.json` drives interpreter, MIR,
VM and native-emission unit tests; `testing/runners.json` compares complete records on all three backends.
`formatter/failure_expectations.json` pins identity and grouping, and the conversion goldens run before and
after formatting on every backend.

The effects scheduler uses shared `effects/worklist.json` cases with deterministic evaluation bounds for
long chains, cycles, disconnected nodes and a seeded graph. The Python checker also bounds summary work on
a small multi-module package in `tests/fixtures/effects/worklist`, and the Rust checker on all 13 ledger modules;
both check an 80-function chain. These tests use no wall-clock threshold. The pilot gate still checks the ledger.

The effects cases include seeded call graphs checked in every declaration order, both for concrete effects and
for parametric operations. `reference/library/parametric-effects.json` is derived from Fortis library bodies by
`python3 -I checker/parametric.py --write`. Both unit suites check the source hashes; run the command without
`--write` to compare the complete derived table after an analysis change. This table adds dependent claim
obligations to public signatures and does not replace the intrinsic metadata audit (X-757, X-745).

The nested optional tests use `runtime/optional_layers.json` for interpreter, VM and native lowering, and
`types/optional_layers.json` for both checkers (X-800, X-801). Seeded properties cover layer round trips,
equality, structural keys and the minimum presence depth retained at a flow join. Execute fixtures cover
construction, consumption, generic collections, outcome propagation and cleanup on all three backends.
The native gate also compiles and executes every shared optional row against the LR oracle. The contextual
null matrix covers both null forms at depths two, three and four in nine expression positions.

## Generated conformance

The `soundness` gate step constructs valid programs and variants that each break one named rule, runs both
checkers, and attempts the interpreter, VM and native backend for every program either checker accepts. Its
unit tests cover construction, seeded interval properties, reduction, comparison, timeout handling and gate
ownership. Fixed-seed valid programs are checked by the reference checker in the unit suite and by the Rust
checker when its binary is present; the mandatory post-build gate campaign always runs both. See
[the generator and replay contract](../conformance/soundness.md).

## Line coverage reports

Run `timeout 26m python3 conformance/tools/coverage_report.py --seconds 1500` after installing `coverage.py`.
The report at `build/coverage/index.html` links to Python and Rust source reports and a JSON manifest containing
the commit, exact commands, failures, exclusions and per-file line counts. Python measures the checker and
interpreter during the unit suite. It does not attribute child-process runs to that in-process workload.

Rust uses `-C instrument-coverage` on the workspace tests, an isolated Cargo target directory, and the matching
`llvm-profdata` and `llvm-cov`. This is an offline equivalent of cargo-llvm-cov when that Cargo extension is not
installed: it reads LLVM's counters and line totals, not test counts. Install `llvm-tools-preview` for rustup Rust,
or matching distribution LLVM tools. Crate files not linked into a measured test executable are explicitly
listed as unmeasured. Standard-library and generated-native-program code is excluded from the crate totals.

CI publishes these reports for code/test pull requests and every tag, separately from the aggregate acceptance
status. No percentage is a gate. Unavailable tools and failed workloads make an explicit partial report.

E3 uses `effects/authority_paths.json`, `effects/failure_sets.json` and `effects/warnings.json` in both checkers.
Failure graphs are seeded and checked in every declaration order; written bounds are tested against every
nonempty subset. The warning command corpus compares complete records and successful exits from both commands.

The interpreter shares the core library's immutable node index and generated optional representation facts.
`python3 -I interpreter/library_facts.py --write` regenerates `reference/library/optional-actions.json` from
the same collector used for user code; `--check` compares the complete table. Its fingerprint covers the
library sources, checker, collector, grammar and generated Python parser. A mismatch falls back to runtime
analysis, and a unit test requires regeneration before commit. Regenerate after rebasing and regenerating
parsers. Immutable library syntax queries are also shared, while runtime classes remain separate. The collector
runs effect convergence in full and records representation facts only on the final pass. Unit guards check
shared index identity, stale-cache rejection, cold library calls without analysis and runtime state isolation.
Core library bodies use the generated parser once per process. Unit tests compare all seven trees with the
recogniser, count parser calls, and reject cached facts after a same-size edit with the original timestamp.
Start-up measurements use alternating cold processes; elapsed time is evidence, not a unit-test assertion.
