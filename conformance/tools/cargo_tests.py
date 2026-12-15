#!/usr/bin/env python3
"""The gate's cargo-test step: every test binary of its five `cargo test` runs, built once, then run at once.

    python3 -I conformance/tools/cargo_tests.py [--jobs N] [--debug] [--part I/2] [--toolchain CMD] [--json OUT]
                                                [--list] [--sequential]

`cargo test` runs its test binaries one after another, each with a harness thread per core; the workspace's 441
took 30 minutes so, though most of them wait on child processes. This tool runs the same tests in three stages:

1. **Build** every run of INVOCATIONS, in order, as `cargo test ARGS --no-run --message-format
   json-render-diagnostics`: the same targets, features and build mode as `cargo test ARGS`, examples included (cargo
   test builds them); a build that fails fails the step with cargo's own messages. The test executables it lists (a
   `compiler-artifact` of a test build, Cargo's own key) are the binaries that must run. The builds leave compiler/target as the
   five cargo test commands left it (the allocator test's build relinks target/release/fortis-query-db with that
   package's features alone, after the workspace's); no test binary starts target/release/fortis-query-db.
2. **Ask cargo how it would run them**: `cargo test ARGS` itself, in order, nothing left to build, with this tool as
   cargo's target runner (`CARGO_TARGET_<HOST>_RUNNER`; `--runner` below). Cargo starts each binary through the runner,
   which records the binary, its arguments (the run's own after `--`: `--test-threads=1` for the allocator test), its
   working directory (the package's) and the environment cargo gives it (CARGO_MANIFEST_DIR, the CARGO_PKG_*
   variables, the library path, a build script's `rustc-env` values, ...), and runs nothing. So every binary is
   started exactly as cargo starts it, not as this tool supposes it would. The binaries cargo names must be exactly
   those the build listed, or the step fails. A run that names no target then runs the libraries' doctests, as
   `cargo test ARGS` does (only those cargo test runs: `cargo test --doc` would also run a library's marked
   `doctest = false`); a doctest that rustdoc starts through the runner (its `rust_out`) runs. That run goes on with
   its doctests beside stage 3 once it has named every binary.
3. **Run** every recorded binary at once, within a budget of `--jobs` cores (FORTIS_JOBS, the gate's share for the
   step; else every core). The longest start first (SECONDS, measured). A binary claims the cores it was
   measured to use (CORES; one for most, whose tests wait on the toolchain's processes), and its harness runs up to
   the budget's number of tests at once (RUST_TEST_THREADS: the step's share, where cargo gives each binary a thread
   per core of the machine); one whose arguments set `--test-threads` keeps them (the allocator test runs on one
   thread, as SP-12b's apparatus needs). Binaries that write the same files must not run at once: SERIAL lists them,
   and each group runs one binary at a time. The binaries in QUIET, whose tests time a server's own threads, run
   after the others, one at a time. Each binary runs in a session of its own, stopped with every process below it at
   BINARY_SECONDS.

Every binary's result is reported in cargo's order, with its `test result:` line, and a failing binary's whole output;
the totals follow. Exit 0 only when every binary and every doctest run passed. `--sequential` runs the five cargo
commands as the step did before, one after another, for comparison; `--list` builds, prints how every binary would
start and runs none of them (cargo's own run still runs the doctests). `--debug` runs every invocation in Cargo's
debug build (its `dev` settings, which CI's debug test job runs), in place of `--release`.

`--part I/2`, for CI, runs half: part 1 the tests of FIRST_PART's packages (fortisc's are few and long: they start both
toolchains and build programs natively), part 2 every other package's, with the runs that name a package; every
package's tests are in exactly one part. A package's features depend on which packages cargo is asked for: without
fortisc, which turns on the VM's HTTP and data features, 205 tests of fortis-runtime and fortis-vm were not compiled and
nothing said so. So part 2 names those features (FEATURES), and each part first compares every package's features with
the whole workspace's (`cargo tree`) and fails on any difference. `--toolchain CMD` runs CMD once everything is built and before any test starts: CI's debug job
fetches there the release fortisc that the reference toolchain starts (D-2197).
"""
import os
import sys

