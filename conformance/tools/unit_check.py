#!/usr/bin/env python3
"""Discover and run Python unit tests, including under python3 -I, spread across worker processes by module."""
import argparse
from concurrent.futures import ProcessPoolExecutor
from contextlib import redirect_stdout
import io
import json
import multiprocessing
import os
from pathlib import Path
import sys
import time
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


# Set before the workers fork; each receives an index into it, never a pickled test case.
GROUPS = []


def run(index):
    """Run one module's tests; return its counts and the text of any failure."""
    stream = io.StringIO()
    with redirect_stdout(stream):
        result = unittest.TextTestRunner(stream=stream, verbosity=0).run(unittest.TestSuite(GROUPS[index]))
    problems = "" if result.wasSuccessful() else stream.getvalue()
    return result.testsRun, len(result.failures), len(result.errors), len(result.skipped), problems


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--json", action="store_true", help="write the summary as JSON on stdout")
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 1, 8),
                    help="worker processes (default: the CPU count, at most 8); 1 runs in this process")
    args = ap.parse_args(argv)
    start = time.perf_counter()
    # Test diagnostics must not corrupt the machine-readable summary on stdout.
    with redirect_stdout(sys.stderr):
        suite = unittest.defaultTestLoader.discover(str(ROOT / "tests" / "python"))
        if args.jobs <= 1:
            result = unittest.TextTestRunner(stream=sys.stderr, verbosity=1).run(suite)
            counts = (result.testsRun, len(result.failures), len(result.errors), len(result.skipped))
            ok = result.wasSuccessful()
        else:
            # Workers are forked after discovery, so each inherits the imported modules; a module runs in one worker.
            GROUPS[:] = modules(suite)
            # Not a multiprocessing.Pool: its daemonic workers cannot start the processes some tests start.
            with ProcessPoolExecutor(args.jobs, mp_context=multiprocessing.get_context("fork")) as pool:
                results = list(pool.map(run, range(len(GROUPS))))
            for *_, problems in results:
                sys.stderr.write(problems)
            counts = tuple(sum(r[i] for r in results) for i in range(4))
            ok = counts[1] == 0 and counts[2] == 0
    ok = ok and counts[0] > 0
    report = {"verdict": "PASS" if ok else "FAIL", "tests": counts[0], "failures": counts[1], "errors": counts[2],
              "skipped": counts[3], "jobs": max(args.jobs, 1), "seconds": round(time.perf_counter() - start, 4)}
    print(json.dumps(report) if args.json else
          f"unit: {report['verdict']} ({report['tests']} tests, {report['jobs']} jobs, {report['seconds']:.4f} s)")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
