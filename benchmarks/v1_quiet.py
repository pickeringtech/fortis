"""The v1.0 performance run: every performance criterion of the v1.0 release check, in one pass, on a quiet machine
(X-149; the v1.0 plan's R9; benchmarks/PREREGISTRATION-v1.0.md, a draft until the integrator commits it as final).

  python3 -I benchmarks/v1_quiet.py [--smoke] [--only STEP,STEP] [--reason TEXT] [--out DIR] [--php PATH] [--ruby PATH]
  python3 -I benchmarks/v1_quiet.py --calibrate [--smoke] [--php PATH] [--ruby PATH]   the CRUD calibrations
  python3 -I benchmarks/v1_quiet.py --list        the steps, and what is listed but not measured here
  python3 -I benchmarks/v1_quiet.py --manifest    the apparatus's files and digest, for the final pre-registration

First it builds, before anything is measured and before any settling: `crud_bench.py build` builds fortisc from this
checkout, the CRUD apparatus's Rust half (its tests, then the load generator), the native service and the Rust
reference, under one declared build environment, and records every binary's sha256 (their provenance) in the
attempt's `tools.json`, which the CRUD steps then use: no step builds what it measures. Then it records the
conditions (the commit and whether the tree is clean, the machine, the kernel, the CPU and its governor, boost and
SMT, memory, the file system the work runs on with its device, mount options and attributes, the toolchains) and
runs each step under its deadline, in an environment of its own (`step_env`: nothing inherited), after waiting (at
most SETTLE_S) for the one-minute load average to fall to QUIET_LOAD, recording the load and the busiest processes
before and after it and how many CPUs other processes kept busy during it:

  nfr01  PROG-NFR-01 and D-4: warm parse and format of 1k lines (benchmarks/fmt_bench.py, DEL-43's pre-registration)
  nfr04  PROG-NFR-04: clean frontend checks of 50k and 500k lines (benchmarks/check_bench.py, DEL-40's)
  nfr06  PROG-NFR-06: the VM applications' start: A2, the CLI (repeated runs to completion), and the CRUD service as
         the B API (process start to first answer; benchmarks/crud/crud_bench.py start)
  nfr08  PROG-NFR-08: the VM CRUD service against plain PHP and plain Ruby, reported separately (crud_bench.py nfr08)
  nfr09  PROG-NFR-09: generated kernels against reviewed Rust kernels (benchmarks/run.py, DEL-40's)
  nfr10  PROG-NFR-10: the native API against the Rust reference on the same libraries (crud_bench.py nfr10)
  d671   D-671: the generated parser's 50 ms per-fixture budget (conformance/tools/genparser_check.py with
         FORTIS_PARSER_TIMING=1); the gate report it rewrites, conformance/generated/check.json, is restored after

Every run is an attempt with a directory of its own, never overwritten: docs/delivery/evidence/v1.0-performance/
attempt-NN/, the one canonical registry of attempts (a run with `--out DIR` is a diagnostic, never admissible),
holding `conditions.json` (with the attempt's reason), `tools.json`, one `<step>.json` and one `<step>.log` per step,
and `summary.json`, rewritten (atomically) as soon as each step ends, which says for each step whether the apparatus
ran, the verdicts its tools reached, the apparatus digest, and whether the step is admissible as the v1.0 judgement:
not a smoke run; written to the canonical registry; the pre-registration final and its apparatus digest this
checkout's; the tree clean; fortisc built by this attempt; the machine, kernel, governor, boost, SMT, file system and
toolchains the pre-registration fixes (`MACHINE`, `PINS`); the one-minute load average at most QUIET_LOAD before the
step; other processes at most QUIET_CPUS on average during the step and during every timed CRUD unit, at most
QUIET_SET_CPUS on the server's and on the load generator's CPU sets, which are the registered ones; the work disk's
traffic that is not the apparatus's at most QUIET_IO_BPS: in the idle second before each unit, and in each unit's
window beyond what the apparatus's own processes account for and the writeback tolerance (attribution, X-1272), beyond
the disk envelope the first fit calibration froze and beyond its operational allowance, with every window and unit
judged, on the file system that allowance assumes; the work disk's identity recorded; every machine counter read and
risen (a missing, malformed or backwards reading is unknown, never zero); for a CRUD step, the first fit calibration
made with this apparatus on this machine (`--calibrate`), whose envelope the step's units were judged against; and
the step complete.
Evidence a step does not record is a reason it is not admissible, never a pass. The first attempt needs no reason;
every later one must give `--reason`, which may only be a failure of the apparatus or a noisy machine, never a result.
After each step, and when an attempt starts, `judgement.json` takes each step from the first attempt, made with this
apparatus digest, in which it was admissible: a step an interrupted attempt completed keeps its place, a later attempt
can never replace a step already judged, and a revision of the apparatus (a new digest) leaves the earlier verdicts
out.

`--smoke` runs every step briefly (one round, few requests) only to prove the apparatus works; it writes to
build/bench/v1-quiet-smoke/ unless `--out` says otherwise, and judges nothing. A step that fails or whose tool is
missing does not stop the others. Every command has a deadline, and only processes started here are stopped.
"""
from __future__ import annotations

import datetime
import glob
import hashlib
import importlib.util
import json
import math
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
PREREGISTRATION = os.path.join(HERE, "PREREGISTRATION-v1.0.md")
EVIDENCE = os.path.join(ROOT, "docs", "delivery", "evidence", "v1.0-performance")
SMOKE_OUT = os.path.join(ROOT, "build", "bench", "v1-quiet-smoke")
CALIBRATIONS = os.path.join(EVIDENCE, "calibration")
SMOKE_CALIBRATIONS = os.path.join(SMOKE_OUT, "calibration")     # `--calibrate --smoke`: proves the code, admits nothing
QUIET_LOAD = 1.0


def _module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# The CRUD apparatus: its build environment, its thresholds and its calibration rule are the run's too.
CRUD = _module("crud_bench", os.path.join(HERE, "crud", "crud_bench.py"))
QUIET_CPUS = CRUD.QUIET_CPUS          # other processes' CPU use, averaged over a step or a timed CRUD unit
QUIET_SET_CPUS = CRUD.QUIET_SET_CPUS  # the same on the server's CPU set and on the load generator's, in a CRUD unit
QUIET_IO_BPS = CRUD.QUIET_IO_BPS      # the work disk's traffic that is not the apparatus's, bytes a second
SETTLE_S = 900            # the longest wait for the load average to fall to QUIET_LOAD before a step
# What the pre-registration fixes about the machine and the toolchains; admissibility tests each. The drive model and
# the memory beyond the minimum are recorded and described, not tested.
MACHINE = {"cpu": "RYZEN AI MAX+ 395", "logical_cpus": 32, "governor": "performance", "boost": "1", "smt": "on",
           "filesystem": "btrfs", "fs_options": ("compress=zstd:3",), "device_prefix": "/dev/nvme",
           "memory_gib_at_least": 32, "kernel_prefix": "7.2.", "arch": "x86_64",
           "server_cpus": list(range(0, 8)) + list(range(16, 24)), "load_cpus": list(range(8, 16)) + list(range(24, 32)),
           # what the work disk's operational allowance (X-1271's analytical bound) and the writeback tolerance (X-1272)
           # assume of the file system (crud_bench.py's NODE, METADATA_COPIES and COMMIT_INTERVAL_S): its tree block
           # size, metadata DUP and data single, its own commit
           # interval, and at most 32 GiB of metadata, so that no tree is more than four levels deep (a 16 KiB node
           # holds 493 pointers; a fifth level needs at least 2 * 123^3 leaves, 57 GiB, even with every node a quarter
           # full, and 32 GiB is two million blocks)
           "btrfs_nodesize": CRUD.NODE, "btrfs_metadata": ["dup"], "btrfs_data": ["single"],
           "btrfs_metadata_at_most": 32 << 30}
