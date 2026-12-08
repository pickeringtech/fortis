#!/usr/bin/env python3
"""The gate: every check of the repository, in order, on one working tree, each under its own deadline, with one
verdict.
    python3 -I conformance/tools/gate.py [--tier quick|full] [--jobs N|auto] [--cores N|auto] [--thorough]
                                         [--json OUT] [--tree DIR] [--from STEP] [--only STEP,...]
With --tier quick --changed BASE, ci_plan.py selects the union of checks affected by
the merge-base diff and prints why. Without --changed, the tier runs as before.
The unit step runs first and stops the gate on failure. After it passes, every selected step runs, and the
report lists each step's verdict, time and the tail of its output.

Two tiers. `quick` is what a pull request must pass, locally before it is marked ready and then in CI (ci.yml):
every behavioural step (programs run and compared on the interpreter, the VM and natively; every documentation
example on both checkers, the interpreter and the VM; both acceptance applications on every backend; the pilot's
tests), less the compile-side and records-side steps in QUICK_SKIPS, each with its reason, and with the few
lighter or split forms in QUICK_FORMS. `full`, the default, runs every step; the release workflow (release.yml)
runs it at every `v*` tag with `--thorough`, which gives some steps larger budgets (THOROUGH). A release candidate
and a release need a full pass. The gate prints its tier first and every step it left out last, and the report
records `tier`, `skipped`, `reduced` and `thorough`: a quick pass never reads as a full one.

The gate runs steps together where they share no writable state (PHASE_OF), within a budget of cores (`--cores N`;
`auto`, the default, is every core this process may run on). Units run first and alone, then the builds, then the
syntax run whose results most checks read, then the independent checks together, then the checks that read the
checker's or the interpreter's results, then the checks that rerun others, then the steps that must run alone (a
time budget of their own, or nothing else writing while they run), then the plan, which reads every result. Every
concurrent step writes only its own report (build/<step>.json or conformance/<step>/results.json) and its own build/
subdirectory; the steps that build programs natively share build/native-build and build/native-prod, where fortisc
locks each program's crate, so they run together (D-2265). The build check is the exception: it deletes the shared
runtimes and reads crates after its own builds, so it runs in a phase where no other step builds natively.
A step that runs its own cases at once (conformance/tools/parallel.py) claims up to WIDTH cores of the budget when it
starts, and is told its share in FORTIS_JOBS, so the steps that run together never start more workers than the
budget has cores; any other step claims one. The longest steps start first (gate-timings.json). `--jobs N` also runs at most N steps at once (`auto`, the default, sets no such limit, in a CI
shard too, whose runner's cores are its budget); `--jobs 1` runs every step in order, one at a time, each with the
whole budget. With `--toolchain`, the steps that need no compiled toolchain start first. The report keeps the step
order and records each step's cores.

`--shard I/N` runs the I-th of N shards of a tier, for CI, where the shards run on separate machines at once
(`--combine REPORT... --unit-report UNIT` checks coverage and passing results). CI runs `--only unit --json UNIT`
once before starting the build jobs and shards, under the same three-minute deadline as the local gate. The
combiner requires that passing unit report from the same commit and tier whenever units are selected. The build
steps are left to CI's own build jobs. The steps are dealt out longest first, by the durations in gate-timings.json (CI's
own, refreshed with `--timings-from REPORT...`; a step the table lacks counts DEFAULT_SECONDS), to the shard with
the least work so far; a step longer than half a shard's share is split where it can be (SPLITS: docset by page,
the pilot's tests by module, parity and native by program). Each shard first runs the steps whose results its own steps read (syntax always,
and PREREQS), so a shard never reads results another machine produced. With `--toolchain CMD`, a shard starts
before CI's build job ends: it runs the steps that need no compiled toolchain first (its prerequisites, mostly),
then CMD, which fetches the build's binaries, then the rest.

Every step runs with its own empty temporary directory (TMPDIR, under build/tmp/ in a directory of the run's own),
removed when the step ends, so no step sees another's temporary files, nor another gate's on the same machine.

A step that checks the maintainers' planning files (the known-limitations pages against the defect register, and
the delivery plan itself) runs only when its tool is in the checkout. Without it the step is reported as skipped,
with the reason, and does not count against the verdict. Exit 0 only if every step that ran passed.
"""
import argparse
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time

