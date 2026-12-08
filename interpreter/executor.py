"""The cooperative executor (DEL-23: Language Reference 12.3–12.6).

Every task of one scope tree runs on one logical thread: a task runs until it completes or `await`s
something pending, and the scheduler then picks the next runnable task in launch order. Tasks are
Python threads that pass a single baton, so the interleaving is deterministic and the evaluator's
recursion stays ordinary. Cancellation is a flag observed only at an `await`: a cancelled task resumes
at its await, raises `CancelSignal`, unwinds (defers, abandon, drops) and completes as cancelled."""
from __future__ import annotations

import contextlib
import threading
import time
from interpreter import output, tracing, request_limits
from typing import Any, List, Optional, Tuple


class CancelSignal(BaseException):
    """Cancellation observed at an await: unwinds the task; never a Fortis Failure (12.4)."""


class DefectSignal(BaseException):
    """A defect (10.8): terminates the task, is never caught, produces no completion value."""
    def __init__(self, kind: str):
        super().__init__(kind)
        self.kind = kind


class TaskStopped(DefectSignal):
    """A descendant of a defective scope tree leaves without cleanup or a second record."""


SCOPE_BOUND = 256            # tasks a scope may hold (launched, not yet joined) and detached tasks a program may queue (PROG-NFR-13)
OBSERVATION_BOUND = 1000     # records the task reporter buffers before overflow becomes visible (PROG-NFR-13)

# How long the main thread waits at a time (`main_wait`, `main_acquire`): a signal's handler runs within this.
SIGNAL_SLICE_S = 0.05


def _on_main_thread() -> bool:
    return threading.current_thread() is threading.main_thread()


def main_wait(event: threading.Event) -> None:
    """Wait until `event` is set. Python runs a signal's handler only on the main thread, between its own steps, and
    where its locks are built on condition variables (macOS: `sys.thread_info.lock` is 'mutex+cond') an untimed wait
    is not interrupted by a signal: SIGTERM or SIGINT then waited for the task the main task awaits, which might
    compute for ever (D-2214). So the main thread waits in slices, and a signal's handler runs within one; any other
    thread waits once, untimed."""
    if _on_main_thread():
        while not event.wait(SIGNAL_SLICE_S):
            pass
    else:
        event.wait()


def main_acquire(lock) -> None:
    """Acquire `lock`, on the main thread in slices, as `main_wait` waits (D-2214)."""
    if _on_main_thread():
        while not lock.acquire(timeout=SIGNAL_SLICE_S):
            pass
    else:
        lock.acquire()


class _HostThread(threading.local):
    """The scheduler whose task a host thread runs, when it is not the program's (D-1872): a served request's own on
    the request's thread, and the scheduler that launched a task on that task's thread."""
    scheduler: Optional["Scheduler"] = None


HOST_THREAD = _HostThread()


@contextlib.contextmanager
def task_of_its_own(interp, name: str):
    """Evaluate the block on this host thread as a task of its own, `name`, under a scheduler of its own: a served
    request's handler, with its own count of live activations (LR 10.8; D-2036). Only this thread sees that scheduler.
    `main` goes on, on its own thread, under the program's, with its own task's frames, stack and count, even while a
    handler still runs beside it after the shutdown deadline (D-1872)."""
    held = HOST_THREAD.scheduler
    sched = Scheduler(interp)
    sched.main.name = name
    HOST_THREAD.scheduler = sched
    try:
        yield sched
    finally:
        HOST_THREAD.scheduler = held


class FutureVal:
    """An async call that has not run: arguments bound, body pending (12.3)."""
    def __init__(self, fname: str, head, body, env, is_try: bool, aspects=()):
        self.fname, self.head, self.body, self.env, self.is_try = fname, head, body, env, is_try
        self.aspects = tuple(aspects)
        self.polled = False
        self.task: Optional["TaskVal"] = None
        # a closure this future owns (launched work, or an async closure a `move f()` call consumed): destroyed when
        # the body has run, or with the future if it never runs (7.9, X-250; D-30)
        self.consumes = None
        self.closure = None
        self.released = False      # its owned arguments and consumed closure were destroyed without running (D-30)
        # the temporaries its launch call made: a directly launched task owns them, and they are destroyed when its
        # body has run, or with it when it is cancelled before it starts (7.9, X-251; D-150.3)
        self.temporaries: list = []

    def display(self) -> str:
        return f"Future({self.fname})"


