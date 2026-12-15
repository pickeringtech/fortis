"""The documentation pilot's tests (examples/apps/ledger), in parts that can run at once.

    python3 -I conformance/tools/pilot_tests.py [--shard J/K] [--jobs N]
    python3 -I conformance/tools/pilot_tests.py --full

The gate's pilot step runs `bin/fortis test examples/apps/ledger` (every module's tests on the definitional
interpreter) and `fortisc test examples/apps/ledger` (the VM). On the interpreter most of the time goes into setting up
each module's interpreter, one module after another, so this runs the same tests as `bin/fortis test
examples/apps/ledger MODULE...`, which checks the package and then runs the named modules' tests. With `--shard J/K`
the modules are dealt out by size, largest first, and part J runs; part 1 also runs the VM's tests. Every part must
pass: exit 0, a summary with no failure, and every test result a pass. Without `--shard` it runs every module, which is
the gate's step.

The two runs are independent, so the VM's runs beside the interpreter's (conformance/tools/parallel.py; `--jobs N`, or
the gate's FORTIS_JOBS, two or more); each line is printed in the order of the runs. The interpreter's modules are not
dealt into more runs here: each run of `bin/fortis test examples/apps/ledger MODULE...` pays most of a whole run's cost
whatever modules it names (eleven runs of one or two modules took 4,930 s of CPU on 3 December, one run of all
thirteen 602 s), so parts are for CI's machines (`--shard`), not for one machine's cores.

`--full` is the full tier's form, the shell's `bin/fortis test examples/apps/ledger --format json && fortisc test
--format json examples/apps/ledger`, with the two whole-package runs at once: each run's output is written as the shell
would have let it write it, in that order, the VM's only when the interpreter's passed, and the status is the shell's.
Beside them it builds the ledger natively (`fortisc build`), runs each of its commands (NATIVE_COMMANDS) on that
executable and on the VM against the sample journal and compares them byte for byte (exit status, standard output,
standard error), and runs its tests natively (`fortisc native --tests`), judged as the other runs are: the largest
program the gate builds natively, thirteen modules (F-09, the outside review's triage row 15). Its lines follow the two
runs' output, and any failure among them fails the step. The quick tier leaves the native part out.
"""
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import parallel  # noqa: E402

PILOT = "examples/apps/ledger"
FORTIS = os.path.join(ROOT, "bin", "fortis")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")


def modules():
    src = os.path.join(ROOT, PILOT, "src")
    return {f[:-3]: os.path.getsize(os.path.join(src, f)) for f in sorted(os.listdir(src)) if f.endswith(".ft")}


def part(mods, j, k):
    load, owner = [0] * k, {}
    for m in sorted(mods, key=lambda m: (-mods[m], m)):
        i = min(range(k), key=lambda s: (load[s], s))
        owner[m] = i + 1
        load[i] += mods[m]
    return sorted(m for m, i in owner.items() if i == j)


def execute(cmd):
    return subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=1800, encoding="utf-8")


def verdict(label, runs):
    """(passed, the lines to print) for one or more runs judged as one: every run exits 0 with no failure in its
    summary, and every test result passes; the lines `judge` prints."""
    recs, out = [], ""
    for r in runs:
        out += r.stdout + r.stderr
        for line in (r.stdout + "\n" + r.stderr).splitlines():
            if line.startswith("{"):
                try:
                    recs.append(json.loads(line))
                except ValueError:
                    pass
    code = next((r.returncode for r in runs if r.returncode != 0), 0)
    results = [x for x in recs if x.get("kind") == "test-result"]
    failing = [x for x in results if x.get("status") != "pass"]
    summary = [x for x in recs if x.get("kind") == "test-summary"]
    ok = code == 0 and not failing and all(x.get("failed", 0) == 0 for x in summary)
    lines = [f"{'PASS' if ok else 'FAIL'} {label}: exit {code}, {len(results)} test results, {len(failing)} not passing"]
    lines += [f"    {x.get('test')} / {x.get('case')}: {x.get('status')}" for x in failing[:10]]
    if not ok and code != 0:
        bad = next(r for r in runs if r.returncode != 0)
        lines.append("\n".join("    " + l for l in (bad.stdout + bad.stderr).strip().splitlines()[-10:]))
    return ok, lines


def judge(label, cmd):
    ok, lines = verdict(label, [execute(cmd)])
    for line in lines:
        print(line)
    return ok


# The full tier's form: the whole package's tests on the interpreter, then on the VM, the second only when the first
# passes (`A && B` in the shell), each command as the gate's shell ran it from the checkout's root.
FULL = (["bin/fortis", "test", PILOT, "--format", "json"], ["compiler/target/release/fortisc", "test", "--format", "json", PILOT])


def full_with_native(full_run=None, native_run=None, jobs=None):
    """The full tier's step: `full()` and `native()` at once; `full()`'s output first, as the shell wrote it, then the
    native part's lines. The status is `full()`'s when it failed, else 1 when the native part failed, else 0."""
    full_run = full_run or full
    native_run = native_run or native
    import concurrent.futures
    with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
        side = pool.submit(native_run)
        code = full_run()
        passed, lines = side.result()
    sys.stdout.flush()
    for line in lines:
        print(line)
    print("pilot native: " + ("OK" if passed else "FAILED"))
    return code if code != 0 else (0 if passed else 1)


