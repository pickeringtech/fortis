"""A check's independent cases run at once on the machine's cores, each result in the order of its input.

    import parallel
    n = parallel.jobs(argv)                       # --jobs N, else the gate's FORTIS_JOBS, else the usable cores
    for result in parallel.ordered(one, items, n):              # threads: cases that wait on child processes
        ...
    for result in parallel.ordered(one, items, n, processes=True):   # processes: cases that compute in Python

`ordered` yields `fn(item)` for every item in the order of `items`, whatever order they finish in, so a check that
prints or writes its report from these results gives the same bytes as when it ran its cases one after another.
With one job it calls `fn` in this process, in order, exactly as a plain loop does. A case keeps its own deadline
(its tool's `timeout=`) and writes its files in a temporary directory of its own, as it did when it ran alone.

Threads suit cases that spend their time in child processes (`fortisc`, `bin/fortis`), which run in parallel while
their threads wait. Processes suit cases that compute in Python (the reference checker, the interpreter), which one
interpreter runs on one core: they are forked on Linux, where each worker inherits what the tool loaded before the
pool started (the grammar, the library), and spawned elsewhere, as unit_check.py's workers are (D-2181). `fn` and
every item must then be picklable on a spawned worker (a function at module level), and a result always must be.

The gate gives each step its share of the machine in FORTIS_JOBS (gate.py `cores`), so the steps it runs together
do not start more workers than the machine has cores; run by hand, a tool takes every core it may run on.
"""
import concurrent.futures
import multiprocessing
import os
import sys

ENV = "FORTIS_JOBS"


def cores():
    """The cores this process may run on (its affinity, where the host has one), at least 1."""
    try:
        return max(1, len(os.sched_getaffinity(0)))
    except (AttributeError, OSError):
        return max(1, os.cpu_count() or 1)


def jobs(argv=None, default=None, environ=None):
    """How many cases run at once: `--jobs N` (or `--jobs=N`, `-j N`) in argv; else FORTIS_JOBS, the gate's share for
    the step; else `default`, else the usable cores. Always at least 1."""
    argv = sys.argv[1:] if argv is None else argv
    environ = os.environ if environ is None else environ
    for i, a in enumerate(argv):
        value = None
        if a in ("--jobs", "-j") and i + 1 < len(argv):
            value = argv[i + 1]
        elif a.startswith("--jobs="):
            value = a.split("=", 1)[1]
        if value is not None:
            return max(1, int(cores() if value == "auto" else value))
    if environ.get(ENV, "").strip().isdigit():
        return max(1, int(environ[ENV]))
    return max(1, int(default) if default is not None else cores())


def start_method(platform=None, environ=None):
    """How worker processes start: forked on Linux, spawned elsewhere (macOS cannot fork safely once it has loaded
    system libraries, Windows cannot fork at all). FORTIS_START=fork|spawn chooses, as the unit tests do on purpose."""
    environ = os.environ if environ is None else environ
    if platform is None and environ.get("FORTIS_START") in ("fork", "spawn"):
        return environ["FORTIS_START"]
    return "fork" if (sys.platform if platform is None else platform).startswith("linux") else "spawn"


_TASK = None


def _prepare(fn, path):
    """A worker's start: the task it runs, the import path the tool built (a spawned worker starts without it), and,
    on Linux, an end with its parent: a gate step stopped at its deadline leaves no worker running."""
    global _TASK
    _TASK = fn
    if path is not None:
        sys.path[:] = path
    if sys.platform.startswith("linux"):
        try:
            import ctypes
            import signal
            ctypes.CDLL(None, use_errno=True).prctl(1, int(signal.SIGKILL), 0, 0, 0)    # PR_SET_PDEATHSIG
        except (OSError, AttributeError):
            pass


def _call(item):
    return _TASK(item)


def ordered(fn, items, jobs, processes=False, on_start=None):
    """Yield fn(item) for each item, in the order of `items`, running up to `jobs` at once (threads, or worker
    processes with `processes`). An exception from a case is raised here, at that case's place in the order, as the
    plain loop would raise it; the cases after it are not waited for. `on_start()`, if given, is called once the
    workers have started, before the first result is awaited: a tool starts its own child processes there, so that
    no forked worker inherits the pipes of a child the tool is still reading."""
    items = list(items)
    n = max(1, min(int(jobs), len(items)))
    if n <= 1:
        if on_start:
            on_start()
        for item in items:
            yield fn(item)
        return
    if not processes:
        with concurrent.futures.ThreadPoolExecutor(max_workers=n) as pool:
            futures = [pool.submit(fn, item) for item in items]
            if on_start:
                on_start()
            try:
                for f in futures:
                    yield f.result()
            finally:
                for f in futures:
                    f.cancel()
        return
    method = start_method()
    path = None if method == "fork" else list(sys.path)
    pool = concurrent.futures.ProcessPoolExecutor(n, mp_context=multiprocessing.get_context(method),
                                                  initializer=_prepare, initargs=(fn, path))
    futures = [pool.submit(_call, item) for item in items]
    try:
        if on_start:
            on_start()
        for f in futures:
            yield f.result()
    finally:
        for f in futures:
            f.cancel()
        pool.shutdown(wait=True, cancel_futures=True)


def run_all(fn, items, jobs, processes=False, on_start=None):
    """`ordered` as a list."""
    return list(ordered(fn, items, jobs, processes, on_start))
