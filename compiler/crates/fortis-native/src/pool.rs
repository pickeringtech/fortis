//! The blocking pool and the CPU worker pool of natively lowered programs (Language Reference 12.5, 12.7; D-1526,
//! D-1810).
//!
//! `launchBlocking` work whose captures and result own `Send` values runs on a pool of OS threads, so blocking calls in
//! sibling tasks overlap; `launchParallel` work whose arguments and result do, and whose body suspends only at
//! `checkpoint()`, runs on the CPU worker pool, as many threads as the cores, so sibling CPU work runs at once (the
//! lowering decides both, `fortis-lower` `pool.rs`). Both pools work alike. The program keeps the logical schedule
//! of the interpreter and the VM. The work runs in segments, from one `checkpoint()` to the next, and each segment
//! waits for its turn: the scheduler grants it when it reaches the task (`task.rs`, `drive_child`), waits for it to
//! end, and then releases what the segment wrote (console output, records and trace events), which the pool thread
//! holds meanwhile. So the output and the trace are the interpreter's, and a cancellation the logical schedule
//! delivers at a checkpoint is observed there. The scheduler also parks the work at a checkpoint by the rule work on
//! its own thread keeps, so a loop on `checkpoint()` never holds virtual time back (`task.rs` `poll_pooled`; D-1831).
//!
//! While the scheduler waits for one segment, pooled work launched after it that is waiting for its turn may run its
//! next segment early, unless it is parked at a checkpoint the logical schedule holds: that is where sibling calls
//! overlap. Such a segment is speculative. Each segment records whether it went on (`Segment::went_on`); when the
//! logical schedule cancels the task at its turn, or never starts it, a segment that went on before that is dropped
//! with what it wrote and how the work ended, and the task ends as the interpreter's (12.4, 12.7; X-1251, X-1253,
//! X-1315, X-1321, for review). Every record the work writes is held with its segment and counted against the run's
//! one bound when the scheduler releases it (`hold_record`, `hold_event`; X-1322).
//!
//! A piece of work keeps its thread from its first segment to its end, so what it keeps in thread-local state
//! between checkpoints stays with it. Threads start on first use, up to `BOUND`; work that finds every thread busy
//! runs on the scheduler's thread, as before (X-1252, for review). A program that launches no pooled work starts
//! no thread (PROG-NFR-14). A thread is never killed: a scope waits for its work (12.4, 12.5).

use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

/// The most OS threads the blocking pool runs at once (LR 12.5's bounded blocking pool).
pub const BOUND: usize = 64;

/// The pool a piece of work runs on (12.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `launchBlocking`'s, of at most `BOUND` threads
    Blocking,
    /// `launchParallel`'s, of `parallel_workers()` threads
    Parallel,
}

/// The CPU worker pool's size forced by the process (0: not forced).
static FORCED: AtomicUsize = AtomicUsize::new(0);