class TaskVal:
    """A launched future (12.5): linear, awaited inside its scope or detached."""
    def __init__(self, future: Optional[FutureVal], name: str):
        self.future, self.name = future, name
        self.trace_context = tracing.capture()
        self.state = "ready"                  # ready | running | suspended | done
        self.result: Any = None
        self.error: Optional[BaseException] = None
        self.completion = "Completed"         # Completed | Cancelled | Defect
        self.cancelled = False
        self.deadline = None
        self.waiting_on: Optional["TaskVal"] = None
        self.sleep_until: Optional[int] = None
        # parked at `checkpoint()`: the scheduler's progress count when it yielded, None otherwise (12.4; D-1619)
        self.yield_mark: Optional[int] = None
        # suspended in `await m.lock()` until another task's guard unlocks the mutex (12.7; D-1614)
        self.waiting_lock = None
        self.wake = threading.Event()
        self.thread: Optional[threading.Thread] = None
        self.detached = False
        self.parent: Optional["TaskVal"] = None
        self.pending_defect: Optional[DefectSignal] = None
        self.stopped = False
        self.defect_join: Optional[str] = None
        self.scope: Optional["ScopeVal"] = None
        self.executor = "cooperative"          # cooperative | parallel | blocking (12.5)
        self.ignores_cancel = False            # waiting for a cancelled join's futures (12.5)
        # per-task evaluator state
        self.frames: List[Any] = []
        self.stack: List[str] = []
        self.activations = 0              # the task's live activations, which LR 10.8 bounds (X-1299)
        self.holes = 0                    # the interpolation holes its running activation is evaluating, one in another
        # the lambdas and cleanups running, each with the depth of `stack` it runs at: the innermost names the
        # function that writes a log record when nothing was called since (13; D-323)
        self.writers: List[Tuple[str, int]] = []
        self.cleanup_depth = 0
        self.temps: List[dict] = []       # statement temporary scopes (7.9): a stack of {id(value): value}, creation order
        # the values the running statement produced as loans ({id(value): value}): a binding of one holds a loan,
        # and its end destroys nothing (7.3, 12.2; D-338)
        self.lent: dict = {}

    @property
    def cancelled(self) -> bool:
        return self._cancelled or (self.deadline is not None and time.monotonic_ns() >= self.deadline)

    @cancelled.setter
    def cancelled(self, value):
        self._cancelled = value

    @property
    def done(self) -> bool:
        return self.state == "done"

    def display(self) -> str:
        return f"Task({self.name})"


class SleepVal(FutureVal):
    """`clock.sleep(d)` awaited: the task suspends until virtual time reaches `until` (controlled scheduler)."""
    def __init__(self, ns: int):
        super().__init__("Clock.sleep", None, None, None, False)
        self.ns = ns

    def display(self) -> str:
        return f"Sleep({self.ns}ns)"


class JoinVal(FutureVal):
    """`join(a, b)` not yet awaited: both futures run to completion inside the parent when it is (12.5)."""
    def __init__(self, futures: List[FutureVal]):
        super().__init__("join", None, None, None, False)
        self.futures = futures

    def display(self) -> str:
        return "Join"


class ScopeVal:
    def __init__(self, name: str):
        self.name = name
        self.tasks: List[TaskVal] = []

    def display(self) -> str:
        return f"Scope({self.name})"