PINS = {"rustc": "rustc 1.99.1 (58cf8f9c3 2026-10-13)", "cargo": "cargo 1.99.1 (5f94df478 2026-08-27)", "python": "3.12."}
A2 = os.path.join(ROOT, "acceptance", "a2")
A2_RUNS, A2_BUDGET_S = 21, 2.0
D671_FIXTURE = "conformance/programs/exec_f2_numeric_text.ft"
D671_SHA256 = "49b8cd327e7998319773df013ab2c5f46a7f3a49b7ced8159c681d91c4762906"
CHECK_JSON = os.path.join(ROOT, "conformance", "generated", "check.json")

# The apparatus: every file whose change would change what is measured or how. The final pre-registration records
# their digest, and a run on another apparatus is not admissible.
APPARATUS = [
    "benchmarks/v1_quiet.py", "benchmarks/crud/crud_bench.py", "benchmarks/crud/Cargo.toml", "benchmarks/crud/Cargo.lock",
    "benchmarks/crud/reference/Cargo.toml", "benchmarks/crud/reference/src/*.rs", "benchmarks/crud/load/Cargo.toml",
    "benchmarks/crud/load/src/*.rs", "benchmarks/crud/load/src/bin/*.rs", "benchmarks/crud/fortis/project.yaml",
    "benchmarks/crud/fortis/src/*.ft",
    "benchmarks/crud/php/*.php", "benchmarks/crud/ruby/*.rb",
    # the host the CRUD service runs on, and the crate versions the Rust reference must share with it
    "compiler/crates/fortis-runtime/Cargo.toml", "compiler/crates/fortis-runtime/src/server.rs",
    "compiler/crates/fortis-runtime/src/data.rs", "compiler/crates/fortis-runtime/src/records.rs",
    "compiler/crates/fortis-runtime/src/metrics.rs", "compiler/crates/fortis-runtime/src/boundary.rs",
    "compiler/crates/fortis-runtime/src/dispatch.rs", "compiler/crates/fortis-runtime/src/lifecycle.rs",
    "compiler/crates/fortis-runtime/src/request_limits.rs", "compiler/crates/fortis-runtime/src/tracing.rs",
    "compiler/crates/fortis-native/src/http.rs", "compiler/crates/fortis-vm/src/http.rs", "compiler/Cargo.lock",
    "compiler/crates/fortis-runtime/src/relay.rs", "compiler/crates/fortis-di/src/models.rs",
    "compiler/crates/fortisc/src/build.rs",
    "benchmarks/fmt_bench.py", "benchmarks/check_bench.py", "benchmarks/check_workload.py", "benchmarks/run.py",
    "benchmarks/fortis/*.ft", "benchmarks/rust/*.rs", "benchmarks/baseline/*",
    "compiler/crates/fortis-fmt/examples/edit_bench.rs", "conformance/tools/genparser_check.py", D671_FIXTURE,
    "acceptance/a2/project.yaml", "acceptance/a2/src/*.ft", "acceptance/a2/data/*", "acceptance/a2/expected/run.out",
]

# What R9 lists without measuring it here, with the reason.
LISTED = [
    ("SP-12b", "its apparatus check (step 9), decision and closing review are run by the integrator from SP-12b's "
               "frozen worktree, under SP-12b's own pre-registration; this runner does not reach that worktree"),
    ("D-543", "`Map.remove` and `Set.remove` cost O(n) in all the entries on the VM alone; amortised O(1) on the interpreter and native; LR 6.7 states the cost"),
    ("D-546", "`SortedSet.add` and `SortedSet.remove` cost O(n) moves; LR 6.7 states the cost"),
    ("D-1562", "the interpreter can deliver a request timeout late while Fortis CPU work holds the GIL; "
               "conformance/tools/request_policy_check.py reports the elapsed times, and the interpreter's timing is "
               "not a v1.0 budget"),
    ("NFR-02, -03, -05, -12, -17", "owned by kit units (DEL-90s, DEL-55s, DEL-95s), not by a G0-G3 unit; they stay "
                                   "with those units"),
    ("NFR-10, the worker half", "jobs arrive in v1.3; the API half is nfr10"),
]


# ---- the pre-registration and the apparatus ------------------------------------------------------------------------

def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def write_json(path, value):
    """Writes `value` whole or not at all: to a temporary file beside `path`, then renamed over it."""
    tmp = f"{path}.{os.getpid()}.tmp"
    with open(tmp, "w", encoding="utf-8", newline="") as f:
        json.dump(value, f, indent=1)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def manifest(root=ROOT, patterns=APPARATUS):
    """[(path, sha256)] of the apparatus's files in path order, and the digest of that list."""
    files = sorted({os.path.relpath(p, root) for pat in patterns for p in glob.glob(os.path.join(root, pat))
                    if os.path.isfile(p)})
    rows = [(f, sha256_file(os.path.join(root, f))) for f in files]
    digest = hashlib.sha256("".join(f"{h}  {f}\n" for f, h in rows).encode()).hexdigest()
    return rows, digest


def preregistration(path=PREREGISTRATION):
    """{'present', 'status' ('draft' or 'final'), 'apparatus_sha256'} from the pre-registration's header lines
    `Status: FINAL` (anything else is a draft) and `Apparatus manifest sha256: `HEX``."""
    if not os.path.exists(path):
        return {"present": False, "status": None, "apparatus_sha256": None}
    with open(path, encoding="utf-8") as f:
        text = f.read()
    status = re.search(r"^Status: (\w+)", text, re.M)
    digest = re.search(r"^Apparatus manifest sha256: `([0-9a-f]{64})`", text, re.M)
    return {"present": True, "status": "final" if status and status.group(1) == "FINAL" else "draft",
            "apparatus_sha256": digest.group(1) if digest else None}