/// The most threads the CPU worker pool runs at once: `FORTIS_PARALLEL_WORKERS` when it names a number from 1 to
/// 1024, else the cores this process may use (12.5; D-1810).
pub fn parallel_workers() -> usize {
    let forced = FORCED.load(Ordering::SeqCst);
    if forced > 0 {
        return forced;
    }
    static WORKERS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *WORKERS.get_or_init(|| {
        std::env::var("FORTIS_PARALLEL_WORKERS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| (1..=1024).contains(n))
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
    })
}

/// Force the CPU worker pool's size for the rest of the process (`0` restores the default), as
/// `FORTIS_PARALLEL_WORKERS` does from the start; work already on a thread keeps it.
pub fn force_parallel_workers(workers: usize) {
    FORCED.store(workers, Ordering::SeqCst);
}

/// What the work produced: its value, or `None` when it observed cancellation.
pub(crate) type Value = Option<Box<dyn Any + Send>>;
/// The work's future, made and polled on one thread.
pub(crate) type Work = Pin<Box<dyn Future<Output = Value>>>;
/// The work as launched: it makes its future where it runs, so the future never crosses threads; only the captures
/// it owns and its result do.
pub(crate) type Make = Box<dyn FnOnce() -> Work + Send>;

// ---- threads --------------------------------------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send>;

struct Threads {
    idle: Vec<mpsc::Sender<Job>>,
    started: usize,
    /// threads running a job now
    busy: usize,
    /// threads stopped for good by work that ended the process, whose run the logical schedule dropped (`end_work`)
    stopped: usize,
}

static BLOCKING: Mutex<Threads> = Mutex::new(Threads { idle: Vec::new(), started: 0, busy: 0, stopped: 0 });
static PARALLEL: Mutex<Threads> = Mutex::new(Threads { idle: Vec::new(), started: 0, busy: 0, stopped: 0 });
static STARTED: AtomicUsize = AtomicUsize::new(0);

fn threads(kind: Kind) -> &'static Mutex<Threads> {
    match kind {
        Kind::Blocking => &BLOCKING,
        Kind::Parallel => &PARALLEL,
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pooled work running now, not waiting for its turn, and the most that ran at once over the run.
static AT_ONCE: AtomicUsize = AtomicUsize::new(0);
static MOST_AT_ONCE: AtomicUsize = AtomicUsize::new(0);

fn starts_running() {
    let now = AT_ONCE.fetch_add(1, Ordering::SeqCst) + 1;
    MOST_AT_ONCE.fetch_max(now, Ordering::SeqCst);
}

fn stops_running() {
    AT_ONCE.fetch_sub(1, Ordering::SeqCst);
}

/// The most pieces of pooled work that ran at once over the run, none of them waiting for its turn: what shows that
/// sibling tasks ran in parallel without timing them (LR 12.5; X-1451).
pub fn most_at_once() -> usize {
    MOST_AT_ONCE.load(Ordering::SeqCst)
}

/// When the environment variable `FORTIS_POOL_REPORT` is set, a line on standard error at the end of the run saying how
/// many pieces of pooled work ran at once at most (LR 12.5; X-1451).
pub fn report() {
    if std::env::var_os("FORTIS_POOL_REPORT").is_some_and(|v| !v.is_empty()) {
        fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("pool: at most {} pieces of pooled work ran at once", most_at_once()));
    }
}

/// OS threads the pools have started over the run (the runtime inventory).
pub fn threads_started() -> usize {
    STARTED.load(Ordering::Relaxed)
}

/// OS threads the pool `kind` has started over the run.
#[cfg(test)]
pub(crate) fn started_in(kind: Kind) -> usize {
    lock(threads(kind)).started
}

/// Whether every thread the pools have started waits for work.
#[cfg(test)]
pub(crate) fn every_thread_is_idle() -> bool {
    [Kind::Blocking, Kind::Parallel].into_iter().all(|kind| {
        let threads = lock(threads(kind));
        threads.idle.len() + threads.stopped == threads.started && threads.busy == 0
    })
}

/// Run `job` on an idle thread of the pool `kind`, or on a new one, while fewer than the pool's bound run a job; the
/// job comes back when they all do.
fn spawn(kind: Kind, job: Job) -> Result<(), Job> {
    let pool = threads(kind);
    let bound = match kind {
        Kind::Blocking => BOUND,
        Kind::Parallel => parallel_workers(),
    };
    let mut threads = lock(pool);
    if threads.busy >= bound {
        return Err(job);
    }
    let mut job = job;
    while let Some(idle) = threads.idle.pop() {
        match idle.send(job) {
            Ok(()) => {
                threads.busy += 1;
                return Ok(());
            }
            Err(mpsc::SendError(back)) => job = back,
        }
    }
    let (tx, rx) = mpsc::channel::<Job>();
    let mine = tx.clone();
    // a pool thread gets the program thread's stack, sized for the call-depth bound (LR 10.8; X-1299)
    let stack = crate::stack::pool_stack();
    let name = match kind {
        Kind::Blocking => "fortis-blocking",
        Kind::Parallel => "fortis-parallel",
    };
    let spawned = std::thread::Builder::new().name(name.into()).stack_size(stack).spawn(move || {
        crate::stack::pool_thread(stack);
        while let Ok(job) = rx.recv() {
            starts_running();
            PLACE.with(|p| *p.borrow_mut() = Some((kind, mine.clone())));
            job();
            // a job that ended without publishing an end (`run` always publishes one) gives its place back here
            give_place_back(false);
            stops_running();
        }
    });
    if spawned.is_err() {
        return Err(job);
    }
    threads.started += 1;
    threads.busy += 1;
    STARTED.fetch_add(1, Ordering::Relaxed);
    tx.send(job).map_err(|mpsc::SendError(back)| back)
}

thread_local! {
    /// The place in its pool that this thread's job holds, until the job gives it back (`give_place_back`).
    static PLACE: RefCell<Option<(Kind, mpsc::Sender<Job>)>> = const { RefCell::new(None) };
}

/// Test only: a pause between a work's end being published and its thread's next step, which widens the window in
/// which a place given back after the end would still be taken (D-3172).
#[cfg(test)]
pub(crate) static END_PAUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
fn end_pause() {
    let ms = END_PAUSE_MS.load(Ordering::SeqCst);
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[cfg(not(test))]
fn end_pause() {}

/// Give this thread's place in its pool back, once: back to the idle threads, or, when `stopped`, as a thread that
/// never runs again (`end_work`). A pooled work gives its place back before it publishes how it ended, so once its
/// scheduler sees the end, the place is free: a scope that waited for its work leaves the pool with every place
/// that work held (D-3172).
fn give_place_back(stopped: bool) {
    let Some((kind, sender)) = PLACE.with(|p| p.borrow_mut().take()) else { return };
    let mut threads = lock(threads(kind));
    threads.busy -= 1;
    if stopped {
        threads.stopped += 1;
    } else {
        threads.idle.push(sender);
    }
}

/// The places of the pool `kind` that no thread holds now.
#[cfg(test)]
pub(crate) fn places_free(kind: Kind) -> usize {
    let bound = match kind {
        Kind::Blocking => BOUND,
        Kind::Parallel => parallel_workers(),
    };
    bound.saturating_sub(lock(threads(kind)).busy)
}

// ---- one piece of work ------------------------------------------------------------------------------------------

/// What ends a segment.
pub(crate) enum End {
    /// the work reached `checkpoint()` uncancelled and waits for its next turn
    Checkpoint,
    Done(Value),
    /// a defect or a dynamic check ended the work; the process ends when the scheduler reaches it
    Ending(Ending),
    /// a Rust panic (a test build unwinds), resumed on the scheduler's thread
    Panic(Box<dyn Any + Send>),
}

/// How a defect or a dynamic check raised in pooled work ends the process.
pub enum Ending {
    Defect,
    Dynamic(String),
}

/// What a segment wrote, in its order.
pub(crate) enum Event {
    Trace(String),
    /// a formatted record, and whether the reporter's bound never drops it (`records::never_dropped` of its fields)
    Record(String, bool),
    /// an observation event, counted and written as `records::event_with` writes it (D-2090)
    Observation(crate::records::HeldEvent),
    Output(fortis_runtime::output::Held),
}

pub(crate) struct Segment {
    pub events: Vec<Event>,
    pub end: End,
    /// the work went on from where the segment began: it started (its first segment), or it resumed past its
    /// checkpoint without observing a cancellation there. A segment that went on before its task's turn, when the
    /// logical schedule then cancels the task at that turn, is speculative and dropped (`task.rs` `poll_pooled`;
    /// X-1321)
    pub went_on: bool,
}

enum Phase {
    /// launched, not yet on a thread
    Waiting(Make),
    /// on a pool thread, which takes the work from here when it starts
    Running(Option<Make>),
    /// run on the scheduler's thread instead, or dropped unstarted
    Taken,
}

struct State {
    phase: Phase,
    /// segments the work may run
    granted: usize,
    /// segments it has ended
    finished: usize,
    /// segments the scheduler has released
    released: usize,
    /// its last segment has ended
    ended: bool,
    segments: VecDeque<Segment>,
}

/// One piece of pooled work, shared by its scheduler and its pool thread.
pub struct Slot {
    kind: Kind,
    state: Mutex<State>,
    changed: Condvar,
    cancelled: AtomicBool,
    /// the work may start before its task's turn, while the scheduler waits on other work (`task.rs`
    /// `release_others`); work whose captures a task that never starts consumes does not (`at_turn`)
    early: AtomicBool,
    /// the work may go on past a checkpoint before its task's turn; work that does not unwind silently does not
    /// (`no_ahead`): a cancellation the logical schedule delivers at that checkpoint would drop the run, and with it the
    /// `defer` blocks, `cleanup`s and `abandon`s its unwinding there runs (12.4; D-3096)
    ahead: AtomicBool,
}

impl Slot {
    pub(crate) fn new(kind: Kind, make: Make) -> Arc<Slot> {
        Arc::new(Slot {
            kind,
            state: Mutex::new(State { phase: Phase::Waiting(make), granted: 0, finished: 0, released: 0, ended: false, segments: VecDeque::new() }),
            changed: Condvar::new(),
            cancelled: AtomicBool::new(false),
            early: AtomicBool::new(true),
            ahead: AtomicBool::new(true),
        })
    }

    /// The work starts at its task's turn, never earlier: what it captures holds a failure or a value with a
    /// `cleanup`, which its scope consumes as the interpreter does if the task never starts (12.3, 12.5; D-1809).
    /// Its later segments wait for their turns too (`no_ahead`), since such work does not unwind silently (D-3096).
    pub(crate) fn at_turn(&self) {
        self.early.store(false, Ordering::SeqCst);
        self.ahead.store(false, Ordering::SeqCst);
    }

    /// The work never goes on past a checkpoint before its task's turn, so a cancellation there unwinds it at that
    /// turn, running its `defer` blocks, `cleanup`s and `abandon`s as the interpreter does (D-3096).
    pub(crate) fn no_ahead(&self) {
        self.ahead.store(false, Ordering::SeqCst);
    }

    /// Whether the work may start before its task's turn.
    pub(crate) fn starts_early(&self) -> bool {
        self.early.load(Ordering::SeqCst)
    }

    /// The scheduler cancelled the task: the work observes it at its next checkpoint (12.4).
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether the work is still waiting for a thread.
    pub(crate) fn waiting(&self) -> bool {
        matches!(lock(&self.state).phase, Phase::Waiting(_))
    }

    /// The work, to run on the scheduler's thread or to drop unstarted.
    pub(crate) fn take(&self) -> Option<Make> {
        let mut state = lock(&self.state);
        match std::mem::replace(&mut state.phase, Phase::Taken) {
            Phase::Waiting(make) => Some(make),
            other => {
                state.phase = other;
                None
            }
        }
    }

    /// Hand the work to a pool thread, granting its first segment. False when every thread is busy (the work stays
    /// waiting) or it is no longer waiting.
    pub(crate) fn submit(self: &Arc<Self>, setup: Setup) -> bool {
        let mut state = lock(&self.state);
        if !matches!(state.phase, Phase::Waiting(_)) {
            return false;
        }
        let slot = self.clone();
        if spawn(self.kind, Box::new(move || run(slot, setup))).is_err() {
            return false;
        }
        // the thread takes the work when it starts, which is after this lock is released
        let Phase::Waiting(make) = std::mem::replace(&mut state.phase, Phase::Taken) else { unreachable!() };
        state.phase = Phase::Running(Some(make));
        state.granted = state.granted.max(1);
        drop(state);
        self.changed.notify_all();
        true
    }

    /// Segments the scheduler has released.
    pub(crate) fn released(&self) -> usize {
        lock(&self.state).released
    }

    /// The scheduler reached the task: the work may run its next segment.
    pub(crate) fn grant_next(&self) {
        let mut state = lock(&self.state);
        state.granted = state.granted.max(state.released + 1);
        drop(state);
        self.changed.notify_all();
    }

    /// While the scheduler waits on other work: a running piece waiting for its turn may run one more segment (the
    /// scheduler chooses which, `task.rs` `release_others`).
    pub(crate) fn release_early(&self) {
        if !self.ahead.load(Ordering::SeqCst) {
            return;
        }
        let mut state = lock(&self.state);
        if matches!(state.phase, Phase::Running(_)) && !state.ended && state.granted == state.finished {
            state.granted += 1;
            drop(state);
            self.changed.notify_all();
        }
    }

    /// The next ended segment, waiting up to `wait` for one.
    pub(crate) fn next(&self, wait: Duration) -> Option<Segment> {
        let mut state = lock(&self.state);
        if state.segments.is_empty() {
            state = self.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
        let segment = state.segments.pop_front();
        if segment.is_some() {
            state.released += 1;
        }
        segment
    }

    // ---- the pool thread's side

    fn wait_turn(&self, index: usize) {
        let state = lock(&self.state);
        if state.granted > index {
            return;
        }
        // the work's thread runs no task while it waits for its turn: a lock it holds is not given back meanwhile
        stops_running();
        crate::task::idle(move || {
            let mut state = state;
            while state.granted <= index {
                state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        });
        starts_running();
    }

    fn finish(&self, segment: Segment) {
        let mut state = lock(&self.state);
        if !matches!(segment.end, End::Checkpoint) {
            state.ended = true;
        }
        state.segments.push_back(segment);
        state.finished += 1;
        drop(state);
        self.changed.notify_all();
    }
}

// ---- the pool thread --------------------------------------------------------------------------------------------

/// What pooled work takes on from the thread that launched it.
pub struct Setup {
    name: String,
    /// the task's identity, which a mutex records for its holder (12.7)
    identity: (u64, usize),
    tracing: bool,
    records: crate::records::Settings,
    /// the request's deadline, a cancellation (12.4)
    deadline: Option<Instant>,
    /// the request's limits, which the HTTP client and the data kit read
    limits: Option<Instant>,
    trace: Option<fortis_runtime::tracing::Context>,
    #[cfg(all(feature = "http", feature = "data"))]
    session: fortis_runtime::sessions::Context,
}

impl Setup {
    /// Capture the launching thread's settings for the task `name`.
    pub(crate) fn capture(name: String, identity: (u64, usize), deadline: Option<Instant>, trace: Option<fortis_runtime::tracing::Context>) -> Setup {
        Setup {
            name,
            identity,
            tracing: crate::trace::tracing(),
            records: crate::records::settings(),
            deadline,
            limits: fortis_runtime::request_limits::deadline(),
            trace,
            #[cfg(all(feature = "http", feature = "data"))]
            session: fortis_runtime::sessions::capture(),
        }
    }
}

struct Worker {
    name: String,
    identity: (u64, usize),
    slot: Arc<Slot>,
    deadline: Option<Instant>,
    events: Vec<Event>,
    /// the current segment went on from where it began (`Segment::went_on`)
    went_on: bool,
}

thread_local! {
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
}

/// The pool thread's settings while it runs one piece of work.
struct Entered {
    _records: crate::records::Adopted,
    _limits: fortis_runtime::request_limits::Guard,
    _trace: fortis_runtime::tracing::Guard,
    #[cfg(all(feature = "http", feature = "data"))]
    _session: fortis_runtime::sessions::Guard,
    _output: fortis_runtime::output::Hold,
}

impl Drop for Entered {
    fn drop(&mut self) {
        WORKER.with(|w| w.borrow_mut().take());
    }
}

fn enter(slot: &Arc<Slot>, setup: Setup) -> Entered {
    crate::trace::set_tracing(setup.tracing);
    WORKER.with(|w| *w.borrow_mut() = Some(Worker { name: setup.name, identity: setup.identity, slot: slot.clone(), deadline: setup.deadline, events: Vec::new(), went_on: false }));
    Entered {
        _records: crate::records::adopt(setup.records),
        _limits: fortis_runtime::request_limits::activate(setup.limits),
        _trace: fortis_runtime::tracing::activate(setup.trace),
        #[cfg(all(feature = "http", feature = "data"))]
        _session: fortis_runtime::sessions::activate(setup.session),
        _output: fortis_runtime::output::hold(|item| {
            if let Err(Event::Output(item)) = hold(Event::Output(item)) {
                fortis_runtime::output::release(item);
            }
        }),
    }
}

/// The segment that ends with `end`: what it wrote and whether it went on; the next segment starts afresh.
fn segment(end: End) -> Segment {
    let (events, went_on) = WORKER.with(|w| {
        w.borrow_mut().as_mut().map(|w| (std::mem::take(&mut w.events), std::mem::take(&mut w.went_on))).unwrap_or_default()
    });
    Segment { events, end, went_on }
}

/// On a pool thread, the work goes on from where its segment began: it starts, or `checkpoint()` lets it resume
/// uncancelled (`Segment::went_on`).
pub(crate) fn went_on() {
    WORKER.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            w.went_on = true;
        }
    });
}

/// The work on its pool thread: each segment waits for its turn, then runs to the next checkpoint or to the end.
fn run(slot: Arc<Slot>, setup: Setup) {
    let make = match &mut lock(&slot.state).phase {
        Phase::Running(make) => make.take().expect("pooled work handed to its thread once"),
        _ => unreachable!("pooled work runs once it is handed to a thread"),
    };
    let _stack = crate::stack::own_base();
    let entered = enter(&slot, setup);
    let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        slot.wait_turn(0);
        went_on();
        let mut work = make();
        let mut cx = Context::from_waker(Waker::noop());
        let mut index = 0;
        loop {
            match work.as_mut().poll(&mut cx) {
                Poll::Ready(value) => return End::Done(value),
                Poll::Pending => {
                    slot.finish(segment(End::Checkpoint));
                    index += 1;
                    slot.wait_turn(index);
                }
            }
        }
    }))
    .unwrap_or_else(End::Panic);
    let last = segment(end);
    drop(entered);
    give_place_back(false);
    slot.finish(last);
    end_pause();
}