# (name, command, deadline in minutes). The order is the runner order of the delivery plan: the reference toolchain,
# then the Rust frontend and its harnesses, the backends, the tooling, acceptance, and the plan itself.
STEPS = [
    # X-778, X-808: the suite reached 60 seconds on CI; keep a finite allowance
    # for runner variation without changing the generator's own campaign budget.
    # At 6,000 tests (175 seconds serially on CI) the runner spreads modules across
    # worker processes. The private repository's CI runners have two vCPUs, where
    # the parallel suite took 146 seconds, so the allowance is five minutes (X-827).
    # The unit suite takes about 4.5 minutes on a CI runner (261 s on 3 November 2026), so 5 timed out on a slow one.
    # At v1.0 it took 19 minutes on Linux ARM64 and about twice as long on Windows, whose two workers each run a module
    # twice as slowly; a module that hangs is stopped at unit_check's own per-module deadline (D-2187).
    ("unit", "python3 -I conformance/tools/unit_check.py --json", 90),
    ("hygiene", "python3 -I conformance/tools/hygiene_check.py --json", 10),
    ("cargo-build-release", "cd compiler && cargo build --release && cargo build --release -p fortisc --features qdb-faults --target-dir target/faults", 60),
    ("cargo-build-debug", "cd compiler && cargo build", 60),
    # cargo_tests.py builds its five cargo test runs once (INVOCATIONS: the workspace; the allocator test, query-db's
    # tests/alloc_run.rs, on its own with one harness thread, which cargo test leaves out; the HTTP host's and client's
    # tests, which need fortis-runtime's `http` feature, which no default build turns on (v0.3 R1, R3, R6; X-899, X-940);
    # fortis-native's data adapters and its HTTP-only modules, which need its own features, which no workspace member
    # turns on), then runs every test binary as cargo starts it, at once within the step's cores (D-2252)
    ("cargo-test", "python3 -I conformance/tools/cargo_tests.py", 60),
    ("syntax", "python3 -I conformance/tools/run.py --json", 30),
    ("names", "python3 -I conformance/tools/names_check.py", 30),
    ("checker", "python3 -I conformance/tools/checker_check.py", 60),
    ("packages", "python3 -I conformance/tools/packages_check.py", 30),
    ("execute", "python3 -I conformance/tools/execute_check.py", 60),
    ("cfg", "python3 -I conformance/tools/cfg_check.py", 30),
    ("aspects", "python3 -I conformance/tools/aspects_check.py", 30),
    ("diagnostics", "python3 -I conformance/tools/diagnostics_check.py", 30),
    ("genparser", "python3 -I conformance/tools/genparser_check.py", 30),
    ("library", "python3 -I conformance/tools/library_check.py --json", 30),
    ("codec", "python3 -I conformance/tools/codec_check.py", 30),
    ("frontend", "python3 -I conformance/tools/frontend_check.py --binary compiler/target/debug/fortisc", 90),
    # the tag campaign: 180 derivations, the work one core did in its 1,800-second budget (measured 3 Dec 2026; D-2253),
    # judged at once by the step's workers, with the budget kept as the campaign's deadline
    ("soundness", "python3 -I conformance/tools/soundness_check.py --cases 180 --seconds 1800", 31),
    ("ir", "python3 -I conformance/tools/ir_check.py --json", 60),
    ("corrections", "python3 -I conformance/tools/corrections_check.py --json", 30),
    ("vm", "python3 -I conformance/tools/vm_check.py --json", 60),
    ("validator", "python3 -I conformance/tools/validator_check.py --json", 60),
    ("native", "python3 -I conformance/tools/native_check.py --json", 120),
    ("parity", "python3 -I conformance/tools/parity_check.py --core --json", 120),
    ("shapes", "python3 -I conformance/tools/shapes_check.py --json", 30),
    ("adapters", "python3 -I conformance/tools/adapter_check.py --json", 60),
    ("di", "python3 -I conformance/tools/di_check.py --json", 60),
    ("querydb", "python3 -I conformance/tools/querydb_check.py --json", 60),
    # v0.9 R1, R13: the daemon's records equal `fortisc check DIR`'s on every package of the corpus, the showcases and
    # examples/apps, at open and after scripted edits, and `verify` is empty; under two minutes, so in the quick tier
    ("daemon", "python3 -I conformance/tools/daemon_check.py --json", 20),
    ("fmt", "python3 -I conformance/tools/fmt_check.py --json", 30),
    ("migration", "python3 -I conformance/tools/migration_check.py", 30),
    ("view", "python3 -I conformance/tools/view_check.py --json", 30),
    # v0.9 R5, R6, R13: the review view and the marker view (view_check.py's review section). It takes under a minute,
    # so the quick tier runs it too, unlike `view`
    ("review", "python3 -I conformance/tools/view_check.py --review --json", 15),
    # feature tracing against its independent oracle (v0.9 R11, R13): in the quick tier too, as it takes seconds
    ("trace", "python3 -I conformance/tools/trace_check.py --json", 15),
    ("lock", "python3 -I conformance/tools/lock_check.py --json", 30),
    ("batch", "python3 -I conformance/tools/batch_check.py --json", 30),
    # v0.9 R9, R10, R13: the language server and the MCP subset, through scripted sessions, against the batch commands
    ("lsp", "python3 -I conformance/tools/lsp_check.py --json", 30),
    ("mcp", "python3 -I conformance/tools/mcp_check.py --json", 30),
    ("tests", "python3 -I conformance/tools/tests_check.py --json", 60),
    ("test-coverage", "python3 -I conformance/tools/coverage_check.py", 11),
    ("docs", "python3 -I conformance/tools/docs_check.py --json", 30),
    ("website", "python3 -I website/build.py --check", 30),
    ("docset", "python3 -I conformance/tools/docset_check.py --json", 90),
    # the first native build compiles the HTTP and data runtime from cold: minutes on a two-vCPU runner (D-2188)
    ("otlp", "python3 -I conformance/tools/otlp_check.py --json", 30),
    # v1.0's prices showcase adds a migration on both toolchains and a native build (X-1261); D-1697 found 15 minutes
    # short under load already
    ("showcase", "python3 -I conformance/tools/showcase_check.py --json", 30),
    ("cite", "python3 -I conformance/tools/cite_check.py --json", 15),
    ("site", "python3 -I conformance/tools/site.py --json", 30),
    ("terms", "python3 -I conformance/tools/terms_check.py --json", 15),
    ("libref", "python3 -I conformance/tools/libref.py --check", 10),
    ("limitations", "python3 -I docs/delivery/tools/limitations.py --check", 5),
    # the shell's `bin/fortis test examples/apps/ledger --format json && compiler/target/release/fortisc test --format
    # json examples/apps/ledger`, the two whole-package runs at once, their output and status as the shell gave them
    ("pilot", "python3 -I conformance/tools/pilot_tests.py --full", 30),
    ("api", "python3 -I conformance/tools/api_check.py --json", 30),
    # LR 4.8's stability promise against the release's baseline (conformance/stability): the core modules' and kits'
    # surfaces, the codes, the record schemas and manifest keys, and the corpus's expectations only grow (X-1329)
    ("stability", "python3 -I conformance/tools/stability_check.py --json", 10),
    # v0.9 R3, R4: the guarantee diff over the semantic-diff corpus, its schema, text and exit statuses (under a minute)
    ("diff", "python3 -I conformance/tools/diff_check.py --json", 30),
    ("limits", "python3 -I conformance/tools/limits_check.py --json", 30),
    # features reads the frontend step's comparison of the checker's builds (D-2268); by hand it makes it again, and
    # matrix by hand reruns features' target checks (D-2175)
    ("features", "python3 -I conformance/tools/features_check.py --json", 75),
    ("build", "python3 -I conformance/tools/build_check.py --json", 90),
    ("matrix", "python3 -I conformance/tools/matrix_check.py --json", 90),
    ("acceptance-a", "python3 -I acceptance/run.py a", 60),
    ("acceptance-a2", "python3 -I acceptance/run.py a2", 60),
    ("plan", "python3 -I docs/delivery/tools/plan_check.py", 30),
]
TIERS = ("quick", "full")
# The quick tier runs every behavioural step: programs run on the interpreter, the VM and natively, and compared
# (execute, vm, native, parity, tests, packages), every documentation example on both checkers, the interpreter
# and the VM (docset), both acceptance applications on every backend, and the pilot's tests. It leaves out these
# compile-side and records-side steps, which the full tier runs at every release tag.
QUICK_SKIPS = {
    "migration": "the release migration before/after proof belongs in the full release gate, not each PR",
    "cargo-build-debug": "the debug build (the full tier builds it, and compares it with the release build)",
    "genparser": "the generated parser against the recogniser, and its timing run (syntax and names still parse every fixture)",
    "codec": "the codec's golden files and round trips",
    "di": "the dependency injection kit",
    "frontend": "the production checker's records against the reference checker's on every fixture (checker, names and packages still judge them)",
    "batch": "fortisc check's batch mode and the query database's agreement with it",
    "querydb": "the query database (edits, corruption, cancellation, equality)",
    "view": "fortis view's queries and rendering",
    "lock": "the lockfile check",
    "features": "the feature sets, the sandboxed check and the debug-build comparison",
    "matrix": "the supported matrix (it reruns the features check)",
}
# The quick tier runs these in a lighter or split form: (command, what is left out or how it differs).
QUICK_FORMS = {
    "soundness": ("python3 -I conformance/tools/soundness_check.py --cases 27 --seconds 270",
                  "the tag campaign's 180 derivations (quick judges 27, the work one core did in 270 seconds, within at most five minutes including reduction)"),
    "cargo-build-release": ("cd compiler && cargo build --release",
                            "the build with the query database's fault switches (qdb-faults)"),
    "docset": ("python3 -I conformance/tools/docset_check.py --json --backends interpreter,vm",
               "the native runs of the documentation examples (both checkers, the interpreter and the VM still judge every example)"),
    "pilot": ("python3 -I conformance/tools/pilot_tests.py",
              "nothing: the same interpreter and VM tests, run module by module so that they can be split"),
    "build": ("python3 -I conformance/tools/build_check.py --json --no-clones",
              "the compiler and an application built from two clean clones (one package is still built from two directories)"),
    "lsp": ("python3 -I conformance/tools/lsp_check.py --json --sample 4",
            "every fourth package and file opened, and fewer packages edited (the corrections fixtures and the dependency edit still run)"),
    "mcp": ("python3 -I conformance/tools/mcp_check.py --json --sample 4",
            "every fourth package, file and code (the protocol, the outside refusals and the edit on disk still run)"),
}
# `--thorough` (the release workflow): larger budgets where a step takes one
THOROUGH = {
    "di": " --permutations 100 --seed 1009",
    "codec": " --runs 300",
}
# The full tier checks the toolchains' caches against fresh work: each of these steps, which start the toolchain many
# times, runs with one cache's check on, which builds what the cache holds afresh beside it and fails on any difference
FULL_ENV = {
    # fortisc's core-library IR (build/library-mir; D-2240), and the reference checker's last check, made again (D-2238)
    "tests": "FORTIS_LIBRARY_CACHE=verify FORTIS_CHECK_REUSE_VERIFY=1",
    "lock": "FORTIS_DIGEST_CACHE=verify",            # fortisc's own digest, kept by its build ID (D-2260)
    # the reference parser's parse cache (D-2230), and the library declarations each check starts from (D-2238)
    "checker": "FORTIS_PARSE_CACHE_VERIFY=1 FORTIS_LIBRARY_LOAD_VERIFY=1",
    "execute": "FORTIS_LIBRARY_VERIFY=1",            # the reference toolchain's shared library modules (D-2232)
    "packages": "FORTIS_EFFECT_SHARE_VERIFY=1",      # the effect summaries a session's checks share (D-2238)
}
# The phases, in order; the steps of a phase run together, within the budget of cores, except where a phase is
# marked alone. A step not named here is independent: it reads the syntax run's results at most.
PHASE_OF = {
    "unit": -1,                                    # fail before any build or corpus work
    "hygiene": 0, "cargo-build-release": 0, "cargo-build-debug": 0, "cargo-test": 0,  # alone: everything uses the build
    "syntax": 1,                                    # conformance/results.json, which most checks read
    # the interpreter's and the reference checker's results
    "vm": 3, "native": 3, "shapes": 3, "parity": 3,
    # together: features, which reads the frontend check's result, so after it; genparser, whose parse timing
    # is recorded but judged only on a quiet machine (FORTIS_PARSER_TIMING=1, X-678); and build, which deletes the
    # shared native runtimes and reads crates after its own builds, so after every other step that builds natively
    "genparser": 4, "features": 4, "build": 4,
    "matrix": 5,                                    # features' target checks of this gate run (FORTIS_GATE_RUN)
    # alone: querydb's 50 ms cancellation budget, and a check that nothing else writes while it runs (view)
    "querydb": 6, "view": 6,
    "plan": 7,                                      # every result
}
ALONE = {-1, 0, 1, 6, 7}
INDEPENDENT = 2