def machine_reasons(cond):
    """Why the machine, its settings or the toolchains are not the ones the pre-registration fixes."""
    reasons = []
    if MACHINE["cpu"] not in (cond.get("cpu") or "").upper():
        reasons.append(f"the CPU is {cond.get('cpu')!r}, not the pre-registered {MACHINE['cpu']}")
    if cond.get("logical_cpus") != MACHINE["logical_cpus"]:
        reasons.append(f"{cond.get('logical_cpus')} logical CPUs, not {MACHINE['logical_cpus']}")
    if cond.get("governors") != [MACHINE["governor"]]:
        reasons.append(f"the CPU governors are {cond.get('governors')}, not {MACHINE['governor']} on every CPU")
    if cond.get("boost") != MACHINE["boost"]:
        reasons.append(f"boost is {cond.get('boost')!r}, not on")
    if cond.get("smt") != MACHINE["smt"]:
        reasons.append(f"SMT is {cond.get('smt')!r}, not on")
    if not (cond.get("kernel") or "").startswith(MACHINE["kernel_prefix"]) or cond.get("arch") != MACHINE["arch"]:
        reasons.append(f"the kernel is {cond.get('kernel')!r} on {cond.get('arch')!r}, not Linux {MACHINE['kernel_prefix']}x on {MACHINE['arch']}")
    fs = cond.get("work_filesystem") or {}
    if fs.get("type") != MACHINE["filesystem"]:
        reasons.append(f"the work directory is on {fs.get('type')}, not {MACHINE['filesystem']}")
    options = (fs.get("options") or "").split(",")
    if any(o not in options for o in MACHINE["fs_options"]) or not (fs.get("device") or "").startswith(MACHINE["device_prefix"]):
        reasons.append(f"the work file system is {fs.get('device')} with {fs.get('options')!r}, not an NVMe device "
                       f"with {', '.join(MACHINE['fs_options'])}")
    attributes = (cond.get("work_attributes") or "").split()
    if not attributes or "C" in attributes[0]:
        reasons.append(f"the work directory's attributes are {cond.get('work_attributes')!r}: copy-on-write must be on")
    tree = cond.get("work_btrfs") or {}
    commit = [o for o in options if o.startswith("commit=")]
    if tree.get("nodesize") != MACHINE["btrfs_nodesize"] or tree.get("metadata") != MACHINE["btrfs_metadata"] \
            or tree.get("data") != MACHINE["btrfs_data"] or not finite(tree.get("metadata_bytes_used")) \
            or tree["metadata_bytes_used"] > MACHINE["btrfs_metadata_at_most"] or commit not in ([], [f"commit={CRUD.COMMIT_INTERVAL_S}"]):
        reasons.append(f"the work file system is btrfs with {tree!r} and {commit or 'the default commit interval'}, not "
                       f"{MACHINE['btrfs_nodesize']}-byte nodes, metadata {MACHINE['btrfs_metadata']}, data {MACHINE['btrfs_data']}, "
                       f"at most {MACHINE['btrfs_metadata_at_most'] >> 30} GiB of metadata and a {CRUD.COMMIT_INTERVAL_S} s "
                       f"commit interval, which the disk's operational allowance and writeback tolerance assume")
    gib = int((cond.get("memory_total") or "0 kB").split()[0]) / 1024 / 1024
    if gib < MACHINE["memory_gib_at_least"]:
        reasons.append(f"{gib:.0f} GiB of memory, under {MACHINE['memory_gib_at_least']}")
    tools = cond.get("toolchains") or {}
    for tool in ("rustc", "cargo"):
        if tools.get(tool) is None or not tools[tool].startswith(PINS[tool]):
            reasons.append(f"{tool} is {tools.get(tool)!r}, not the pinned {PINS[tool]}")
    if not (tools.get("python") or "").startswith(PINS["python"]):
        reasons.append(f"Python is {tools.get('python')}, not {PINS['python']}x")
    if not (cond.get("build") or {}).get("fortisc_built"):
        reasons.append("fortisc was not built from this checkout by this attempt")
    return reasons


def finite(v):
    """Whether `v` is a finite number, never a boolean or a missing value."""
    return isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v)


# What a CRUD step's report must say about its timed units before the step can be admitted: missing evidence is a
# reason, never a pass.
MACHINE_EVIDENCE = ("other_cpus_max", "other_cpus_server_set_max", "other_cpus_load_set_max", "idle_io_bytes_per_s_max",
                    "unit_foreign_io_bytes_per_s_max", "unit_excess_io_bytes_per_s_max",
                    "unit_over_bound_io_bytes_per_s_max", "storage_unjudged", "unsettled_units", "invalid_observations")


def step_reasons(name, res):
    """Why one step is not the v1.0 judgement: it did not complete; the load average before it; other processes' CPU
    use during it; and, for a CRUD step, during each timed unit (over every CPU, on each of the two CPU sets), the
    work disk's traffic that was not the apparatus's (in the idle window before each unit and after the last, and in
    each unit beyond what its own processes account for and the writeback tolerance (X-1272), beyond its envelope and
    beyond its operational allowance), a window or unit whose disk or own counters could not be read, a unit whose
    machine counters could not be read or went backwards, the CPU sets, the work disk's identity, and the settling. A
    figure the step does not record is a reason: missing evidence never passes."""
    reasons = []
    if not res.get("ran"):
        reasons.append(f"{name} did not complete")
    load = (res.get("before") or {}).get("load")
    if not isinstance(load, list) or not load or not finite(load[0]):
        reasons.append(f"no one-minute load average was recorded before {name}")
    elif load[0] > QUIET_LOAD:
        reasons.append(f"the one-minute load average was {load[0]:.2f} before {name}, over {QUIET_LOAD}")
    other = (res.get("used") or {}).get("other_cpus")
    if not finite(other):
        reasons.append(f"no record of other processes' CPU use during {name}")
    elif other > QUIET_CPUS:
        reasons.append(f"other processes kept {other:.2f} CPUs busy during {name}, over {QUIET_CPUS}")
    if name not in CRUD_STEPS:
        return reasons
    report = res.get("result") if isinstance(res.get("result"), dict) else {}
    machine = report.get("machine") if isinstance(report.get("machine"), dict) else {}
    missing = [k for k in MACHINE_EVIDENCE if not finite(machine.get(k))]
    if missing:
        reasons.append(f"{name} has no record of {', '.join(missing)} for its timed units")
    if finite(machine.get("other_cpus_max")) and machine["other_cpus_max"] > QUIET_CPUS:
        reasons.append(f"other processes kept {machine['other_cpus_max']:.2f} CPUs busy during a timed unit of {name}")
    for key, where in (("other_cpus_server_set_max", "the server's"), ("other_cpus_load_set_max", "the load generator's")):
        if finite(machine.get(key)) and machine[key] > QUIET_SET_CPUS:
            reasons.append(f"other processes kept {machine[key]:.2f} CPUs of {where} set busy during a timed unit of {name}, "
                           f"over {QUIET_SET_CPUS}")
    if finite(machine.get("idle_io_bytes_per_s_max")) and machine["idle_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"the work disk moved {machine['idle_io_bytes_per_s_max']} bytes a second of storage traffic in an idle "
                       f"window of {name}, while the apparatus did nothing, over {QUIET_IO_BPS}")
    if finite(machine.get("unit_foreign_io_bytes_per_s_max")) and machine["unit_foreign_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"the work disk moved {machine['unit_foreign_io_bytes_per_s_max']} bytes a second in a timed unit of "
                       f"{name} that no process of the apparatus accounts for, beyond the writeback tolerance, over {QUIET_IO_BPS}")
    if finite(machine.get("unit_excess_io_bytes_per_s_max")) and machine["unit_excess_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"the work disk moved {machine['unit_excess_io_bytes_per_s_max']} bytes a second of storage traffic beyond "
                       f"a timed unit's envelope in {name}, over {QUIET_IO_BPS}")
    if finite(machine.get("unit_over_bound_io_bytes_per_s_max")) and machine["unit_over_bound_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"the work disk moved {machine['unit_over_bound_io_bytes_per_s_max']} bytes a second of storage traffic "
                       f"beyond a timed unit's operational allowance in {name}, over {QUIET_IO_BPS}")
    if finite(machine.get("storage_unjudged")) and machine["storage_unjudged"]:
        reasons.append(f"the work disk's traffic could not be judged for {machine['storage_unjudged']} windows or units of {name}")
    if finite(machine.get("unsettled_units")) and machine["unsettled_units"]:
        reasons.append(f"{machine['unsettled_units']} units of {name} started before the dirty pages were written back")
    if finite(machine.get("invalid_observations")) and machine["invalid_observations"]:
        reasons.append(f"the machine's counters could not be read, or went backwards, in {machine['invalid_observations']} "
                       f"units of {name}")
    disk = report.get("work_disk") if isinstance(report.get("work_disk"), dict) else {}
    if not disk.get("disk"):
        reasons.append(f"{name} has no record of its work disk's identity: {disk.get('why')}")
    cpus = report.get("cpus")
    if not isinstance(cpus, dict):
        reasons.append(f"{name} has no record of its CPU sets")
    elif not cpus.get("disjoint") or cpus.get("server") != MACHINE["server_cpus"] or cpus.get("load") != MACHINE["load_cpus"]:
        reasons.append(f"the server's CPUs {cpus.get('server')} and the load generator's {cpus.get('load')} in {name} are not "
                       f"the registered, disjoint sets")
    return reasons


