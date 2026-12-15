"""The host's job runner (Platform 5.5, jobs and schedules; v1.1, X-1410), the peer of `fortis-runtime/src/jobs.rs`:
the jobs and schedules an `application` head lists in `jobs:`, kept in memory, in the process (the owner's decision of 9
December: in memory; `every:` and `cron:` in UTC; waiting runs dropped at shutdown, with a record; a schedule requires
`Clock`). Both languages run the case table `tests/cases/jobs/runner.json`.

`Core` is the runner's state, with time given to every step, so the same steps give the same runs on every backend:

- **A run** is one enqueued payload (`Queue[T].enqueue`, trigger `queue`) or one occurrence of a schedule (trigger
  `schedule`), with its ID (32 hexadecimal digits, as a request's), its attempt (from 1), the job time it falls due and
  the order of its first enqueueing. It waits until it is due and its job has a free slot (`concurrency:`); runs start
  in the order they fell due, ties in the order of first enqueueing.
- **A failure** with attempts left waits `min(backoff * 2^(n-1), maxBackoff)` after the n-th attempt, then runs again
  with the same payload and ID (`retrying`); otherwise the run has `failed`. A defect is not retried.
- **A schedule** falls due at each occurrence after the server starts (`every: D`: the whole multiples of `D` after the
  Unix epoch; `cron:`, the cron text's instants in UTC); an occurrence is in progress from the moment it falls due until
  it succeeds or fails for the last time, and one that falls due while the previous is in progress is `skipped`. A host
  behind by several runs the latest and skips the others. Nothing before the start is caught up.
- **The bound** (`queue:`): at most that many runs of a job waiting (queued, or waiting to retry); `enqueue` then
  fails `job.full`, and once the host has begun to stop, `job.stopping`.
- **A stop** drops every waiting run, counted per job (`job.dropped`); runs in flight go on, and a run that fails after
  the stop is not retried.

Two drivers run a core: `Driver` (a test's: `start` runs nothing by itself, `runJobs()` and `advance(by:)` run what is
due in job time, on the program's thread, one at a time) and `Pool` (production's: `run` runs everything on the host's
own workers, on the clock's time)."""
from __future__ import annotations

import secrets
import threading
import time
from dataclasses import dataclass, field
from typing import Callable, Dict, List, Optional, Tuple

FULL = "job.full"
STOPPING = "job.stopping"
TIMEOUT = "job.timeout"
UNFINISHED = "job.unfinished"
DROPPED = "job.dropped"
DEFECT = "runtime.defect"
# the most runs one `runJobs()` or `advance(by:)` runs, past which it fails `job.unfinished` (a job that enqueues itself
# forever)
MAX_RUNS = 10_000
RULE = "PLAT-05-06"
STILL_RUNNING = "job still running at the shutdown deadline"
DROPPED_MESSAGE = "waiting runs dropped at shutdown"


@dataclass
class Spec:
    """A job or schedule the head lists: its module-qualified name, `job` or `schedule`, and its properties."""
    name: str
    kind: str = "job"
    attempts: int = 1
    backoff_ns: int = 1_000_000_000
    max_backoff_ns: int = 600_000_000_000
    timeout_ns: Optional[int] = None
    concurrency: int = 1
    queue: int = 1000
    every_ns: Optional[int] = None
    cron: Optional[str] = None
    payload: Optional[str] = None          # a job's payload type, by the name the program keys it under


@dataclass
class Run:
    id: str
    job: int
    payload: Optional[str]
    attempt: int
    due: int
    seq: int
    trigger: str
    parent: object = None                  # the trace context it was enqueued under (a span's parent)


@dataclass
class Ended:
    """What one step of a run came to: `succeeded`, `retrying` (with the wait), `failed` (with the code) or `skipped`
    (an occurrence that never ran: no run)."""
    job: int
    outcome: str
    run: Optional[Run] = None
    failure: Optional[str] = None
    retry_ns: Optional[int] = None