def phase_of(part):
    """A step's phase, or a part's. build's clean clones (build[1/2]) touch nothing in this checkout and need no compiled
    toolchain, so a shard runs them while it waits for one; only build's other checks delete the shared runtimes."""
    return INDEPENDENT if part == "build[1/2]" else PHASE_OF.get(part.split("[")[0], INDEPENDENT)


# `--cores`: the most cores a step's own workers use at once (FORTIS_JOBS; conformance/tools/parallel.py), or the
# jobs a build's Cargo runs. A step not named claims one core: it runs its child processes one after another.
WIDTH = {
    "unit": 16, "cargo-build-release": 32, "cargo-build-debug": 32, "cargo-test": 32, "build": 24,
    "docset": 24, "daemon": 8, "lsp": 8, "mcp": 8, "migration": 16,
    "names": 16, "checker": 16, "execute": 16, "genparser": 16, "frontend": 16, "features": 16, "matrix": 8,
    "native": 5, "parity": 3, "view": 16, "review": 8, "soundness": 16, "ir": 8, "vm": 8,
    "codec": 16, "di": 16, "test-coverage": 16, "acceptance-a": 12, "acceptance-a2": 4, "validator": 8, "batch": 4, "otlp": 4,
    "packages": 16, "fmt": 16, "tests": 16, "showcase": 11, "lock": 8, "pilot": 2,
}
# a step that runs its cases at once starts with at least this many cores of the budget (or all of it, if smaller),
# so that it is not started on one core while a larger share is about to free up
MIN_CLAIM = 4


# `--shard`: the steps CI's build jobs run instead (compiler/target comes from the build job's artifact)
BUILD_STEPS = ("cargo-build-release", "cargo-build-debug", "cargo-test")
# Unit results are not inputs to other steps. CI runs them once before fan-out, and
# combine requires their report (X-808). Only data-producing prerequisites repeat.
CI_STEPS = ("unit",) + BUILD_STEPS
# Where syntax is selected, shards repeat it because most checks read its results.
PREREQS = {"vm": ["execute"], "native": ["execute"], "shapes": ["checker"], "parity": ["checker", "execute"],
           "matrix": ["execute"]}
# and in a full tier's shard: the plan holds its claims to these checks' results, at a release to this commit's own rather
# than the committed ones a pull request's plan reads
FULL_PREREQS = {"plan": ["names", "packages", "checker", "execute"]}
# steps that can be split across shards: (the tool in the step's command that takes the option, the option)
SPLITS = {"docset": ("docset_check.py", "--shard {j}/{k}"), "pilot": ("pilot_tests.py", "--shard {j}/{k}"),
          "build": ("build_check.py", "--shard {j}/{k}"),
          "parity": ("parity_check.py", "--shard {j}/{k}"), "native": ("native_check.py", "--shard {j}/{k}"),
          "migration": ("migration_check.py", "--shard {j}/{k}")}
# at most this many parts: each part of parity brings the checker's and the interpreter's whole runs as prerequisites, and
# each of native the interpreter's
SPLIT_MAX = {"parity": 2, "native": 3, "build": 2, "migration": 8}
# a split step's parts count alike, but for build's two, its clean clones and its other checks (measured: 744 s and 323 s)
PART_SHARES = {"build": (0.7, 0.3)}


def part_share(part):
    """The share of its step's seconds that a part counts: 1 for a whole step."""
    name, _, of = part.rstrip("]").partition("[")
    if not of:
        return 1.0
    j, k = (int(x) for x in of.split("/"))
    return PART_SHARES[name][j - 1] if len(PART_SHARES.get(name, ())) == k else 1 / k


def splittable(name, cmd):
    """Whether a step's command can be dealt out in parts: its tool takes --shard (the pilot's --full form does not, and
    the quick tier's build, without its clones, has one part)."""
    return name in SPLITS and SPLITS[name][0] in cmd and "--full" not in cmd and "--no-clones" not in cmd
TIMINGS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "gate-timings.json")
DEFAULT_SECONDS = 30


def load_timings(tier):
    try:
        return json.load(open(TIMINGS, encoding="utf-8")).get(tier, {})
    except (OSError, ValueError):
        return {}


THOROUGH_ON = False      # set by --thorough