def calibration_records(criterion, digest, directory):
    """[(path, record)] of the calibrations of a CRUD criterion in `directory` made with this apparatus digest, in the
    order they were made (their names hold the time). A record that cannot be read is skipped."""
    out = []
    for path in sorted(glob.glob(os.path.join(directory, f"{criterion}-*.json"))):
        try:
            c = read_json(path)
        except (OSError, ValueError):
            continue
        if isinstance(c, dict) and c.get("apparatus_sha256") == digest:
            out.append((path, c))
    return out


def fit_calibration(criterion, digest, directory=CALIBRATIONS):
    """(path, reasons): the first calibration of a CRUD criterion, made with this apparatus digest, on the registered
    machine, quiet as a step must be (`step_reasons`), whose report `crud_bench.calibration_reasons` finds fit; or
    (None, why none is). The first fit one is the one: a later calibration can never replace its frozen disk envelope,
    as a later attempt can never replace a judged step."""
    found = []
    for path, c in calibration_records(criterion, digest, directory):
        why = (machine_reasons(c.get("conditions") or {}) + step_reasons(criterion, dict(c.get("step") or {}, result=c.get("report") or {}))
               + CRUD.calibration_reasons(c.get("report") or {}))
        if not why:
            return path, []
        found.append(f"{os.path.basename(path)}: {'; '.join(why[:4])}")
    if not found:
        return None, [f"no calibration of {criterion} was made with this apparatus (benchmarks/v1_quiet.py --calibrate)"]
    return None, [f"no calibration of {criterion} with this apparatus is fit: {found[-1]}"]


def calibration_reasons(criterion, digest, directory=CALIBRATIONS, used=None):
    """Why no calibration of a CRUD criterion admits its step: there is no fit one (`fit_calibration`), or the step's
    report (`used`, its `disk_envelope`) did not judge the work disk against that calibration's frozen envelope (B3 of
    Codex's fourth review). `used` None checks the calibration alone. Empty when one admits it."""
    path, reasons = fit_calibration(criterion, digest, directory)
    if reasons or used is None:
        return reasons
    if not isinstance(used, dict) or not used.get("bytes_per") or used.get("sha256") != sha256_file(path):
        return [f"{criterion}'s work disk was not judged against the first fit calibration's envelope "
                f"({os.path.basename(path)}): {(used or {}).get('why') or (used or {}).get('calibration')}"]
    return []


CRUD_STEPS = ("nfr08", "nfr10")


def envelope_used(res):
    """The disk envelope a CRUD step's report says its units were judged against (`disk_envelope`), or {} when it says
    none: a reason, never a pass."""
    report = res.get("result") if isinstance(res.get("result"), dict) else {}
    return report.get("disk_envelope") if isinstance(report.get("disk_envelope"), dict) else {}


def calibration_for(ctx, criterion):
    """The calibration record a CRUD step's work disk is judged against: for a step that may be admitted, the first
    fit one of this digest (`fit_calibration`); for a smoke run, which judges nothing, the latest smoke calibration of
    this digest (`--calibrate --smoke`), fit or not. None when there is none, and then the disk is not judged."""
    if ctx["smoke"]:
        found = calibration_records(criterion, ctx["digest"], SMOKE_CALIBRATIONS)
        return found[-1][0] if found else None
    return fit_calibration(criterion, ctx["digest"], ctx.get("calibrations", CALIBRATIONS))[0]


def attempt_reasons(smoke, prereg, digest, clean, cond, canonical=True):
    """Why nothing an attempt measures is the v1.0 judgement, whatever its steps."""
    reasons = []
    if smoke:
        reasons.append("a smoke run proves the apparatus and judges nothing")
    if not canonical:
        reasons.append("written outside the canonical registry of attempts (a smoke run or --out): a diagnostic")
    if not prereg["present"]:
        reasons.append("the pre-registration is not in this checkout (a maintainers' planning file)")
    elif prereg["status"] != "final":
        reasons.append("the pre-registration is a draft")
    elif prereg["apparatus_sha256"] != digest:
        reasons.append(f"the apparatus's digest {digest} is not the pre-registered {prereg['apparatus_sha256']}")
    if not clean:
        reasons.append("the working tree has changes the commit does not hold")
    return reasons + machine_reasons(cond)


def admissibility(smoke, prereg, digest, clean, cond, steps, canonical=True, calibrations=CALIBRATIONS):
    """(admissible, reasons, {step: reasons}): why an attempt, and each of its steps, is not the v1.0 judgement. A
    step is admissible when the attempt's reasons and its own are both empty."""
    reasons = attempt_reasons(smoke, prereg, digest, clean, cond, canonical)
    per_step = {name: step_reasons(name, res) + (calibration_reasons(name, digest, calibrations, envelope_used(res))
                                                 if name in CRUD_STEPS else [])
                for name, res in steps.items()}
    every = reasons + [r for rs in per_step.values() for r in rs]
    return not every, every, per_step


def judgement(attempts, digest):
    """Each step's judgement: the verdicts of the first attempt, made with the apparatus whose digest is `digest`, in
    which the step was admissible. `attempts` is [(number, summary)] in order; an attempt made with another digest
    (before a revision) judges nothing."""
    out = {}
    for number, summary in attempts:
        if summary.get("apparatus_sha256") != digest:
            continue
        for name, step in (summary.get("steps") or {}).items():
            if name not in out and step.get("admissible") and step.get("apparatus_sha256", digest) == digest:
                out[name] = {"attempt": number, "verdicts": step.get("verdicts"), "reason": summary.get("reason"),
                             "apparatus_sha256": digest}
    return out


def refresh_judgement(base, digest):
    """Rewrites `base`/judgement.json from every attempt's summary there."""
    attempts = []
    for d in sorted(os.listdir(base)) if os.path.isdir(base) else []:
        m = re.match(r"^attempt-(\d+)$", d)
        summary = read_json(os.path.join(base, d, "summary.json")) if m else None
        if summary:
            attempts.append((int(m.group(1)), summary))
    attempts.sort(key=lambda a: a[0])
    write_json(os.path.join(base, "judgement.json"), {"apparatus_sha256": digest, "steps": judgement(attempts, digest)})


def next_attempt(base):
    """The next attempt's number and directory under `base`: one more than the highest there."""
    numbers = [int(m.group(1)) for d in (os.listdir(base) if os.path.isdir(base) else [])
               for m in [re.match(r"^attempt-(\d+)$", d)] if m]
    n = max(numbers, default=0) + 1
    return n, os.path.join(base, f"attempt-{n:02d}")


# ---- the conditions ------------------------------------------------------------------------------------------------

def read(path, default=None):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    except OSError:
        return default