def retry_wait(spec: Spec, attempt: int) -> int:
    """The wait after the `attempt`-th attempt failed: `backoff` doubled for each attempt before it, at most
    `maxBackoff`; no jitter, so a test's times are exact."""
    wait = spec.backoff_ns
    for _ in range(1, attempt):
        if wait >= spec.max_backoff_ns:
            break
        wait *= 2
    return min(wait, spec.max_backoff_ns)


def next_occurrence(spec: Spec, after: int) -> Optional[int]:
    """The schedule's first occurrence strictly after the instant `after` (nanoseconds since the Unix epoch, UTC)."""
    if spec.every_ns:
        return (after // spec.every_ns + 1) * spec.every_ns
    if spec.cron is not None:
        return cron_next(spec.cron, after)
    return None


def cron_next(text: str, after: int) -> Optional[int]:
    """The cron text's first instant strictly after `after`, in UTC: the checkers' parser (checker/cron.py, which
    fortis_runtime::cron ports), which refuses a text that never fires when the program is checked."""
    from checker import cron
    parsed = _CRONS.get(text)
    if parsed is None:
        parsed = _CRONS[text] = cron.parse(text)
    return cron.next_after(parsed, after // 1_000_000_000) * 1_000_000_000


_CRONS: Dict[str, object] = {}


def fresh_id() -> str:
    return secrets.token_hex(16)


class Core:
    """The runner's state (the module comment). Not thread-safe: `Pool` and `Driver` hold their own lock around it."""

    def __init__(self, specs: List[Spec], now: int, ids: Callable[[], str] = fresh_id):
        self.specs = specs
        self.ids = ids
        self.waiting: List[Run] = []
        self.running = [0] * len(specs)
        self.flight: Dict[str, Run] = {}
        self.in_progress = [False] * len(specs)
        self.next_at: List[Optional[int]] = [next_occurrence(s, now) if s.kind == "schedule" else None for s in specs]
        self.seq = 0
        self.stopping = False

    def index(self, name: str) -> int:
        return next(i for i, s in enumerate(self.specs) if s.name == name)

    def enqueue(self, job: int, payload: Optional[str], now: int, parent=None) -> Optional[str]:
        """A payload's run, due now; or the failure's code (`job.full`, `job.stopping`)."""
        if self.stopping:
            return STOPPING
        if self.waiting_count(job) >= self.specs[job].queue:
            return FULL
        self.seq += 1
        self.waiting.append(Run(self.ids(), job, payload, 1, now, self.seq, "queue", parent))
        return None

    def tick(self, now: int) -> List[Ended]:
        """The occurrences fallen due by `now`: the latest of each schedule's is queued unless one is in progress;
        every other is skipped."""
        if self.stopping:
            return []
        out: List[Ended] = []
        for j, spec in enumerate(self.specs):
            at = self.next_at[j]
            if at is None or at > now:
                continue
            due = []
            while at is not None and at <= now:
                due.append(at)
                at = next_occurrence(spec, at)
            self.next_at[j] = at
            for _ in due[:-1]:
                out.append(Ended(j, "skipped"))
            if self.in_progress[j]:
                out.append(Ended(j, "skipped"))
                continue
            self.in_progress[j] = True
            self.seq += 1
            self.waiting.append(Run(self.ids(), j, None, 1, due[-1], self.seq, "schedule"))
        return out

    def take(self, now: int) -> Optional[Run]:
        """The next run to start at `now`: due, of a job with a free slot, the earliest due, then the first enqueued."""
        if self.stopping:
            return None
        best = None
        for r in self.waiting:
            if r.due <= now and self.running[r.job] < self.specs[r.job].concurrency:
                if best is None or (r.due, r.seq) < (best.due, best.seq):
                    best = r
        if best is not None:
            self.waiting.remove(best)
            self.running[best.job] += 1
            self.flight[best.id] = best
        return best

    def put_back(self, run: Run) -> None:
        """A run taken and not started goes back to wait, as it was."""
        self.running[run.job] -= 1
        self.flight.pop(run.id, None)
        self.waiting.append(run)

    def finish(self, run: Run, now: int, failure: Optional[str], defect: bool = False) -> Ended:
        """A run's attempt ended at `now`, with the failure's code or None."""
        self.running[run.job] -= 1
        self.flight.pop(run.id, None)
        spec = self.specs[run.job]
        if failure is None:
            self.in_progress[run.job] = False
            return Ended(run.job, "succeeded", run)
        if not defect and run.attempt < spec.attempts and not self.stopping:
            wait = retry_wait(spec, run.attempt)
            self.waiting.append(Run(run.id, run.job, run.payload, run.attempt + 1, now + wait, run.seq, run.trigger, run.parent))
            return Ended(run.job, "retrying", run, failure, wait)
        self.in_progress[run.job] = False
        return Ended(run.job, "failed", run, failure)

    def next_event(self, now: int) -> Optional[int]:
        """The first instant after `now` at which something falls due: a retry, or a schedule's occurrence; none once
        stopping."""
        if self.stopping:
            return None
        times = [r.due for r in self.waiting if r.due > now] + [t for t in self.next_at if t is not None and t > now]
        return min(times) if times else None

    def stop(self) -> List[Tuple[int, int]]:
        """Begin to stop: the scheduler stops, and each job's waiting runs are dropped, (job, count) for each that had
        some, in the head's order."""
        self.stopping = True
        out = []
        for j in range(len(self.specs)):
            n = self.waiting_count(j)
            if n:
                out.append((j, n))
        self.waiting = []
        return out

    def waiting_count(self, job: int) -> int:
        return sum(1 for r in self.waiting if r.job == job)

    def in_flight(self) -> List[Run]:
        return list(self.flight.values())


# ---- the outcome a run reports ------------------------------------------------------------------------------------

OUTCOMES = ("succeeded", "retrying", "failed", "skipped")
VARIANTS = {"succeeded": "Succeeded", "retrying": "Retrying", "failed": "Failed", "skipped": "Skipped"}


@dataclass
class Report:
    """One step the runner reports, as the record, the metrics and a test's `JobRun` see it."""
    name: str
    outcome: str
    attempt: int
    code: Optional[str]
    trigger: str
    run: Optional[str] = None
    duration_ns: Optional[int] = None
    retry_ns: Optional[int] = None


def report(core: Core, e: Ended, duration_ns: Optional[int]) -> Report:
    spec = core.specs[e.job]
    if e.run is None:
        return Report(spec.name, "skipped", 1, None, "schedule")
    return Report(spec.name, e.outcome, e.run.attempt, e.failure, e.run.trigger, e.run.id, duration_ns, e.retry_ns)


def attempt(lock, core: Core, run: Run, now: Callable[[], int], execute, emit) -> Report:
    """One attempt of `run`, taken from `core` under `lock`: run by `execute`, ended at `now()`, and reported through
    `emit` (its record and its count). It runs in a span of its own when tracing is on (Platform 6.6): `INTERNAL`,
    named `job` and the job's name, a child of the span that enqueued it, or a new trace for a schedule's run; its
    record carries that trace."""
    from interpreter import tracing
    spec = core.specs[run.job]
    with tracing.activate(run.parent):
        span = tracing.start(f"job {spec.name}", 1, {"fortis.job.name": spec.name, "fortis.job.attempt": run.attempt,
                                                     "fortis.job.trigger": run.trigger})
        try:
            started = time.monotonic_ns()
            failure, defect = execute(run)
            # a run past its `timeout:` fails `job.timeout`, its result discarded, and is retried as any failure is
            if failure is None and spec.timeout_ns is not None and time.monotonic_ns() - started >= spec.timeout_ns:
                failure = TIMEOUT
            with lock:
                e = core.finish(run, now(), failure, defect)
            if span is not None and failure is not None:
                span.error(failure)
            return emit(report(core, e, time.monotonic_ns() - started))
        finally:
            tracing.finish(span)


# ---- a test's driver ----------------------------------------------------------------------------------------------

class Unfinished(Exception):
    """`runJobs()` or `advance(by:)` ran `MAX_RUNS` and found more due."""


class Driver:
    """A started server's jobs (LR 14's test form): nothing runs by itself. `run_jobs` runs, on the caller's thread and
    one at a time, every run due at the job time, those they enqueue included, until none is due; `advance` moves job
    time, stopping at each instant something falls due on the way. `execute(run)` runs one attempt and gives (the
    failure's code or None, whether it was a defect); `emit(report)` writes its record and counts it."""

    def __init__(self, core: Core, now: int):
        self.core = core
        self.now = now
        self.lock = threading.RLock()

    def enqueue(self, job: int, payload: Optional[str], parent=None) -> Optional[str]:
        with self.lock:
            return self.core.enqueue(job, payload, self.now, parent)

    def _due(self, execute, emit, out: List[Report]) -> None:
        while True:
            with self.lock:
                for e in self.core.tick(self.now):
                    out.append(emit(report(self.core, e, None)))
                run = self.core.take(self.now)
            if run is None:
                return
            if sum(1 for r in out if r.outcome != "skipped") >= MAX_RUNS:
                with self.lock:
                    self.core.put_back(run)
                raise Unfinished()
            out.append(attempt(self.lock, self.core, run, lambda: self.now, execute, emit))

    def run_jobs(self, execute, emit) -> List[Report]:
        out: List[Report] = []
        self._due(execute, emit, out)
        return out

    def advance(self, by_ns: int, execute, emit) -> List[Report]:
        out: List[Report] = []
        target = self.now + max(0, by_ns)
        while True:
            with self.lock:
                at = self.core.next_event(self.now)
            if at is None or at > target:
                break
            self.now = at
            self._due(execute, emit, out)
        self.now = target
        self._due(execute, emit, out)
        return out

    def stop(self) -> List[Tuple[int, int]]:
        with self.lock:
            return self.core.stop()

    def in_flight(self) -> List[Run]:
        with self.lock:
            return self.core.in_flight()


# ---- production's pool --------------------------------------------------------------------------------------------

class Pool:
    """`run`'s jobs: `workers` threads of the host's own, each taking the next run due on the clock's time (UTC
    nanoseconds), so a run never takes a request's worker. Each sleeps until the next instant something falls due, or
    until an enqueue or an ended run wakes it."""

    def __init__(self, core: Core, workers: int, execute, emit, clock: Callable[[], int] = time.time_ns):
        self.core = core
        self.execute, self.emit, self.clock = execute, emit, clock
        self.cond = threading.Condition()
        self.threads = [threading.Thread(target=self._work, daemon=True, name=f"fortis-job-{i}") for i in range(max(1, workers))]

    def begin(self) -> None:
        for t in self.threads:
            t.start()

    def enqueue(self, job: int, payload: Optional[str], parent=None) -> Optional[str]:
        with self.cond:
            code = self.core.enqueue(job, payload, self.clock(), parent)
            if code is None:
                self.cond.notify()
            return code

    def _work(self) -> None:
        while True:
            with self.cond:
                while True:
                    if self.core.stopping:
                        return
                    now = self.clock()
                    skipped = self.core.tick(now)
                    run = self.core.take(now)
                    if skipped or run is not None:
                        break
                    at = self.core.next_event(now)
                    self.cond.wait(None if at is None else max(0.001, (at - now) / 1e9))
            for e in skipped:
                self.emit(report(self.core, e, None))
            if run is None:
                continue
            attempt(self.cond, self.core, run, self.clock, self.execute, self._emit)

    def _emit(self, rep: Report) -> Report:
        with self.cond:
            self.cond.notify_all()                 # a slot is free, or a retry waits
        return self.emit(rep)

    def stop(self) -> List[Tuple[int, int]]:
        with self.cond:
            dropped = self.core.stop()
            self.cond.notify_all()
            return dropped

    def in_flight(self) -> List[Run]:
        with self.cond:
            return self.core.in_flight()

    def wait_idle(self, timeout_s: float) -> List[Run]:
        """After `stop`: wait until no run is in flight, or the deadline; those still running."""
        until = time.monotonic() + max(0.0, timeout_s)
        with self.cond:
            while self.core.flight:
                left = until - time.monotonic()
                if left <= 0:
                    break
                self.cond.wait(min(left, 0.05))
            return self.core.in_flight()