def tier_steps(tier):
    """(name, command, minutes) of every step a tier runs, in order, with the quick tier's lighter forms and,
    under --thorough, the larger budgets."""
    out = []
    for name, cmd, minutes in STEPS:
        if tier == "quick" and name in QUICK_SKIPS:
            continue
        if tier == "quick" and name in QUICK_FORMS:
            cmd = QUICK_FORMS[name][0]
        if THOROUGH_ON and name in THOROUGH:
            cmd += THOROUGH[name]
        if tier == "full" and name in FULL_ENV:
            cmd = f"{FULL_ENV[name]} {cmd}"
        out.append((name, cmd, minutes))
    return out


# steps that need no compiled toolchain (the reference tools in Python, and the pilot's interpreter parts): with
# --py-shards P, they fill shards 1 to P, which CI starts at once, without waiting for its build job
PYTHON_ONLY = {"unit", "hygiene", "syntax", "names", "checker", "execute", "cfg", "aspects", "diagnostics", "library", "cite",
               "terms", "limitations", "plan"}


def python_only(part):
    base = part.split("[")[0]
    if base == "pilot" and "[" in part:
        return not part.startswith("pilot[1/")          # part 1 also runs the VM's tests
    if part == "build[1/2]":
        return True                                     # the clean clones build the compilers they use
    return base in PYTHON_ONLY