class Scheduler:
    def __init__(self, interp):
        self.it = interp
        self.main = TaskVal(None, "main")
        self.main.state = "running"
        self.current = self.main
        self.all: List[TaskVal] = []
        self.counter = 0
        self.detached: List[TaskVal] = []
        self.request_started = None
        self.request_deadline = None
        self.now = 0                           # virtual time in nanoseconds; advances only when nothing can run
        # the schedule's progress: launches, starts, completions, cancellations and time advances. A pool task parked
        # at `checkpoint()` is not progress, so tasks that only yield cannot hold virtual time back (D-1619)
        self.progress = 0

    @property
    def now(self):
        return self._now if self.request_started is None else time.monotonic_ns() - self.request_started

    @now.setter
    def now(self, value):
        self._now = value

    # ---- trace ----------------------------------------------------------------
    def trace(self, event: str):
        self.it.trace.append(event)

    # ---- creation ---------------------------------------------------------------
    def launch(self, fut: FutureVal, scope: Optional[ScopeVal], executor: str = "cooperative") -> TaskVal:
        if scope is not None and len(scope.tasks) >= SCOPE_BOUND:
            raise DefectSignal("out_of_memory")      # the scope queue has a declared bound; overflow is a visible defect
        self.counter += 1
        t = TaskVal(fut, f"{fut.fname}#{self.counter}")
        fut.task = t
        fut.polled = True
        t.deadline = self.request_deadline
        t.scope = scope
        t.parent = self.current
        t.executor = executor
        self.all.append(t)
        if scope is not None:
            scope.tasks.append(t)
        self.trace(f"launch {t.name}" + ("" if executor == "cooperative" else f" on {executor}"))
        self.progress += 1
        return t

    def checkpoint(self):
        """`checkpoint()` (12.4): a cancellation point for parallel and blocking tasks, modelled as a yield to
        the scheduler; cooperative tasks observe cancellation only at `await`. The task parks: every other task that
        can run goes first, unstarted ones included; then a parked task that has not yielded since the schedule last
        progressed; and when only parked tasks remain, virtual time advances to the earliest sleeper, so work that
        loops on `checkpoint()` never holds a sleeping task back (D-1619)."""
        me = self.current
        if me.executor == "cooperative":
            return
        self.trace(f"checkpoint {me.name}")
        if me.cancelled:
            self.trace(f"cancelled {me.name}")
            raise CancelSignal()
        me.state = "suspended"
        me.waiting_on, me.sleep_until, me.yield_mark = None, None, self.progress
        nxt = self._runnable()
        if nxt is not None and nxt is not me:
            try:
                self._switch_to(nxt)
            finally:
                me.yield_mark = None
        me.state, me.waiting_on, me.sleep_until, me.yield_mark = "running", None, None, None
        if me.cancelled:
            self.trace(f"cancelled {me.name}")
            raise CancelSignal()

    @output.executor()
    def _body(self, t: TaskVal):
        # Each evaluator task has its own host thread. Capture at launch, not when the scheduler starts it. The thread
        # evaluates under the scheduler that launched the task, a served request's as well as the program's (D-1872).
        held, HOST_THREAD.scheduler = HOST_THREAD.scheduler, self
        try:
            with tracing.activate(t.trace_context), request_limits.activate(t.deadline):
                self._body_active(t)
        finally:
            HOST_THREAD.scheduler = held

    def _body_active(self, t: TaskVal):
        t.wake.wait()
        t.wake.clear()
        try:
            if t.cancelled:
                self.trace(f"cancelled {t.name}")      # cancelled before it started: never polled
                t.completion = "Cancelled"
                if t.future is not None:
                    self.it.not_started(t.future, "supervisor" if t.detached else "abandoned")
            else:
                self.trace(f"start {t.name}")
                self.progress += 1
                t.result = self.it.run_future(t.future)
        except TaskStopped:
            return
        except CancelSignal:
            t.completion = "Cancelled"
        except RecursionError:
            t.error = DefectSignal("stack_exhaustion")
            t.completion = "Defect"
        except BaseException as e:  # noqa: BLE001  (defects and dynamic failures reach the awaiting task)
            t.error = e
            t.completion = "Defect"
        if t.completion == "Defect":
            if isinstance(t.error, DefectSignal) and not hasattr(t.error, "task"):
                t.error.task = t.name
            self.it.poison_task_guards(t)        # the guards it held poison their mutexes (X-952, D-1150)
            self.stop_descendants(t)
        t.state = "done"
        self.trace(f"complete {t.name}")
        self.progress += 1
        if t.detached:
            try:
                self.it.task_completion(t)
            except BaseException as error:  # the host consumer is inside the detached task's defect boundary
                if isinstance(error, DefectSignal) and not hasattr(error, "task"):
                    error.task = t.name
                t.error = error
                t.completion = "Defect"
                self.it.poison_task_guards(t)
                self.stop_descendants(t)
        self._pick_next(t)                       # hand the baton on; this thread ends

    def stop_descendants(self, root: TaskVal, include_detached: bool = False):
        """Retire a defective tree without running user cleanup or leaving parked host threads.

        The evaluator's stacks belong to ``current``. A stopped thread must therefore receive the
        baton alone while its Python finally blocks unwind, and finish before its supervisor resumes.
        No Fortis body resumes: the suspended switch raises TaskStopped before returning to its caller.
        """
        owner = self.current
        try:
            for child in self.all:
                ancestor = child
                while ancestor is not None and ancestor is not root and (include_detached or not ancestor.detached):
                    ancestor = ancestor.parent
                if child is root or ancestor is not root or child.done:
                    continue
                child.stopped = True
                child.state = "done"
                self.current = child
                self.it.poison_task_guards(child)
                if child.thread is not None:
                    child.wake.set()
                    child.thread.join(timeout=10)
                    if child.thread.is_alive():
                        raise RuntimeError(f"executor: stopped task {child.name} did not retire within 10 seconds")
        finally:
            self.current = owner

    def _start_thread(self, t: TaskVal):
        t.thread = threading.Thread(target=self._body, args=(t,), daemon=True)
        t.thread.start()

    # ---- switching ----------------------------------------------------------------
    def _can_run(self, t: TaskVal) -> bool:
        if t.state == "ready":
            return True
        if t.state != "suspended":
            return False
        if t.cancelled and not t.ignores_cancel:
            return True
        if t.waiting_lock is not None:
            return not t.waiting_lock.held or t.waiting_lock.poisoned
        if t.sleep_until is not None:
            return t.sleep_until <= self.now
        return t.waiting_on is None or t.waiting_on.done

    @staticmethod
    def _parked(t: TaskVal) -> bool:
        """A pool task parked at `checkpoint()`, not cancelled: it runs only when no other task can (D-1619)."""
        return t.yield_mark is not None and t.state == "suspended" and not t.cancelled

    def _after_current(self, tasks: List[TaskVal]) -> TaskVal:
        """The first of `tasks` after the current task in launch order, wrapping round: parked tasks take turns."""
        here = self.all.index(self.current) if self.current in self.all else -1
        return next((t for t in tasks if self.all.index(t) > here), tasks[0])

    def _runnable(self, finished: Optional[TaskVal] = None) -> Optional[TaskVal]:
        """Parent first: the task awaiting `finished` resumes before any other task starts; then ready tasks in
        launch order; then any other task that can run (a controlled, deterministic schedule). A task parked at
        `checkpoint()` runs only when no other task can: first one that has not yielded since the schedule last
        progressed; when every parked task has, virtual time advances to the earliest sleeper (12.4; D-1619)."""
        if finished is not None:
            for t in self.all + [self.main]:
                if t.state == "suspended" and t.waiting_on is finished and t is not self.current:
                    return t
        for t in self.all:
            if self._can_run(t) and not self._parked(t):
                return t
        if self.main.state == "suspended" and self._can_run(self.main) and self.main is not self.current:
            return self.main
        if self.current.state == "suspended" and self._can_run(self.current) and not self._parked(self.current):
            return self.current                  # only the waiting task itself can go on (its deadline has passed)
        parked = [t for t in self.all if self._parked(t)]
        stale = [t for t in parked if t.yield_mark != self.progress]
        if stale:
            return self._after_current(stale)
        # nothing else can run: advance virtual time to the earliest sleeper (controlled scheduler)
        sleepers = [t for t in self.all + [self.main] if t.state == "suspended" and t.sleep_until is not None and not t.cancelled]
        if sleepers:
            until = min(t.sleep_until for t in sleepers)
            self.now = until
            if self.request_started is not None:
                wake = self.request_started + until
                if self.request_deadline is not None:
                    wake = min(wake, self.request_deadline)
                time.sleep(max(0, wake - time.monotonic_ns()) / 1e9)
                self.now = time.monotonic_ns() - self.request_started
            self.trace(f"time {self.now // 1_000_000}ms")
            self.progress += 1
            return self._runnable()
        if parked:
            return self._after_current(parked)   # only parked work remains: it goes on, in turn
        return None

    def _switch_to(self, t: TaskVal):
        me = self.current
        self.current = t
        if t.state == "ready":
            t.state = "running"
            self._start_thread(t)
        else:
            t.state = "running"
            self.trace(f"resume {t.name}")
        t.wake.set()
        if me.state != "done":
            main_wait(me.wake)               # the main task waits in slices: a signal ends it (D-2214)
            me.wake.clear()
            if me.stopped:
                raise TaskStopped("runtime_invariant")
            self.current = me
            if me.pending_defect is not None:
                if me.defect_join is not None:
                    self.trace(f"join {me.defect_join}")
                raise me.pending_defect

    def _pick_next(self, finished: TaskVal):
        """A task finished: wake whoever can run next (ready tasks in launch order, then a suspended task
        whose awaited task is done, then the main task)."""
        if isinstance(finished.error, DefectSignal) and not finished.detached:
            # Stop the scope tree at the first raised defect. Wake only its parent;
            # propagation through the parent's suspended stack runs no user cleanup.
            nxt = finished.parent or self.main
            nxt.pending_defect = finished.error
            if nxt.waiting_on is finished:
                nxt.defect_join = finished.name
        else:
            nxt = self._runnable(finished)
        if nxt is None:
            raise RuntimeError("executor: no runnable task")
        self.current = nxt
        if nxt.state == "ready":
            nxt.state = "running"
            self._start_thread(nxt)
        else:
            nxt.state = "running"
            self.trace(f"resume {nxt.name}")
        nxt.wake.set()

    def block_until(self, target: Optional[TaskVal], until: Optional[int] = None, observe_cancel: bool = True):
        """The current task waits for `target` to complete, or for virtual time `until` (an await):
        suspend, run the other tasks, resume when the condition holds or the task is cancelled (unless
        `observe_cancel` is false: a cancelled `join` still waits for both of its futures, 12.5)."""
        me = self.current
        def satisfied():
            if target is not None:
                return target.done
            return self.now >= until
        me.ignores_cancel = not observe_cancel
        try:
            self._wait(me, target, until, satisfied, observe_cancel)
        finally:
            me.ignores_cancel = False

    def _wait(self, me, target, until, satisfied, observe_cancel):
        while not satisfied():
            if me.cancelled and observe_cancel:
                raise CancelSignal()
            me.state = "suspended"
            me.waiting_on = target
            me.sleep_until = until
            self.trace(f"suspend {me.name}")
            nxt = self._runnable()
            if nxt is None or nxt is me:
                if target is not None and target.state == "ready":
                    nxt = target
                elif nxt is me:
                    me.state, me.waiting_on, me.sleep_until = "running", None, None
                    continue
                else:
                    raise RuntimeError(f"executor: {me.name} waits for something that cannot progress")
            self._switch_to(nxt)
            me.waiting_on, me.sleep_until = None, None
            me.state = "running"
            if me.cancelled and observe_cancel:
                raise CancelSignal()

    def has_task(self, t) -> bool:
        """Whether `t` is a task of this executor (a served request's executor holds only its own)."""
        return t is self.main or any(x is t for x in self.all)

    def wait_for_lock(self, lock):
        """`await m.lock()` while another task of this executor holds the lock: suspend until it is unlocked; a
        cancellation is observed here, as at any await (12.4, 12.7; D-1614)."""
        me = self.current
        me.waiting_lock = lock
        try:
            self._wait(me, None, None, lambda: not lock.held or lock.poisoned, True)
        except CancelSignal:
            self.trace(f"cancelled {me.name}")
            raise
        finally:
            me.waiting_lock = None

    # ---- cancellation and joins -----------------------------------------------------
    def cancel(self, t: TaskVal):
        if not t.done and not t.cancelled:
            t.cancelled = True
            self.trace(f"cancel {t.name}")
            self.progress += 1

    def join(self, t: TaskVal):
        """Run `t` to completion from the current task (a scope exit or an await)."""
        if not t.done:
            self.block_until(t)
        self.trace(f"join {t.name}")
        self.it.raise_child_defect(t)
        if t.error is not None:
            raise t.error

    def detach(self, t: TaskVal):
        if len(self.detached) >= SCOPE_BOUND:
            raise DefectSignal("out_of_memory")      # the detached-task queue has a declared bound (PROG-NFR-13)
        self.detached.append(t)
        t.detached = True
        self.trace(f"detach {t.name}")
        if t.done:
            self.it.task_completion(t)

    def drain_detached(self, observe_cancel: bool = True):
        """The supervisor waits for each detached task in detach order. A served request's executor drains its own
        when the handler ends, past its deadline too, without observing the request's cancellation (D-1834)."""
        for t in list(self.detached):
            if not t.done:
                self.block_until(t, observe_cancel=observe_cancel)
