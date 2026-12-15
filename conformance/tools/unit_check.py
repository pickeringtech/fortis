#!/usr/bin/env python3
"""Discover and run Python unit tests, including under python3 -I, spread across worker processes.

A worker runs a module whole, the longest first by tests/python/durations.json (each module's measured seconds; one
it lacks counts its tests at the average second per test), except a module longer than its share of the run (the
total over the workers, at least MIN_PART seconds): its tests go out in that many consecutive parts, each class with
a fixture (setUpClass, tearDownClass) kept whole in one part; a module with a fixture of its own (setUpModule) is never
split. The durations only schedule the run. A progress file (FORTIS_UNIT_PROGRESS) gets one line for each module once
all its parts have ended. `--by-module` runs every module whole, in order of size, as before."""
import argparse
from concurrent.futures import ProcessPoolExecutor, as_completed
from concurrent.futures.process import BrokenProcessPool
from contextlib import redirect_stdout
import faulthandler
import io
import json
import multiprocessing
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import traceback
import unittest

ROOT = Path(__file__).resolve().parents[2]
# -I deliberately supplies no script directory. support adds the repository root.
sys.path.insert(0, str(ROOT / "tests" / "python"))
import support  # noqa: E402,F401


def cases(suite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from cases(item)
        else:
            yield item


def modules(suite):
    """The discovered tests grouped by module, largest first, so the longest modules start earliest."""
    groups = {}
    for case in cases(suite):
        groups.setdefault(type(case).__module__, []).append(case)
    return sorted(groups.values(), key=len, reverse=True)


def has_class_fixture(case):
    """Whether a test's class sets up or tears down a fixture its tests share (setUpClass, tearDownClass)."""
    cls = type(case)
    return any(getattr(getattr(cls, name, None), "__func__", None) is not getattr(unittest.TestCase, name).__func__
               for name in ("setUpClass", "tearDownClass"))


def has_module_fixture(case):
    """Whether a test's module sets up or tears down a fixture its tests share (setUpModule, tearDownModule)."""
    module = sys.modules.get(type(case).__module__)
    return any(hasattr(module, name) for name in ("setUpModule", "tearDownModule"))


DURATIONS = ROOT / "tests" / "python" / "durations.json"
# a module is split only into parts at least this long, so that each part's own start (its imports' work, a fixture's
# setup) stays small beside it
MIN_PART = 60


def load_durations(path=None):
    """{module: seconds} from DURATIONS, or nothing (every module then counts its tests at one second each)."""
    try:
        with open(path or DURATIONS, encoding="utf-8") as source:
            return json.load(source).get("seconds", {})
    except (OSError, ValueError):
        return {}


def atoms(group):
    """A module's tests in the pieces that stay together: a test on its own, or its class's tests when the class has a
    fixture, in the module's order."""
    out, together = [], {}
    for case in group:
        if has_class_fixture(case):
            if type(case) not in together:
                together[type(case)] = []
                out.append(together[type(case)])
            together[type(case)].append(case)
        else:
            out.append([case])
    return out


def plan(suite, jobs, durations=None):
    """[(label, tests)]: the units a worker runs whole, the longest first (see the module's docstring). A module whole is
    labelled by its name, a part of one `module[k/n]`."""
    durations = load_durations() if durations is None else durations
    groups = modules(suite)
    known = [(durations[type(g[0]).__module__], len(g)) for g in groups if type(g[0]).__module__ in durations]
    per_test = sum(sec for sec, _ in known) / max(1, sum(n for _, n in known)) if known else 1.0
    estimate = lambda g: durations.get(type(g[0]).__module__, len(g) * per_test)  # noqa: E731
    share = max(MIN_PART, sum(estimate(g) for g in groups) / max(1, jobs))
    out = []
    for g in groups:
        module, seconds = type(g[0]).__module__, estimate(g)
        pieces = [g] if has_module_fixture(g[0]) else atoms(g)
        n = min(len(pieces), int(-(-seconds // share)))
        if n <= 1:
            out.append((seconds, module, g))
            continue
        parts, size, taken = [[] for _ in range(n)], len(g) / n, 0
        for piece in pieces:                       # each piece to the part its middle test falls in
            parts[min(n - 1, int((taken + len(piece) / 2) / size))].extend(piece)
            taken += len(piece)
        parts = [part for part in parts if part]
        for k, part in enumerate(parts, 1):
            out.append((seconds * len(part) / len(g), f"{module}[{k}/{len(parts)}]", part))
    out.sort(key=lambda x: -x[0])          # stable: modules of equal estimate keep their order
    return [(label, part) for _, label, part in out]


# Set before the workers fork; each receives an index into it, never a pickled test case. LABELS names each unit,
# and MODULE_OF each unit's module (by index, and by name for spawned workers), for the progress file; SIZES holds the
# number of tests discovery found in each unit, which a worker must load.
GROUPS = []
LABELS = []
MODULE_OF = {}
SIZES = {}

# The longest one module may run in a worker before it is stopped and reported, with every thread's stack, as a
# failure: a module that hangs on a host would otherwise hold its worker until the step's own deadline and hide every
# result after it (D-2187). The slowest module took 541 s on CI's Windows host.
MODULE_DEADLINE = 1200

# A worker's own settings (prepare): the directory where it leaves its markers, and the deadline.
WATCH = {"dir": None, "deadline": None}


def strays(groups):
    """The modules, of those the tests' classes name, that discovery does not load (it loads test_*.py): a spawned worker
    finds no test there. A class made by another module's function names that module unless it is given its own."""
    names = {type(g[0]).__module__ for g in groups}
    return sorted(n for n in names if not n.startswith("unittest.") and not n.rpartition(".")[2].startswith("test_"))


def start_method(platform=None):
    """How workers start: forked after discovery on Linux, where each inherits the imported modules; spawned
    elsewhere, each loading its own modules by name, since macOS cannot fork a process safely once it has imported
    system libraries and Windows cannot fork at all (D-2181)."""
    if platform is None and os.environ.get("FORTIS_UNIT_START") in ("fork", "spawn"):
        return os.environ["FORTIS_UNIT_START"]  # to run the other way on purpose, as the tests of this tool do
    return "fork" if (sys.platform if platform is None else platform).startswith("linux") else "spawn"


def prepare(path, watch, deadline):
    """A worker's start. A spawned one takes the import path the discovered modules left in the parent, where a forked
    worker inherits it (some test modules add the tools' directory, which others then import); every worker takes the
    directory for its markers and the deadline of one module."""
    if path is not None:
        sys.path[:] = path
    WATCH.update(dir=watch, deadline=deadline)


def name_of(item):
    """A unit's label: its module's name, or `module[k/n]` for a part of one. A spawned worker's item is a module's name,
    or (label, the part's test ids)."""
    if isinstance(item, str):
        return item
    if isinstance(item, tuple):
        return item[0]
    return LABELS[item] if item < len(LABELS) else type(GROUPS[item][0]).__module__


def module_of(item):
    return MODULE_OF.get(item, name_of(item))


def expire(marker, name, deadline):
    """A unit ran past its deadline: leave its name and every thread's stack where the parent finds them, and end
    this worker (the parent then reports the unit and runs the rest in new workers)."""
    with open(marker + ".hung", "w", encoding="utf-8", newline="") as out:
        out.write(f"{name}\nthe unit was still running after its deadline of {deadline} s; every thread's stack:\n")
        out.flush()
        faulthandler.dump_traceback(file=out, all_threads=True)
    os._exit(70)


def run(index, size=None):
    """Run one unit's tests (an index into GROUPS, or the unit's name in a spawned worker); return its counts, the
    text of any failure, the unit and the seconds it took. While it runs, a marker names it (in prepare's
    directory), and a watchdog stops the worker at the unit's deadline (expire). SIZE is the number of tests discovery
    found in it: a spawned worker that loads another number by the unit's name is an error, never a pass (D-2272)."""
    t = time.perf_counter()
    name, marker, watchdog = name_of(index), None, None
    if WATCH["dir"]:
        marker = os.path.join(WATCH["dir"], str(os.getpid()))
        with open(marker, "w", encoding="utf-8", newline="") as out:
            out.write(name)
        watchdog = threading.Timer(WATCH["deadline"], expire, (marker, name, WATCH["deadline"]))
        watchdog.daemon = True
        watchdog.start()
    try:
        stream = io.StringIO()
        with redirect_stdout(stream):
            if isinstance(index, str):
                tests = unittest.defaultTestLoader.loadTestsFromName(index)
            elif isinstance(index, tuple):
                tests = unittest.defaultTestLoader.loadTestsFromNames(list(index[1]))
            else:
                tests = unittest.TestSuite(GROUPS[index])
            loaded = tests.countTestCases()
            result = run_suite(tests, stream, name)
    finally:
        if watchdog:
            watchdog.cancel()
            os.remove(marker)
    problems, errors = "" if result.wasSuccessful() else stream.getvalue(), len(result.errors)
    if size is not None and loaded != size:
        problems += f"{name}: its worker loaded {loaded} tests, and discovery found {size}\n"
        errors += 1
    return result.testsRun, len(result.failures), errors, len(result.skipped), problems, name, time.perf_counter() - t


def run_suite(tests, stream, name, verbosity=0):
    """Run a suite and return its result. unittest records what a test raises, but lets a `SystemExit` raised in a
    class's or a module's fixture (`setUpClass`, `setUpModule`) end the run: a `sys.exit` there, website/build.py's on a
    moved example among them, would leave this worker and the parent with it, and the run would exit 1 with no summary
    and no line naming the unit (D-2550). It is this suite's error instead, with its traceback."""
    result = unittest.TextTestResult(stream, True, verbosity)
    try:
        result = unittest.TextTestRunner(stream=stream, verbosity=verbosity).run(tests)
    except SystemExit as e:
        stream.write(f"ERROR: {name}: SystemExit({e.code!r}) escaped its tests (a fixture called sys.exit)\n{traceback.format_exc()}\n")
        result.errors.append((tests, traceback.format_exc()))
    return result


def markers(watch):
    """The modules a broken pool's workers were running: {name: text} of those stopped at their deadline, and the
    names of the rest; the markers are removed."""
    hung, running = {}, set()
    for entry in sorted(os.listdir(watch)):
        path = os.path.join(watch, entry)
        with open(path, encoding="utf-8", errors="replace") as source:
            text = source.read()
        os.remove(path)
        if entry.endswith(".hung"):
            name, _, why = text.partition("\n")
            hung[name] = why
        else:
            running.add(text)
    return hung, running - set(hung)


def in_workers(work, jobs, method, watch, deadline, log):
    """Run WORK (indices or names of units) in JOBS workers; return each item's result. A unit that passes its
    deadline is reported as an error with its threads' stacks, and the units its pool was running run again in new
    workers; a unit whose worker died otherwise runs again alone, and is reported as an error if it kills that worker
    too. The progress file gets a module's line once all its units have ended (module_of)."""
    results, pending, alone = {}, list(work), []
    # spawned workers load their units by name, on the import path the discovery left; forked ones inherit it
    initargs = (None if method == "fork" else list(sys.path), watch, deadline)
    left_in = {}
    for item in work:
        left_in[module_of(item)] = left_in.get(module_of(item), 0) + 1
    ended = {}

    def record(item, r):
        results[item] = r
        module = module_of(item)
        done = ended.setdefault(module, [])
        done.append(r)
        if log and len(done) == left_in[module]:
            tests, problems, seconds = sum(x[0] for x in done), "".join(x[4] for x in done), sum(x[6] for x in done)
            log.write(f"{seconds:8.1f} s  {tests:5d} tests  {'ok' if not problems else 'FAIL'}  {module}\n")
            # a failing module's own report follows its line, so a host's artifact says why
            log.write("".join(f"    | {l}\n" for l in problems.splitlines()[-60:]))
            log.flush()

    def pool_run(items, workers):
        """Run ITEMS; True when the pool broke (a worker ended without returning)."""
        broken = False
        # Not a multiprocessing.Pool: its daemonic workers cannot start the processes some tests start.
        with ProcessPoolExecutor(workers, mp_context=multiprocessing.get_context(method), initializer=prepare,
                                 initargs=initargs) as pool:
            futures = {pool.submit(run, item, SIZES.get(item)): item for item in items}
            for future in as_completed(futures):
                try:
                    record(futures[future], future.result())
                except BrokenProcessPool:
                    broken = True
        return broken

    while pending or alone:
        single = None if pending else alone.pop(0)
        items = pending if single is None else [single]
        broken = pool_run(items, jobs if single is None else 1)
        hung, running = markers(watch) if broken else ({}, set())
        for item in items:
            if item not in results and name_of(item) in hung:
                record(item, (0, 0, 1, 0, f"{name_of(item)}: {hung[name_of(item)]}", name_of(item), float(deadline)))
        if single is not None:
            if single not in results:
                record(single, (0, 0, 1, 0, f"{name_of(single)}: its worker process ended without a result, also when "
                                "it ran alone\n", name_of(single), 0.0))
            continue
        left = [item for item in pending if item not in results]
        if broken and not hung:
            if not running:
                # no worker had started a module: nothing new would come of running them again
                for item in left:
                    record(item, (0, 0, 1, 0, f"{name_of(item)}: the workers ended before running it\n", name_of(item), 0.0))
                left = []
            # a worker died with no deadline passed: each module the pool was running runs again alone
            alone += [item for item in left if name_of(item) in running]
            left = [item for item in left if name_of(item) not in running]
        pending = left
    return [results[item] for item in work]


def write_durations(progress):
    """tests/python/durations.json from a progress file: each module's line `SECONDS s  N tests  ok|FAIL  MODULE`."""
    import re
    seconds = {}
    for line in open(progress, encoding="utf-8"):
        m = re.match(r"^ *([0-9.]+) s +\d+ tests +(?:ok|FAIL) +(\S+)$", line)
        if m:
            seconds[m.group(2)] = round(float(m.group(1)), 1)
    table = json.load(open(DURATIONS, encoding="utf-8")) if DURATIONS.exists() else {}
    table["seconds"] = dict(sorted(seconds.items()))
    with open(DURATIONS, "w", encoding="utf-8", newline="") as out:
        out.write(json.dumps(table, indent=1) + "\n")
    print(f"unit: {len(seconds)} module durations written to {DURATIONS.relative_to(ROOT).as_posix()}")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--json", action="store_true", help="write the summary as JSON on stdout")
    import parallel
    # the gate gives the step its share of the cores (FORTIS_JOBS: the unit step runs alone, with all of them)
    ap.add_argument("--jobs", type=int, default=parallel.jobs([], default=min(os.cpu_count() or 1, 8)),
                    help="worker processes (default: the gate's FORTIS_JOBS, else the CPU count, at most 8); 1 runs in this process")
    ap.add_argument("--module-deadline", type=float, default=MODULE_DEADLINE,
                    help=f"seconds one unit (a test, or a class or module run whole) may run in a worker before it is stopped and reported (default {MODULE_DEADLINE})")
    ap.add_argument("--by-module", action="store_true", help="run every module whole in one worker, largest first, as before durations")
    ap.add_argument("--durations-from", metavar="PROGRESS", help="write tests/python/durations.json from a progress file (FORTIS_UNIT_PROGRESS) of a run --by-module, and exit")
    args = ap.parse_args(argv)
    if args.durations_from:
        return write_durations(args.durations_from)
    start = time.perf_counter()
    # Test diagnostics must not corrupt the machine-readable summary on stdout.
    with redirect_stdout(sys.stderr):
        suite = unittest.defaultTestLoader.discover(str(ROOT / "tests" / "python"))
        lost = strays(modules(suite))          # before the run, which empties the suite
        if args.jobs <= 1:
            result = run_suite(suite, sys.stderr, "the suite", verbosity=1)
            counts = (result.testsRun, len(result.failures), len(result.errors), len(result.skipped))
            ok = result.wasSuccessful()
        else:
            # A unit runs in one worker, the longest first. Forked workers inherit the discovered suite and receive
            # indices into it; spawned ones receive a module's name, or a part's label and its tests' ids (start_method).
            units = [(type(g[0]).__module__, g) for g in modules(suite)] if args.by_module else plan(suite, args.jobs)
            GROUPS[:] = [g for _, g in units]
            LABELS[:] = [label for label, _ in units]
            method = start_method()
            work = range(len(GROUPS)) if method == "fork" else [
                label if label == type(g[0]).__module__ else (label, tuple(t.id() for t in g)) for label, g in units]
            MODULE_OF.clear()
            SIZES.clear()
            for item, group in zip(work, GROUPS):
                MODULE_OF[item] = type(group[0]).__module__
                SIZES[item] = len(group)
            # FORTIS_UNIT_PROGRESS names a file that gets a line as each module ends, in the order they end, so that a
            # step stopped at its deadline still shows what had finished and how long each took (tier1.py sets it on
            # the hosts)
            progress = os.environ.get("FORTIS_UNIT_PROGRESS")
            log = open(progress, "a", encoding="utf-8", newline="") if progress else None
            try:
                with tempfile.TemporaryDirectory(prefix="fortis-unit-") as watch:
                    results = in_workers(list(work), args.jobs, method, watch, args.module_deadline, log)
            finally:
                if log:
                    log.close()
            for r in results:
                sys.stderr.write(r[4])
            counts = tuple(sum(r[i] for r in results) for i in range(4))
            ok = counts[1] == 0 and counts[2] == 0
        for name in lost:
            sys.stderr.write(f"unit: tests say they are in {name}, which is no test module: where workers are spawned (macOS) "
                             "they would not run; set the class's __module__ to the module that holds it\n")
    ok = ok and counts[0] > 0 and not lost
    report = {"verdict": "PASS" if ok else "FAIL", "tests": counts[0], "failures": counts[1], "errors": counts[2],
              "skipped": counts[3], "jobs": max(args.jobs, 1), "seconds": round(time.perf_counter() - start, 4)}
    print(json.dumps(report) if args.json else
          f"unit: {report['verdict']} ({report['tests']} tests, {report['jobs']} jobs, {report['seconds']:.4f} s)")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