def output(cmd, timeout=60, env=None):
    try:
        p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=timeout, env=env, encoding="utf-8")
        return (p.stdout or p.stderr).strip() if p.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def load_average():
    text = read("/proc/loadavg")
    return [float(x) for x in text.split()[:3]] if text else list(os.getloadavg())


def snapshot():
    """The machine's state now: load, the busiest processes, temperatures, memory available."""
    temps = {}
    for zone in sorted(glob.glob("/sys/class/thermal/thermal_zone*")):
        t = read(os.path.join(zone, "temp"))
        if t and t.lstrip("-").isdigit():
            temps[read(os.path.join(zone, "type"), os.path.basename(zone))] = int(t) / 1000
    busiest = output(["ps", "-eo", "pcpu,pid,comm", "--sort=-pcpu", "--no-headers"])
    meminfo = dict(line.split(":", 1) for line in (read("/proc/meminfo") or "").splitlines() if ":" in line)
    return {"time": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"), "load": load_average(),
            "busiest": (busiest or "").splitlines()[:8], "temperatures_c": temps,
            "memory_available": meminfo.get("MemAvailable", "").strip()}


def filesystem_of(path):
    """The mount point, device, file-system type and mount options that hold `path` (the longest matching mount):
    the options say whether it compresses (btrfs `compress=`), and every implementation's files share them."""
    best = ("", "?", "?", "")
    for line in (read("/proc/mounts") or "").splitlines():
        parts = line.split()
        if len(parts) >= 4 and os.path.abspath(path).startswith(parts[1]) and len(parts[1]) > len(best[0]):
            best = (parts[1], parts[0], parts[2], parts[3])
    return {"mount": best[0], "device": best[1], "type": best[2], "options": best[3]}


def btrfs_of(path, sys_fs="/sys/fs/btrfs"):
    """The btrfs file system that holds `path`, from /sys/fs/btrfs (readable without root): its tree block size, how
    its metadata and data are kept (DUP, single), and its metadata's size, which the work disk's operational allowance
    (X-1271) and writeback tolerance (X-1272) assume. {} when it cannot be found."""
    part = CRUD.device_of(path)
    for devices in sorted(glob.glob(os.path.join(sys_fs, "*", "devices"))):
        if not part or not os.path.exists(os.path.join(devices, part)):
            continue
        base = os.path.dirname(devices)

        def integer(*p):
            text = read(os.path.join(base, *p))
            return int(text) if text and text.isdigit() else None

        def kept_as(kind):
            return sorted(os.path.basename(p) for p in glob.glob(os.path.join(base, "allocation", kind, "*"))
                          if os.path.isdir(p))
        return {"uuid": os.path.basename(base), "nodesize": integer("nodesize"), "metadata": kept_as("metadata"),
                "data": kept_as("data"), "metadata_bytes_used": integer("allocation", "metadata", "bytes_used")}
    return {}


def cpu_counters():
    """(wall, /proc/stat's CPU rows (`crud_bench.cpu_lines`: a malformed row None, a missing one absent), and this
    process's and its waited children's user and system CPU seconds): raw cumulative counters, which `other_cpus`
    checks before it subtracts."""
    lines = CRUD.cpu_lines(read("/proc/stat") or "")
    own, kids = CRUD.own_cpu()                     # None where the host has no getrusage (D-2211)
    return (time.monotonic(), lines, None if own is None else own + kids)


def other_cpus(before, after):
    """How many CPUs processes other than this one and its children kept busy, on average, between two counters. None
    (with `invalid`) when a reading is unknown, when any raw cumulative counter it is made from went backwards (the
    machine's `cpu` row, any CPU's row, or this process's or its children's times: Codex's fifth review, B2), or when no
    time passed: never zero. Separately, a residual below zero from counters that rose is clamped, and kept in
    `clamped_s` (D-1869)."""
    wall = after[0] - before[0]
    rises, regressed = CRUD.cpu_rises(before[1], after[1])
    busy, ours = CRUD.machine_busy(rises), CRUD.rise(before[2], after[2])
    out = {"wall_s": round(wall, 1), "ours_cpu_s": None if ours is None else round(ours, 1)}
    if busy is None or ours is None or wall <= 0:
        why = ("no time passed" if wall <= 0 else
               f"a raw CPU counter went backwards ({', '.join(regressed) or 'this process or its children'})"
               if regressed or (ours is None and before[2] is not None and after[2] is not None) else
               "/proc/stat's CPU rows could not be read")
        return dict(out, other_cpus=None, invalid=why, regressed=regressed)
    residual = busy - ours
    out["other_cpus"] = round(max(0.0, residual) / wall, 3)
    if residual < 0:
        out["clamped_s"] = round(residual, 3)
    return out


def settle(limit_s=SETTLE_S):
    """Waits, at most `limit_s`, until the one-minute load average is at most QUIET_LOAD; returns what it saw."""
    started = time.monotonic()
    while load_average()[0] > QUIET_LOAD and time.monotonic() - started < limit_s:
        time.sleep(5)
    return {"waited_s": round(time.monotonic() - started, 1), "load": load_average()[0]}


def build(out, log):
    """Every binary the attempt measures, before anything is measured and before any settling (`crud_bench.py build`,
    under its declared build environment): fortisc from this checkout, the CRUD apparatus's Rust half, the native
    service and the Rust reference, with their sha256 in `out`/tools.json, which the CRUD steps then use."""
    tools_path = os.path.join(out, "tools.json")
    code = run_logged(python("benchmarks/crud/crud_bench.py", "build", "--json", tools_path), log, 4 * 3600)
    tools = read_json(tools_path) or {}
    fortisc = tools.get("fortisc") or {}
    return {"tools": os.path.relpath(tools_path, ROOT), "exit": code, "error": tools.get("error"),
            "fortisc_built": code == 0 and bool(fortisc.get("built")), "fortisc_sha256": fortisc.get("sha256"),
            "sha256": {n: (tools.get(n) or {}).get("sha256") for n in CRUD.MEASURED}}


def conditions():
    # the work file system is the one under the CRUD units' directory, which the preregistration's dedicated set-up
    # mounts on a disk of its own (X-1272); without it, it is the checkout's
    os.makedirs(CRUD.WORK, exist_ok=True)
    cpus = sorted(glob.glob("/sys/devices/system/cpu/cpu[0-9]*"))
    governors = sorted({read(os.path.join(c, "cpufreq", "scaling_governor"), "?") for c in cpus})
    model = next((l.split(":", 1)[1].strip() for l in (read("/proc/cpuinfo") or "").splitlines()
                  if l.startswith("model name")), platform.processor())
    meminfo = dict(line.split(":", 1) for line in (read("/proc/meminfo") or "").splitlines() if ":" in line)
    status = output(["git", "status", "--porcelain", "--untracked-files=no"])
    return {
        "commit": output(["git", "rev-parse", "HEAD"]), "clean": status == "",
        "environment_otel": sorted(k for k in os.environ if k.startswith("OTEL_")),
        "changed": (status or "").splitlines()[:50],
        "kernel": platform.release(), "arch": platform.machine(), "system": platform.platform(), "cpu": model,
        "logical_cpus": os.cpu_count(),
        "governors": governors, "boost": read("/sys/devices/system/cpu/cpufreq/boost"),
        "smt": read("/sys/devices/system/cpu/smt/control"), "memory_total": meminfo.get("MemTotal", "").strip(),
        "swap_total": meminfo.get("SwapTotal", "").strip(), "work_filesystem": filesystem_of(CRUD.WORK),
        # the work directory's file attributes: `C` would mean copy-on-write off, `c` compression forced
        "work_attributes": output(["lsattr", "-d", os.path.relpath(CRUD.WORK, ROOT)]),
        # what the disk's operational allowance and writeback tolerance assume of the file system (MACHINE's btrfs_*)
        "work_btrfs": btrfs_of(CRUD.WORK),
        # which disk that is, and what else is on it (X-1272)
        "work_disk": CRUD.disk_identity(CRUD.WORK),
        "tcp_tw_reuse": read("/proc/sys/net/ipv4/tcp_tw_reuse"),
        "ip_local_port_range": read("/proc/sys/net/ipv4/ip_local_port_range"),
        # the toolchains the builds use: found on the build environment's PATH
        "toolchains": {"python": platform.python_version(), "rustc": output(["rustc", "--version"], env=CRUD.build_env()),
                       "cargo": output(["cargo", "--version"], env=CRUD.build_env()),
                       "fortisc": os.path.relpath(FORTISC, ROOT) if os.path.exists(FORTISC) else None,
                       "fortisc_sha256": sha256_file(FORTISC) if os.path.exists(FORTISC) else None,
                       "php": output(["php", "--version"]), "ruby": output(["ruby", "--version"])},
        "uptime_s": float((read("/proc/uptime") or "0").split()[0]),
    }