def plan_shards(tier, n, py=0, build=0, selected=None):
    """The N shards of a tier: for each, its (name, command, minutes, role) in step order, role `own` or
    `prerequisite`. With py > 0, shards 1 to py take only steps that need no compiled toolchain. With build > 0,
    the toolchain arrives `build` seconds after a shard starts in a cold run (CI's build job; --toolchain), and
    WARM_BUILD seconds after in a warm one, and a shard's steps that need no toolchain run meanwhile: a shard ends
    at max(build, its python steps) plus its toolchain steps. The parts go to the shard whose cold and warm ends,
    added, grow least, so a shard with long prerequisites takes less of the rest; a step some shard already runs as a
    prerequisite is that shard's. Deterministic for a given table of timings."""
    timings = load_timings(tier)
    steps = [st for st in tier_steps(tier) if st[0] not in CI_STEPS and (selected is None or st[0] in selected)]
    cost = {name: float(timings.get(name, DEFAULT_SECONDS)) for name, _, _ in steps}
    share = sum(cost.values()) / n
    order = {name: i for i, (name, _, _) in enumerate(steps)}
    parts = []          # (name, command, minutes, cost, order key)
    for name, cmd, minutes in steps:
        # a split step goes in parts of at most half a share, which pack well around the other steps
        k = min(n, SPLIT_MAX.get(name, n), max(1, -(-2 * int(cost[name]) // max(1, int(share))))) if splittable(name, cmd) else 1
        if k == 1:
            parts.append((name, cmd, minutes, cost[name], (order[name], 0)))
        else:
            for j in range(1, k + 1):
                part = f"{name}[{j}/{k}]"
                parts.append((part, cmd + " " + SPLITS[name][1].format(j=j, k=k), minutes, cost[name] * part_share(part), (order[name], j)))
    by_name = {name: (name, cmd, minutes) for name, cmd, minutes in steps}
    pyload, toolload = [0.0] * n, [0.0] * n     # each shard's seconds of steps that need no toolchain, and of the rest
    present = [set() for _ in range(n)]         # the steps a shard runs, its own and their prerequisites
    owned = [[] for _ in range(n)]

    def needs(name):
        base = name.split("[")[0]
        more = PREREQS.get(base, []) + (FULL_PREREQS.get(base, []) if tier == "full" else [])
        return [p for p in (["syntax"] + more if base != "syntax" else []) if p in by_name]

    def adds(k, part):
        """(python seconds, toolchain seconds) that `part` adds to shard k, with the prerequisites it brings; a shard
        that already runs one saves it."""
        total = {True: 0.0, False: 0.0}
        for p in needs(part[0]):
            if p not in present[k] and p in by_name:
                total[python_only(p)] += cost.get(p, DEFAULT_SECONDS)
        total[python_only(part[0])] += part[3]
        return total[True], total[False]

    def ends(k, add=(0.0, 0.0)):
        p, t = pyload[k] + add[0], toolload[k] + add[1]
        if not build:
            return p + t
        return (max(build, p) + t if t else p) + (max(min(build, WARM_BUILD), p) + t if t else p)

    # longest first, a step counted with the prerequisites it brings
    for part in sorted(parts, key=lambda x: (-(x[3] + sum(cost.get(p, DEFAULT_SECONDS) for p in needs(x[0]) if p != "syntax")), x[4])):
        pool = range(n) if not py else (range(py) if python_only(part[0]) else range(py, n))
        running = [i for i in range(n) if part[0] in present[i]]
        if running:
            # a shard runs it already, for a step of its own that reads its results: that run is the step's, whichever
            # kind of shard it is, and no shard runs it once more only to own it
            k, a = min(running, key=lambda i: (ends(i), i)), (0.0, 0.0)
        else:
            k = min(pool, key=lambda i: (ends(i, adds(i, part)), i))
            a = adds(k, part)
        pyload[k] += a[0]
        toolload[k] += a[1]
        present[k] |= {part[0]} | set(needs(part[0]))
        owned[k].append(part)
    shards = []
    for k in range(n):
        own = {x[0] for x in owned[k]}
        rows = [(x[0], x[1], x[2], "own", x[4]) for x in owned[k]]
        for p in sorted({q for x in owned[k] for q in needs(x[0]) if q in by_name and q not in own}):
            name, cmd, minutes = by_name[p]
            rows.append((name, cmd, minutes, "prerequisite", (order[name], 0)))
        shards.append([r[:4] for r in sorted(rows, key=lambda r: r[4])])
    return shards


def combine(paths, change_plan=None, unit_report=None):
    """Check shard coverage and the separate, single unit result before accepting a tier."""
    reports = [json.load(open(x, encoding="utf-8")) for x in paths]
    tiers = {r.get("tier") for r in reports}
    shards = sorted(r.get("shard", "") for r in reports)
    problems = []
    if change_plan:
        expected = plan_shards("quick", change_plan["shards"], change_plan["py_shards"],
                               change_plan["build_seconds"], change_plan["steps"])
        by_shard = {f"{i}/{len(expected)}": {(nm, role) for nm, _, _, role in shard}
                    for i, shard in enumerate(expected, 1)}
        for report in reports:
            if report.get("plan") != change_plan:
                problems.append("a shard's plan differs from the requested plan")
            if report.get("tier") != change_plan["tier"]:
                problems.append("a shard's tier differs from the requested plan")
            if report.get("verdict") != "PASS":
                problems.append(f"shard {report.get('shard')} did not pass")
            for st in report.get("steps", []):
                need = NEEDS.get(st["step"])
                if st.get("status") == "skipped" and (not need or os.path.exists(os.path.join(os.path.dirname(__file__), "..", "..", need))):
                    problems.append(f"planned step {st['step']} was skipped")
            got = [(s["step"], s.get("role")) for s in report.get("steps", [])]
            if len(got) != len(set(got)) or set(got) != by_shard.get(report.get("shard")):
                problems.append(f"shard {report.get('shard')} did not run exactly its planned steps and prerequisites")
        if len(reports) != change_plan["shards"]:
            problems.append(f"expected {change_plan['shards']} shard reports, got {len(reports)}")
        if len({r.get("commit") for r in reports}) != 1:
            problems.append("the reports are from different commits")
    if len(tiers) != 1:
        problems.append(f"the reports are of different tiers: {sorted(map(str, tiers))}")
    tier = reports[0].get("tier") if reports else "quick"
    unit_required = change_plan is None or "unit" in change_plan["steps"]
    if unit_required:
        if unit_report is None:
            problems.append("unit result is missing")
        else:
            if unit_report.get("tier") != tier:
                problems.append("the unit report is from a different tier")
            commit = unit_report.get("commit")
            if not commit or commit == "(not a git checkout)" or any(r.get("commit") != commit for r in reports):
                problems.append("the unit report and shards are not from the same commit")
            units = unit_report.get("steps", [])
            if (unit_report.get("verdict") != "PASS" or unit_report.get("shard") is not None
                    or len(units) != 1 or units[0].get("step") != "unit"
                    or units[0].get("status") != "pass" or units[0].get("role") not in (None, "own")):
                problems.append("the unit report must contain exactly one passing unit step")
    elif unit_report is not None:
        problems.append("unit ran but is outside the change plan")
    n = len(reports)
    if shards != sorted(f"{i}/{n}" for i in range(1, n + 1)):
        problems.append(f"the reports are shards {shards}, not 1/{n} to {n}/{n}")
    owners, rows = {}, []
    for r in reports:
        for st in r.get("steps", []):
            if st["step"] == "unit":
                problems.append(f"unit ran in shard {r.get('shard')} instead of once before the shards")
            if st.get("role") == "prerequisite":
                if st["status"] not in ("pass", "skipped"):
                    problems.append(f"{st['step']} (a prerequisite in shard {r.get('shard')}) {st['status']}")
                continue
            base = st["step"].split("[")[0]
            owners.setdefault(base, []).append(st["step"])
            rows.append((st["step"], r.get("shard"), st["status"], st["seconds"]))
            if st["status"] not in ("pass", "skipped"):
                problems.append(f"{st['step']} (shard {r.get('shard')}) {st['status']}")
    want = [name for name, _, _ in tier_steps(tier) if name not in CI_STEPS
            and (change_plan is None or name in change_plan["steps"])]
    for name in want:
        if name not in owners:
            problems.append(f"{name} ran in no shard")
    for name in owners:
        if name not in want:
            problems.append(f"{name} ran but is not a step of the {tier} tier")
        parts = owners[name]
        if name in SPLITS and len(parts) > 1:
            k = len(parts)
            if sorted(parts) != sorted(f"{name}[{j}/{k}]" for j in range(1, k + 1)):
                problems.append(f"{name} ran as {sorted(parts)}, not as parts 1 to {k}")
        elif len(parts) != 1:
            problems.append(f"{name} ran {len(parts)} times")
    order = {nm: i for i, (nm, _, _) in enumerate(STEPS)}
    if unit_report is not None:
        for st in unit_report.get("steps", []):
            print(f"{st.get('status', 'missing'):<22} {st.get('seconds', 0):>6} s  {st.get('step')}  (before shards)")
    for step, shard, status, seconds in sorted(rows, key=lambda x: order.get(x[0].split("[")[0], len(order))):
        print(f"{status:<22} {seconds:>6} s  {step}  (shard {shard})")
    left = [f"{x}: quick tier: {QUICK_SKIPS[x]}" for x in QUICK_SKIPS] if tier == "quick" else []
    if change_plan:
        left += [f"{nm}: outside the change plan" for nm, _, _ in tier_steps(tier) if nm not in change_plan["steps"]]
    left += [f"{x}: run by CI's build and rust-tests jobs" for x in BUILD_STEPS
             if change_plan is None or x in change_plan["steps"]]
    print(f"not run in the shards ({tier} tier):")
    for x in left:
        print(f"    {x}")
    for x in problems:
        print(f"PROBLEM {x}")
    verdict = "PASS" if not problems else "FAIL"
    print(f"gate: {verdict} ({tier} tier, {n} shards combined; {len(want)} steps)" + ("; a quick pass is not a release pass" if tier == "quick" else ""))
    return verdict, tier, problems


def timings_from(paths):
    """Refresh gate-timings.json from gate reports: a step's average over the shards that ran it, as their own or as a
    prerequisite, since one of CI's runners may take twice as long as another over the same step; a split step's parts
    added up."""
    table = json.load(open(TIMINGS, encoding="utf-8")) if os.path.exists(TIMINGS) else {}
    runs, got = {}, {}
    for x in paths:
        r = json.load(open(x, encoding="utf-8"))
        for st in r.get("steps", []):
            if st["status"] == "pass":
                runs.setdefault((r.get("tier", "full"), st["step"]), []).append(st["seconds"])
    for (tier, step), seconds in runs.items():
        base, steps = step.split("[")[0], got.setdefault(tier, {})
        steps[base] = steps.get(base, 0) + sum(seconds) / len(seconds)
    got = {tier: {step: round(seconds) for step, seconds in steps.items()} for tier, steps in got.items()}
    for tier, steps in got.items():
        table.setdefault(tier, {}).update(steps)
    with open(TIMINGS, "w", encoding="utf-8", newline="") as out:
        json.dump(table, out, indent=1, sort_keys=True)
        out.write("\n")
    print(f"gate: timings updated in {os.path.relpath(TIMINGS)}")


# steps that need a maintainers' planning tool: the step runs only when the file exists in the tree
NEEDS = {
    "limitations": "docs/delivery/tools/limitations.py",
    "plan": "docs/delivery/tools/plan_check.py",
}


RUN_TMP = None          # this run's own directory under build/tmp/ (main); each step gets a fresh one inside it
PLANNED = []            # the names of the steps this run runs (main)
DELIVERED = False       # whether another job builds this run's toolchain (--toolchain; main): its steps do not build it again
TOOLCHAIN_MINUTES = 30  # --toolchain's deadline
WARM_BUILD = 15         # with --build-seconds: when the toolchain arrives in a warm run, CI's build all cached

# X-1241: these checks exercise OS facilities, not portable language behaviour.
# Keep the rows in reports even under --only: a platform omission is never a pass.
NON_LINUX_SKIPS = {
    "build": "Linux network namespaces and ELF reproducibility probes (unshare, /proc)",
    "features": "Linux seccomp and network-namespace isolation",
    "lock": "Linux network-namespace isolation (unshare)",
    "matrix": "includes the Linux feature-isolation probe",
    "querydb": "Linux /proc and size-class allocator measurements",
}
WINDOWS_SKIPS = {
    "batch": "POSIX pseudo-terminal and FIFO probes",
    "view": "POSIX pseudo-terminal probes",
    # the campaign stops a child's whole tree on Windows since D-2215 (taskkill /T), but has never run on a Windows host:
    # the step stays out there until a Windows run shows it, rather than risk a tier-1 round on it (integrator, 2 Dec)
    "soundness": "the campaign has not yet run on a Windows host (its process-tree stop there is new, D-2215)",
}


def platform_skip(name, host=None):
    host = sys.platform if host is None else host
    if host == "win32" and name in WINDOWS_SKIPS:
        return WINDOWS_SKIPS[name]
    if host != "linux" and name in NON_LINUX_SKIPS:
        return NON_LINUX_SKIPS[name]
    return None


def step_shell(host=None, environ=None):
    """The bash that runs a step's command. On Windows it is Git for Windows' bash, named by FORTIS_BASH or found in
    its default place: a bare `bash` resolves to System32's WSL launcher before PATH there (X-1241)."""
    host = sys.platform if host is None else host
    environ = os.environ if environ is None else environ
    if host != "win32":
        return "bash"
    if environ.get("FORTIS_BASH"):
        return environ["FORTIS_BASH"]
    git = os.path.join(environ.get("ProgramFiles", "C:\\Program Files"), "Git", "bin", "bash.exe")
    return git if os.path.isfile(git) else "bash"


def step_command(cmd, host=None, python=None):
    """A step's command as this host runs it. On Windows `python3` is this gate's own interpreter, since a Windows
    installation of Python has no `python3` (X-1241); elsewhere the command is unchanged."""
    host = sys.platform if host is None else host
    if host != "win32":
        return cmd
    exe = shlex.quote((python or sys.executable).replace("\\", "/"))
    return re.sub(r"(?<![\w./-])python3(?= )", lambda _: exe, cmd)


def step_env(tmp, host=None, environ=None, python=None, cores=None):
    """A step's environment: its own temporary directory, the cores it may use (FORTIS_JOBS, which the tools' own
    workers read: conformance/tools/parallel.py), and on Windows `PYTHON`, this gate's interpreter, which the Rust
    tests start for Python (fortis_testkit::process::python; D-1770, X-1231), as `step_command` gives it to the step's
    commands. Elsewhere the tests find `python3` on PATH, as before."""
    host = sys.platform if host is None else host
    env = dict(os.environ if environ is None else environ, TMPDIR=tmp, TMP=tmp, TEMP=tmp)
    if RUN_TMP:
        # this run's name and its steps: matrix reads the features step's result of this run, when the run has one
        env["FORTIS_GATE_RUN"] = os.path.basename(RUN_TMP)
        env["FORTIS_GATE_STEPS"] = ",".join(PLANNED)
    if cores:
        env["FORTIS_JOBS"] = str(cores)
    if DELIVERED:
        env["FORTIS_DELIVERED_TOOLCHAIN"] = "1"
    if host == "win32":
        env["PYTHON"] = python or sys.executable
    return env


def as_text(data):
    """A timed-out step's partial output: bytes from subprocess.run, text from run_tree."""
    return data.decode(errors="replace") if isinstance(data, bytes) else (data or "")


def run_tree(argv, cwd, env, capture_output, text, timeout, encoding=None, errors=None):
    """subprocess.run for a step on Windows: the step starts in a process group of its own, and at its deadline the
    whole tree is stopped (`taskkill /T`). Killing only the shell left its command and that command's workers holding
    the output pipes there, so the gate waited for them to finish however long they took (D-2181)."""
    p = subprocess.Popen(argv, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=text,
                         encoding=encoding, errors=errors, creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0))
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(p.pid)], capture_output=True)
        p.kill()
        try:
            out, err = p.communicate(timeout=60)
        except subprocess.TimeoutExpired:
            out, err = "", "the step's output could not be read after its tree was stopped"
        raise subprocess.TimeoutExpired(argv, timeout, output=out, stderr=err)
    return subprocess.CompletedProcess(argv, p.returncode, out, err)