def full(commands=FULL, run=None, write=None):
    """`bin/fortis test examples/apps/ledger --format json && fortisc test --format json examples/apps/ledger` with the
    two commands run at once. Each command's output (standard output and standard error, captured) is then written to
    this process's own streams as the command would have written it, in the order of the commands, the second's only
    when the first passed; the status is the shell's for `A && B`: the first non-zero status, else the last."""
    import chains
    import hostcmd
    run = run or (lambda cmd: subprocess.run(cmd, cwd=ROOT, capture_output=True, timeout=1800))
    write = write or chains.replay
    # POSIX runs each command exactly as the shell did; Windows runs bin/fortis through this interpreter (hostcmd)
    argvs = [hostcmd.command(os.path.join(ROOT, cmd[0])) + list(cmd[1:]) if hostcmd.windows() else list(cmd) for cmd in commands]
    code = 0
    for r in parallel.ordered(run, argvs, len(argvs)):
        write((r.stdout, r.stderr))
        code = r.returncode
        if code != 0:
            break
    return code


# The ledger's commands the native part runs on the native executable and on the VM, each against the sample journal
# (FORTIS_DEV_ROOT, as docs/delivery/pilot/README.md runs them), with the exit status each must end with: every report,
# each report alone (0), and `check`, which ends with exit status 1 on the journal's errors. Each must also print
# something, so two runs that fail alike (a journal not found) do not pass as the same.
NATIVE_COMMANDS = (((), 0), (("balance",), 0), (("tree",), 0), (("trial",), 0), (("income", "2026-01-01", "2026-01-31"), 0),
                   (("register", "assets:bank"), 0), (("check",), 1))
DATA = os.path.join(PILOT, "data")


def native(work=None, run=None):
    """The full tier's native part: build the ledger, compare each of NATIVE_COMMANDS on it and on the VM, run its tests
    natively. Returns (passed, the lines to print). `run(argv, env)` gives a CompletedProcess with bytes (the tests
    replace it)."""
    import hostcmd
    work = work or os.path.join(ROOT, "build", "pilot-native")
    env = dict(os.environ, FORTIS_DEV_ROOT=DATA)
    run = run or (lambda cmd, env=None: subprocess.run(cmd, cwd=ROOT, capture_output=True, timeout=1800, env=env))
    os.makedirs(work, exist_ok=True)
    exe = os.path.join(work, hostcmd.executable("ledger"))
    lines = []
    b = run([FORTISC, "build", "--format", "json", "--out", exe, PILOT])
    if b.returncode != 0 or not os.path.exists(exe):
        lines.append(f"FAIL native build: exit {b.returncode}")
        lines += ["    " + l for l in (b.stdout + b.stderr).decode("utf-8", "replace").strip().splitlines()[-10:]]
        return False, lines
    lines.append("PASS native build: exit 0")
    ok = True
    for args, expected in NATIVE_COMMANDS:
        label = " ".join(args) or "(no arguments)"
        n = run([exe, *args], env)
        v = run([FORTISC, "vm", "--program", PILOT, "--", *args], env)
        differ = [what for what, a, c in (("exit status", n.returncode, v.returncode), ("standard output", n.stdout, v.stdout),
                                           ("standard error", n.stderr, v.stderr)) if a != c]
        if differ:
            ok = False
            lines.append(f"FAIL native and VM, {label}: {', '.join(differ)} differ (native exit {n.returncode}, VM exit {v.returncode})")
        elif n.returncode != expected or not n.stdout.strip():
            ok = False
            lines.append(f"FAIL native and VM, {label}: both exit {n.returncode} with {len(n.stdout.splitlines())} lines, where the "
                         f"command ends with exit {expected} and prints its report")
        else:
            lines.append(f"PASS native and VM, {label}: exit {n.returncode}, {len(n.stdout.splitlines())} lines, the same")
    t = run([FORTISC, "native", "--tests", "--format", "json", PILOT])
    # `fortisc native --tests` writes each record after `record: `, among its build's evidence lines
    out = "\n".join(l[len("record: "):] if l.startswith("record: ") else l for l in t.stdout.decode("utf-8", "replace").splitlines())
    passed, judged = verdict("native tests", [subprocess.CompletedProcess(t.args, t.returncode, out, t.stderr.decode("utf-8", "replace"))])
    if passed and judged[0].startswith("PASS native tests: exit 0, 0 test results"):
        passed, judged = False, ["FAIL native tests: no test result"]
    return ok and passed, lines + judged


def main(argv):
    if "--full" in argv:
        if "--shard" in argv:
            print("pilot tests: --full runs the whole package's tests in one run on each backend; it takes no --shard")
            return 2
        return full_with_native()
    j, k = 1, 1
    if "--shard" in argv:
        spec = argv[argv.index("--shard") + 1]
        if not re.fullmatch(r"[1-9]\d*/[1-9]\d*", spec) or int(spec.split("/")[0]) > int(spec.split("/")[1]):
            print("pilot tests: --shard takes J/K with 1 <= J <= K")
            return 2
        j, k = (int(x) for x in spec.split("/"))
    mods = modules()
    mine = part(mods, j, k) if k > 1 else sorted(mods)
    # the runs, the interpreter's and then the VM's, at once; each judged and printed in that order
    tasks = []
    if mine:
        tasks.append((f"interpreter, modules {', '.join(mine)}", [sys.executable, "-I", FORTIS, "test", PILOT] + mine + ["--format", "json"]))
    if j == 1:
        tasks.append(("VM, every module", [FORTISC, "test", "--format", "json", PILOT]))
    runs = parallel.run_all(execute, [cmd for _, cmd in tasks], parallel.jobs(argv))
    ok = True
    for (label, _), r in zip(tasks, runs):
        passed, lines = verdict(label, [r])
        for line in lines:
            print(line)
        ok &= passed
    print("pilot tests: " + ("OK" if ok else "FAILED") + (f" (part {j}/{k})" if k > 1 else ""))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