# ---- the steps -----------------------------------------------------------------------------------------------------

def python(script, *args):
    return [sys.executable, "-I", os.path.join(ROOT, script), *args]


def step_env(**extra):
    """The whole environment of a step's tools: the CRUD apparatus's declared build environment (nothing inherited:
    no RUSTFLAGS, CARGO_ENCODED_RUSTFLAGS, CFLAGS or SQLite build variables of the caller's), with this Python's
    directory first on PATH, tracing off, and the step's own variables."""
    env = CRUD.build_env(OTEL_SDK_DISABLED="true", **extra)
    env["PATH"] = os.path.dirname(sys.executable) + ":" + env["PATH"]
    return env


def run_logged(cmd, log, timeout, env=None, cwd=ROOT):
    """Runs `cmd` under its deadline, in `step_env` with `env`, appending its output to the step's log; returns its
    exit status (124 when the deadline passed)."""
    started = time.monotonic()
    with open(log, "a", encoding="utf-8", newline="") as f:
        home = os.environ.get("HOME") or "\0"
        f.write(f"$ {' '.join(os.path.relpath(c, ROOT) if os.path.isabs(c) and c.startswith(ROOT) else c.replace(home, '~') for c in cmd)}\n")
        f.flush()
        try:
            p = subprocess.run(cmd, cwd=cwd, stdout=f, stderr=subprocess.STDOUT, timeout=timeout, env=step_env(**(env or {})))
            code = p.returncode
        except subprocess.TimeoutExpired:
            code = 124
        f.write(f"exit {code} after {time.monotonic() - started:.1f} s\n")
    return code


def read_json(path):
    if not os.path.exists(path):
        return None
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def fresh_json(path, since):
    """The JSON a tool wrote at `path` during this step, or None."""
    if os.path.exists(path) and os.path.getmtime(path) >= since:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    return None


def judged(ctx, met):
    """A budget's verdict, which a smoke run never gives."""
    return "smoke run: not judged" if ctx["smoke"] else ("met" if met else "not met")


def step_nfr01(ctx, log):
    since = time.time()
    code = run_logged(python("benchmarks/fmt_bench.py", "--json"), log, 3600)
    res = fresh_json(os.path.join(ROOT, "build", "bench", "fmt-results.json"), since)
    if res is None:
        return {"ran": False, "exit": code}
    p = res["pooled"]
    return {"ran": True, "exit": code, "result": res,
            "verdicts": [f"PROG-NFR-01 (D-4): pooled p95 {p['p95_ms']:.3f} ms against 10 ms: {judged(ctx, res['met'])}"]}


def step_nfr04(ctx, log):
    since = time.time()
    code = run_logged(python("benchmarks/check_bench.py", "--runs", "1" if ctx["smoke"] else "7", "--json"), log, 7200)
    res = fresh_json(os.path.join(ROOT, "build", "bench", "check-results.json"), since)
    if res is None or len(res.get("rows", [])) != 2:
        return {"ran": False, "exit": code, "result": res}
    return {"ran": True, "exit": code, "result": res,
            "verdicts": [f"PROG-NFR-04: {r['workload']} median {r['median_s']} s against {r['budget_s']} s: "
                         f"{judged(ctx, r['met'])}" for r in res["rows"]]}


def vm_stdout(text):
    """The program's own output from `fortisc vm`'s report: the `observed:` line's parts, less its failures."""
    obs = next((l[len("observed: "):] for l in text.splitlines() if l.startswith("observed: ")), "")
    return "".join(x + "\n" for x in (obs.split("|") if obs else []) if not x.startswith("fail:"))