def run_step(tree, name, cmd, minutes, cores=None):
    why = platform_skip(name)
    if why:
        return {"step": name, "command": cmd, "status": "skipped", "seconds": 0, "tail": [f"platform {sys.platform}: {why}"]}
    need = NEEDS.get(name)
    if need and not os.path.exists(os.path.join(tree, need)):
        why = f"{need} is a maintainers' planning tool and is not in this checkout"
        return {"step": name, "command": cmd, "status": "skipped", "seconds": 0, "tail": [why]}
    t = time.time()
    # the step's own temporary directory, removed when it ends
    tmp = tempfile.mkdtemp(prefix=re.sub(r"[^\w.-]", "_", name) + "-", dir=RUN_TMP)
    env = step_env(tmp, cores=cores)
    try:
        r = (run_tree if sys.platform == "win32" else subprocess.run)(
            # every tool writes UTF-8 (D-2202); a byte that is not is the step's own output, kept as U+FFFD: decoded as the
            # host's code page (cp1252 on Windows under -I) a byte it does not map would have stopped the gate itself
            [step_shell(), "-c", step_command(cmd)], cwd=tree, env=env, capture_output=True, text=True, encoding="utf-8",
            errors="replace", timeout=minutes * 60)
        status = "pass" if r.returncode == 0 else f"fail (exit {r.returncode})"
        out = (r.stdout + r.stderr).strip().splitlines()
    except subprocess.TimeoutExpired as e:
        status = f"timeout after {minutes} min"
        out = (as_text(e.stdout) + as_text(e.stderr)).strip().splitlines()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    # what a step left out because a maintainers' planning file is not in this checkout (planning.py's lines)
    notes = [l for l in out if "maintainers' planning file" in l]
    res = {"step": name, "command": cmd, "status": status, "seconds": round(time.time() - t), "tail": out[-15:], "notes": notes}
    if cores:
        res["cores"] = cores
    return res


def priorities(timings, planned, toolchain_later=False):
    """The seconds each planned step is ranked by (run_phases starts the longest first): its timing, and with a
    toolchain that arrives later (--toolchain), every step that needs none ahead of every step that does, so that the
    shard's cores work while the build job is still running."""
    out = {name: float(timings.get(name.split("[")[0], DEFAULT_SECONDS)) for name, _, _ in planned}
    if toolchain_later:
        ahead = max(out.values(), default=0.0) + 1.0
        for name in out:
            if python_only(name):
                out[name] += ahead
    return out


def width(name, cores):
    """The cores a step claims at most: its WIDTH, within the budget."""
    return max(1, min(WIDTH.get(name.split("[")[0], 1), cores))