CAPTURE = "CARGO_TESTS_CAPTURE"     # the file a start is recorded in, a line each
BUILT = "CARGO_TESTS_BUILT"         # a file naming the build's test executables, one per line


def runner(argv, environ=None):
    """The target runner (stage 2): a test binary is recorded, with how cargo starts it (a Python literal a line), and
    not run; a doctest that rustdoc starts through the runner (its `rust_out`, which the build did not list) runs, as
    it would without one. Any other program is recorded too, so that one the build did not list fails the step
    (`same_binaries`). It needs nothing beyond os and sys, as cargo starts it once per binary."""
    environ = os.environ if environ is None else environ
    built = set()
    if environ.get(BUILT):
        with open(environ[BUILT], encoding="utf-8") as f:
            built = set(f.read().splitlines())
    if os.path.realpath(argv[0]) not in built and os.path.basename(argv[0]).startswith("rust_out"):
        import subprocess
        return subprocess.call(argv)
    with open(environ[CAPTURE], "a", encoding="utf-8", newline="") as out:
        out.write(repr({"argv": list(argv), "cwd": os.getcwd(), "env": dict(environ)}) + "\n")
    # what libtest prints for a binary that ran nothing, so that cargo goes on to the next one
    print("\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n")
    return 0


if __name__ == "__main__" and sys.argv[1:2] == ["--runner"]:
    sys.exit(runner(sys.argv[2:]))

# the tool itself (the runner above needs none of these)
import ast  # noqa: E402
import json  # noqa: E402
import re  # noqa: E402
import shlex  # noqa: E402
import shutil  # noqa: E402
import signal  # noqa: E402
import subprocess  # noqa: E402
import tempfile  # noqa: E402
import threading  # noqa: E402
import time  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
COMPILER = os.path.join(ROOT, "compiler")
sys.path.insert(0, HERE)
# parallel (its multiprocessing) is imported where it is used: the runner starts once per test binary, and starts fast

# The step's runs, in order: (cargo test arguments, the binaries' own arguments after `--`). They are the gate's former
# command (gate.py STEPS, cargo-test): the workspace; the allocator test on its own with one harness thread, which
# `cargo test` leaves out (query-db's Cargo.toml); the HTTP host's and client's tests and the mail kit's SMTP session's,
# which need fortis-runtime's `http` feature; fortis-native's data adapters and its HTTP-only modules, which need its own features.
INVOCATIONS = (
    (("--release",), ()),
    (("--release", "-p", "fortis-query-db", "--test", "alloc"), ("--test-threads=1",)),
    (("--release", "-p", "fortis-runtime", "--features", "http", "--test", "server", "--test", "client", "--test", "smtp"), ()),
    (("--release", "-p", "fortis-native", "--features", "data", "--test", "data_adapters"), ()),
    (("--release", "-p", "fortis-native", "--features", "http,data", "--lib"), ()),
)
# `--part I/2`: the packages of part 1, whose tests take about half the time, and the features that they turn on in the
# packages of part 2 (feature_problems holds both parts to the whole workspace's features)
FIRST_PART = ("fortisc", "fortis-lower")
FEATURES = "fortis-vm/http,fortis-vm/data,fortis-vm/postgres"
# a run that names any of these selects its targets; one that names none also runs the libraries' doctests
TARGET_FLAGS = ("--lib", "--bin", "--bins", "--example", "--examples", "--test", "--tests", "--bench", "--benches",
                "--all-targets", "--doc")

