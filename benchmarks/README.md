# Fortis performance against Rust

`python3 -I benchmarks/run.py [--runs N] [--vm] [--json]`

Each benchmark is a Fortis program in `fortis/` and a Rust program in `rust/` that performs the same operations
in the same order, reviewed independently for equal work before the DEL-40 measurement
(the DEL-40 kernel reviews). The Fortis program is checked, lowered to safe Rust by the production
lowering (`fortisc native`, `#![forbid(unsafe_code)]`, overflow checks on, `panic = "abort"`) and built in release
mode. The Rust program is built with the same code-generation settings: `rustc -C opt-level=3 -C codegen-units=1
-C overflow-checks=yes -C panic=abort`. The runner alternates the two programs in a seeded random order per round,
checks every run's exit status and output, and reports each side's median, minimum and maximum, and the ratio of
medians with a 95% bootstrap interval over whole rounds. A baseline pair (`baseline/`) shows the fixed cost of a run.

| benchmark | what it exercises |
|---|---|
| fib | recursive calls and integer arithmetic |
| loops | a tight integer loop |
| lists | list building, library `map` and `filter` with closures, iteration |
| maps | a separate lookup and insertion per key in an insertion-ordered map |
| objects | small value classes and method calls, a result that depends on every iteration |
| sort | a user-written merge sort (saturating index arithmetic, optional element reads) |
| strings | string interpolation and scalar counting |

What each one measures:

- **fib, loops, objects, sort** measure the lowering: the generated code against hand-written Rust.
- **lists** measures the lowering together with the native bodies of `List.map` and `List.filter`. Those are
  hand-written in the runtime with iterators, as a Rust programmer would write them.
- **maps** measures the lowering and the native `Map`. The Rust program builds the same structure itself: an
  insertion-ordered map (Fortis maps iterate in first-insertion order, 6.7), using the same folded-multiply hasher
  (X-119).
- **strings** measures the lowering and native interpolation. The Rust program writes digits directly into a sized
  string, as the runtime does, rather than using `format!`.

## The v1.0 run

`python3 -I benchmarks/v1_quiet.py [--smoke]` runs every performance criterion of the v1.0 release check in one
pass on a quiet machine and records the conditions beside the figures: the benchmarks above, the formatter and
checker benchmarks, the VM applications' start, and the CRUD comparisons in `crud/`. There one service is written
five ways (Fortis on the VM and natively, plain PHP, plain Ruby on Puma, and Rust compiled as `fortisc build`
compiles a program, against the native runtime's own builds of the libraries they share); `crud/crud_bench.py build`
builds every binary first, under one declared environment, and `crud/crud_bench.py` checks that every service answers
the same requests the same way, writes the same records and metrics and runs with the same settings before it
measures any, checks every timed unit against the plan it replays itself, and attributes the work disk's traffic in
each unit to its own processes (`/proc/PID/io`), refusing a unit whose disk carried anyone else's beyond the file
system's writeback tolerance. Each figure is judged end to end. The
floor, a responder that does no work (`crud/load`'s `crud-floor`), and PHP's shared registry's cost are measured and
published beside it, and where taking them away would put a latency ratio on the other side of its budget, the
verdict is inconclusive. `--calibrate` runs the CRUD calibrations the preregistration requires before it is final,
and freezes the work disk's envelope every judged unit is held to, only when each calibration unit's traffic was
attributed to the apparatus and lies within an operational allowance that no run sets and close to its siblings'. Every run is an attempt kept in a directory
of its own, judged step by step as each ends. `--smoke` only proves that the apparatus works, and judges nothing.