fn hold(event: Event) -> Result<(), Event> {
    WORKER.with(|w| match w.borrow_mut().as_mut() {
        Some(w) => {
            w.events.push(event);
            Ok(())
        }
        None => Err(event),
    })
}

/// On a pool thread, hold a trace event for the scheduler; elsewhere it comes back.
pub(crate) fn hold_trace(text: String) -> Result<(), String> {
    hold(Event::Trace(text)).map_err(|e| match e {
        Event::Trace(text) => text,
        _ => unreachable!(),
    })
}

/// On a pool thread, hold a formatted record for the scheduler, which counts it against the record bound when it
/// releases it (`kept`: the bound never drops it); elsewhere it comes back. Every record pooled work writes reaches
/// the scheduler so, and none is counted on the pool thread (D-2090).
pub(crate) fn hold_record(line: String, kept: bool) -> Result<(), String> {
    hold(Event::Record(line, kept)).map_err(|e| match e {
        Event::Record(line, _) => line,
        _ => unreachable!(),
    })
}

/// On a pool thread, hold an observation event for the scheduler, as `hold_record` holds a record; elsewhere it comes
/// back (D-2090).
pub(crate) fn hold_event(event: crate::records::HeldEvent) -> Result<(), crate::records::HeldEvent> {
    hold(Event::Observation(event)).map_err(|e| match e {
        Event::Observation(event) => event,
        _ => unreachable!(),
    })
}