# What the longest and the busiest binaries took when cargo test ran them one after another, each with a harness
# thread per core (the former command, on 32 cores, warm, the machine otherwise lightly loaded: 2cfc48b76, 3 Dec 2026):
# SECONDS of wall time, to start the longest first, and CORES, the CPU they used over that time (their child processes
# included), rounded up, which is what they claim of the budget. Any other binary took under 9 s and claims one core.
# Only the order and the claims depend on these; every binary runs whatever they say.
SECONDS = {
    "fortisc/http_backends": 226, "fortisc/request_policy": 102, "fortisc/editions": 68, "fortisc/mutants": 59,
    "fortisc/start_turn": 27, "fortisc/start_deadline": 24, "fortisc/effect_report": 21,
    "fortisc/http_client_backends": 13, "fortis-types/effect_worklist": 10, "fortis-runtime/fortis_runtime": 9,
    # measured 9 Dec 2026 under a loaded machine: each golden package of tests/cases/agents generated twice (X-1416)
    "fortis-agents/packs": 34,
}
CORES = {
    "fortisc/http_backends": 2, "fortisc/editions": 4, "fortisc/mutants": 5, "fortisc/http_client_backends": 2,
    "fortisc/model_positions": 3, "fortisc/runner_agreement": 3, "fortis-types/fortis_types": 3,
    "fortis-types/data_elaboration": 16, "fortis-types/refined_reads": 15, "fortis-types/mixin_worklist": 6,
    "fortis-di/data_imports": 10, "fortis-query-db/fortis_query_db": 6, "fortis-runtime/fortis_runtime": 2,
}
# Binaries that write the same files outside their own temporary directories, so never run at once: each group runs
# one binary at a time, by package/target name. None do (3 Dec 2026): a test's own files are in a directory named by
# its process (std::env::temp_dir with std::process::id, under the step's TMPDIR); its ports are drawn at random and
# retried when taken; the files under build/ that a binary writes are its own (deterministic_lowering's
# build/determinism, request_policy's build/request-policy-*.log, workspace's directory named by its process), and the
# native programs they build (fortisc native and build: crates named after the program's file in build/native-prod
# and build/native-build) are named differently in every binary, as the step's survey of every fortisc process found.
SERIAL = ()
# Binaries whose tests race a server's worker threads against the client's next request (fortis-runtime's server.rs:
# `past_the_pool_and_its_queue_a_request_is_overloaded` expects the pool's one worker free as soon as its client has
# the answer): with other binaries running beside them they failed (3 Dec 2026), and passed on their own every time,
# as under cargo test. They run last, one at a time, with nothing else of the step running.
QUIET = ("fortis-runtime/server",)
# a task waiting for its claim starts once this fraction of the budget (1/MIN_SHARE) is free
MIN_SHARE = 8
# a binary's own deadline: the step's (gate.py, 60 minutes) bounds the whole run
BINARY_SECONDS = 3600


def target_selected(args):
    """Whether `cargo test ARGS` names its targets (and so runs no doctests unless it names --doc)."""
    return any(a in TARGET_FLAGS or any(a.startswith(f + "=") for f in TARGET_FLAGS) for a in args)


def runs_doctests(args):
    return not target_selected(args) or "--doc" in args


# ---- stage 1: the build --------------------------------------------------------------------------------------------

def artifacts(lines):
    """The test executables a `--message-format json` build lists, in its order and once each: (package id, target
    kind, target name, executable)."""
    out, seen = [], set()
    for line in lines:
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            m = record = json.loads(line)
        except ValueError:
            continue
        # Cargo's JSON key (terms_check.py external_tool_terms)
        test_build = (record.get("profile") or {}).get("test")
        if m.get("reason") != "compiler-artifact" or not test_build or not m.get("executable"):
            continue
        if m["executable"] in seen:
            continue
        seen.add(m["executable"])
        t = m.get("target") or {}
        out.append((m.get("package_id", ""), "/".join(t.get("kind") or []), t.get("name", ""), m["executable"]))
    return out


def package_name(package_id):
    """A package's name from cargo's package id (`path+file:///…/fortis-syntax#fortis-syntax@1.0.0`, or the older
    `fortis-syntax 1.0.0 (path+file:///…)`)."""
    if "#" in package_id:
        tail = package_id.rsplit("#", 1)[1]
        return tail.split("@", 1)[0] if "@" in tail else package_id.rsplit("#", 1)[0].rstrip("/").rsplit("/", 1)[-1]
    return package_id.split(" ", 1)[0]


# ---- stage 2: how cargo starts each binary ----------------------------------------------------------------------------

