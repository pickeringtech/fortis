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


def main(argv):
    if "--full" in argv:
        if "--shard" in argv:
            print("pilot tests: --full runs the whole package's tests in one run on each backend; it takes no --shard")
            return 2
        return full()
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