/// Whether this thread is running pooled work.
pub(crate) fn on_worker() -> bool {
    WORKER.with(|w| w.borrow().is_some())
}

/// The identity of the task whose work this pool thread runs (12.7).
pub(crate) fn worker_identity() -> Option<(u64, usize)> {
    WORKER.with(|w| w.borrow().as_ref().map(|w| w.identity))
}

/// The name of the task whose work this pool thread runs.
pub(crate) fn worker_name() -> Option<String> {
    WORKER.with(|w| w.borrow().as_ref().map(|w| w.name.clone()))
}

/// On a pool thread, whether its task is cancelled: by its scope or `abandon`, or by the request's deadline.
pub(crate) fn worker_cancelled() -> Option<bool> {
    WORKER.with(|w| {
        w.borrow().as_ref().map(|w| w.slot.cancelled.load(Ordering::SeqCst) || w.deadline.is_some_and(|d| Instant::now() >= d))
    })
}

/// A defect or a dynamic check in pooled work: the work stops here, and its scheduler ends the process when it
/// reaches it, after releasing what precedes it (10.8). Off the pool, this returns.
pub fn end_work(ending: Ending) {
    let slot = WORKER.with(|w| w.borrow().as_ref().map(|w| w.slot.clone()));
    if let Some(slot) = slot {
        // the process ends from the scheduler's thread when the logical schedule reaches this work. A run the schedule
        // drops instead (12.4) goes on without this thread, which is never resumed: it gives its place in the pool back
        // before its end is published, so later work finds one as soon as its scope has ended (D-3097, D-3172), and
        // runs no task meanwhile, so a lock its work holds is never waited for (`task::Runner`)
        give_place_back(true);
        slot.finish(segment(End::Ending(ending)));
        end_pause();
        stops_running();
        crate::task::idle(|| loop {
            std::thread::park();
        });
    }
}