def run_phases(planned, one, jobs, cores, timings=None):
    """Run the steps phase by phase (PHASE_OF); yield each result as it finishes. A phase marked alone runs its steps
    one at a time, each with the whole budget of `cores`. In any other phase the steps run together: the longest
    first (`timings`, seconds by step), each as soon as the budget has its claim free (`width`, at least MIN_CLAIM
    of it), at most `jobs` at once (0: no limit). `one(step, n)` runs a step with n cores."""
    import concurrent.futures
    timings = timings or {}
    phases = {}
    for st in planned:
        phases.setdefault(phase_of(st[0]), []).append(st)

    def guarded(st, n):
        # a step's own failure is its result; an error in the gate itself must not leave the wait below hanging
        try:
            return one(st, n)
        except Exception as e:  # noqa: BLE001
            return {"step": st[0], "command": st[1], "status": "fail (gate error)", "seconds": 0, "tail": [repr(e)]}

    for ph in sorted(phases):
        if ph in ALONE:
            for st in phases[ph]:
                yield guarded(st, width(st[0], cores))
            continue
        rest = list(phases[ph])
        order = {st[0]: i for i, st in enumerate(phases[ph])}
        cost = lambda st: float(timings.get(st[0], DEFAULT_SECONDS))  # noqa: E731
        running = {}           # future -> (step, cores claimed)
        free = cores
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, len(phases[ph]))) as pool:
            while rest or running:
                for st in sorted(rest, key=lambda st: (-cost(st), order[st[0]])):
                    if jobs and len(running) >= jobs:
                        break
                    want = width(st[0], cores)
                    if free < min(want, MIN_CLAIM):
                        continue
                    n = min(want, free)
                    free -= n
                    rest.remove(st)
                    running[pool.submit(guarded, st, n)] = (st, n)
                done, _ = concurrent.futures.wait(list(running), return_when=concurrent.futures.FIRST_COMPLETED)
                for fut in sorted(done, key=lambda f: order[running[f][0][0]]):
                    free += running.pop(fut)[1]
                    yield fut.result()


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--tree", default=os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..")))
    ap.add_argument("--json")
    ap.add_argument("--from", dest="start")
    ap.add_argument("--only")
    ap.add_argument("--tier", choices=TIERS, default="full")
    ap.add_argument("--changed", metavar="BASE", help="quick tier: run what changes since BASE's merge base can affect")
    ap.add_argument("--ci-plan", metavar="JSON", help="run/combine the exact JSON plan supplied by CI's plan job")
    ap.add_argument("--jobs", default="auto", help="steps at once, at most: a number, or auto (as many as the cores allow, in a shard too)")
    ap.add_argument("--cores", default="auto", help="the budget of cores the steps share: a number, or auto (every core this process may use)")
    ap.add_argument("--thorough", action="store_true", help="larger budgets where a step takes one (THOROUGH; the release workflow)")
    ap.add_argument("--shard", help="I/N: run the I-th of N shards (CI)")
    ap.add_argument("--py-shards", type=int, default=0, metavar="P", help="with --shard or --plan-shards: shards 1 to P take only the steps that need no compiled toolchain")
    ap.add_argument("--plan-shards", type=int, metavar="N", help="print how the tier's steps fall into N shards, and exit")
    ap.add_argument("--build-seconds", type=float, default=0, metavar="S", help="with --shard or --plan-shards: the toolchain shards' first S seconds go to "
                                                                              "CI's build, while their steps that need no toolchain run (--toolchain); every shard of a run must be given the same S")
    ap.add_argument("--combine", nargs="+", metavar="REPORT", help="check that shard reports cover the tier and passed")
    ap.add_argument("--unit-report", metavar="REPORT", help="with --combine: the single pre-shard --only unit report")
    ap.add_argument("--toolchain", metavar="CMD", help="with --shard: a command that makes the compiled toolchain available (CI's fetches the build "
                                                       "job's artifact); the steps that need no toolchain run first, and CMD runs, under its own "
                                                       f"{TOOLCHAIN_MINUTES}-minute deadline, before the first step that needs it")
    ap.add_argument("--timings-from", nargs="+", metavar="REPORT", help="refresh gate-timings.json from reports")
    a = ap.parse_args(argv)
    change_plan = None
    if a.changed or a.ci_plan:
        if a.changed and a.ci_plan or a.start or a.only or a.thorough or a.tier != "quick":
            ap.error("--changed/--ci-plan requires --tier quick, without --from, --only or --thorough")
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import ci_plan
        change_plan = ci_plan.from_diff(a.tree, a.changed) if a.changed else json.loads(a.ci_plan)
        ci_plan.describe(change_plan)
        a.py_shards, a.build_seconds = change_plan["py_shards"], change_plan["build_seconds"]
    selected = change_plan["steps"] if change_plan else None
    global THOROUGH_ON
    THOROUGH_ON = a.thorough
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import parallel
    a.cores = parallel.cores() if a.cores == "auto" else max(1, int(a.cores))
    if a.jobs == "auto":
        a.jobs = 0          # as many steps at once as the budget of cores allows: a CI shard's runner's cores too
    else:
        a.jobs = max(1, int(a.jobs))
    if a.timings_from:
        timings_from(a.timings_from)
        return 0
    if a.unit_report and not a.combine:
        ap.error("--unit-report goes with --combine")
    if a.combine:
        unit_report = None
        if a.unit_report:
            try:
                with open(a.unit_report, encoding="utf-8") as source:
                    unit_report = json.load(source)
                if not isinstance(unit_report, dict):
                    raise ValueError("expected a unit report object")
            except (OSError, ValueError) as e:
                print(f"gate: FAIL: cannot read unit report {a.unit_report}: {e}")
                return 1
        verdict, tier, problems = combine(a.combine, change_plan, unit_report)
        if a.json:
            os.makedirs(os.path.dirname(os.path.abspath(a.json)), exist_ok=True)
            report = {"tier": tier, "verdict": verdict, "problems": problems, "shards": a.combine}
            if change_plan:
                report["plan"] = change_plan
            if unit_report is not None:
                report["unit"] = unit_report
            json.dump(report, open(a.json, "w", encoding="utf-8", newline=""), indent=1)
        return 0 if verdict == "PASS" else 1
    if a.plan_shards:
        timings = load_timings(a.tier)
        for i, shard in enumerate(plan_shards(a.tier, a.plan_shards, a.py_shards, a.build_seconds, selected), 1):
            secs = {True: 0.0, False: 0.0}
            for nm, _, _, _ in shard:
                secs[python_only(nm)] += float(timings.get(nm.split("[")[0], DEFAULT_SECONDS)) * part_share(nm)
            end = max(a.build_seconds, secs[True]) + secs[False] if secs[False] else secs[True]
            warm = max(min(a.build_seconds, WARM_BUILD), secs[True]) + secs[False] if secs[False] else secs[True]
            print(f"shard {i}/{a.plan_shards} (about {end:.0f} s" + (f", {warm:.0f} s warm" if a.build_seconds else "") + "): "
                  + ", ".join(nm + (" (prerequisite)" if role != "own" else "") for nm, _, _, role in shard))
        return 0
    steps = [st for st in STEPS if selected is None or st[0] in selected]
    roles = {}
    if a.shard:
        if a.start or a.only or not re.fullmatch(r"[1-9]\d*/[1-9]\d*", a.shard) or int(a.shard.split("/")[0]) > int(a.shard.split("/")[1]):
            ap.error("--shard takes I/N with 1 <= I <= N, and no --from or --only")
        i, n = (int(x) for x in a.shard.split("/"))
        if change_plan and n != change_plan["shards"]:
            ap.error("--shard denominator differs from the plan")
        mine = plan_shards(a.tier, n, a.py_shards, a.build_seconds, selected)[i - 1]
        steps = [(nm, cmd, minutes) for nm, cmd, minutes, _ in mine]
        roles = {nm: role for nm, _, _, role in mine}
    if a.start:
        steps = steps[[s[0] for s in steps].index(a.start):]
    if a.only:
        keep = set(a.only.split(","))
        steps = [s for s in steps if s[0] in keep]
    try:
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=a.tree, capture_output=True, text=True, timeout=60, encoding="utf-8").stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        head = ""
    head = head or "(not a git checkout)"
    if a.shard:
        print(f"gate: tier {a.tier}, shard {a.shard}: " + ", ".join(nm + (" (prerequisite)" if roles[nm] != "own" else "") for nm, _, _ in steps)
              + "; `--combine` over every shard's report gives the tier's verdict", flush=True)
    elif change_plan:
        print(f"gate: tier quick: {len(steps)} steps selected by the change plan; a release needs the full tier", flush=True)
    elif a.tier == "quick":
        print(f"gate: tier quick: {len(QUICK_SKIPS)} steps left out and {len(QUICK_FORMS)} reduced (listed at the end); "
              f"a release needs the full tier", flush=True)
    else:
        print("gate: tier full: every step", flush=True)
    reduced, planned = [], []
    for name, cmd, minutes in steps:
        if a.shard:
            if a.tier == "quick" and name.split("[")[0] in QUICK_FORMS and roles[name] == "own":
                reduced.append({"step": name, "why": f"quick tier leaves out {QUICK_FORMS[name.split('[')[0]][1]}"})
        elif a.tier == "quick" and name in QUICK_FORMS:
            cmd, left_out = QUICK_FORMS[name]
            reduced.append({"step": name, "why": f"quick tier leaves out {left_out}"})
        if not a.shard and THOROUGH_ON and name in THOROUGH:
            cmd += THOROUGH[name]
        if not a.shard and a.tier == "full" and name in FULL_ENV:
            cmd = f"{FULL_ENV[name]} {cmd}"
        planned.append((name, cmd, minutes))

    # --toolchain: the steps that need no compiled toolchain first, while CI's build job is still running
    toolchain = {}
    if a.toolchain:
        if not a.shard:
            ap.error("--toolchain goes with --shard")
        planned = [st for st in planned if python_only(st[0])] + [st for st in planned if not python_only(st[0])]
    toolchain_lock = threading.Lock()

    def fetch_toolchain():
        """Run --toolchain once, under its deadline: True when the toolchain is there, else why not."""
        with toolchain_lock:
            if "ready" not in toolchain:
                t = time.time()
                try:
                    r = subprocess.run(["bash", "-c", a.toolchain], cwd=a.tree, capture_output=True, text=True, timeout=TOOLCHAIN_MINUTES * 60, encoding="utf-8")
                    tail = (r.stdout + r.stderr).strip().splitlines()[-5:]
                    toolchain["ready"] = True if r.returncode == 0 else f"`{a.toolchain}` exited {r.returncode}: " + " / ".join(tail)
                except subprocess.TimeoutExpired:
                    tail = []
                    toolchain["ready"] = f"`{a.toolchain}` passed its {TOOLCHAIN_MINUTES}-minute deadline"
                toolchain["seconds"] = round(time.time() - t)
                print(f"gate: toolchain {'ready' if toolchain['ready'] is True else 'missing'} after {toolchain['seconds']} s"
                      + "".join(f"\n    {line}" for line in tail), flush=True)
            return toolchain["ready"]

    def one(step, cores=None):
        name, cmd, minutes = step
        if a.tier == "quick" and name in QUICK_SKIPS:
            return {"step": name, "command": cmd, "status": "skipped", "seconds": 0, "tail": [f"quick tier: {QUICK_SKIPS[name]}"]}
        if a.toolchain and not python_only(name):
            ready = fetch_toolchain()
            if ready is not True:
                return {"step": name, "command": cmd, "status": "fail (no toolchain)", "seconds": 0, "tail": [ready]}
        return run_step(a.tree, name, cmd, minutes, cores=cores or a.cores)

    started = time.time()
    global RUN_TMP, DELIVERED
    DELIVERED = bool(a.toolchain)
    PLANNED[:] = [name for name, _, _ in planned]
    os.makedirs(os.path.join(a.tree, "build", "tmp"), exist_ok=True)
    RUN_TMP = tempfile.mkdtemp(prefix="gate-", dir=os.path.join(a.tree, "build", "tmp"))
    if a.jobs == 1:
        done = (one(st) for st in planned)
    else:
        done = run_phases(planned, one, a.jobs, a.cores, priorities(load_timings(a.tier), planned, bool(a.toolchain)))
    by_name = {}
    try:
        for res in done:
            name = res["step"]
            by_name[name] = res
            print(f"{res['status']:<22} {res['seconds']:>6} s  {name}", flush=True)
            if res["status"] == "skipped":
                print(f"    skipped: {res['tail'][0]}", flush=True)
            elif res["status"] == "pass":
                for line in res.get("notes", []):
                    print(f"    {line}", flush=True)
            if res["status"] not in ("pass", "skipped"):
                for line in res["tail"]:
                    print(f"    {line}", flush=True)
                if name == "unit":
                    for pending, cmd, _ in planned:
                        if pending not in by_name:
                            by_name[pending] = {"step": pending, "command": cmd, "status": "not run (unit failed)",
                                                "seconds": 0, "tail": ["unit tests failed; stopped before further work"]}
                    break
    finally:
        shutil.rmtree(RUN_TMP, ignore_errors=True)
        RUN_TMP = None     # a later run_step in this process (a unit test's) makes its own directory again
        DELIVERED = False
    results = [by_name[name] for name, _, _ in planned]
    for r in results:
        if roles:
            r["role"] = roles[r["step"]]
    ok = all(r["status"] in ("pass", "skipped") for r in results)
    skipped = [{"step": r["step"], "why": r["tail"][0]} for r in results if r["status"] == "skipped"]
    # `host` binds the report to the system and machine it ran on, which the release record's DW-08 reads (X-1330)
    report = {"tree": a.tree, "commit": head, "tier": a.tier, "verdict": "PASS" if ok else "FAIL", "skipped": skipped,
              "reduced": reduced, "jobs": a.jobs, "cores": a.cores, "thorough": THOROUGH_ON, "seconds": round(time.time() - started), "steps": results,
              "host": {"system": platform.system(), "machine": platform.machine()}}
    if a.shard:
        report["shard"] = a.shard
    if change_plan:
        report["plan"] = change_plan
    if "seconds" in toolchain:
        report["toolchain_seconds"] = toolchain["seconds"]
    if a.json:
        os.makedirs(os.path.dirname(os.path.abspath(a.json)), exist_ok=True)
        json.dump(report, open(a.json, "w", encoding="utf-8", newline=""), indent=1)
    if skipped or reduced:
        print(f"not run in this gate ({a.tier} tier):")
        for x in skipped:
            print(f"    skipped {x['step']}: {x['why']}")
        for x in reduced:
            print(f"    reduced {x['step']}: {x['why']}")
    ran = len(results) - len(skipped)
    print(f"gate: {report['verdict']} ({a.tier} tier) at {head if head.startswith('(') else head[:12]} "
          f"({sum(r['status'] == 'pass' for r in results)}/{ran} steps passed"
          + (f"; {len(skipped)} skipped" if skipped else "") + (f"; {len(reduced)} reduced" if reduced else "")
          + f"; {report['seconds']} s" + (f" with up to {a.jobs} at once" if a.jobs > 1 else "")
          + (f" on {a.cores} cores" if a.jobs != 1 else "") + ")"
          + ("; a quick pass is not a release pass" if a.tier == "quick" else ""))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