def host_triple():
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, encoding="utf-8", timeout=120).stdout
    m = re.search(r"^host: (\S+)$", out, re.M)
    if not m:
        raise RuntimeError("rustc -vV names no host")
    return m.group(1)


def runner_variable(triple):
    return "CARGO_TARGET_" + re.sub(r"[^A-Za-z0-9]", "_", triple).upper() + "_RUNNER"




def runner_command(python=None, script=None):
    """The runner as cargo's environment variable takes it: words split at white space. None when a path holds white
    space, which that form cannot carry (the tool then runs the commands one after another, as cargo does)."""
    words = [python or sys.executable, "-I", "-S", script or os.path.abspath(__file__), "--runner"]
    return None if any(re.search(r"\s", w) for w in words) else " ".join(words)


def captured(lines, drop=()):
    """The recorded starts (`--runner`), in cargo's order: {argv, cwd, env}, with the capture's own variables removed."""
    out = []
    for line in lines:
        if not line.strip():
            continue
        rec = ast.literal_eval(line)
        rec["env"] = {k: v for k, v in rec["env"].items() if k not in drop and k not in (CAPTURE, BUILT)}
        out.append(rec)
    return out


def same_binaries(starts, built):
    """Problems, if the binaries cargo would start are not exactly those the build listed."""
    want = sorted(os.path.realpath(b[3]) for b in built)
    got = sorted(os.path.realpath(s["argv"][0]) for s in starts)
    if want == got:
        return []
    missing = sorted(set(want) - set(got))
    extra = sorted(set(got) - set(want))
    return [f"cargo would run {len(got)} binaries, the build listed {len(want)}"
            + (f"; not run: {', '.join(map(os.path.basename, missing))}" if missing else "")
            + (f"; not built: {', '.join(map(os.path.basename, extra))}" if extra else "")]


# ---- stage 3: the runs ------------------------------------------------------------------------------------------------

RESULT = re.compile(r"^test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out")


def results(text):
    """Every `test result:` line of a run's output: (status, passed, failed, ignored, measured, filtered)."""
    return [(m.group(1),) + tuple(int(m.group(i)) for i in range(2, 7)) for m in map(RESULT.match, text.splitlines()) if m]


def doc_results(text):
    """The doctests' results by crate, from `cargo test --doc` (cargo's `Doc-tests NAME` line, then libtest's)."""
    out, crate = [], None
    for line in text.splitlines():
        m = re.match(r"^\s*Doc-tests (\S+)\s*$", line)
        if m:
            crate = m.group(1)
            continue
        r = RESULT.match(line)
        if r and crate is not None:
            out.append((crate, (r.group(1),) + tuple(int(r.group(i)) for i in range(2, 7))))
            crate = None
    return out


def thread_flag(argv):
    """The harness threads the binary's own arguments set, or None."""
    for i, a in enumerate(argv):
        if a.startswith("--test-threads="):
            return int(a.split("=", 1)[1])
        if a == "--test-threads" and i + 1 < len(argv):
            return int(argv[i + 1])
    return None


def claim(task, budget):
    """The cores a task claims of the budget: its own `--test-threads`, else the CPU it is known to use (CORES), else
    one; never more than the budget."""
    fixed = thread_flag(task["argv"])
    want = fixed or task.get("cores") or 1
    return max(1, min(int(want), budget))


def stop_tree(proc):
    """Stop a binary and every process below it (its own session on POSIX; its tree on Windows)."""
    if os.name == "nt":
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, timeout=60)
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    try:
        proc.kill()
    except OSError:
        pass


def run_one(task, cores):
    """Run a task's command with its own working directory and environment; (exit status, output, seconds). The
    harness runs up to the task's `threads` tests at once (the step's share of the machine, where cargo would give it
    a thread per core), else `cores`, unless the binary's own arguments set its threads."""
    env = dict(task["env"])
    if thread_flag(task["argv"]) is None:
        env["RUST_TEST_THREADS"] = str(task.get("threads") or cores)
    started = time.monotonic()
    with tempfile.TemporaryFile() as out:
        proc = subprocess.Popen(task["argv"], cwd=task["cwd"], env=env, stdout=out, stderr=subprocess.STDOUT,
                                **({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}))
        try:
            code = proc.wait(timeout=BINARY_SECONDS)
        except subprocess.TimeoutExpired:
            stop_tree(proc)
            proc.wait(timeout=60)
            code = f"timeout after {BINARY_SECONDS} s"
        out.seek(0)
        text = out.read().decode("utf-8", errors="replace")
    return code, text, time.monotonic() - started