def p95(values):
    s = sorted(values)
    return s[max(1, -(-95 * len(s) // 100)) - 1] if s else None


def a2_starts(runs, log):
    """A2 on the VM, `runs` times: each run on a fresh copy of its data, timed from the process's start to its exit,
    and checked against its expected output."""
    with open(os.path.join(A2, "spec.json"), encoding="utf-8") as f:
        spec = json.load(f)
    with open(os.path.join(A2, spec["expected_stdout"]), encoding="utf-8") as f:
        expected = f.read()
    times, problems = [], []
    work = os.path.join(ROOT, "build", "bench", "a2-start")
    os.makedirs(work, exist_ok=True)
    for i in range(runs):
        root = tempfile.mkdtemp(prefix=f"run-{i}-", dir=work)
        shutil.copytree(os.path.join(A2, spec["data"]), root, dirs_exist_ok=True)
        env = step_env(FORTIS_DEV_ROOT=root, **spec.get("env", {}))
        started = time.monotonic()
        try:
            p = subprocess.run([FORTISC, "vm", A2], cwd=ROOT, capture_output=True, text=True, timeout=600, env=env, encoding="utf-8")
        except subprocess.TimeoutExpired:
            problems.append(f"run {i}: passed its 600 s deadline")
            break
        took = time.monotonic() - started
        shutil.rmtree(root, ignore_errors=True)
        if p.returncode != 0 or vm_stdout(p.stdout) != expected:
            problems.append(f"run {i}: exit {p.returncode}, output {'as expected' if vm_stdout(p.stdout) == expected else 'differs'}")
            with open(log, "a", encoding="utf-8", newline="") as f:
                f.write(p.stdout[-2000:] + p.stderr[-2000:])
            break
        times.append(took)
    return times, problems


def step_nfr06(ctx, log):
    runs = 2 if ctx["smoke"] else A2_RUNS
    a2, problems = a2_starts(runs, log) if os.path.exists(FORTISC) else ([], ["fortisc is not built"])
    out = os.path.join(ctx["work"], "nfr06-b.json")
    code = run_logged(python("benchmarks/crud/crud_bench.py", "start", "--json", out, *(["--smoke"] if ctx["smoke"] else [])), log, 3600)
    b = read_json(out)
    verdicts = []
    if a2:
        verdict = judged(ctx, p95(a2) <= A2_BUDGET_S)
        verdicts.append(f"PROG-NFR-06 (A2 CLI on the VM): median {statistics.median(a2):.3f} s, p95 {p95(a2):.3f} s, "
                        f"max {max(a2):.3f} s over {len(a2)} runs against {A2_BUDGET_S} s: {verdict}")
    if b and "median_s" in b:
        verdicts.append(f"PROG-NFR-06 (B API, the CRUD service on the VM): median {b['median_s']} s, p95 {b['p95_s']} s "
                        f"against {b['budget_s']} s: {b['verdict']}")
    ran = len(a2) == runs and not problems and code == 0 and b is not None and "median_s" in b
    return {"ran": ran, "exit": code, "result": {"a2": {"runs": runs, "seconds": [round(t, 4) for t in a2],
                                                        "problems": problems, "budget_s": A2_BUDGET_S}, "b": b},
            "verdicts": verdicts}


def crud_step(criterion):
    def step(ctx, log):
        out = os.path.join(ctx["work"], f"{criterion}.json")
        args = ["--json", out, "--tools", ctx["tools"]] + (["--smoke"] if ctx["smoke"] else [])
        calibration = calibration_for(ctx, criterion)
        if calibration:
            args += ["--calibration", calibration]
        for flag in ("php", "ruby"):
            if ctx.get(flag):
                args += [f"--{flag}", ctx[flag]]
        code = run_logged(python("benchmarks/crud/crud_bench.py", criterion, *args), log, 4 * 3600)
        res = read_json(out)
        if res is None:
            return {"ran": False, "exit": code}
        verdicts = []
        for c in res.get("comparisons", []):
            figures = "; ".join(f"{f['phase']} {f['figure']} end-to-end ratio {f['ratio']} ({f['ratio_ci95'][0]} to "
                                f"{f['ratio_ci95'][1]}){CRUD.adjusted_text(f.get('adjusted'))}, budget {f['direction']} "
                                f"{f['budget']}: {f['verdict']}" if "ratio" in f else
                                f"{f['phase']} {f['figure']}: {f['verdict']}" for f in c.get("figures", []))
            verdicts.append(f"{res['rule']}: {c['subject']} against {c['baseline']}: {c['verdict']}"
                            + (f" ({c.get('why')})" if c.get("why") else "") + (f": {figures}" if figures else ""))
        missing = sorted(res.get("not_run", {}))
        # a comparison not run (a baseline missing or failing) leaves the step incomplete
        complete = code == 0 and not res.get("error") and all(c["verdict"] != "not run" for c in res.get("comparisons", []))
        return {"ran": complete, "exit": code, "result": res, "verdicts": verdicts, "not_run": missing}
    return step


def step_nfr09(ctx, log):
    since = time.time()
    code = run_logged(python("benchmarks/run.py", "--runs", "1" if ctx["smoke"] else "31", "--json"), log, 4 * 3600)
    res = fresh_json(os.path.join(ROOT, "build", "bench", "results.json"), since)
    if res is None:
        return {"ran": False, "exit": code}
    return {"ran": code == 0, "exit": code, "result": res,
            "verdicts": [f"PROG-NFR-09: {r['benchmark']} ratio {r['ratio']} ({r['ratio_ci95'][0]} to {r['ratio_ci95'][1]}): "
                         f"{'smoke run: not judged' if ctx['smoke'] else r['verdict']}"
                         for r in res["rows"] if r["benchmark"] != "baseline"]}


def step_d671(ctx, log):
    saved = None
    if os.path.exists(CHECK_JSON):
        with open(CHECK_JSON, "rb") as f:
            saved = f.read()
    since = time.time()
    try:
        code = run_logged(python("conformance/tools/genparser_check.py"), log, 3600, env={"FORTIS_PARSER_TIMING": "1"})
        res = fresh_json(CHECK_JSON, since)
    finally:
        if saved is not None:
            with open(CHECK_JSON, "wb") as f:
                f.write(saved)
    if res is None or not res.get("timing"):
        return {"ran": False, "exit": code}
    fixture = sha256_file(os.path.join(ROOT, D671_FIXTURE))
    row = next((t for t in res["timing"] if t["sha256"] == fixture), None)
    slowest = max(res["timing"], key=lambda t: t["median_ms"])
    kept = {"timing_enforced": res.get("timing_enforced"), "budget_ms": res.get("timing_budget_ms"),
            "platform": res.get("platform"), "python": res.get("python"), "fixture": D671_FIXTURE,
            "fixture_sha256": fixture, "fixture_is_the_defects": fixture == D671_SHA256, "fixture_timing": row,
            "slowest": slowest, "over_budget": [t for t in res["timing"] if t["median_ms"] >= res.get("timing_budget_ms", 50)],
            "fixtures_timed": len(res["timing"])}
    budget = res.get("timing_budget_ms", 50)
    verdicts = []
    if row:
        verdicts.append(f"D-671: {D671_FIXTURE} warm median {row['median_ms']} ms (p95 {row['p95_ms']} ms) against {budget} ms: "
                        f"{judged(ctx, row['median_ms'] < budget)}")
    verdicts.append(f"the generated parser: {len(kept['over_budget'])} of {len(res['timing'])} fixtures at or over {budget} ms")
    # genparser_check exits 1 when a timed fixture is over the budget: a result, not a failure of the apparatus
    agreement = all(a["agree"] for a in res.get("agreement", []))
    return {"ran": row is not None and agreement, "exit": code, "result": kept, "verdicts": verdicts}


STEPS = [
    ("nfr01", "PROG-NFR-01 and D-4: warm parse and format of 1k lines", step_nfr01),
    ("nfr04", "PROG-NFR-04: clean frontend checks of 50k and 500k lines", step_nfr04),
    ("nfr06", "PROG-NFR-06: the VM applications' start (A2 CLI, B API)", step_nfr06),
    ("nfr08", "PROG-NFR-08: the VM CRUD service against PHP and Ruby", crud_step("nfr08")),
    ("nfr09", "PROG-NFR-09: generated kernels against reviewed Rust kernels", step_nfr09),
    ("nfr10", "PROG-NFR-10: the native API against the Rust reference", crud_step("nfr10")),
    ("d671", "D-671: the generated parser's per-fixture budget", step_d671),
]


def selected(only):
    """The steps `--only` names, in run order; every step when it names none."""
    names = [s for s in (only or "").split(",") if s]
    unknown = [n for n in names if n not in {s[0] for s in STEPS}]
    if unknown:
        raise SystemExit(f"unknown steps: {', '.join(unknown)}; the steps are {', '.join(s[0] for s in STEPS)}")
    return [s for s in STEPS if not names or s[0] in names]


def calibrate(argv):
    """`--calibrate`: the CRUD criteria's calibrations, which the pre-registration requires before it is final, which
    admit their steps (`calibration_reasons`), and whose units freeze the disk envelope a judged run is held to. Builds
    as an attempt does, then for each criterion waits for the machine to settle and runs `crud_bench.py calibrate`
    (CALIBRATION_ROUNDS full-size rounds) with those tools; each calibration is kept, never overwritten, in
    docs/delivery/evidence/v1.0-performance/calibration/<criterion>-<time>.json, with the apparatus digest, the
    conditions and the reasons it is not fit (none when it is). With `--smoke` it runs smoke calibrations, which prove
    the code, are never fit, and are kept apart (SMOKE_CALIBRATIONS) for smoke runs alone."""
    value = lambda flag: argv[argv.index(flag) + 1] if flag in argv else None  # noqa: E731
    smoke = "--smoke" in argv
    kept_in = SMOKE_CALIBRATIONS if smoke else CALIBRATIONS
    while True:     # a stamp no calibration has used, so that none is ever overwritten and their order is their time
        stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        out = os.path.join(ROOT, "build", "bench", "v1-calibration", stamp)
        if not os.path.exists(out) and not glob.glob(os.path.join(kept_in, f"*-{stamp}.json")):
            break
        time.sleep(1)
    os.makedirs(out)
    os.makedirs(kept_in, exist_ok=True)
    built = build(out, os.path.join(out, "build.log"))
    _, digest = manifest()
    cond = conditions()
    cond.update({"build": built, "apparatus_sha256": digest})
    fit = True
    for criterion in CRUD_STEPS:
        settled = settle(60 if smoke else SETTLE_S)
        before = snapshot()
        counters = cpu_counters()
        path = os.path.join(out, f"calibrate-{criterion}.json")
        args = ["calibrate", criterion, "--json", path, "--tools", built["tools"]] + (["--smoke"] if smoke else [])
        for flag in ("php", "ruby"):
            if value(f"--{flag}"):
                args += [f"--{flag}", value(f"--{flag}")]
        code = run_logged(python("benchmarks/crud/crud_bench.py", *args), os.path.join(out, f"calibrate-{criterion}.log"), 4 * 3600)
        report = read_json(path) or {}
        step = {"ran": code == 0 and not report.get("error"), "before": before, "used": other_cpus(counters, cpu_counters()),
                "settle": settled}
        reasons = machine_reasons(cond) + step_reasons(criterion, dict(step, result=report)) + CRUD.calibration_reasons(report)
        record = {"criterion": criterion, "apparatus_sha256": digest, "commit": cond["commit"], "clean": cond["clean"],
                  "smoke": smoke, "conditions": cond, "step": step, "exit": code, "reasons": reasons, "report": report}
        kept = os.path.join(kept_in, f"{criterion}-{stamp}.json")
        write_json(kept, record)
        fit = fit and not reasons
        print(f"{criterion}: calibration {'fit to measure' if not reasons else 'not fit: ' + '; '.join(reasons[:6])}; "
              f"kept in {os.path.relpath(kept, ROOT)}", flush=True)
    return 0 if fit else 1


def main(argv):
    if "--list" in argv:
        for name, title, _ in STEPS:
            print(f"{name:<6} {title}")
        for name, why in LISTED:
            print(f"listed, not measured here: {name}: {why}")
        return 0
    if "--manifest" in argv:
        rows, digest = manifest()
        for f, h in rows:
            print(f"{h}  {f}")
        print(f"Apparatus manifest sha256: `{digest}`")
        return 0
    if "--calibrate" in argv:
        return calibrate(argv)
    value = lambda flag: argv[argv.index(flag) + 1] if flag in argv else None  # noqa: E731
    smoke = "--smoke" in argv
    canonical = not smoke and not value("--out")
    base = os.path.abspath(value("--out") or (SMOKE_OUT if smoke else EVIDENCE))
    number, out = next_attempt(base)
    reason = value("--reason")
    if number > 1 and not reason:
        print(f"attempt {number}: give --reason (a failure of the apparatus or a noisy machine, never a result); the "
              f"earlier attempts are in {os.path.relpath(base, ROOT)}")
        return 2
    os.makedirs(out)
    reason = reason or "the first attempt"
    with open(os.path.join(out, "reason.txt"), "w", encoding="utf-8", newline="") as f:
        f.write(reason + "\n")
    steps = selected(value("--only"))
    print(f"v1.0 performance attempt {number}{' (smoke: proves the apparatus, judges nothing)' if smoke else ''}: {reason}", flush=True)
    built = build(out, os.path.join(out, "build.log"))
    rows, digest = manifest()
    prereg = preregistration()
    cond = conditions()
    cond.update({"attempt": number, "reason": reason, "smoke": smoke, "canonical": canonical, "steps": [s[0] for s in steps],
                 "apparatus_sha256": digest, "apparatus": [{"path": f, "sha256": h} for f, h in rows],
                 "preregistration": prereg, "build": built, "before": snapshot()})
    write_json(os.path.join(out, "conditions.json"), cond)
    print(f"commit {cond['commit']}, {'clean' if cond['clean'] else 'changed'} tree, governors {cond['governors']}, "
          f"load {cond['before']['load']}, fortisc {'built' if built['fortisc_built'] else 'NOT built'} by this attempt", flush=True)
    ctx = {"smoke": smoke, "work": out, "php": value("--php"), "ruby": value("--ruby"), "tools": built["tools"], "digest": digest}
    general = attempt_reasons(smoke, prereg, digest, cond["clean"], cond, canonical)
    summary = {"attempt": number, "reason": reason, "apparatus_sha256": digest, "commit": cond["commit"], "smoke": smoke,
               "canonical": canonical, "admissible": False, "not_admissible_because": general, "steps": {},
               "listed": [{"item": n, "why": w} for n, w in LISTED]}
    write_json(os.path.join(out, "summary.json"), summary)
    refresh_judgement(base, digest)
    for name, title, step in steps:
        log = os.path.join(out, f"{name}.log")
        open(log, "w", encoding="utf-8", newline="").close()
        settled = settle(60 if smoke else SETTLE_S)
        before = snapshot()
        counters = cpu_counters()
        started = time.monotonic()
        print(f"{name}: {title} (load {before['load'][0]:.2f} after {settled['waited_s']} s settling)", flush=True)
        try:
            res = step(ctx, log)
        except Exception as e:  # a broken step is reported, and the others still run
            res = {"ran": False, "error": f"{type(e).__name__}: {e}"}
        res.update({"title": title, "seconds": round(time.monotonic() - started, 1), "settle": settled, "before": before,
                    "after": snapshot(), "used": other_cpus(counters, cpu_counters())})
        write_json(os.path.join(out, f"{name}.json"), res)
        # the step's admissibility, persisted at once: an interruption later never loses it
        reasons = general + step_reasons(name, res) + (calibration_reasons(name, digest, CALIBRATIONS, envelope_used(res))
                                                       if name in CRUD_STEPS else [])
        summary["steps"][name] = {k: res.get(k) for k in ("title", "ran", "exit", "error", "verdicts", "not_run", "seconds", "used")}
        summary["steps"][name].update({"apparatus_sha256": digest, "admissible": not reasons, "not_admissible_because": reasons})
        summary["admissible"] = not general and all(s["admissible"] for s in summary["steps"].values())
        summary["not_admissible_because"] = general + [r for n, s in summary["steps"].items() for r in s["not_admissible_because"] if r not in general]
        write_json(os.path.join(out, "summary.json"), summary)
        refresh_judgement(base, digest)
        for v in res.get("verdicts", []):
            print(f"  {v}")
        if not res.get("ran"):
            print(f"  the apparatus did not complete this step (exit {res.get('exit')}{'; ' + res['error'] if res.get('error') else ''}); "
                  f"see {os.path.relpath(log, ROOT)}")
    broken = [n for n, s in summary["steps"].items() if not s.get("ran")]
    print(f"apparatus: {len(steps) - len(broken)} of {len(steps)} steps ran{' (not: ' + ', '.join(broken) + ')' if broken else ''}; "
          f"{'admissible as the v1.0 judgement' if summary['admissible'] else 'not admissible: ' + '; '.join(summary['not_admissible_because'][:6])}; "
          f"written to {os.path.relpath(out, ROOT)}")
    return 0 if not broken else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "conformance", "tools"))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