/// Release a segment's events on the scheduler's thread, in their order.
pub(crate) fn release(events: Vec<Event>) {
    for event in events {
        match event {
            Event::Trace(text) => crate::trace::record(|| text),
            Event::Record(line, kept) => crate::records::emit_line(line, kept),
            Event::Observation(event) => event.write(),
            Event::Output(item) => fortis_runtime::output::release(item),
        }
    }
}

#[cfg(test)]
mod tests {
    /// The runtime types the lowering treats as plain data (fortis-lower pool.rs) can cross to a pool thread; a type
    /// that stopped being `Send` would fail to compile here, not in a user's program (E-INT-002).
    fn send<T: Send + 'static>() {}
    fn sync<T: Sync + 'static>() {}

    #[test]
    fn the_runtime_types_the_lowering_pools_are_send() {
        use crate::host::*;
        send::<Console>();
        send::<Clock>();
        send::<Network>();
        send::<Process>();
        send::<Environment>();
        send::<Supervisor>();
        send::<SecretAccess>();
        send::<RawSql>();
        send::<FileSystem>();
        send::<Path>();
        send::<File>();
        send::<Secret<String>>();
        send::<crate::Failure>();
        send::<crate::failure::Report>();
        send::<crate::AtomicInt>();
        send::<crate::AtomicBool>();
        send::<crate::text::Builder>();
        send::<crate::Decimal>();
        send::<crate::Duration>();
        send::<crate::Timestamp>();
        send::<crate::OrderedMap<String, Vec<i64>>>();
        send::<crate::OrderedSet<String>>();
        send::<crate::Outcome<Option<(String, Vec<u8>)>>>();
        // shared ownership and synchronisation are thread-safe (Appendix C.1; D-1809)
        send::<crate::Shared<crate::AtomicInt>>();
        send::<crate::Shared<crate::Mutex<Vec<String>>>>();
        send::<crate::WeakRef<crate::Mutex<i64>>>();
        send::<crate::Mutex<crate::OrderedMap<String, i64>>>();
        sync::<crate::Shared<crate::Mutex<Vec<String>>>>();
        sync::<crate::Mutex<String>>();
        #[cfg(feature = "http")]
        {
            send::<crate::http::Client>();
            send::<crate::http::Response>();
            send::<crate::http::Header>();
            send::<crate::http::Session>();
            send::<crate::http::CsrfToken>();
        }
        #[cfg(feature = "data")]
        send::<crate::data::Database>();
    }
}