def schedule(tasks, budget, run=None):
    """Run every task within `budget` cores: the longest first (`seconds`, then `tests`), each when its claim is free
    (or all of the budget is), tasks of one serial group one at a time. Returns {index: (status, output, seconds,
    threads)}."""
    import concurrent.futures
    run = run or run_one
    done = {i: t["done"] for i, t in enumerate(tasks) if "done" in t}
    quiet = [i for i, t in enumerate(tasks) if t.get("quiet") and i not in done]
    pending = sorted((i for i in range(len(tasks)) if i not in done and i not in quiet),
                     key=lambda i: (-tasks[i].get("seconds", 0), i))
    running, free, busy_groups = {}, budget, set()
    lock = threading.Lock()
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(len(tasks), budget * 2))) as pool:
        while pending or running:
            for i in list(pending):
                group = tasks[i].get("group")
                if group is not None and group in busy_groups:
                    continue
                n = claim(tasks[i], budget)
                # a wide task starts with what is free once that is a fair share (MIN_SHARE of the budget), so that
                # the narrow ones finishing beside it cannot keep it waiting
                if free < min(n, max(1, budget // MIN_SHARE)) and running:
                    continue
                n = min(n, max(1, free))
                free -= n
                pending.remove(i)
                if group is not None:
                    busy_groups.add(group)
                running[pool.submit(run, tasks[i], n)] = (i, n)
            finished, _ = concurrent.futures.wait(list(running), return_when=concurrent.futures.FIRST_COMPLETED)
            for f in finished:
                i, n = running.pop(f)
                with lock:
                    free += n
                    busy_groups.discard(tasks[i].get("group"))
                code, text, secs = f.result()
                done[i] = (code, text, secs, n)
    for i in quiet:
        # alone: nothing else of the step runs
        n = claim(tasks[i], budget)
        code, text, secs = run(tasks[i], n)
        done[i] = (code, text, secs, n)
    return done


def label(task):
    return task["name"]


def describe(task, outcome):
    code, text, secs, threads = outcome
    rs = results(text) if task["kind"] != "doctests" else [r for _, r in doc_results(text)]
    passed, failed, ignored = (sum(r[i] for r in rs) for i in (1, 2, 3))
    ok = code == 0 and rs and all(r[0] == "ok" for r in rs)
    if task["kind"] != "doctests" and len(rs) != 1:
        ok = False
    return ok, passed, failed, ignored, rs


# ---- the cargo commands -----------------------------------------------------------------------------------------------

def cargo_command(args):
    """`cargo test ARGS` on the workspace (a stand-in replaces it in the tool's tests)."""
    return ["cargo", "test", "--manifest-path", os.path.join(COMPILER, "Cargo.toml")] + list(args)


def cargo(args, env=None, merge=False, seconds=3600):
    """`cargo test ARGS` in compiler/; with `merge`, its standard error in its standard output, in the order written
    (cargo's `Doc-tests NAME` lines and libtest's results)."""
    return subprocess.run(cargo_command(args),
                          cwd=COMPILER, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT if merge else subprocess.PIPE,
                          text=True, encoding="utf-8", errors="replace", timeout=seconds)


# a recording run's deadline: naming its binaries takes seconds, its doctests (rustdoc, one library after another) minutes
ASK_SECONDS = 1800


def read_text(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def recorded(record, variable):
    """The starts a recording run has named so far: every complete line of its record."""
    text = read_text(record)
    return captured(text[:text.rfind("\n") + 1].splitlines(), drop=(variable,))


def ask(k, args, test_args, listed, work, variable, run_with):
    """Start `cargo test ARGS` with the recording runner, and return once it has named every binary the build listed
    (or ended): {proc, out, record, starts, ...}. A run that goes on to its doctests goes on running."""
    record = os.path.join(work, f"starts-{k}.jsonl")
    listing = os.path.join(work, f"built-{k}.txt")
    out = os.path.join(work, f"cargo-{k}.out")
    open(record, "w", encoding="utf-8", newline="").close()
    with open(listing, "w", encoding="utf-8", newline="") as f:
        f.write("".join(os.path.realpath(b[3]) + "\n" for b in listed))
    env = dict(os.environ, **{variable: run_with, CAPTURE: record, BUILT: listing})
    started = time.monotonic()
    with open(out, "w", encoding="utf-8", newline="") as sink:
        proc = subprocess.Popen(cargo_command(list(args) + (["--"] + list(test_args) if test_args else [])), cwd=COMPILER, env=env, stdout=sink,
                                stderr=subprocess.STDOUT, **({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}))
    while proc.poll() is None and len(recorded(record, variable)) < len(listed) and time.monotonic() - started < ASK_SECONDS:
        time.sleep(0.05)
    run = {"k": k, "args": args, "proc": proc, "out": out, "record": record, "started": started, "starts": recorded(record, variable)}

    def ends():
        # when cargo's run ends (its doctests), which the step reads only once the binaries have run
        proc.wait()
        run["ended"] = time.monotonic()
    threading.Thread(target=ends, daemon=True).start()
    return run


def stop_asking(runs):
    for run in runs:
        if run["proc"].poll() is None:
            stop_tree(run["proc"])
            run["proc"].wait(timeout=60)


def invocations(debug=False, part=None):
    """INVOCATIONS, or with `debug` the same runs in Cargo's debug build, each without `--release`; with `part` (1 or 2),
    that part's (FIRST_PART)."""
    runs = INVOCATIONS
    if part is not None:
        named = tuple(a for p in FIRST_PART for a in ("-p" if part == 1 else "--exclude", p))
        if part == 2:
            named = ("--workspace",) + named + ("--features", FEATURES)
        runs = ((runs[0][0] + named, runs[0][1]),) + (runs[1:] if part == 2 else ())
    if not debug:
        return runs
    return tuple((tuple(a for a in args if a != "--release"), test_args) for args, test_args in runs)


def package_features(args):
    """{(package, version, features)} of every package `cargo test ARGS` builds, as cargo resolves them."""
    r = subprocess.run(cargo_tree(args), cwd=COMPILER, capture_output=True, text=True, encoding="utf-8", timeout=300)
    if r.returncode != 0:
        raise RuntimeError(f"cargo tree failed: {r.stderr.strip()[-400:]}")
    out = set()
    for line in r.stdout.splitlines():
        package, bar, features = line.replace(" (*)", "").strip().partition("|")
        if bar:
            out.add((*package.split(" ")[:2], features))
    return out


def cargo_tree(args):
    return ["cargo", "tree", "--offline", "--prefix", "none", "-e", "all", "-f", "{p}|{f}"] + [a for a in args if a != "--release"]


def feature_problems(args, features=None):
    """Why the workspace's run limited to a part (ARGS) would not build its packages as the whole run does: a package
    with other features has other tests, and cargo says nothing of those it leaves out."""
    features = features or package_features
    part, whole = features(args), features(("--workspace",))
    return [f"{name} {version} is built with the features [{got}] in this part, and with {sorted(f for n, v, f in whole if (n, v) == (name, version))} in the whole run"
            for name, version, got in sorted(part - whole)]


def option(argv, name):
    return argv[argv.index(name) + 1] if name in argv else None


def sequential(runs=INVOCATIONS):
    """The step as it was: the five cargo test commands, one after another, stopping at the first failure."""
    for args, test_args in runs:
        r = subprocess.run(["cargo", "test"] + list(args) + (["--"] + list(test_args) if test_args else []), cwd=COMPILER, timeout=3600)
        if r.returncode != 0:
            return r.returncode
    return 0


def main(argv):
    if argv and argv[0] == "--runner":
        # cargo starts a test binary through this tool (stage 2): record how, run nothing
        return runner(argv[1:])
    part = option(argv, "--part")
    if part is not None and part not in ("1/2", "2/2"):
        print("cargo tests: --part takes 1/2 or 2/2")
        return 2
    runs = invocations("--debug" in argv, int(part[0]) if part else None)
    if "--sequential" in argv:
        return sequential(runs)
    if part:
        different = feature_problems(runs[0][0])
        if different:
            print("\n".join(f"cargo tests: FAILED: {p}" for p in different))
            return 1
    import parallel
    budget = parallel.jobs(argv)
    started = time.monotonic()
    run_with = runner_command()
    if run_with is None:
        print("cargo tests: a path holds white space, which cargo's runner variable cannot carry; running cargo test as before")
        return sequential(runs)
    variable = runner_variable(host_triple())
    tasks, problems, asking = [], [], []
    build_seconds = 0.0
    work = tempfile.mkdtemp(prefix="fortis-cargo-tests-")
    try:
        # 1. every build, in the step's order
        listed = []
        for args, _ in runs:
            t = time.monotonic()
            built = cargo(list(args) + ["--no-run", "--message-format", "json-render-diagnostics"])
            build_seconds += time.monotonic() - t
            if built.returncode != 0:
                print(f"cargo tests: FAILED: `cargo test {' '.join(args)} --no-run` did not build (exit {built.returncode}):")
                print("\n".join(built.stderr.strip().splitlines()[-60:]))
                return 1
            listed.append(artifacts(built.stdout.splitlines()))
        fetch = option(argv, "--toolchain")
        if fetch:
            got = subprocess.run(fetch, shell=True, cwd=ROOT, timeout=3600)
            if got.returncode != 0:
                print(f"cargo tests: FAILED: the toolchain did not arrive (`{fetch}` exited {got.returncode})")
                return 1
        # 2. cargo's own runs, through the recording runner, one after another; a run that goes on to the doctests once
        # it has named its binaries goes on beside the rest (asking)
        for k, (args, test_args) in enumerate(runs):
            line = "cargo test " + " ".join(args) + (" -- " + " ".join(test_args) if test_args else "")
            run = ask(k, args, test_args, listed[k], work, variable, run_with)
            if runs_doctests(args):
                asking.append(run)
            else:
                run["proc"].wait(timeout=ASK_SECONDS)
                if run["proc"].returncode != 0:
                    print(f"cargo tests: FAILED: `{line}` with the recording runner exited {run['proc'].returncode}:")
                    print("\n".join(read_text(run["out"]).strip().splitlines()[-40:]))
                    return 1
                run["starts"] = recorded(run["record"], variable)
                problems += [f"`{line}`: {p}" for p in same_binaries(run["starts"], listed[k])]
            names = {os.path.realpath(b[3]): b for b in listed[k]}
            for st in run["starts"]:
                pkg, kind, target, exe = names.get(os.path.realpath(st["argv"][0]), ("", "", os.path.basename(st["argv"][0]), st["argv"][0]))
                key = f"{package_name(pkg)}/{target}"
                tasks.append({"name": f"{key} ({kind})" + (f" [{' '.join(args[1:])}]" if k else ""), "key": key, "kind": kind,
                              "argv": st["argv"], "cwd": st["cwd"], "env": st["env"], "seconds": SECONDS.get(key, 0),
                              "cores": CORES.get(key, 1), "threads": budget, "quiet": key in QUIET,
                              "invocation": k, "group": next((g for g, members in enumerate(SERIAL) if key in members), None)})
        if problems:
            for p in problems:
                print(f"cargo tests: FAILED: {p}")
            stop_asking(asking)
            return 1
        print(f"cargo tests: {len(tasks)} test binaries, built in {build_seconds:.0f} s and named by cargo in "
              f"{time.monotonic() - started - build_seconds:.0f} s; running them on {budget} cores, the doctests beside them", flush=True)
        if "--list" in argv:
            # how each would start, and nothing run (the doctests still run, as cargo test runs them)
            for task in tasks:
                print(f"{task['name']}: {shlex.join(task['argv'])} (in {os.path.relpath(task['cwd'], ROOT)}; claims {claim(task, budget)}"
                      + ("; runs last, alone" if task.get("quiet") else "") + ")")
        outcomes = schedule(tasks, budget) if "--list" not in argv else {}
        # 3. the doctests: each run that had them ends, and names no binary beyond those it named before
        for run in asking:
            line = "cargo test " + " ".join(run["args"])
            try:
                run["proc"].wait(timeout=max(60, ASK_SECONDS - (time.monotonic() - run["started"])))
            except subprocess.TimeoutExpired:
                stop_tree(run["proc"])
                run["proc"].wait(timeout=60)
            text = read_text(run["out"])
            starts = recorded(run["record"], variable)
            problems += [f"`{line}`: {p}" for p in same_binaries(starts, listed[run["k"]])]
            lines = text.splitlines()
            first = next((i for i, l in enumerate(lines) if re.match(r"^\s*Doc-tests \S+\s*$", l)), None)
            doc = doc_results(text)
            code = run["proc"].returncode
            # all cargo printed after the binaries: the doctests, or why the run ended without them
            shown = "\n".join(lines[first:]) if first is not None else "\n".join(lines[-40:])
            outcomes[len(tasks)] = (code, shown, run.get("ended", time.monotonic()) - run["started"], 1)
            tasks.append({"name": f"doctests of {len(doc)} libraries" + (f" [{' '.join(run['args'])}]" if run["k"] else ""),
                          "key": "doctests", "kind": "doctests", "argv": ["cargo", "test"] + list(run["args"]), "cwd": COMPILER,
                          "env": {}, "invocation": run["k"], "group": None})
        if problems:
            for p in problems:
                print(f"cargo tests: FAILED: {p}")
            return 1
        if "--list" in argv:
            return 0
    finally:
        stop_asking(asking)
        shutil.rmtree(work, ignore_errors=True)
    totals = [0, 0, 0]
    bad = []
    report = []
    for i, task in enumerate(tasks):
        ok, passed, failed, ignored, rs = describe(task, outcomes[i])
        code, text, secs, threads = outcomes[i]
        totals[0] += passed
        totals[1] += failed
        totals[2] += ignored
        lines = [l for l in text.splitlines() if RESULT.match(l)]
        harness = thread_flag(task["argv"]) or task.get("threads") or threads
        print(f"{'ok  ' if ok else 'FAIL'} {secs:7.1f} s  {threads:2d} cores {harness:2d} threads  {label(task)}: {passed} passed, {failed} failed, {ignored} ignored"
              + ("" if ok else f" (exit {code})"))
        report.append({"name": task["name"], "argv": [os.path.relpath(task["argv"][0], ROOT) if os.path.isabs(task["argv"][0]) else task["argv"][0]] + task["argv"][1:],
                       "ok": bool(ok), "exit": code, "seconds": round(secs, 1), "cores": threads, "threads": harness,
                       "passed": passed, "failed": failed, "ignored": ignored, "results": lines})
        if not ok:
            bad.append((task, text))
    for task, text in bad:
        print(f"\n---- {label(task)}: `{shlex.join(task['argv'])}` in {task['cwd']}")
        print(text.rstrip())
    n = sum(t["kind"] != "doctests" for t in tasks)
    print(f"\ncargo tests: {n} test binaries and doctests: {totals[0]} passed, {totals[1]} failed, {totals[2]} ignored; "
          f"{len(bad)} run(s) failed; {time.monotonic() - started:.0f} s ({build_seconds:.0f} s building)")
    print("cargo tests: " + ("OK" if not bad else "FAILED"))
    if "--json" in argv:
        out = argv[argv.index("--json") + 1]
        os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
        with open(out, "w", encoding="utf-8", newline="") as f:
            json.dump({"runs": report, "passed": totals[0], "failed": totals[1], "ignored": totals[2],
                       "binaries": n, "build_seconds": round(build_seconds, 1)}, f, indent=1)
    return 1 if bad else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
