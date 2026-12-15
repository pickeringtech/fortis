//! Structured concurrency for natively lowered programs (Language Reference 12; Appendix C.1 `async func`, `scope`,
//! `launchParallel`; DEL-39).
//!
//! A Fortis `async func` lowers to a Rust `async fn` whose result is `Async<T>`: `Err(Cancelled)` is the
//! cancellation exit, an ordinary path on which the lowered code runs its deferred blocks and `abandon`. A `scope`
//! owns the futures launched on it, so a cooperative child may borrow the parent's locals; awaiting a task drives
//! the scope's children in launch order until that task completes, which is the definitional interpreter's
//! parent-first schedule (interpreter/executor.py). One thread polls the root (the main task); when every task is
//! pending, virtual time advances to the earliest sleeper (the controlled scheduler). `launchBlocking` work whose
//! captures and result own `Send` values runs on the blocking pool's OS threads, and `launchParallel` work whose
//! arguments and result do and whose body suspends only at `checkpoint()` on the CPU worker pool's, a segment at a
//! time on this schedule, so sibling work runs at once while the output and the trace keep the logical order
//! (`pool.rs`; LR 12.5, 12.7; D-1526, D-1810); other pool work runs here, labelled by its executor.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

/// The cancellation exit of an async function (12.4): never a Failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

pub type Async<T> = Result<T, Cancelled>;

/// An unpolled Fortis future keeps its originating function beside its unboxed state machine.
/// IntoFuture lets Rust pin that state machine at the await site, without unsafe projection or allocation.
pub struct FutureValue<F> {
    pub name: &'static str,
    pub future: F,
}
impl<F: Future> FutureValue<join_tree::Leaf<F>> {
    pub fn new(name: &'static str, future: F) -> Self { Self { name, future: join_tree::Leaf::new(name, future) } }
}
impl<F> crate::show::Show for FutureValue<F> {
    fn show(&self) -> String { format!("Future({})", self.name) }
}
impl<F: Future> std::future::IntoFuture for FutureValue<F> {
    type Output = F::Output;
    type IntoFuture = F;
    fn into_future(self) -> F { self.future }
}

/// An opaque Rust callable still owns a typed Fortis environment. Its generated consumer is
/// invoked only when the completed-result consumer drops it, never by polling its body.
#[derive(Clone)]
pub struct OwnedEnvironment<T, C: FnOnce(T, &str)> {
    value: Option<T>,
    consume: Option<C>,
}
impl<T, C: FnOnce(T, &str)> OwnedEnvironment<T, C> {
    pub fn new(value: T, consume: C) -> Self { Self { value: Some(value), consume: Some(consume) } }
    pub fn take(mut self) -> T { self.value.take().unwrap() }
}
impl<T, C: FnOnce(T, &str)> std::ops::Deref for OwnedEnvironment<T, C> {
    type Target = T;
    fn deref(&self) -> &T { self.value.as_ref().unwrap() }
}
impl<T, C: FnOnce(T, &str)> std::ops::DerefMut for OwnedEnvironment<T, C> {
    fn deref_mut(&mut self) -> &mut T { self.value.as_mut().unwrap() }
}
thread_local! {
    static ENVIRONMENT_CONSUMER: Cell<Option<&'static str>> = const { Cell::new(None) };
}
struct EnvironmentConsumer(Option<&'static str>);
impl Drop for EnvironmentConsumer {
    fn drop(&mut self) { ENVIRONMENT_CONSUMER.set(self.0); }
}
impl<T, C: FnOnce(T, &str)> Drop for OwnedEnvironment<T, C> {
    fn drop(&mut self) {
        if let Some(reported_by) = ENVIRONMENT_CONSUMER.get() {
            if let Some(value) = self.value.take() {
                // The callback explicitly walks its owned parts; unrelated drops in user cleanup
                // must not inherit this context.
                let _context = EnvironmentConsumer(ENVIRONMENT_CONSUMER.replace(None));
                self.consume.take().unwrap()(value, reported_by);
            }
        }
    }
}
/// Destroy a closure or cold future under the result owner's reporting context.
pub fn consume_environment<T>(value: T, reported_by: &str) {
    let reported_by = match reported_by {
        "supervisor" => "supervisor",
        "abandoned" => "abandoned",
        _ => crate::defect("runtime_invariant"),
    };
    let _context = EnvironmentConsumer(ENVIRONMENT_CONSUMER.replace(Some(reported_by)));
    drop(value);
}
#[path = "task_join.rs"]
mod join_tree;
pub use join_tree::{join_values, FutureTree};
pub use join_tree::{first, rest, Choice}; // N4 (D-1617): a future returned from several `return`s

/// Tasks a scope may hold, and detached tasks a program may queue (PROG-NFR-13).
pub const SCOPE_BOUND: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ready,
    Running,
    Suspended,
    Done,
}

struct TaskInfo {
    name: String,
    state: State,
    cancelled: bool,
    detached: bool,
    completion: &'static str,
    executor: &'static str,
    trace_context: Option<fortis_runtime::tracing::Context>,
    /// blocking work for the pool's threads (D-1526)
    pool: Option<std::sync::Arc<crate::pool::Slot>>,
    /// pooled work parked at `checkpoint()`: the schedule's progress when it parked, as inline work's `checkpoint()`
    /// keeps it (X-1151; D-1831)
    parked: Option<u64>,
    /// its live activations while another task runs (LR 10.8; X-1299): `drive_child` swaps them in and out
    depth: usize,
}

#[derive(Default)]
struct Exec {
    tasks: Vec<TaskInfo>,
    /// the tasks being polled, innermost last (the current task is the last; empty: main)
    stack: Vec<usize>,
    counter: usize,
    /// virtual nanoseconds
    now: i64,
    request_clock: Option<fortis_runtime::request_limits::TaskClock>,
    /// the earliest deadline of the sleepers registered since the last time advance (a single value, so that a
    /// sleep allocates nothing, C.3)
    next_wake: Option<i64>,
    /// bumps on every state change, so a driver knows whether a pass made progress
    progress: u64,
    /// the bumps of `progress` that were pool work parking at `checkpoint()`: the rest is the schedule's progress,
    /// which a parked task waits for before it goes on (D-1619)
    yields: u64,
    /// virtual time has just advanced: the woken tasks run first, the children in launch order before the main task,
    /// and pool work parked at `checkpoint()` waits for them (D-1613, D-1619)
    woke: bool,
    /// this executor's identity, distinct for each served request's (a mutex records its holder's, 12.7; D-1614)
    serial: u64,
    /// set for the root's idle pass: nothing progressed, so each open scope runs its runnable children
    idle: bool,
    /// the `join` future being polled inline (its trace name; it runs in the current task)
    alias: Option<(&'static str, usize)>,
    detached: Vec<Pin<Box<dyn Future<Output = ()>>>>,
    /// the tasks whose blocking work is for the pool's threads, in launch order
    pooled: Vec<usize>,
    /// the task that most recently ran user code (`MAIN` for the main task): switching to a suspended task from
    /// another is a `resume`, a sleeper that simply continues is not
    last: usize,
    /// the executor of a request's handler ([`Serving`]): its main task is the request's, named `request`
    request: bool,
}

const MAIN: usize = usize::MAX;

thread_local! {
    static EXEC: RefCell<Exec> = RefCell::new(Exec { last: MAIN, ..Default::default() });
}

/// The executors made over the run, on every thread: one count for the process, so no two executors on two threads
/// (two served requests, a scheduler and a pool) ever share an identity, which a mutex compares for its holder (D-1614;
/// deep review of 11 December, P1-6.2; D-3165).
static SERIALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A new executor's identity: each served request's executor has its own (D-1614).
fn next_serial() -> u64 {
    SERIALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// The running task's identity, which a mutex records for its holder: its executor and its task (12.7; D-1614).
/// Pooled work has its task's, on its own thread.
pub fn identity() -> (u64, usize) {
    if let Some(identity) = crate::pool::worker_identity() {
        return identity;
    }
    (with(|e| e.serial), me())
}

/// A thread that runs Fortis tasks, as the holder of a lock knows it (12.7; D-1809): whether it runs one now. A lock
/// held by a task on another thread that is running is given back without the waiting task giving way, so
/// `lockBlocking` waits for it; one held by a task whose thread waits (the scheduler waiting for pooled work, a pool
/// thread waiting for its turn) is the deadlock.
#[derive(Clone, Debug)]
pub struct Runner(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Runner {
    pub(crate) fn same(&self, other: &Runner) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn running(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

thread_local! {
    static RUNNER: Runner = Runner(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
}

/// This thread, as a lock's holder knows it.
pub fn runner() -> Runner {
    RUNNER.with(|r| r.clone())
}

/// This thread runs no task while `wait` waits.
pub(crate) fn idle<R>(wait: impl FnOnce() -> R) -> R {
    RUNNER.with(|r| r.0.store(false, std::sync::atomic::Ordering::SeqCst));
    let out = wait();
    RUNNER.with(|r| r.0.store(true, std::sync::atomic::Ordering::SeqCst));
    out
}

/// `await m.lock()` (12.7; D-1614): `attempt` gives the lock's outcome, or None while another task of this executor
/// holds it; meanwhile the task is suspended, and a cancellation is observed as at any await.
pub fn lock_wait<R>(mut attempt: impl FnMut() -> Option<R>) -> impl Future<Output = Async<R>> {
    let mut suspended = false;
    std::future::poll_fn(move |_cx| {
        if cancelled() {
            resumed();
            trace(|| format!("cancelled {}", current_name()));
            return Poll::Ready(Err(Cancelled));
        }
        if let Some(r) = attempt() {
            if suspended {
                resumed();
            }
            return Poll::Ready(Ok(r));
        }
        if !suspended {
            suspended = true;
            trace(|| format!("suspend {}", current_name()));
        }
        Poll::Pending
    })
}

fn me() -> usize {
    with(|e| e.alias).map_or_else(|| current().unwrap_or(MAIN), |(_, n)| alias_id(n))
}

/// The identity of a `join` future polled inline, for the switch detection of `resume` events.
fn alias_id(n: usize) -> usize {
    (MAIN >> 1) + n
}

/// The current task resumes after a suspension: a `resume` event when another task ran meanwhile. On a pool thread
/// nothing: the scheduler records the switch when it releases the work's next segment.
fn resumed() {
    if crate::pool::on_worker() {
        return;
    }
    let id = me();
    let switched = with(|e| {
        let s = e.last != id;
        e.last = id;
        s
    });
    if switched {
        trace(|| format!("resume {}", current_name()));
    }
}

fn with<R>(f: impl FnOnce(&mut Exec) -> R) -> R {
    EXEC.with(|e| f(&mut e.borrow_mut()))
}

/// Record a scheduler event when tracing; the event text is formatted only then, so an untraced run allocates
/// nothing for it.
fn trace(event: impl FnOnce() -> String) {
    crate::trace::record(event);
}

/// The name of the task running now (`main` outside any task), for a defect record.
pub fn running_task() -> String {
    current_name()
}

/// The task whose activations count now (`MAIN` outside any task): an inline `join` runs in it.
pub(crate) fn depth_owner() -> usize {
    current().unwrap_or(MAIN)
}

/// An activation of a task that is not running ended (its future dropped while another task runs): its count goes
/// down where the executor keeps it.
pub(crate) fn release_depth(task: usize) {
    with(|e| {
        if let Some(t) = e.tasks.get_mut(task) {
            t.depth = t.depth.saturating_sub(1);
        }
    });
}

/// A task's name (`fname#n`), for traces and records.
fn task_name(id: usize) -> String {
    with(|e| e.tasks[id].name.clone())
}

fn bump() {
    with(|e| e.progress += 1);
}

fn current() -> Option<usize> {
    with(|e| e.stack.last().copied())
}

fn current_name() -> String {
    if let Some(name) = crate::pool::worker_name() {
        return name;
    }
    if let Some((f, n)) = with(|e| e.alias) {
        return format!("{f}#{n}");
    }
    with(|e| e.stack.last().map_or_else(|| if e.request { "request" } else { "main" }.to_string(), |&t| e.tasks[t].name.clone()))
}

/// A request's handler runs as a task of its own while this guard lives (LR 10.8; D-2036): on an executor of its own,
/// whose main task a defect record names `request`, with a count of live activations of its own, never the count of
/// the task that sent the request, as on the interpreter and the VM. The enclosing executor and count come back when
/// it drops. The generated `Handlers::call` holds one for each call.
pub struct Serving {
    previous: Option<Exec>,
    depth: usize,
}

impl Serving {
    pub fn enter() -> Serving {
        let previous = with(|e| std::mem::replace(e, Exec { last: MAIN, serial: next_serial(), request: true, ..Default::default() }));
        Serving { previous: Some(previous), depth: crate::stack::swap_depth(0) }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        let previous = self.previous.take().expect("the enclosing executor");
        with(|e| *e = previous);
        crate::stack::swap_depth(self.depth);
    }
}

/// Whether the current task has been cancelled (main never is).
pub fn cancelled() -> bool {
    if let Some(cancelled) = crate::pool::worker_cancelled() {
        return cancelled;
    }
    with(|e| e.request_clock.is_some_and(|c| c.expired()) || e.stack.last().is_some_and(|&t| e.tasks[t].cancelled))
}

/// The trace of the run (scheduler events), when `FORTIS_TRACE` is set.
pub fn take_trace() -> Vec<String> {
    crate::trace::take()
}

/// The run's trace as one JSON record on standard error (`executor-trace`), when `FORTIS_TRACE` is set; the
/// conformance harness compares it with a fixture's `execute-trace`.
pub fn flush_trace() {
    crate::trace::flush();
}

/// Tasks launched over the run (the runtime inventory and the thread probe).
pub fn launched() -> usize {
    with(|e| e.tasks.len())
}

/// OS threads the blocking pool has started over the run (D-1526): none in a program that launches no pooled work.
pub fn threads_started() -> usize {
    crate::pool::threads_started()
}

fn noop_cx<R>(f: impl FnOnce(&mut Context<'_>) -> R) -> R {
    let mut cx = Context::from_waker(Waker::noop());
    f(&mut cx)
}

// ---- the root ---------------------------------------------------------------------------------------------------

/// Run the main task's future to completion under the controlled scheduler, the detached tasks whenever it is
/// suspended (D-1165); then those still running.
pub fn block_on<F: Future>(fut: F) -> F::Output {
    let _output_executor = fortis_runtime::output::Executor::enter();
    let mut fut = std::pin::pin!(fut);
    let out = loop {
        let before = with(|e| e.progress);
        if with(|e| e.woke) {
            // virtual time has advanced: an idle pass first, so each open scope runs its woken children in launch
            // order before the main task resumes, as the interpreter and the VM do (D-1613); it repeats while they
            // make progress, and pool work parked at `checkpoint()` waits until they stop (D-1619)
            with(|e| e.idle = true);
            let r = noop_cx(|cx| fut.as_mut().poll(cx));
            with(|e| e.idle = false);
            if let Poll::Ready(v) = r {
                break v;
            }
            if with(|e| e.progress) == before {
                run_detached();
            }
            if with(|e| e.progress) == before {
                with(|e| e.woke = false);
            }
            continue;
        }
        match noop_cx(|cx| fut.as_mut().poll(cx)) {
            Poll::Ready(v) => break v,
            Poll::Pending => {
                if with(|e| e.progress) == before {
                    // an idle pass: every open scope runs its runnable children (`Scope::waiting`)
                    with(|e| e.idle = true);
                    let r = noop_cx(|cx| fut.as_mut().poll(cx));
                    with(|e| e.idle = false);
                    if let Poll::Ready(v) = r {
                        break v;
                    }
                    // the detached tasks run while the main task is suspended, as on the VM and the interpreter,
                    // not only once it has ended (12.5; D-1165)
                    run_detached();
                    if with(|e| e.progress) == before {
                        if !advance_time() {
                            crate::dynamic("executor: the main task waits for something that cannot progress");
                        }
                        with(|e| e.woke = true);
                    }
                }
            }
        }
    };
    // the main task has ended: its woken phase is over, so parked detached work is not held (D-1619)
    with(|e| e.woke = false);
    drain_detached();
    out
}

/// Run a request on its own cooperative executor, restoring an enclosing application/test executor afterwards.
pub fn request<F, T>(fut: F, deadline: Option<std::time::Instant>) -> Async<T>
where F: Future<Output = Async<T>> {
    struct Restore(Option<Exec>);
    impl Drop for Restore {
        fn drop(&mut self) { with(|e| *e = self.0.take().unwrap()); }
    }
    let previous = with(|e| std::mem::replace(e, Exec {
        last: MAIN, serial: next_serial(), request: true, request_clock: Some(fortis_runtime::request_limits::TaskClock::new(deadline)), ..Default::default()
    }));
    let _restore = Restore(Some(previous));
    block_on(awaited(fut))
}

/// Nothing can run: virtual time advances to the earliest sleeper. False when there is none.
fn advance_time() -> bool {
    let next = with(|e| {
        let n = e.next_wake.take();
        n
    });
    match next {
        Some(t) => {
            with(|e| {
                e.now = e.request_clock.map_or(t.max(e.now), |clock| clock.wait_until(t));
                e.progress += 1;
            });
            trace(|| format!("time {}ms", with(|e| e.now) / 1_000_000));
            true
        }
        None => false,
    }
}

/// One pass over the detached tasks, in detach order, while the main task is suspended and its scopes' children
/// cannot run (12.5; D-1165): each runs until it completes or suspends, and a completed one leaves the list, so the
/// Supervisor's wait at the end joins only those still running. A task detached meanwhile joins the list's end.
fn run_detached() {
    let mut list = with(|e| std::mem::take(&mut e.detached));
    if list.is_empty() {
        return;
    }
    list.retain_mut(|f| {
        if noop_cx(|cx| f.as_mut().poll(cx)).is_ready() {
            bump();
            false
        } else {
            true
        }
    });
    with(|e| {
        let later = std::mem::take(&mut e.detached);
        list.extend(later);
        e.detached = list;
    });
}

/// The Supervisor's wait at the program's end (15, 12.5): the main task waits for each detached task in detach
/// order; meanwhile the detached tasks run in detach order, and the main task resumes first when the one it waits
/// for completes.
fn drain_detached() {
    let mut list: Vec<Option<Pin<Box<dyn Future<Output = ()>>>>> = with(|e| std::mem::take(&mut e.detached)).into_iter().map(Some).collect();
    for target in 0..list.len() {
        if list[target].is_none() {
            continue;
        }
        trace(|| format!("suspend {}", current_name()));
        'scan: loop {
            let before = with(|e| e.progress);
            for i in 0..list.len() {
                let Some(f) = list[i].as_mut() else { continue };
                if noop_cx(|cx| f.as_mut().poll(cx)).is_ready() {
                    list[i] = None;
                    bump();
                    if i == target {
                        break 'scan;
                    }
                    continue 'scan;
                }
            }
            if with(|e| e.progress) == before && !advance_time() {
                crate::dynamic("executor: a detached task waits for something that cannot progress");
            }
        }
        resumed();
    }
}

/// Takeable fields let a completed cleanup class run its cleanup before consuming
/// fields in declaration order, without unsafe moves or allocation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompletedField<T>(Option<T>);
impl<T> CompletedField<T> {
    pub fn new(value: T) -> Self { Self(Some(value)) }
    pub fn take(&mut self) -> T { self.0.take().expect("completed field consumed once") }
}
impl<T> std::ops::Deref for CompletedField<T> {
    type Target = T;
    fn deref(&self) -> &T { self.0.as_ref().expect("live completed field") }
}
impl<T> std::ops::DerefMut for CompletedField<T> {
    fn deref_mut(&mut self) -> &mut T { self.0.as_mut().expect("live completed field") }
}
impl<T: crate::Show> crate::Show for CompletedField<T> {
    fn show(&self) -> String { (**self).show() }
}

// ---- tasks and scopes ---------------------------------------------------------------------------------------------

/// A launched future (12.5): a typed handle on the scope that owns the future.
pub struct Task<'s, 'a, T> {
    id: usize,
    scope: &'s Scope<'a>,
    _t: PhantomData<fn() -> T>,
}

/// `Task(name#n)`, as the interpreter displays a task.
impl<T> crate::show::Show for Task<'_, '_, T> {
    fn show(&self) -> String {
        format!("Task({})", with(|e| e.tasks[self.id].name.clone()))
    }
}

impl<T> Clone for Task<'_, '_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Task<'_, '_, T> {}

impl<'s, 'a, T: 'static> Task<'s, 'a, T> {
    /// `await task`.
    pub fn join(self) -> impl Future<Output = Async<T>> + use<'s, 'a, T> {
        self.scope.join(self)
    }

    /// The source type supplies the consumer for any completed value left to its owner.
    pub fn consume_with(self, consume: impl FnOnce(T, &str) + 'static) -> Self {
        let mut children = self.scope.children.borrow_mut();
        let child = children.iter_mut().find(|child| child.id == self.id).expect("task belongs to its scope");
        child.consume = Some(Box::new(move |value, reported_by| {
            consume(*value.downcast::<T>().expect("a task's result type"), reported_by);
        }));
        self
    }

    /// Pooled work that starts at its task's turn, never earlier (`pool::Slot::at_turn`): the lowering marks work whose
    /// captures or arguments a task that never starts consumes, reporting a failure or running a `cleanup` (12.3,
    /// 12.5; D-1809). Other tasks are unchanged.
    pub fn at_turn(self) -> Self {
        if let Some(slot) = with(|e| e.tasks[self.id].pool.clone()) {
            slot.at_turn();
        }
        self
    }

    /// Pooled work that never goes on past a checkpoint before its task's turn (`pool::Slot::no_ahead`): the lowering
    /// marks work that does not unwind silently, holding a `defer`, a `cleanup` value or an `Abandonable` one, so a
    /// cancellation the logical schedule delivers at a checkpoint unwinds it there, as on the interpreter (12.4; D-3096).
    pub fn no_ahead(self) -> Self {
        if let Some(slot) = with(|e| e.tasks[self.id].pool.clone()) {
            slot.no_ahead();
        }
        self
    }

    /// `task.abandon()` (12.4): cancel the task and wait for it to finish unwinding.
    pub async fn abandon(self) -> Async<()> {
        let cancels = with(|e| {
            let live = !e.tasks[self.id].cancelled && e.tasks[self.id].state != State::Done;
            if live {
                cancel_task(e, self.id);
            }
            live
        });
        if cancels {
            trace(|| format!("cancel {}", task_name(self.id)));
        }
        let scope = self.scope;
        let id = self.id;
        let suspended = !scope.is_done(id);
        if suspended {
            set_state(current(), State::Suspended);
            trace(|| format!("suspend {}", current_name()));
        }
        std::future::poll_fn(move |cx| scope.poll_until(id, cx)).await;
        if suspended {
            set_state(current(), State::Running);
            resumed();
        }
        trace(|| format!("join {}", with(|e| e.tasks[id].name.clone())));
        let (consume, failure_of, result) = {
            let mut children = scope.children.borrow_mut();
            let child = children.iter_mut().find(|c| c.id == id).unwrap();
            child.consumed = true;
            (child.consume.take(), child.failure_of, child.result.take())
        };
        consume_completed(consume, failure_of, result, "abandoned");
        Ok(())
    }
}

enum Outcome {
    Value(Box<dyn Any>),
    Cancelled,
}

/// A child's future: one that may borrow the parent's locals, a `'static` one (which may be detached), or blocking
/// work for the pool's threads (which owns what it holds, so it may be detached too; D-1526).
enum ChildFut<'a> {
    Local(Pin<Box<dyn Future<Output = Outcome> + 'a>>),
    Static(Pin<Box<dyn Future<Output = Outcome>>>),
    Pooled(std::sync::Arc<crate::pool::Slot>),
}

impl ChildFut<'_> {
    /// Poll the future of the task `id`.
    fn poll(&mut self, id: usize, cx: &mut Context<'_>) -> Poll<Outcome> {
        match self {
            ChildFut::Local(f) => f.as_mut().poll(cx),
            ChildFut::Static(f) => f.as_mut().poll(cx),
            ChildFut::Pooled(slot) => poll_pooled(id, &slot.clone()),
        }
    }
}

/// Cancel a task (12.4): pooled work observes it at its next checkpoint.
fn cancel_task(e: &mut Exec, id: usize) {
    e.tasks[id].cancelled = true;
    e.progress += 1;
    if let Some(slot) = &e.tasks[id].pool {
        slot.cancel();
    }
}

/// A task's failure value when its result was never awaited (reported as abandoned at the scope's exit, 12.5).
type FailureOf = fn(Box<dyn Any>) -> Option<crate::Failure>;
type Consume = Box<dyn FnOnce(Box<dyn Any>, &str)>;

/// Every owner uses the same typed consumer, including explicit abandonment.
fn consume_completed(consume: Option<Consume>, failure_of: Option<FailureOf>, result: Option<Outcome>, reported_by: &str) {
    let Some(Outcome::Value(value)) = result else { return };
    if let Some(consume) = consume {
        consume(value, reported_by);
    } else if let Some(failure) = failure_of.and_then(|extract| extract(value)) {
        crate::records::report(&failure, reported_by);
    }
}

struct Child<'a> {
    id: usize,
    fut: Option<ChildFut<'a>>,
    result: Option<Outcome>,
    done: bool,
    started: bool,
    consumed: bool,
    fname: String,
    failure_of: Option<FailureOf>,
    consume: Option<Consume>,
}

/// A supervisor records completion, then consumes under the detached task's identity.
fn consume_detached(child: &mut Child<'_>) {
    let id = child.id;
    let (name, completion) = with(|e| (e.tasks[id].name.clone(), e.tasks[id].completion));
    crate::records::task_completion(&name, completion);
    let parent_alias = with(|e| { e.stack.push(id); e.alias.take() });
    consume_completed(child.consume.take(), child.failure_of, child.result.take(), "supervisor");
    with(|e| { e.stack.pop(); e.alias = parent_alias; });
}

/// A `scope`: the join set of the tasks launched on it, polled by its owner (C.1).
pub struct Scope<'a> {
    children: RefCell<Vec<Child<'a>>>,
    _owner: Cell<()>,
}

impl<'a> Default for Scope<'a> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Scope<'a> {
    pub fn new() -> Scope<'a> {
        Scope { children: RefCell::new(vec![]), _owner: Cell::new(()) }
    }

    fn register(&self, fname: &str, executor: &'static str) -> usize {
        if self.children.borrow().iter().filter(|c| !c.done).count() >= SCOPE_BOUND {
            crate::defect("out_of_memory");
        }
        let id = with(|e| {
            e.counter += 1;
            e.tasks.push(TaskInfo { name: format!("{fname}#{}", e.counter), state: State::Ready, cancelled: false, detached: false, completion: "Completed", executor, trace_context: fortis_runtime::tracing::capture(), pool: None, parked: None, depth: 0 });
            e.progress += 1;
            e.tasks.len() - 1
        });
        trace(|| if executor == "cooperative" { format!("launch {}", task_name(id)) } else { format!("launch {} on {executor}", task_name(id)) });
        id
    }

    fn push(&self, id: usize, fname: &str, fut: ChildFut<'a>, failure_of: Option<FailureOf>) {
        self.children.borrow_mut().push(Child { id, fut: Some(fut), result: None, done: false, started: false, consumed: false, fname: fname.to_string(), failure_of, consume: None });
    }

    fn local<F, T>(fut: F) -> ChildFut<'a>
    where
        F: Future<Output = Async<T>> + 'a,
        T: 'static,
    {
        ChildFut::Local(Box::pin(async move {
            match fut.await {
                Ok(v) => Outcome::Value(Box::new(v)),
                Err(Cancelled) => Outcome::Cancelled,
            }
        }))
    }

    fn statik<F, T>(fut: F) -> ChildFut<'a>
    where
        F: Future<Output = Async<T>> + 'static,
        T: 'static,
    {
        ChildFut::Static(Box::pin(async move {
            match fut.await {
                Ok(v) => Outcome::Value(Box::new(v)),
                Err(Cancelled) => Outcome::Cancelled,
            }
        }))
    }

    /// `scope.launch(f())`: a cooperative task in launch order, ready to run.
    pub fn launch<'s, F, T>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, T>
    where
        F: Future<Output = Async<T>> + 'a,
        T: 'static,
    {
        let id = self.register(fname, "cooperative");
        self.push(id, fname, Self::local(fut), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launch(f())` of a `try` function: a failure it returns is reported if the task is never awaited.
    pub fn launch_try<'s, F, U>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, crate::Outcome<U>>
    where
        F: Future<Output = Async<crate::Outcome<U>>> + 'a,
        U: 'static,
    {
        let id = self.register(fname, "cooperative");
        self.push(id, fname, Self::local(fut), Some(|v: Box<dyn Any>| v.downcast::<crate::Outcome<U>>().ok().and_then(|o| (*o).err())));
        Task { id, scope: self, _t: PhantomData }
    }

    /// A cooperative launch whose future owns all it holds (`'static`), so the task may be detached.
    pub fn launch_detachable<'s, F, T>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, T>
    where
        F: Future<Output = Async<T>> + 'static,
        T: 'static,
    {
        let id = self.register(fname, "cooperative");
        self.push(id, fname, Self::statik(fut), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// Owned cooperative work retains the failure consumer until its obligation is transferred.
    pub fn launch_detachable_try<'s, F, U>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, crate::Outcome<U>>
    where
        F: Future<Output = Async<crate::Outcome<U>>> + 'static,
        U: 'static,
    {
        let id = self.register(fname, "cooperative");
        self.push(id, fname, Self::statik(fut), Some(|v: Box<dyn Any>| v.downcast::<crate::Outcome<U>>().ok().and_then(|o| (*o).err())));
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launchParallel(f())` that the lowering cannot pool (`launch_parallel_pooled`): the controlled scheduler
    /// runs it on the task thread, labelled by its executor, as the interpreter does; its future is `'static` (C.2: a
    /// future holding a loan is not launched on a parallel pool).
    pub fn launch_parallel<'s, F, T>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, T>
    where
        F: Future<Output = Async<T>> + 'static,
        T: 'static,
    {
        let id = self.register(fname, "parallel");
        self.push(id, fname, Self::statik(fut), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// A parallel task's unawaited failure is consumed by its scope, as a local task's is.
    pub fn launch_parallel_try<'s, F, U>(&'s self, fname: &str, fut: F) -> Task<'s, 'a, crate::Outcome<U>>
    where
        F: Future<Output = Async<crate::Outcome<U>>> + 'static,
        U: 'static,
    {
        let id = self.register(fname, "parallel");
        self.push(id, fname, Self::statik(fut), Some(|v: Box<dyn Any>| v.downcast::<crate::Outcome<U>>().ok().and_then(|o| (*o).err())));
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launchBlocking(fn once() T)`: blocking work, run when the scheduler reaches it.
    pub fn launch_blocking<'s, W, T>(&'s self, work: W) -> Task<'s, 'a, T>
    where
        W: FnOnce() -> T + 'a,
        T: 'static,
    {
        let id = self.register("work", "blocking");
        self.push(id, "work", Self::local(async move { Ok(work()) }), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launchBlocking(fn once() T)` lowered as a future (its body may reach `checkpoint()`).
    pub fn launch_blocking_future<'s, F, T>(&'s self, work: F) -> Task<'s, 'a, T>
    where
        F: Future<Output = Async<T>> + 'a,
        T: 'static,
    {
        let id = self.register("work", "blocking");
        self.push(id, "work", Self::local(work), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launchBlocking(fn once() T)` whose captures and result own `Send` values (D-1526): it runs on the
    /// blocking pool's threads, a segment at a time on this schedule (`pool.rs`). `make` makes the work's future
    /// where it runs, so the future never crosses threads; the work may be detached, as it owns what it holds.
    pub fn launch_blocking_pooled<'s, M, F, T>(&'s self, make: M) -> Task<'s, 'a, T>
    where
        M: FnOnce() -> F + Send + 'static,
        F: Future<Output = Async<T>> + 'static,
        T: Send + 'static,
    {
        let id = self.register("work", "blocking");
        self.push_pooled(id, "work", crate::pool::Kind::Blocking, make, None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.launchParallel(f())` whose arguments and result own `Send` values and whose body suspends only at
    /// `checkpoint()` (the lowering decides, `fortis-lower` `pool.rs`): it runs on the CPU worker pool's threads, a
    /// segment at a time on this schedule, as pooled blocking work does (`pool.rs`; D-1810). `make` makes the future
    /// where it runs, from the arguments it owns.
    pub fn launch_parallel_pooled<'s, M, F, T>(&'s self, fname: &str, make: M) -> Task<'s, 'a, T>
    where
        M: FnOnce() -> F + Send + 'static,
        F: Future<Output = Async<T>> + 'static,
        T: Send + 'static,
    {
        let id = self.register(fname, "parallel");
        self.push_pooled(id, fname, crate::pool::Kind::Parallel, make, None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// A pooled parallel task's unawaited failure is consumed by its scope, as a local task's is.
    pub fn launch_parallel_pooled_try<'s, M, F, U>(&'s self, fname: &str, make: M) -> Task<'s, 'a, crate::Outcome<U>>
    where
        M: FnOnce() -> F + Send + 'static,
        F: Future<Output = Async<crate::Outcome<U>>> + 'static,
        U: Send + 'static,
    {
        let id = self.register(fname, "parallel");
        self.push_pooled(id, fname, crate::pool::Kind::Parallel, make, Some(|v: Box<dyn Any>| v.downcast::<crate::Outcome<U>>().ok().and_then(|o| (*o).err())));
        Task { id, scope: self, _t: PhantomData }
    }

    /// The task `id`'s work for the pool `kind`: `make` makes its future on the thread that runs it.
    fn push_pooled<M, F, T>(&self, id: usize, fname: &str, kind: crate::pool::Kind, make: M, failure_of: Option<FailureOf>)
    where
        M: FnOnce() -> F + Send + 'static,
        F: Future<Output = Async<T>> + 'static,
        T: Send + 'static,
    {
        let make: crate::pool::Make = Box::new(move || -> crate::pool::Work {
            let work = make();
            Box::pin(async move { work.await.ok().map(|value| Box::new(value) as Box<dyn Any + Send>) })
        });
        let slot = crate::pool::Slot::new(kind, make);
        with(|e| {
            e.tasks[id].pool = Some(slot.clone());
            e.pooled.push(id);
        });
        self.push(id, fname, ChildFut::Pooled(slot), failure_of);
    }

    /// Blocking work with an owned environment may leave its original scope (D-182).
    pub fn launch_blocking_detachable<'s, F, T>(&'s self, work: F) -> Task<'s, 'a, T>
    where
        F: Future<Output = Async<T>> + 'static,
        T: 'static,
    {
        let id = self.register("work", "blocking");
        self.push(id, "work", Self::statik(work), None);
        Task { id, scope: self, _t: PhantomData }
    }

    /// `scope.detach(task, supervisor)`: the supervisor takes over the join obligation; the task runs when the main
    /// task yields or at the program's end, and its completion is recorded (12.5, 12.6). A detached future is
    /// `'static`.
    pub fn detach<T>(&self, t: Task<'_, 'a, T>) {
        if with(|e| e.detached.len()) >= SCOPE_BOUND {
            crate::defect("out_of_memory");
        }
        let mut child = {
            let mut cs = self.children.borrow_mut();
            let i = cs.iter().position(|c| c.id == t.id).expect("detach of a task this scope does not hold");
            cs.remove(i)
        };
        let mut child = Child {
            id: child.id,
            fut: match child.fut {
                Some(ChildFut::Static(f)) => Some(ChildFut::Static(f)),
                Some(ChildFut::Pooled(slot)) => Some(ChildFut::Pooled(slot)),
                Some(ChildFut::Local(_)) => crate::dynamic("detach of a task whose future holds a loan (it must own what it holds)"),
                None => None,
            },
            result: child.result.take(), done: child.done, started: child.started, consumed: false,
            fname: child.fname, failure_of: child.failure_of, consume: child.consume.take(),
        };
        let id = child.id;
        with(|e| e.tasks[id].detached = true);
        trace(|| format!("detach {}", task_name(id)));
        if child.done {
            consume_detached(&mut child);
            return;
        }
        let fut: Pin<Box<dyn Future<Output = ()> + 'static>> = Box::pin(std::future::poll_fn(move |cx| {
            let r = if child.done { Poll::Ready(()) } else { drive_child(&mut child, cx) };
            match r {
                Poll::Ready(()) => {
                    consume_detached(&mut child);
                    Poll::Ready(())
                }
                Poll::Pending => Poll::Pending,
            }
        }));
        with(|e| e.detached.push(fut));
    }

    fn index_of(&self, id: usize) -> usize {
        self.children.borrow().iter().position(|c| c.id == id).expect("a task of this scope")
    }

    /// Poll one unfinished child (moved out while it runs, so a nested scope may use this one). True when it
    /// completed.
    fn poll_child(&self, i: usize, cx: &mut Context<'_>) -> bool {
        let mut child = {
            let mut cs = self.children.borrow_mut();
            Child { id: cs[i].id, fut: cs[i].fut.take(), result: None, done: false, started: cs[i].started, consumed: cs[i].consumed, fname: std::mem::take(&mut cs[i].fname), failure_of: cs[i].failure_of, consume: cs[i].consume.take() }
        };
        let r = drive_child(&mut child, cx);
        let mut cs = self.children.borrow_mut();
        cs[i].fut = child.fut;
        cs[i].started = child.started;
        cs[i].fname = child.fname;
        cs[i].consume = child.consume.take();
        if r.is_ready() {
            cs[i].result = child.result;
            cs[i].done = true;
            return true;
        }
        false
    }

    fn is_done(&self, id: usize) -> bool {
        self.children.borrow()[self.index_of(id)].done
    }

    /// Drive the children in launch order until `id` completes (the parent then resumes first) or none can
    /// progress; after any child completes the scan restarts from the first task, as the interpreter's scheduler
    /// picks the first runnable task in launch order.
    fn poll_until(&self, id: usize, cx: &mut Context<'_>) -> Poll<()> {
        'scan: loop {
            if self.is_done(id) {
                return Poll::Ready(());
            }
            let before = with(|e| e.progress);
            let n = self.children.borrow().len();
            for i in 0..n {
                if self.children.borrow()[i].done {
                    continue;
                }
                let completed = self.poll_child(i, cx);
                if self.is_done(id) {
                    return Poll::Ready(());
                }
                if completed {
                    continue 'scan;
                }
            }
            if with(|e| e.progress) == before {
                return Poll::Pending;
            }
        }
    }

    /// An await of something other than one of this scope's tasks (a sleep, an inline call, `join`), inside the
    /// scope's block: in the root's idle pass the scope's runnable children run first, in launch order, as the
    /// interpreter's scheduler runs the first runnable task whenever the current one suspends (12.3). The pass stops
    /// at a child's completion, so a task waiting on it resumes first; enclosing scopes wrap first, so their
    /// earlier-launched children run first.
    pub async fn waiting<F: Future>(&self, fut: F) -> F::Output {
        let mut fut = std::pin::pin!(fut);
        std::future::poll_fn(move |cx| {
            if with(|e| e.idle) {
                let before = with(|e| e.progress);
                let n = self.children.borrow().len();
                for i in 0..n {
                    let runnable = self.children.borrow().get(i).map_or(false, |c| !c.done && c.fut.is_some());
                    if runnable && self.poll_child(i, cx) {
                        return Poll::Pending;
                    }
                }
                if with(|e| e.progress) != before {
                    return Poll::Pending;
                }
                // the woken children have run: the task resumes as it would after any idle pass, and its own later
                // awaits poll their futures first (D-1613)
                with(|e| {
                    if e.woke {
                        e.woke = false;
                        e.idle = false;
                    }
                });
            }
            fut.as_mut().poll(cx)
        })
        .await
    }

    /// `await task` (12.3, 12.5): the parent suspends, the scope's tasks run in launch order, and the parent resumes
    /// first when the task completes; its result is the task's value. Cancellation of the awaiting task is
    /// observed here.
    pub fn join<'s, T: 'static>(&'s self, t: Task<'_, 'a, T>) -> impl Future<Output = Async<T>> + use<'s, 'a, T> {
        let t = Task::<'s, 'a, T> { id: t.id, scope: self, _t: PhantomData };
        let mut suspended = false;
        std::future::poll_fn(move |cx| {
            if cancelled() {
                resumed();
            trace(|| format!("cancelled {}", current_name()));
                return Poll::Ready(Err(Cancelled));
            }
            let done = self.is_done(t.id);
            if !done {
                if !suspended {
                    suspended = true;
                    set_state(current(), State::Suspended);
                    trace(|| format!("suspend {}", current_name()));
                }
                if self.poll_until(t.id, cx).is_pending() {
                    return Poll::Pending;
                }
            }
            // A blocking child's last poll may have passed the deadline. Leave its result for
            // the scope's ordinary disposal, and unwind before the awaiting task continues.
            if cancelled() {
                resumed();
                trace(|| format!("cancelled {}", current_name()));
                return Poll::Ready(Err(Cancelled));
            }
            if suspended {
                set_state(current(), State::Running);
                resumed();
            }
            trace(|| format!("join {}", task_name(t.id)));
            let mut cs = self.children.borrow_mut();
            let i = cs.iter().position(|c| c.id == t.id).unwrap();
            cs[i].consumed = true;
            match cs[i].result.take() {
                Some(Outcome::Value(v)) => Poll::Ready(Ok(*v.downcast::<T>().expect("a task's result type"))),
                Some(Outcome::Cancelled) => crate::dynamic(&format!("awaited task {} was cancelled: cancellation of a child reaches the parent (12.5)", task_name(t.id))),
                None => crate::dynamic("awaited task has no result"),
            }
        })
    }

    /// The scope's exit (12.5): its unjoined tasks are cancelled, then each is joined in launch order; a never-awaited
    /// failure is reported as abandoned by the caller (the scope does not know result types).
    pub fn finish<'s>(&'s self) -> impl Future<Output = Async<()>> + use<'s, 'a> {
        let mut cancelled_all = false;
        let mut idx = 0usize;
        let mut suspended = false;
        std::future::poll_fn(move |cx| {
            if !cancelled_all {
                cancelled_all = true;
                let ids: Vec<usize> = self.children.borrow().iter().filter(|c| !c.done).map(|c| c.id).collect();
                for id in ids {
                    with(|e| {
                        if !e.tasks[id].cancelled && e.tasks[id].state != State::Done {
                            cancel_task(e, id);
                        }
                    });
                    trace(|| format!("cancel {}", with(|e| e.tasks[id].name.clone())));
                }
            }
            loop {
                let (id, consumed, done) = match self.children.borrow().get(idx) {
                    Some(c) => (c.id, c.consumed, c.done),
                    None => break,
                };
                if consumed {
                    idx += 1;
                    continue;
                }
                if !done {
                    if !suspended {
                        suspended = true;
                        trace(|| format!("suspend {}", current_name()));
                    }
                    if self.poll_until(id, cx).is_pending() {
                        return Poll::Pending;
                    }
                    if suspended {
                        suspended = false;
                        resumed();
                    }
                }
                trace(|| format!("join {}", with(|e| e.tasks[id].name.clone())));
                let (consume, failure_of, result) = {
                    let mut cs = self.children.borrow_mut();
                    cs[idx].consumed = true;
                    (cs[idx].consume.take(), cs[idx].failure_of, cs[idx].result.take())
                };
                consume_completed(consume, failure_of, result, "abandoned");
                idx += 1;
            }
            Poll::Ready(Ok(()))
        })
    }
}


fn set_state(t: Option<usize>, s: State) {
    if let Some(t) = t {
        with(|e| e.tasks[t].state = s);
    }
}

/// Poll one child once (start, resume, or observe a cancellation before it started).
fn drive_child(child: &mut Child<'_>, cx: &mut Context<'_>) -> Poll<()> {
    let id = child.id;
    // A child launched inside an inline join has its own identity, including when its unpolled
    // future is destroyed. The parent's join alias must not mask it (D-1454).
    let parent_alias = with(|e| {
        e.stack.push(id);
        e.alias.take()
    });
    let _trace_guard = fortis_runtime::tracing::activate(with(|e| e.tasks[id].trace_context.clone()));
    let cancelled_before = with(|e| e.tasks[id].cancelled && !child.started);
    if cancelled_before {
        // Pooled work that a thread took before its task's turn started speculatively: the scope waits for it to end
        // and drops what it wrote and how it ended, and the task never started, as inline work cancelled before it
        // starts never does (X-1321; D-2093). Pooled work that no thread took never ran.
        if let Some(ChildFut::Pooled(slot)) = &child.fut {
            if !slot.waiting() {
                let slot = slot.clone();
                let first = next_segment(id, &slot);
                discard(id, &slot, first);
            }
        }
        trace(|| format!("cancelled {}", task_name(id)));
        crate::records::not_started(&child.fname);
        // what the never-started work owned goes through the owned-result consumer: a failure among its owned
        // arguments or captures is reported, as abandoned by its scope or by a detached task's supervisor (12.5;
        // D-1603); pooled work that no thread took holds its captures in its slot, and they are destroyed here the
        // same way, as an unpolled future's are (D-1526)
        let detached = with(|e| e.tasks[id].detached);
        let reported_by = if detached { "supervisor" } else { "abandoned" };
        match child.fut.take() {
            Some(ChildFut::Pooled(slot)) => consume_environment(slot.take(), reported_by),
            fut => consume_environment(fut, reported_by),
        }
        child.result = Some(Outcome::Cancelled);
        with(|e| {
            e.tasks[id].state = State::Done;
            e.tasks[id].completion = "Cancelled";
            e.progress += 1;
            e.last = id;
        });
        trace(|| format!("complete {}", task_name(id)));
        with(|e| {
            e.stack.pop();
            e.alias = parent_alias;
        });
        return Poll::Ready(());
    }
    if !child.started {
        child.started = true;
        trace(|| format!("start {}", task_name(id)));
        with(|e| {
            e.progress += 1;
            e.last = id;
        });
    }
    // Pooled work goes to a pool thread at its turn. A test case runs it here, where its budget and coverage are
    // counted, and so does work that finds every thread busy (D-1526; X-1252).
    if let Some(ChildFut::Pooled(slot)) = &child.fut {
        if slot.waiting() && (crate::testing::in_case() || !slot.submit(setup(id))) {
            if let Some(make) = slot.take() {
                child.fut = Some(ChildFut::Static(Box::pin(async move {
                    match make().await {
                        Some(value) => Outcome::Value(value),
                        None => Outcome::Cancelled,
                    }
                })));
            }
        }
    }
    let own_depth = with(|e| {
        e.tasks[id].state = State::Running;
        e.tasks[id].depth
    });
    // the child's activations count while it runs, its parent's again after (LR 10.8; X-1299)
    let parent_depth = crate::stack::swap_depth(own_depth);
    let r = match child.fut.as_mut() {
        Some(f) => f.poll(id, cx),
        None => Poll::Ready(Outcome::Cancelled),
    };
    let own_depth = crate::stack::swap_depth(parent_depth);
    let trace_context = fortis_runtime::tracing::capture();
    with(|e| {
        e.tasks[id].trace_context = trace_context;
        e.tasks[id].depth = own_depth;
        e.stack.pop();
        e.alias = parent_alias;
    });
    match r {
        Poll::Ready(out) => {
            let completion = if matches!(out, Outcome::Cancelled) { "Cancelled" } else { "Completed" };
            child.result = Some(out);
            child.fut = None;
            with(|e| {
                e.tasks[id].state = State::Done;
                e.tasks[id].completion = completion;
                e.progress += 1;
            });
            trace(|| format!("complete {}", task_name(id)));
            Poll::Ready(())
        }
        Poll::Pending => {
            let was_running = with(|e| e.tasks[id].state == State::Running);
            if was_running {
                with(|e| e.tasks[id].state = State::Suspended);
            }
            Poll::Pending
        }
    }
}

// ---- the blocking pool (D-1526) --------------------------------------------------------------------------------

/// What pooled work takes on from this thread: the task's name and trace context, and the request's deadline.
fn setup(id: usize) -> crate::pool::Setup {
    let (name, deadline, context, serial) = with(|e| (e.tasks[id].name.clone(), e.request_clock.and_then(|c| c.deadline()), e.tasks[id].trace_context.clone(), e.serial));
    crate::pool::Setup::capture(name, (serial, id), deadline, context)
}

/// One logical poll of the pooled work of the task `id`: grant its next segment, wait for the segment to end, and
/// release what it wrote. A segment after the first resumes the task after its checkpoint, as inline work's next poll
/// does. Work parked at `checkpoint()` is parked here, on the scheduler's thread, by the rule inline work's
/// `checkpoint()` applies (X-1151): while it must wait, this poll grants nothing and makes no progress, so the root can
/// advance virtual time to a sleeper (D-1831).
fn poll_pooled(id: usize, slot: &std::sync::Arc<crate::pool::Slot>) -> Poll<Outcome> {
    if with(|e| holds(e, id)) {
        return Poll::Pending;
    }
    with(|e| e.tasks[id].parked = None);
    if slot.released() > 0 {
        resumed();
    }
    // the cancellation the logical schedule delivers to the task at this turn, by its scope or `abandon` (12.4)
    let cancelled = with(|e| e.tasks[id].cancelled);
    slot.grant_next();
    let segment = next_segment(id, slot);
    if cancelled && segment.went_on {
        // released early, before the cancellation, the work went on past the checkpoint where the logical schedule
        // now cancels it: what it did from there is speculative and dropped, and the task ends cancelled at that
        // checkpoint, as the interpreter's does (X-1321; D-2092)
        discard(id, slot, segment);
        trace(|| format!("cancelled {}", task_name(id)));
        return Poll::Ready(Outcome::Cancelled);
    }
    crate::pool::release(segment.events);
    match segment.end {
        crate::pool::End::Checkpoint => {
            // the work reached `checkpoint()` uncancelled: it parks there, a yield rather than the schedule's progress,
            // as inline work does at its first poll of `checkpoint()`
            with(|e| {
                let mark = park(e);
                e.tasks[id].parked = Some(mark);
            });
            Poll::Pending
        }
        crate::pool::End::Done(value) => Poll::Ready(value.map_or(Outcome::Cancelled, |value| Outcome::Value(value))),
        crate::pool::End::Ending(crate::pool::Ending::Defect) => crate::defect_exit(),
        crate::pool::End::Ending(crate::pool::Ending::Dynamic(message)) => crate::dynamic(&message),
        crate::pool::End::Panic(payload) => std::panic::resume_unwind(payload),
    }
}

/// Drop pooled work's speculative run (X-1321): `segment` is the first segment that went on before the cancellation
/// the logical schedule delivers to the task `id`. Wait for the work to end, dropping what each segment wrote and how
/// the work ended (its value, a defect or a dynamic check), as the logical schedule never ran it. The work observes
/// the cancellation at its next checkpoint; a scope waits for it, so a thread is never stopped (12.5). A thread whose
/// work ended with a defect or a dynamic check stays parked (`pool::end_work`).
fn discard(id: usize, slot: &std::sync::Arc<crate::pool::Slot>, mut segment: crate::pool::Segment) {
    slot.cancel();
    while matches!(segment.end, crate::pool::End::Checkpoint) {
        slot.grant_next();
        segment = next_segment(id, slot);
    }
}

/// Wait for a segment of the pooled work of the task `id`. Meanwhile other pooled work may run its next segment early
/// (`release_others`), and the servers this thread started are answered (X-941).
fn next_segment(id: usize, slot: &crate::pool::Slot) -> crate::pool::Segment {
    if let Some(segment) = slot.next(std::time::Duration::ZERO) {
        return segment;
    }
    release_others(id);
    loop {
        #[cfg(feature = "http")]
        let answering = crate::http::pump_started();
        #[cfg(not(feature = "http"))]
        let answering: Option<bool> = None;
        let wait = match answering {
            Some(true) => std::time::Duration::ZERO,
            Some(false) => std::time::Duration::from_millis(1),
            None => std::time::Duration::from_millis(50),
        };
        if let Some(segment) = idle(|| slot.next(wait)) {
            return segment;
        }
    }
}

/// While the scheduler waits on the pooled work of the task `waited`, the pooled work launched after it that is waiting
/// for its turn may run its next segment: this is where sibling blocking calls overlap (X-1251). That is the work the
/// logical scan reaches next. Work launched before it waits for its turn: the scan reaches it again only after every
/// later task, any of which may cancel it first. So does cancelled work, which observes the cancellation at its turn,
/// and work parked at `checkpoint()` that must wait there, which the logical schedule holds until the schedule
/// progresses or virtual time advances (X-1315; D-1831). Work that starts at its turn (`Task::at_turn`) is not started
/// here. A test case runs its work on its own thread.
fn release_others(waited: usize) {
    if crate::testing::in_case() {
        return;
    }
    let others: Vec<(usize, std::sync::Arc<crate::pool::Slot>)> = with(|e| {
        let tasks = &e.tasks;
        e.pooled.retain(|&i| tasks[i].state != State::Done);
        let e = &*e;
        e.pooled
            .iter()
            .filter(|&&i| i > waited && !e.tasks[i].cancelled && !holds(e, i))
            .filter_map(|&i| e.tasks[i].pool.clone().map(|slot| (i, slot)))
            .collect()
    });
    for (id, slot) in others {
        if slot.waiting() {
            if slot.starts_early() {
                slot.submit(setup(id));
            }
        } else {
            slot.release_early();
        }
    }
}

// ---- awaiting -------------------------------------------------------------------------------------------------

/// `await f()` of an unlaunched future: it runs inline in the current task; the current task's cancellation is
/// observed before it runs and whenever it resumes.
pub async fn awaited<F, T>(fut: F) -> Async<T>
where
    F: Future<Output = Async<T>>,
{
    awaited_dispose(fut, drop).await
}

/// Consume a completed value when cancellation prevents delivery to the awaiting task.
pub async fn awaited_dispose<F, T>(fut: F, dispose: impl FnOnce(T)) -> Async<T>
where F: Future<Output = Async<T>> {
    let mut dispose = Some(dispose);
    // pinned in place inside the awaiting future's state: an await allocates nothing (C.2, SP-04-async)
    let mut fut = std::pin::pin!(fut);
    let mut started = false;
    std::future::poll_fn(move |cx| {
        if !started && cancelled() {
            resumed();
            trace(|| format!("cancelled {}", current_name()));
            return Poll::Ready(Err(Cancelled));
        }
        // Once polled, the future must resume to run its own cancellation cleanup; dropping it here skips defer.
        started = true;
        match fut.as_mut().poll(cx) {
            Poll::Ready(Ok(value)) if cancelled() => {
                dispose.take().unwrap()(value);
                resumed();
                trace(|| format!("cancelled {}", current_name()));
                Poll::Ready(Err(Cancelled))
            }
            result => result,
        }
    })
    .await
}

/// `clock.sleep(d)` awaited: the task suspends until virtual time reaches the deadline.
pub fn sleep(ns: i64) -> impl Future<Output = Async<()>> {
    let mut until: Option<i64> = None;
    let mut suspended = false;
    std::future::poll_fn(move |_cx| {
        if cancelled() {
            resumed();
            trace(|| format!("cancelled {}", current_name()));
            return Poll::Ready(Err(Cancelled));
        }
        let now = with(|e| {
            if let Some(clock) = e.request_clock { e.now = clock.elapsed(); }
            e.now
        });
        let deadline = *until.get_or_insert(now + ns);
        if now >= deadline {
            if suspended {
                resumed();
            }
            return Poll::Ready(Ok(()));
        }
        if !suspended {
            suspended = true;
            trace(|| format!("suspend {}", current_name()));
        }
        with(|e| e.next_wake = Some(e.next_wake.map_or(deadline, |w| w.min(deadline))));
        Poll::Pending
    })
}

/// One future of a `join`, polled inline by the parent: named like a task in the trace (`fname#n`), it runs in the
/// parent's task, so it observes the parent's cancellation.
pub struct JoinLeaf<'f, F: Future> {
    fname: &'static str,
    n: usize,
    fut: Pin<&'f mut F>,
    started: bool,
    out: Option<F::Output>,
    trace_context: Option<fortis_runtime::tracing::Context>,
}

impl<'f, F: Future> JoinLeaf<'f, F> {
    pub fn new(fname: &'static str, fut: Pin<&'f mut F>) -> Self {
        let n = with(|e| { e.counter += 1; e.counter });
        trace(|| format!("launch {fname}#{n}"));
        Self { fname, n, fut, started: false, out: None, trace_context: fortis_runtime::tracing::capture() }
    }

    pub fn take(&mut self) -> Option<F::Output> { self.out.take() }
}

/// A stack-allocated join can drive heterogeneous leaves without erasing their result types.
pub trait JoinOperand {
    fn done(&self) -> bool;
    fn identity(&self) -> (&'static str, usize);
    fn poll(&mut self, cx: &mut Context<'_>) -> bool;
}

impl<F: Future> JoinOperand for JoinLeaf<'_, F> {
    fn identity(&self) -> (&'static str, usize) { (self.fname, self.n) }

    fn done(&self) -> bool {
        self.out.is_some()
    }

    /// Poll once under the future's trace name; true when it completed now.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        let _trace_guard = fortis_runtime::tracing::activate(self.trace_context.clone());
        let alias = alias_id(self.n);
        let prev = with(|e| e.alias.replace((self.fname, self.n)));
        if !self.started {
            self.started = true;
            trace(|| format!("start {}#{}", self.fname, self.n));
            with(|e| {
                e.progress += 1;
                e.last = alias;
            });
        }
        let r = self.fut.as_mut().poll(cx);
        self.trace_context = fortis_runtime::tracing::capture();
        with(|e| e.alias = prev);
        match r {
            Poll::Ready(v) => {
                self.out = Some(v);
                trace(|| format!("complete {}#{}", self.fname, self.n));
                with(|e| {
                    e.progress += 1;
                    e.last = alias;
                });
                true
            }
            Poll::Pending => false,
        }
    }
}

/// `join(a, b)` awaited (12.5): both futures run to completion inside the parent, which waits for the first and
/// then the second; a failure value is part of the returned pair, and when the parent is cancelled both futures
/// observe it and run to completion first. Both futures are pinned in the join's own state: it allocates nothing.
pub async fn join2<A, B, TA, TB>(fa: &'static str, a: A, fb: &'static str, b: B) -> Async<(TA, TB)>
where
    A: Future<Output = Async<TA>>,
    B: Future<Output = Async<TB>>,
{
    join2_dispose(fa, a, fb, b, drop, drop).await
}

/// A typed consumer for each completed operand keeps cancellation from discarding
/// failures or owned values. Generated code reports failures and drops success payloads.
pub async fn join2_dispose<A, B, TA, TB>(fa: &'static str, a: A, fb: &'static str, b: B,
    dispose_a: impl FnOnce(TA), dispose_b: impl FnOnce(TB)) -> Async<(TA, TB)>
where
    A: Future<Output = Async<TA>>,
    B: Future<Output = Async<TB>>,
{
    join_values(FutureValue::new(fa, a), FutureValue::new(fb, b), dispose_a, dispose_b).await
}

/// Check cancellation before registering any leaf of a join.
pub fn begin_join() -> Async<()> {
    if cancelled() {
        resumed();
        join_cancelled()
    } else {
        Ok(())
    }
}

/// Finish a cancelled join after its completed values have been consumed.
pub fn join_cancelled<T>() -> Async<T> {
    trace(|| format!("cancelled {}", current_name()));
    Err(Cancelled)
}

/// Drive flattened join leaves in launch order. The generated caller keeps each
/// pinned future and its typed result on its own stack, and reconstructs the tuple.
pub async fn join_leaves(leaves: &mut [&mut dyn JoinOperand]) -> bool {
    let mut target = 0usize;
    let mut suspended = false;
    let mut cancel_seen = false;
    let mut launched = false;
    std::future::poll_fn(|cx| {
        loop {
            if cancelled() && !cancel_seen {
                cancel_seen = true;
                resumed();
                for leaf in leaves.iter() {
                    if !leaf.done() {
                        let (f, n) = leaf.identity();
                        trace(|| format!("cancel {f}#{n}"));
                    }
                }
                suspended = false;
            }
            if target == leaves.len() {
                return Poll::Ready(());
            }
            if leaves[target].done() {
                if suspended {
                    suspended = false;
                    resumed();
                }
                if !cancel_seen {
                    let (f, n) = leaves[target].identity();
                    trace(|| format!("join {f}#{n}"));
                }
                target += 1;
                continue;
            }
            if !suspended {
                suspended = true;
                trace(|| format!("suspend {}", current_name()));
            }
            if !launched {
                // Existing tasks precede these newly registered leaves (12.3).
                launched = true;
                bump();
                return Poll::Pending;
            }
            let before = with(|e| e.progress);
            for leaf in leaves.iter_mut() {
                // A completion restarts the scan before another leaf can run.
                if !leaf.done() && leaf.poll(cx) { break; }
            }
            if with(|e| e.progress) == before {
                return Poll::Pending;
            }
        }
    }).await;
    cancel_seen
}

/// A task parks at `checkpoint()`: a yield, which is not the schedule's progress. The mark it keeps is the
/// schedule's progress now (D-1619).
fn park(e: &mut Exec) -> u64 {
    e.progress += 1;
    e.yields += 1;
    e.progress - e.yields
}

/// Whether an uncancelled task parked at `checkpoint()` with `mark` waits there still (X-1151): virtual time has just
/// advanced, so the woken tasks run first; or the schedule has not progressed since it parked while a task sleeps, so
/// the root may advance time to the sleeper.
fn parks(e: &Exec, mark: u64) -> bool {
    e.woke || (e.progress - e.yields == mark && e.next_wake.is_some())
}

/// Whether the pooled work of the task `id` is parked at `checkpoint()` and waits there still, by the rule inline
/// work's `checkpoint()` applies (D-1831): a cancellation, by its scope, `abandon` or the request's deadline, ends the
/// wait, and the work observes it at that checkpoint.
fn holds(e: &Exec, id: usize) -> bool {
    e.tasks[id].parked.is_some_and(|mark| {
        let cancelled = e.tasks[id].cancelled || e.request_clock.is_some_and(|c| c.expired());
        !cancelled && parks(e, mark)
    })
}

/// `checkpoint()` (12.4): a cancellation point for pool tasks; cooperative tasks observe cancellation only at await.
/// The task parks: every other task that can run goes first; it goes on once the schedule has progressed since it
/// parked, or when no task sleeps. When only parked work remains, nothing progresses and the root advances virtual
/// time to the earliest sleeper, so work that loops on `checkpoint()` never holds a sleeping task back (D-1619).
pub fn checkpoint() -> impl Future<Output = Async<()>> {
    let mut mark: Option<u64> = None;
    std::future::poll_fn(move |_cx| {
        // pooled work's yield ends its segment; its scheduler parks it, by the same rule, and grants the next segment
        // at the task's turn (`poll_pooled`; D-1526, D-1831)
        let pooled = crate::pool::on_worker();
        let cooperative = !pooled && with(|e| e.stack.last().map_or(true, |&t| e.tasks[t].executor == "cooperative"));
        if cooperative {
            return Poll::Ready(Ok(()));
        }
        let Some(mark) = mark else {
            trace(|| format!("checkpoint {}", current_name()));
            if cancelled() {
                trace(|| format!("cancelled {}", current_name()));
                return Poll::Ready(Err(Cancelled));
            }
            mark = Some(if pooled { 0 } else { with(park) });
            return Poll::Pending;
        };
        let parked = !pooled && !cancelled() && with(|e| parks(e, mark));
        if parked {
            return Poll::Pending;
        }
        resumed();
        if cancelled() {
            trace(|| format!("cancelled {}", current_name()));
            return Poll::Ready(Err(Cancelled));
        }
        if pooled {
            // the work resumes past this checkpoint uncancelled: its segment went on (X-1321)
            crate::pool::went_on();
        }
        Poll::Ready(Ok(()))
    })
}

/// `checkpoint()` in synchronous code (12.4; D-1010, X-933). The controlled scheduler runs one task at a time and never
/// preempts synchronous code, so no cancellation can be delivered while it runs: a task that resumed at its last
/// `await` or `checkpoint()` uncancelled is still uncancelled here, and the check does not yield. A cooperative task
/// observes cancellation only at `await`. A cancelled pool task here would mean the scheduler's guarantee is broken,
/// which is the runtime-invariant defect (10.8).
pub fn checkpoint_sync() {
    if crate::pool::on_worker() {
        // Pooled work runs on its own thread, so a cancellation may arrive while synchronous code runs; it is observed
        // at the next checkpoint the work's cancellable code reaches (D-1526).
        trace(|| format!("checkpoint {}", current_name()));
        return;
    }
    let cooperative = with(|e| e.stack.last().map_or(true, |&t| e.tasks[t].executor == "cooperative"));
    if cooperative {
        return;
    }
    trace(|| format!("checkpoint {}", current_name()));
    if cancelled() {
        crate::defect("runtime_invariant");
    }
}

/// A block-exit event the lowered code records (`loans-end`, `defer`, `abandon T`, `drop T`), when tracing.
pub fn trace_event(event: &str) {
    crate::trace::event(event);
}

/// Whether a scope has launched any task (its exit then records `loans-end`, as the interpreter's does).
impl Scope<'_> {
    pub fn has_tasks(&self) -> bool {
        !self.children.borrow().is_empty()
    }
}

/// Turn the trace on or off (tests; programs read `FORTIS_TRACE`).
pub fn set_tracing(on: bool) {
    crate::trace::set_tracing(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! { static CONSUMED: RefCell<Vec<(i64, String, String)>> = const { RefCell::new(Vec::new()) }; }
    fn consume_number(value: i64, by: &str) {
        CONSUMED.with(|values| values.borrow_mut().push((value, by.into(), running_task())));
    }

    #[test]
    fn takeable_completed_fields_preserve_read_write_and_single_destruction() {
        struct Count(std::rc::Rc<Cell<usize>>);
        impl Drop for Count { fn drop(&mut self) { self.0.set(self.0.get() + 1); } }
        let count = std::rc::Rc::new(Cell::new(0));
        let mut value = CompletedField::new(Count(count.clone()));
        drop(value.take());
        drop(value);
        assert_eq!(count.get(), 1);
        let mut field = CompletedField::new("first".to_string());
        assert_eq!(crate::Show::show(&field), "first");
        *field = "second".to_string();
        assert_eq!(&*field, "second");
        assert_eq!(field.take(), "second");
    }

    #[test]
    fn completed_result_consumer_survives_polling_and_all_owners() {
        CONSUMED.with(|values| values.borrow_mut().clear());
        block_on(async {
            let scope = Scope::new();
            let abandoned = scope.launch("abandoned", async { Ok(1_i64) }).consume_with(consume_number);
            let unawaited = scope.launch("unawaited", async { Ok(2_i64) }).consume_with(consume_number);
            let detached = scope.launch_detachable("detached", async { Ok(3_i64) }).consume_with(consume_number);
            scope.waiting(awaited(sleep(1))).await.unwrap();
            assert!(scope.is_done(abandoned.id));
            assert!(scope.is_done(unawaited.id));
            assert!(scope.is_done(detached.id));
            abandoned.abandon().await.unwrap();
            scope.detach(detached);
            CONSUMED.with(|values| assert_eq!(values.borrow().len(), 2, "already-completed detach consumes immediately"));
            scope.finish().await.unwrap();
        });
        CONSUMED.with(|values| assert_eq!(*values.borrow(), vec![
            (1, "abandoned".into(), "main".into()),
            (3, "supervisor".into(), "detached#3".into()),
            (2, "abandoned".into(), "main".into()),
        ]));
    }

    #[test]
    fn awaiting_result_transfers_value_without_consuming_it() {
        CONSUMED.with(|values| values.borrow_mut().clear());
        block_on(async {
            let scope = Scope::new();
            let task = scope.launch("owned", async { Ok(4_i64) }).consume_with(consume_number);
            assert_eq!(task.join().await, Ok(4));
            scope.finish().await.unwrap();
        });
        CONSUMED.with(|values| assert!(values.borrow().is_empty()));
    }

    #[test]
    fn flattened_join_launches_and_observes_leaves_in_source_order() {
        set_tracing(true);
        let result = block_on(async {
            begin_join()?;
            let a = std::pin::pin!(async { Ok::<_, Cancelled>(1) });
            let b = std::pin::pin!(async { Ok::<_, Cancelled>("two") });
            let c = std::pin::pin!(async { Ok::<_, Cancelled>(true) });
            let mut a = JoinLeaf::new("a", a);
            let mut b = JoinLeaf::new("b", b);
            let mut c = JoinLeaf::new("c", c);
            assert!(!join_leaves(&mut [&mut a, &mut b, &mut c]).await);
            Ok::<_, Cancelled>(((a.take().unwrap()?, b.take().unwrap()?), c.take().unwrap()?))
        });
        assert_eq!(result, Ok(((1, "two"), true)));
        assert_eq!(take_trace().join("|"), "launch a#1|launch b#2|launch c#3|suspend main|start a#1|complete a#1|resume main|join a#1|suspend main|start b#2|complete b#2|resume main|join b#2|suspend main|start c#3|complete c#3|resume main|join c#3");
    }

    #[test]
    fn cancelled_join_disposes_completed_values_once() {
        let disposed = RefCell::new(Vec::new());
        let result = block_on(async {
            let scope = Scope::new();
            let _parent = scope.launch("parent", async {
                join2_dispose("slow", async { awaited(sleep(20_000_000)).await?; Ok(1) },
                    "fast", async { awaited(sleep(1_000_000)).await?; Ok(2) },
                    |x| disposed.borrow_mut().push(x), |x| disposed.borrow_mut().push(x)).await
            });
            scope.waiting(awaited(sleep(5_000_000))).await?;
            scope.finish().await
        });
        assert_eq!(result, Ok(()));
        assert_eq!(*disposed.borrow(), vec![2]);
    }

    #[test]
    fn future_value_preserves_identity_and_runs_without_boxing() {
        let future = FutureValue::new("late", std::future::ready(17));
        assert_eq!(future.name, "late");
        assert_eq!(crate::show::Show::show(&future), "Future(late)");
        assert_eq!(block_on(std::future::IntoFuture::into_future(future)), 17);
    }

    #[test]
    fn owned_blocking_future_can_be_detached() {
        block_on(async {
            let scope = Scope::new();
            let text = String::from("owned");
            let task = scope.launch_blocking_detachable(async move { Ok(text.len()) });
            let id = task.id;
            assert_eq!(with(|e| e.tasks[id].executor), "blocking");
            scope.detach(task);
            assert!(with(|e| e.tasks[id].detached));
            assert!(scope.children.borrow().is_empty());
        });
    }


    #[test]
    fn parallel_and_detachable_results_retain_failure_extractors() {
        block_on(async {
            let scope = Scope::new();
            let parallel = scope.launch_parallel_try("pool", async { Ok(Ok::<i64, crate::Failure>(1)) });
            let detachable = scope.launch_detachable_try("owned", async { Ok(Ok::<i64, crate::Failure>(2)) });
            for (task, executor) in [(&parallel, "parallel"), (&detachable, "cooperative")] {
                assert_eq!(with(|e| e.tasks[task.id].executor), executor);
                let children = scope.children.borrow();
                let child = children.iter().find(|c| c.id == task.id).unwrap();
                assert!(matches!(child.fut, Some(ChildFut::Static(_))));
                let extract = child.failure_of.expect("unawaited failures must remain observable");
                let failure = extract(Box::new(Err::<i64, _>(crate::Failure::new("demo.bad", "pool")))).unwrap();
                assert_eq!(failure.code, "demo.bad");
                assert!(extract(Box::new(Ok::<i64, crate::Failure>(1))).is_none());
            }
            assert_eq!(parallel.join().await.unwrap().unwrap(), 1);
            assert_eq!(detachable.join().await.unwrap().unwrap(), 2);
        });
    }

    #[test]
    fn explicit_abandon_traces_the_parent_wait() {
        set_tracing(true);
        let r = block_on(async {
            let tasks = Scope::new();
            let child = tasks.launch("cold", async { Ok::<_, Cancelled>(()) });
            child.abandon().await?;
            tasks.finish().await?;
            Ok::<_, Cancelled>(())
        });
        assert_eq!(r, Ok(()));
        assert_eq!(take_trace().join("|"),
            "launch cold#1|cancel cold#1|suspend main|cancelled cold#1|complete cold#1|resume main|join cold#1");
    }

    #[test]
    fn a_scoped_child_of_join_keeps_its_own_task_identity() {
        let out = RefCell::new(vec![]);
        async fn parent(out: &RefCell<Vec<String>>) -> Async<()> {
            out.borrow_mut().push(running_task());
            let scope = Scope::new();
            let child = scope.launch("child", async {
                out.borrow_mut().push(running_task());
                awaited(sleep(1)).await?;
                out.borrow_mut().push(running_task());
                Ok(())
            });
            scope.join(child).await?;
            scope.finish().await?;
            out.borrow_mut().push(running_task());
            Ok(())
        }
        assert_eq!(block_on(join2("left", parent(&out), "right", async { Ok(()) })), Ok(((), ())));
        assert_eq!(*out.borrow(), ["left#1", "child#3", "child#3", "left#1"]);
        assert_eq!(running_task(), "main");
    }

    #[test]
    fn an_unpolled_child_of_join_keeps_its_own_task_identity() {
        let out = RefCell::new(vec![]);
        // Destruction before the first poll also belongs to the child, not the inline parent.
        struct Identity<'a>(&'a RefCell<Vec<String>>);
        impl Drop for Identity<'_> {
            fn drop(&mut self) { self.0.borrow_mut().push(running_task()); }
        }
        async fn cold_parent(out: &RefCell<Vec<String>>) -> Async<()> {
            let scope = Scope::new();
            let identity = Identity(out);
            let _child = scope.launch("cold", async move { drop(identity); Ok(()) });
            scope.finish().await?;
            out.borrow_mut().push(running_task());
            Ok(())
        }
        assert_eq!(block_on(join2("left", cold_parent(&out), "right", async { Ok(()) })), Ok(((), ())));
        assert_eq!(*out.borrow(), ["cold#3", "left#1"]);
        assert_eq!(running_task(), "main");
    }

    fn print(out: &RefCell<Vec<String>>, s: &str) {
        out.borrow_mut().push(s.to_string());
    }

    fn trace_context(span: &str) -> fortis_runtime::tracing::Context {
        fortis_runtime::tracing::Context { trace_id: "1".repeat(32), span_id: span.repeat(16), sampled: true, tracestate: None }
    }

    async fn traced_child(parent: fortis_runtime::tracing::Context, own: fortis_runtime::tracing::Context) -> Async<()> {
        assert_eq!(fortis_runtime::tracing::capture(), Some(parent));
        let _span = fortis_runtime::tracing::activate(Some(own.clone()));
        awaited(sleep(1)).await?;
        assert_eq!(fortis_runtime::tracing::capture(), Some(own));
        Ok(())
    }

    #[test]
    fn observation_trace_context_survives_task_switches_and_inline_join() {
        let parent = trace_context("1");
        let _parent = fortis_runtime::tracing::activate(Some(parent.clone()));
        let r = block_on(async {
            let tasks = Scope::new();
            let a = tasks.launch("a", traced_child(parent.clone(), trace_context("2")));
            let b = tasks.launch("b", traced_child(parent.clone(), trace_context("3")));
            tasks.join(a).await?;
            assert_eq!(fortis_runtime::tracing::capture(), Some(parent.clone()));
            tasks.join(b).await?;
            tasks.finish().await?;
            join2("c", traced_child(parent.clone(), trace_context("4")), "d", traced_child(parent.clone(), trace_context("5"))).await?;
            assert_eq!(fortis_runtime::tracing::capture(), Some(parent.clone()));
            Ok::<(), Cancelled>(())
        });
        assert_eq!(r, Ok(()));
        assert_eq!(fortis_runtime::tracing::capture(), Some(parent));
    }

    #[test]
    fn two_tasks_awaited_in_turn() {
        set_tracing(true);
        let out = RefCell::new(vec![]);
        async fn fetch(out: &RefCell<Vec<String>>, n: i64) -> Async<i64> {
            print(out, &format!("fetch {n}"));
            Ok(n)
        }
        let r = block_on(async {
            let tasks = Scope::new();
            let a = tasks.launch("fetch", fetch(&out, 1));
            let b = tasks.launch("fetch", fetch(&out, 2));
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<i64, Cancelled>(x + y)
        });
        assert_eq!(r, Ok(3));
        assert_eq!(out.borrow().join("|"), "fetch 1|fetch 2");
        assert_eq!(
            take_trace().join("|"),
            "launch fetch#1|launch fetch#2|suspend main|start fetch#1|complete fetch#1|resume main|join fetch#1|suspend main|start fetch#2|complete fetch#2|resume main|join fetch#2|loans-end"
        );
    }

    #[test]
    fn pool_work_looping_on_checkpoint_lets_a_sleeping_parent_wake() {
        // D-1619, X-1151: the parked loop holds virtual time back no longer; the parent wakes and its scope cancels it
        set_tracing(true);
        let r = block_on(async {
            let tasks = Scope::new();
            let _w = tasks.launch_blocking_future(async {
                loop {
                    checkpoint().await?;
                }
                #[allow(unreachable_code)]
                Ok::<i64, Cancelled>(0)
            });
            tasks.waiting(awaited(sleep(5_000_000))).await?;
            tasks.finish().await?;
            Ok::<(), Cancelled>(())
        });
        assert_eq!(r, Ok(()));
        assert_eq!(
            take_trace().join("|"),
            "launch work#1 on blocking|suspend main|start work#1|checkpoint work#1|time 5ms|resume main|cancel work#1|suspend main|resume work#1|cancelled work#1|complete work#1|resume main|join work#1"
        );
    }

    #[test]
    fn parked_work_lets_an_unstarted_sibling_run() {
        // D-1619: two loops parked at their checkpoints, and a third task that has not started yet runs and completes
        set_tracing(true);
        let r = block_on(async {
            let tasks = Scope::new();
            let spin = || async {
                loop {
                    checkpoint().await?;
                }
                #[allow(unreachable_code)]
                Ok::<i64, Cancelled>(0)
            };
            let _a = tasks.launch_blocking_future(spin());
            let _b = tasks.launch_blocking_future(spin());
            let d = tasks.launch("quick", async { Ok::<i64, Cancelled>(7) });
            let v = tasks.join(d).await?;
            tasks.finish().await?;
            Ok::<i64, Cancelled>(v)
        });
        assert_eq!(r, Ok(7));
        assert!(take_trace().join("|").starts_with("launch work#1 on blocking|launch work#2 on blocking|launch quick#3|suspend main|start work#1|checkpoint work#1|start work#2|checkpoint work#2|start quick#3|complete quick#3|resume main|join quick#3"));
    }

    #[test]
    fn a_child_woken_with_main_runs_before_it() {
        // D-1613: at equal virtual time the woken child completes before the main task resumes
        set_tracing(true);
        let r = block_on(async {
            let tasks = Scope::new();
            let b = tasks.launch("b", async { awaited(sleep(2_000_000)).await?; Ok::<i64, Cancelled>(1) });
            tasks.waiting(awaited(sleep(2_000_000))).await?;
            b.abandon().await?;
            tasks.finish().await?;
            Ok::<(), Cancelled>(())
        });
        assert_eq!(r, Ok(()));
        assert_eq!(take_trace().join("|"), "launch b#1|suspend main|start b#1|suspend b#1|time 2ms|complete b#1|resume main|join b#1");
    }

    #[test]
    fn a_never_started_task_consumes_what_it_owns() {
        // D-1603: the future dropped before its first poll hands its owned environment to the consumer, as abandoned
        let seen = std::rc::Rc::new(RefCell::new(vec![]));
        let r = block_on({
            let seen = seen.clone();
            async move {
                let tasks = Scope::new();
                let env = OwnedEnvironment::new(5i64, move |v: i64, by: &str| seen.borrow_mut().push(format!("{by} {v}")));
                let _t = tasks.launch_detachable("hold", async move {
                    let v = env.take();
                    Ok::<i64, Cancelled>(v)
                });
                tasks.finish().await?;
                Ok::<(), Cancelled>(())
            }
        });
        assert_eq!(r, Ok(()));
        assert_eq!(*seen.borrow(), ["abandoned 5"]);
    }

    #[test]
    fn await_lock_waits_for_pool_work_holding_it() {
        // D-1614, X-1153: the waiter suspends while the pool work holds the lock across checkpoint, then takes it
        let m = crate::Mutex::create(5i64);
        let r = block_on(async {
            let tasks = Scope::new();
            let w = tasks.launch_blocking_future(async {
                let g = m.lock_blocking().unwrap();
                checkpoint().await?;
                g.set(6);
                Ok::<i64, Cancelled>(g.get())
            });
            let t = tasks.launch("taker", async { Ok::<_, Cancelled>(m.lock().await?.map(|g| g.get())) });
            let a = tasks.join(w).await?;
            let b = tasks.join(t).await?;
            tasks.finish().await?;
            Ok::<_, Cancelled>((a, b.ok()))
        });
        assert_eq!(r, Ok((6, Some(6))));
        // the task that holds it still gets `mutex.deadlock`
        let held = m.lock_blocking().unwrap();
        assert_eq!(m.lock_blocking().err().map(|f| f.code), Some("mutex.deadlock"));
        drop(held);
    }

    #[test]
    fn a_sleeping_sibling_runs_after_virtual_time_advances() {
        set_tracing(true);
        let out = RefCell::new(vec![]);
        async fn quick(out: &RefCell<Vec<String>>) -> Async<i64> {
            print(out, "quick");
            Ok(0)
        }
        async fn slow(out: &RefCell<Vec<String>>) -> Async<i64> {
            print(out, "slow start");
            awaited(sleep(10_000_000)).await?;
            print(out, "slow end");
            Ok(7)
        }
        let r = block_on(async {
            let tasks = Scope::new();
            let a = tasks.launch("quick", quick(&out));
            let b = tasks.launch("slow", slow(&out));
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<i64, Cancelled>(x + y)
        });
        assert_eq!(r, Ok(7));
        assert_eq!(out.borrow().join("|"), "quick|slow start|slow end");
        assert_eq!(
            take_trace().join("|"),
            "launch quick#1|launch slow#2|suspend main|start quick#1|complete quick#1|resume main|join quick#1|suspend main|start slow#2|suspend slow#2|time 10ms|complete slow#2|resume main|join slow#2|loans-end"
        );
    }

    #[test]
    fn a_task_cancelled_before_it_starts_never_runs() {
        set_tracing(true);
        let out = RefCell::new(vec![]);
        async fn note(out: &RefCell<Vec<String>>, s: &'static str) -> Async<i64> {
            print(out, s);
            Ok(1)
        }
        let r = block_on(async {
            let tasks = Scope::new();
            let a = tasks.launch("quick", note(&out, "quick"));
            let _late = tasks.launch("late", note(&out, "late"));
            let x = tasks.join(a).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<i64, Cancelled>(x)
        });
        assert_eq!(r, Ok(1));
        assert_eq!(out.borrow().join("|"), "quick");
        assert_eq!(
            take_trace().join("|"),
            "launch quick#1|launch late#2|suspend main|start quick#1|complete quick#1|resume main|join quick#1|loans-end|cancel late#2|suspend main|cancelled late#2|complete late#2|resume main|join late#2"
        );
    }

    #[test]
    fn a_synchronous_checkpoint_is_silent_in_a_cooperative_task_and_traced_in_pool_work() {
        // D-1010, X-933: a synchronous function's checkpoint() needs no await; it does not yield
        set_tracing(true);
        fn step(n: i64) -> i64 {
            checkpoint_sync();
            n + 1
        }
        let r = block_on(async {
            let first = step(0);
            let tasks = Scope::new();
            let w = tasks.launch_blocking_future(async { Ok::<i64, Cancelled>(step(step(first))) });
            let x = tasks.join(w).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<i64, Cancelled>(x)
        });
        assert_eq!(r, Ok(3));
        let trace = take_trace();
        assert_eq!(trace.iter().filter(|e| e.starts_with("checkpoint ")).count(), 2, "{trace:?}");
    }
}

#[cfg(test)]
mod request_unwind_tests {
    use super::*;
    #[test]
    fn expired_request_never_polls_its_body() {
        let ran = Cell::new(false);
        let result = request(async { ran.set(true); Ok::<_, Cancelled>(7) },
            Some(std::time::Instant::now() - std::time::Duration::from_secs(1)));
        assert_eq!(result, Err(Cancelled));
        assert!(!ran.get());
        assert!(!cancelled());
    }

    #[test]
    fn await_observes_cancellation_delivered_during_its_final_poll() {
        let continued = Cell::new(false);
        let result = block_on(async {
            awaited(async {
                with(|e| e.request_clock = Some(fortis_runtime::request_limits::TaskClock::new(Some(std::time::Instant::now()))));
                Ok::<_, Cancelled>(4)
            }).await?;
            continued.set(true);
            Ok::<_, Cancelled>(())
        });
        with(|e| e.request_clock = None);
        assert_eq!(result, Err(Cancelled));
        assert!(!continued.get());
    }

    #[test]
    fn task_await_does_not_consume_a_result_after_deadline() {
        let result = block_on(async {
            let scope = Scope::new();
            let child = scope.launch_blocking_future(async {
                with(|e| e.request_clock = Some(fortis_runtime::request_limits::TaskClock::new(Some(std::time::Instant::now()))));
                Ok::<_, Cancelled>(4)
            });
            let result = scope.join(child).await;
            let consumed = scope.children.borrow()[0].consumed;
            scope.finish().await?;
            assert!(!consumed);
            result
        });
        with(|e| e.request_clock = None);
        assert_eq!(result, Err(Cancelled));
    }

    #[test]
    fn await_disposes_value_when_scope_cancels_during_final_poll() {
        let disposed = Cell::new(0);
        let result = block_on(async {
            let scope = Scope::new();
            let child = scope.launch("child", async {
                awaited_dispose(async {
                    with(|e| { let id = *e.stack.last().unwrap(); e.tasks[id].cancelled = true; });
                    Ok::<_, Cancelled>(4)
                }, |v| disposed.set(v)).await
            });
            // Drive as a cancellation unwind, which does not await a cancelled value.
            let _ = noop_cx(|cx| { scope.poll_until(child.id, cx) });
            scope.finish().await
        });
        assert_eq!(result, Ok(()));
        assert_eq!(disposed.get(), 4);
    }

    #[test]
    fn an_awaited_future_resumes_after_cancellation() {
        let cleaned = Cell::new(false);
        let result = request(async {
            awaited(async {
                let result = sleep(60_000_000_000).await;
                cleaned.set(true);
                result
            }).await
        }, Some(std::time::Instant::now() + std::time::Duration::from_millis(2)));
        assert_eq!(result, Err(Cancelled));
        assert!(cleaned.get());
        assert!(!cancelled());
    }
}

#[cfg(test)]
mod environment_tests {
    use super::*;

    #[test]
    fn owned_environment_consumes_once_without_polling_or_calling() {
        let seen = RefCell::new(Vec::new());
        let value = OwnedEnvironment::new(7, |v, who| seen.borrow_mut().push((v, who.to_string())));
        let cold = async move { let _v = value.take(); panic!("must not poll"); };
        consume_environment(cold, "abandoned");
        assert_eq!(*seen.borrow(), vec![(7, "abandoned".into())]);
        let value = OwnedEnvironment::new(8, |v, who| seen.borrow_mut().push((v, who.to_string())));
        let closure = move || value.take();
        consume_environment(closure, "supervisor");
        assert_eq!(seen.borrow()[1], (8, "supervisor".into()));
    }

    #[test]
    fn ordinary_drop_and_take_do_not_consume() {
        let seen = Cell::new(0);
        drop(OwnedEnvironment::new(7, |_, _| seen.set(1)));
        assert_eq!(OwnedEnvironment::new(8, |_, _| seen.set(2)).take(), 8);
        assert_eq!(seen.get(), 0);
        let mut environment = OwnedEnvironment::new(1, |_, _| seen.set(3));
        *environment = 2;
        assert_eq!(*environment, 2);
    }

    #[test]
    fn nested_consumption_restores_context_and_excludes_user_cleanup() {
        let seen = RefCell::new(Vec::new());
        let inner = OwnedEnvironment::new(1, |v, who| seen.borrow_mut().push((v, who.to_string())));
        let outer = OwnedEnvironment::new(inner, |inner, who| {
            assert_eq!(who, "supervisor");
            assert_eq!(ENVIRONMENT_CONSUMER.get(), None);
            consume_environment(inner, "abandoned");
            assert_eq!(ENVIRONMENT_CONSUMER.get(), None);
        });
        consume_environment(outer, "supervisor");
        assert_eq!(*seen.borrow(), vec![(1, "abandoned".into())]);
        assert_eq!(ENVIRONMENT_CONSUMER.get(), None);
    }
}

#[cfg(test)]
mod pool_tests {
    //! The blocking pool (D-1526): pooled work overlaps, keeps the logical trace and output, and is cancelled where
    //! the logical schedule cancels it. Overlap is proved by a rendezvous, never by timing.
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A rendezvous no logical (one-at-a-time) schedule can complete: each side announces itself, then waits for
    /// the other. The wait is long, so only a failure takes it.
    fn meet(announce: mpsc::Sender<()>, other: mpsc::Receiver<()>) -> bool {
        announce.send(()).is_ok() && other.recv_timeout(Duration::from_secs(120)).is_ok()
    }

    /// The pool is the process's, and work that finds every thread busy runs on the scheduler's thread (X-1252): the test
    /// that fills the pool runs alone, so that every other finds a thread free (D-2281).
    static POOL: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn shared() -> std::sync::RwLockReadGuard<'static, ()> {
        POOL.read().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn sibling_pooled_work_overlaps_and_keeps_the_logical_trace() {
        let _pool = shared();
        set_tracing(true);
        let _ = take_trace();
        let (to_b, from_a) = mpsc::channel();
        let (to_a, from_b) = mpsc::channel();
        let r = block_on(async move {
            let tasks = Scope::new();
            let a = tasks.launch_blocking_pooled(move || async move { Ok(meet(to_b, from_b)) });
            let b = tasks.launch_blocking_pooled(move || async move { Ok(meet(to_a, from_a)) });
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            tasks.finish().await?;
            Ok::<_, Cancelled>((x, y))
        });
        assert_eq!(r, Ok((true, true)), "the two pieces of work did not overlap");
        assert_eq!(take_trace().join("|"), "launch work#1 on blocking|launch work#2 on blocking|suspend main|start work#1|complete work#1|resume main|join work#1|suspend main|start work#2|complete work#2|resume main|join work#2");
        assert!(threads_started() >= 1);
    }

    #[test]
    fn sibling_parallel_work_runs_at_once_on_the_cpu_pool_and_keeps_the_logical_trace() {
        // D-1810: the two futures rendezvous, which no one-at-a-time schedule completes
        let _pool = shared();
        set_tracing(true);
        let _ = take_trace();
        let (to_b, from_a) = mpsc::channel();
        let (to_a, from_b) = mpsc::channel();
        let r = block_on(async move {
            let tasks = Scope::new();
            let a = tasks.launch_parallel_pooled("meet", move || async move { Ok(meet(to_b, from_b)) });
            let b = tasks.launch_parallel_pooled("meet", move || async move { Ok(meet(to_a, from_a)) });
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            tasks.finish().await?;
            Ok::<_, Cancelled>((x, y))
        });
        assert_eq!(r, Ok((true, true)), "the two parallel tasks did not run at once");
        assert_eq!(take_trace().join("|"), "launch meet#1 on parallel|launch meet#2 on parallel|suspend main|start meet#1|complete meet#1|resume main|join meet#1|suspend main|start meet#2|complete meet#2|resume main|join meet#2");
        assert!(crate::pool::started_in(crate::pool::Kind::Parallel) >= 1);
    }

    /// Parallel tasks that each count, passing a checkpoint after each step, the most of them that ran at once, and
    /// the trace: one task at a time on one worker, whatever the schedule, and the same results and trace on any.
    fn counted(workers: usize) -> (Vec<i64>, usize, String) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        crate::pool::force_parallel_workers(workers);
        let running = std::sync::Arc::new(AtomicUsize::new(0));
        let most = std::sync::Arc::new(AtomicUsize::new(0));
        let (r, trace) = within(120, {
            let (running, most) = (running.clone(), most.clone());
            move || {
                fresh();
                set_tracing(true);
                let _ = take_trace();
                let r = block_on(async move {
                    let tasks = Scope::new();
                    let mut launched = Vec::new();
                    for n in 1..=4i64 {
                        let (running, most) = (running.clone(), most.clone());
                        launched.push(tasks.launch_parallel_pooled("count", move || async move {
                            let mut total = 0;
                            for step in 0..n {
                                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                                most.fetch_max(now, Ordering::SeqCst);
                                // long enough that two threads that may overlap do
                                for _ in 0..20_000 { std::hint::black_box(()); }
                                total += step;
                                running.fetch_sub(1, Ordering::SeqCst);
                                checkpoint().await?;
                            }
                            Ok(total)
                        }));
                    }
                    let mut totals = Vec::new();
                    for t in launched {
                        totals.push(tasks.join(t).await?);
                    }
                    tasks.finish().await?;
                    Ok::<_, Cancelled>(totals)
                });
                (r, take_trace().join("|"))
            }
        });
        crate::pool::force_parallel_workers(0);
        (r.unwrap(), most.load(Ordering::SeqCst), trace)
    }

    #[test]
    fn the_cpu_pool_size_can_be_forced_and_never_changes_what_the_program_does() {
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        let (one, at_once, one_trace) = counted(1);
        assert_eq!(one, vec![0, 1, 3, 6]);
        assert_eq!(at_once, 1, "one worker ran two tasks at once");
        let (four, _, four_trace) = counted(4);
        assert_eq!(four, one);
        assert_eq!(four_trace, one_trace);
        assert!(one_trace.starts_with("launch count#1 on parallel|launch count#2 on parallel"), "{one_trace}");
    }

    #[test]
    fn three_parallel_tasks_meet_on_three_workers() {
        // each waits until all three have arrived: only three workers at once complete it
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        crate::pool::force_parallel_workers(3);
        let arrived = std::sync::Arc::new(std::sync::Barrier::new(3));
        let r = within(150, move || {
            fresh();
            block_on(async move {
                let tasks = Scope::new();
                let mut launched = Vec::new();
                for _ in 0..3 {
                    let arrived = arrived.clone();
                    launched.push(tasks.launch_parallel_pooled("meet", move || async move { Ok(arrived.wait().is_leader() as i64) }));
                }
                let mut leaders = 0;
                for t in launched {
                    leaders += tasks.join(t).await?;
                }
                tasks.finish().await?;
                Ok::<_, Cancelled>(leaders)
            })
        });
        crate::pool::force_parallel_workers(0);
        assert_eq!(r, Ok(1));
    }

    /// A fresh executor, so two runs on one thread number their tasks alike.
    fn fresh() {
        with(|e| *e = Exec { last: MAIN, ..Default::default() });
    }

    /// Two pieces of blocking work that write output, records and trace events around their checkpoints, launched
    /// pooled or inline; what this thread releases, and the trace.
    fn segments(pooled: bool) -> (Vec<String>, String) {
        fresh();
        set_tracing(true);
        let _ = take_trace();
        let written = std::rc::Rc::new(RefCell::new(Vec::new()));
        let sink = written.clone();
        let hold = fortis_runtime::output::hold(move |item| match item {
            fortis_runtime::output::Held::Write(_, bytes) => sink.borrow_mut().push(String::from_utf8(bytes).unwrap()),
            fortis_runtime::output::Held::Work(job) => job(),
        });
        fn work(label: &'static str) -> impl FnOnce() -> Pin<Box<dyn Future<Output = Async<usize>>>> + Send + 'static {
            move || Box::pin(async move {
                fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, &format!("{label} one"));
                trace_event(&format!("{label} event"));
                checkpoint().await?;
                crate::records::emit(vec![("kind", format!("\"{label}\""))]);
                checkpoint().await?;
                fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, &format!("{label} two"));
                Ok(label.len())
            })
        }
        let r = block_on(async {
            let tasks = Scope::new();
            let (a, b) = if pooled {
                (tasks.launch_blocking_pooled(work("a")), tasks.launch_blocking_pooled(work("bb")))
            } else {
                (tasks.launch_blocking_future(work("a")()), tasks.launch_blocking_future(work("bb")()))
            };
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<_, Cancelled>(x + y)
        });
        drop(hold);
        assert_eq!(r, Ok(3));
        let out = written.borrow().clone();
        (out, take_trace().join("|"))
    }

    #[test]
    fn pooled_output_records_and_trace_keep_the_logical_order() {
        let _pool = shared();
        let (inline_out, inline_trace) = segments(false);
        let (pooled_out, pooled_trace) = segments(true);
        assert_eq!(pooled_out, inline_out);
        assert_eq!(pooled_trace, inline_trace);
        assert_eq!(inline_out, ["a one\n", "bb one\n", "{\"kind\":\"a\"}\n", "{\"kind\":\"bb\"}\n", "a two\n", "bb two\n"]);
    }

    /// Exec_pool_blocking_checkpoint's shape: a sibling's failure leaves the scope while the work waits at its
    /// checkpoint, where the cancellation is observed.
    fn cancelled_at_checkpoint(pooled: bool) -> (Result<i64, i64>, String, usize) {
        fresh();
        set_tracing(true);
        let _ = take_trace();
        let iterations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = iterations.clone();
        let spin = move || async move {
            loop {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                checkpoint().await?;
            }
        };
        let r = block_on(async move {
            let tasks = Scope::new();
            let w: Task<'_, '_, i64> = if pooled { tasks.launch_blocking_pooled(spin) } else { tasks.launch_blocking_future(spin()) };
            let q = tasks.launch("quick", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
            let x = tasks.join(q).await?;
            if x.is_err() {
                trace_event("loans-end");
                tasks.finish().await?;
                return Ok(x);
            }
            let y = tasks.join(w).await?;
            tasks.finish().await?;
            Ok::<_, Cancelled>(Ok(y))
        });
        (r.unwrap(), take_trace().join("|"), iterations.load(std::sync::atomic::Ordering::SeqCst))
    }

    #[test]
    fn pooled_work_is_cancelled_at_the_checkpoint_where_it_waits() {
        let _pool = shared();
        let inline = cancelled_at_checkpoint(false);
        let pooled = cancelled_at_checkpoint(true);
        assert_eq!(pooled, inline);
        assert_eq!(pooled.1, "launch work#1 on blocking|launch quick#2|suspend main|start work#1|checkpoint work#1|start quick#2|complete quick#2|resume main|join quick#2|loans-end|cancel work#1|suspend main|resume work#1|cancelled work#1|complete work#1|resume main|join work#1");
        assert_eq!(pooled.2, 1, "the work ran past its first checkpoint");
    }

    #[test]
    fn pooled_work_cancelled_before_it_starts_never_runs() {
        let _pool = shared();
        set_tracing(true);
        let _ = take_trace();
        struct Owned(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl Drop for Owned {
            fn drop(&mut self) {
                self.0.lock().unwrap().push(std::thread::current().name().unwrap_or("").to_string());
            }
        }
        let dropped = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let ran = std::sync::Arc::new(AtomicBool::new(false));
        let (owned, flag) = (Owned(dropped.clone()), ran.clone());
        let here = std::thread::current().name().unwrap_or("").to_string();
        let r = block_on(async move {
            let tasks = Scope::new();
            let _w = tasks.launch_blocking_pooled(move || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                async move { drop(owned); Ok(()) }
            });
            trace_event("loans-end");
            tasks.finish().await
        });
        assert_eq!(r, Ok(()));
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "work cancelled before it started was made");
        assert_eq!(*dropped.lock().unwrap(), [here], "its captures are destroyed where the scope ends");
        assert_eq!(take_trace().join("|"), "launch work#1 on blocking|loans-end|cancel work#1|suspend main|cancelled work#1|complete work#1|resume main|join work#1");
    }
    use std::sync::atomic::AtomicBool;

    #[test]
    fn detached_pooled_work_runs_on_a_pool_thread_and_its_supervisor_consumes_it() {
        let _pool = shared();
        CONSUMED_BY.with(|c| c.borrow_mut().clear());
        block_on(async {
            let tasks = Scope::new();
            let t = tasks.launch_blocking_pooled(|| async { Ok(std::thread::current().name().unwrap_or("").to_string()) })
                .consume_with(|name: String, by: &str| CONSUMED_BY.with(|c| c.borrow_mut().push((name, by.to_string()))));
            tasks.detach(t);
            tasks.finish().await.unwrap();
        });
        CONSUMED_BY.with(|c| assert_eq!(*c.borrow(), [("fortis-blocking".to_string(), "supervisor".to_string())]));
    }
    thread_local! { static CONSUMED_BY: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) }; }

    #[test]
    fn a_full_scope_stays_within_the_thread_bound() {
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        let names = block_on(async {
            let tasks = Scope::new();
            let mut launched = Vec::new();
            for _ in 0..SCOPE_BOUND {
                launched.push(tasks.launch_blocking_pooled(|| async { Ok(std::thread::current().name().unwrap_or("").to_string()) }));
            }
            let mut names = Vec::new();
            for t in launched {
                names.push(tasks.join(t).await?);
            }
            tasks.finish().await?;
            Ok::<_, Cancelled>(names)
        })
        .unwrap();
        assert_eq!(names.len(), SCOPE_BOUND);
        assert!(names.iter().any(|n| n == "fortis-blocking"));
        assert!(crate::pool::started_in(crate::pool::Kind::Blocking) <= crate::pool::BOUND);
        // a thread is free again a moment after its work has ended: the next test must find one
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !crate::pool::every_thread_is_idle() {
            assert!(std::time::Instant::now() < until, "a pool thread never became idle");
            std::thread::yield_now();
        }
    }

    #[test]
    fn pooled_work_measures_its_recursion_from_its_own_stack() {
        let _pool = shared();
        // the program's base is this thread's; a pool thread's stack lies elsewhere (D-1526)
        crate::stack::init();
        fn recurse(n: usize) -> usize {
            let _depth = crate::stack::enter();
            if n == 0 { 0 } else { 1 + recurse(n - 1) }
        }
        let r = block_on(async {
            let tasks = Scope::new();
            let w = tasks.launch_blocking_pooled(|| async { Ok(recurse(1000)) });
            let r = tasks.join(w).await;
            tasks.finish().await?;
            r
        });
        assert_eq!(r, Ok(1000));
    }

    #[test]
    fn pooled_work_counts_its_own_activations() {
        let _pool = shared();
        // the work is a task of its own: its activations count from none, on a pool thread or inline (LR 10.8; X-1299)
        crate::stack::init();
        let _outer = crate::stack::enter();
        let _again = crate::stack::enter();
        let r = block_on(async {
            let tasks = Scope::new();
            let w = tasks.launch_blocking_pooled(|| async {
                let _d = crate::stack::enter();
                Ok(crate::stack::depth())
            });
            let r = tasks.join(w).await;
            tasks.finish().await?;
            r
        });
        assert_eq!(r, Ok(1));
        assert_eq!(crate::stack::depth(), 2);
    }

    // ---- D-1831: the scheduler parks pooled work at `checkpoint()` by inline work's rule (X-1151)

    /// Run `f` on a thread of its own, with a fresh executor, and wait for it at most `secs`: a schedule that never
    /// ends fails the test instead of holding the run.
    fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(Duration::from_secs(secs)) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the schedule did not end within {secs} s"),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("the schedule panicked"),
        }
    }

    /// Blocking work that loops on `checkpoint()` until it is cancelled.
    fn forever() -> impl Future<Output = Async<i64>> {
        async {
            loop {
                checkpoint().await?;
            }
        }
    }

    /// Blocking work that passes `n` checkpoints, then returns `n`.
    fn count(n: i64) -> impl Future<Output = Async<i64>> {
        async move {
            let mut i = 0;
            while i < n {
                checkpoint().await?;
                i += 1;
            }
            Ok(i)
        }
    }

    fn launch_work<'s, 'a, F: Future<Output = Async<i64>> + 'static>(tasks: &'s Scope<'a>, pooled: bool, work: impl FnOnce() -> F + Send + 'static) -> Task<'s, 'a, i64> {
        if pooled { tasks.launch_blocking_pooled(work) } else { tasks.launch_blocking_future(work()) }
    }

    /// The traced run of `shape`, its blocking work pooled or inline, on a thread of its own under a deadline.
    fn traced<R: Send + 'static>(pooled: bool, shape: fn(bool) -> R) -> (R, String) {
        within(60, move || {
            fresh();
            set_tracing(true);
            let _ = take_trace();
            let r = shape(pooled);
            (r, take_trace().join("|"))
        })
    }

    /// v10f4_checkpoint_sleeping_parent's shape: the scope's own task sleeps while the work loops, then leaves.
    fn sleeping_parent(pooled: bool) -> Async<()> {
        block_on(async move {
            let tasks = Scope::new();
            let _w = launch_work(&tasks, pooled, forever);
            tasks.waiting(awaited(sleep(5_000_000))).await?;
            trace_event("loans-end");
            tasks.finish().await
        })
    }

    #[test]
    fn pooled_work_looping_on_checkpoint_lets_a_sleeping_parent_wake() {
        let _pool = shared();
        let inline = traced(false, sleeping_parent);
        assert_eq!(traced(true, sleeping_parent), inline);
        assert_eq!(inline.1, "launch work#1 on blocking|suspend main|start work#1|checkpoint work#1|time 5ms|resume main|loans-end|cancel work#1|suspend main|resume work#1|cancelled work#1|complete work#1|resume main|join work#1");
    }

    /// v10f4_checkpoint_nested_scope's shape: the loop is in a child's own scope, and `main` sleeps, then abandons it.
    fn nested_scope(pooled: bool) -> Async<()> {
        block_on(async move {
            let tasks = Scope::new();
            let h = tasks.launch("holder", async move {
                let inner = Scope::new();
                let w = launch_work(&inner, pooled, forever);
                let r = inner.join(w).await;
                trace_event("loans-end");
                inner.finish().await?;
                r
            });
            tasks.waiting(awaited(sleep(4_000_000))).await?;
            h.abandon().await?;
            trace_event("loans-end");
            tasks.finish().await
        })
    }

    #[test]
    fn pooled_work_in_a_nested_scope_lets_a_sleeping_grandparent_abandon_it() {
        let _pool = shared();
        let inline = traced(false, nested_scope);
        assert_eq!(traced(true, nested_scope), inline);
        assert!(inline.1.contains("checkpoint work#2|time 4ms|resume main|cancel holder#1"), "{}", inline.1);
        assert!(inline.1.contains("resume work#2|cancelled work#2|complete work#2"), "{}", inline.1);
    }

    /// v10f4_checkpoint_finite_sleeper's shape: finite work and a sleeping sibling; time advances while the work is
    /// parked at its second checkpoint.
    fn finite_sleeper(pooled: bool) -> Async<(i64, i64)> {
        block_on(async move {
            let tasks = Scope::new();
            let w = launch_work(&tasks, pooled, || count(3));
            let t = tasks.launch("tick", async {
                awaited(sleep(1_000_000)).await?;
                Ok::<i64, Cancelled>(1)
            });
            let n = tasks.join(w).await?;
            let one = tasks.join(t).await?;
            tasks.finish().await?;
            Ok((n, one))
        })
    }

    #[test]
    fn parked_pooled_work_lets_virtual_time_advance_to_a_sleeping_sibling() {
        let _pool = shared();
        let inline = traced(false, finite_sleeper);
        assert_eq!(traced(true, finite_sleeper), inline);
        assert_eq!(inline.0, Ok((3, 1)));
        assert!(inline.1.contains("resume work#1|checkpoint work#1|time 1ms|resume tick#2|complete tick#2|resume work#1|checkpoint work#1|complete work#1"), "{}", inline.1);
    }

    /// Two loops parked at their checkpoints take turns until each has yielded since the schedule last progressed;
    /// then time advances to the sleeping parent. The second loop, parked, is not released early while the scheduler
    /// waits for the first (X-1315).
    fn two_loops_sleeping_parent(pooled: bool) -> Async<()> {
        block_on(async move {
            let tasks = Scope::new();
            let _a = launch_work(&tasks, pooled, forever);
            let _b = launch_work(&tasks, pooled, forever);
            tasks.waiting(awaited(sleep(3_000_000))).await?;
            trace_event("loans-end");
            tasks.finish().await
        })
    }

    #[test]
    fn two_parked_pooled_loops_let_a_sleeping_parent_wake_in_the_logical_order() {
        let _pool = shared();
        let inline = traced(false, two_loops_sleeping_parent);
        assert!(inline.1.contains("resume work#1|checkpoint work#1|time 3ms|"), "{}", inline.1);
        for _ in 0..10 {
            assert_eq!(traced(true, two_loops_sleeping_parent), inline);
        }
    }

    /// v10f4_checkpoint_unstarted_sibling's shape: two loops parked at their checkpoints, and an unstarted sibling
    /// that fails; its parent leaves the scope, cancelling both at their checkpoints.
    fn unstarted_sibling(pooled: bool) -> Result<i64, i64> {
        block_on(async move {
            let tasks = Scope::new();
            let _a = launch_work(&tasks, pooled, forever);
            let _b = launch_work(&tasks, pooled, forever);
            let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
            let x = tasks.join(d).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<_, Cancelled>(x)
        })
        .unwrap()
    }

    #[test]
    fn parked_pooled_loops_let_an_unstarted_sibling_cancel_them_in_the_logical_order() {
        let _pool = shared();
        // the first loop is not released early while the scheduler waits for the second's first segment, so the
        // failing sibling cancels it at the checkpoint where the logical schedule left it (X-1315; D-1831)
        let inline = traced(false, unstarted_sibling);
        assert_eq!(inline.1, "launch work#1 on blocking|launch work#2 on blocking|launch bad#3|suspend main|start work#1|checkpoint work#1|start work#2|checkpoint work#2|start bad#3|complete bad#3|resume main|join bad#3|loans-end|cancel work#1|cancel work#2|suspend main|resume work#1|cancelled work#1|complete work#1|resume main|join work#1|suspend main|resume work#2|cancelled work#2|complete work#2|resume main|join work#2");
        for _ in 0..30 {
            assert_eq!(traced(true, unstarted_sibling), inline);
        }
    }

    #[test]
    fn work_launched_before_the_waited_task_is_not_released_early() {
        let _pool = shared();
        // while the scheduler waits for the second piece's long segment, the first, which the logical scan reaches
        // only after it, stays at its checkpoint: it is cancelled there, after one pass of its loop (X-1315)
        fn shape(pooled: bool) -> (Async<()>, usize) {
            let passes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = passes.clone();
            let r = block_on(async move {
                let tasks = Scope::new();
                let _a = launch_work(&tasks, pooled, move || async move {
                    loop {
                        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        checkpoint().await?;
                    }
                });
                let b = launch_work(&tasks, pooled, || async {
                    std::thread::sleep(Duration::from_millis(300));
                    Ok(1)
                });
                tasks.join(b).await?;
                trace_event("loans-end");
                tasks.finish().await
            });
            (r, passes.load(std::sync::atomic::Ordering::SeqCst))
        }
        let inline = traced(false, shape);
        assert_eq!(inline.0, (Ok(()), 1));
        assert_eq!(traced(true, shape), inline);
    }

    #[test]
    fn sibling_pooled_work_overlaps_past_its_checkpoint() {
        let _pool = shared();
        // the showcase's shape (v0.7.0-quotes): each piece passes a checkpoint, then makes its call; while the
        // scheduler waits for the first call, the second, launched after it, runs its call early
        let r = within(150, || {
            let (to_b, from_a) = mpsc::channel();
            let (to_a, from_b) = mpsc::channel();
            block_on(async move {
                let tasks = Scope::new();
                let a = tasks.launch_blocking_pooled(move || async move {
                    checkpoint().await?;
                    Ok(meet(to_b, from_b))
                });
                let b = tasks.launch_blocking_pooled(move || async move {
                    checkpoint().await?;
                    Ok(meet(to_a, from_a))
                });
                let x = tasks.join(a).await?;
                let y = tasks.join(b).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>((x, y))
            })
        });
        assert_eq!(r, Ok((true, true)), "the two calls did not overlap");
    }

    #[test]
    fn pooled_work_observes_the_request_deadline_at_its_checkpoint() {
        let _pool = shared();
        let r = request(async {
            let tasks = Scope::new();
            let w = tasks.launch_blocking_pooled(|| async {
                loop {
                    checkpoint().await?;
                }
            });
            let r: Async<()> = tasks.join(w).await;
            tasks.finish().await?;
            r
        }, Some(std::time::Instant::now() + Duration::from_millis(20)));
        assert_eq!(r, Err(Cancelled));
    }

    // ---- D-2090, D-2091: every record pooled work writes is counted against the run's one bound, on this thread

    use crate::records::bound_tests::{reset, state, written};

    /// What `shape` writes to standard error and the trace, and the reporter's count, with its blocking work pooled or
    /// inline, on a thread of its own under a deadline; the run's held record and overflow record are written at its
    /// end, as `records::flush` writes them.
    fn reported<R: Send + 'static>(pooled: bool, shape: fn(bool) -> R) -> (R, Vec<String>, String, (usize, usize)) {
        within(90, move || {
            fresh();
            set_tracing(true);
            let _ = take_trace();
            reset(0);
            let mut r = None;
            let mut trace = Vec::new();
            let lines = written(|| {
                r = Some(shape(pooled));
                // the trace is compared on its own; the held record and the overflow record end the run's records
                trace = take_trace();
                crate::records::flush();
            });
            let counts = state();
            reset(0);
            (r.unwrap(), lines, trace.join("|"), counts)
        })
    }

    fn events(from: i64, to: i64) {
        for i in from..to {
            crate::records::event_with("Sample", 1, &[("value", &i)], None);
        }
    }

    /// p5's shape: 601 events on the main task, then 601 from blocking work.
    fn main_then_work(pooled: bool) -> Async<i64> {
        events(0, 601);
        block_on(async move {
            let tasks = Scope::new();
            let w = launch_work(&tasks, pooled, || async {
                events(1000, 1601);
                Ok(1)
            });
            let x = tasks.join(w).await?;
            tasks.finish().await?;
            Ok(x)
        })
    }

    #[test]
    fn pooled_events_count_against_the_run_s_one_bound() {
        let _pool = shared();
        let inline = reported(false, main_then_work);
        let pooled = reported(true, main_then_work);
        assert_eq!(inline.3, (crate::records::OBSERVATION_BOUND, 203));
        assert_eq!(inline.1.len(), 1000, "999 events and the overflow record");
        assert_eq!(inline.1[999], "{\"bound\":1000,\"dropped\":203,\"kind\":\"buffer-overflow\",\"rule\":\"PROG-NFR-13\"}\n");
        assert_eq!(pooled, inline);
    }

    /// The review's shape (D-2090): exactly the bound's 1,000 events, all from blocking work.
    fn bound_from_work(pooled: bool) -> Async<i64> {
        block_on(async move {
            let tasks = Scope::new();
            let w = launch_work(&tasks, pooled, || async {
                events(0, 1000);
                Ok(7)
            });
            let x = tasks.join(w).await?;
            tasks.finish().await?;
            Ok(x)
        })
    }

    #[test]
    fn the_bound_s_last_event_from_pooled_work_is_held_not_lost() {
        let _pool = shared();
        let inline = reported(false, bound_from_work);
        let pooled = reported(true, bound_from_work);
        assert_eq!(inline.3, (crate::records::OBSERVATION_BOUND, 0));
        assert_eq!(inline.1.len(), 1000, "every event, the last one held to the end");
        assert_eq!(pooled, inline);
    }

    /// p3's shape with the review's nested field (D-2091): blocking work writes 1,200 events with checkpoints among
    /// them, then a log whose fields say `kind: defect`, then a sibling's events follow.
    fn nested_kind_past_the_bound(pooled: bool) -> Async<i64> {
        block_on(async move {
            let tasks = Scope::new();
            let a = launch_work(&tasks, pooled, || async {
                for i in 0..1200 {
                    crate::records::event_with("Sample", 1, &[("value", &i)], None);
                    if i % 100 == 0 {
                        checkpoint().await?;
                    }
                }
                crate::records::log_fields("info", "late", "work", vec![("kind", "defect".to_string())]);
                Ok(1)
            });
            let b = launch_work(&tasks, pooled, || async {
                events(0, 10);
                Ok(2)
            });
            let x = tasks.join(a).await?;
            let y = tasks.join(b).await?;
            tasks.finish().await?;
            Ok(x + y)
        })
    }

    #[test]
    fn a_pooled_log_with_a_nested_kind_is_counted_like_any_record() {
        let _pool = shared();
        let inline = reported(false, nested_kind_past_the_bound);
        let pooled = reported(true, nested_kind_past_the_bound);
        assert_eq!(inline.0, Ok(3));
        assert_eq!(inline.3, (crate::records::OBSERVATION_BOUND, 212), "1,211 records: 999 written, 212 dropped");
        assert!(inline.1.iter().all(|l| !l.contains("\"message\":\"late\"")), "{:?}", inline.1.last());
        assert_eq!(pooled, inline);
    }

    // ---- D-2092, D-2093: work released early is speculative (X-1321)

    /// Long enough for the scheduler's thread to see a piece of work end the segment it signalled from.
    const SETTLE: Duration = Duration::from_millis(250);

    /// Wait for `rx` pooled (where the other side runs at once), never inline (where it runs later on this thread).
    fn signalled(pooled: bool, rx: &mpsc::Receiver<()>) -> bool {
        if pooled { rx.recv_timeout(Duration::from_secs(60)).is_ok() } else { rx.try_recv().is_ok() }
    }

    fn stop() -> Async<i64> {
        panic!("work the logical schedule never runs ended the run")
    }

    fn went_on_flag() -> std::sync::Arc<AtomicBool> {
        std::sync::Arc::new(AtomicBool::new(false))
    }

    /// p1's shape (D-2092): `c` writes, reaches its checkpoint and, released early while the scheduler waits for `b`,
    /// goes on past it to end the run (a panic here, a defect in the program); `d` fails, its parent leaves the scope
    /// and cancels `c` at that checkpoint. `ending` is what `c` ends with past it: `None` a panic, `Some(v)` a value
    /// its scope would consume.
    fn past_the_cancellation(pooled: bool, ending: Option<i64>) -> (Result<i64, i64>, bool, Vec<String>) {
        let (ready_tx, ready) = mpsc::channel::<()>();
        let (passed_tx, passed) = mpsc::channel::<()>();
        let ran_on = went_on_flag();
        let flag = ran_on.clone();
        let consumed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = consumed.clone();
        let r = block_on(async move {
            let tasks = Scope::new();
            let _a = launch_work(&tasks, pooled, move || async move {
                if signalled(pooled, &ready) {
                    std::thread::sleep(SETTLE);
                }
                Ok(1)
            });
            let _b = launch_work(&tasks, pooled, move || async move { Ok(i64::from(signalled(pooled, &passed))) });
            let _c = launch_work(&tasks, pooled, move || async move {
                crate::records::log("info", "c one", "late");
                let _ = ready_tx.send(());
                checkpoint().await?;
                crate::records::log("info", "c two", "late");
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = passed_tx.send(());
                match ending {
                    Some(v) => Ok(v),
                    None => stop(),
                }
            })
            .consume_with(move |v: i64, by: &str| sink.lock().unwrap().push(format!("{v} {by}")));
            let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
            let x = tasks.join(d).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<_, Cancelled>(x)
        })
        .unwrap();
        let consumed = consumed.lock().unwrap().clone();
        (r, ran_on.load(std::sync::atomic::Ordering::SeqCst), consumed)
    }

    #[test]
    fn work_that_went_on_past_its_cancellation_is_dropped_there() {
        let _pool = shared();
        for ending in [None, Some(5)] {
            let shape = if ending.is_none() { |p| past_the_cancellation(p, None) } else { |p| past_the_cancellation(p, Some(5)) };
            let inline = reported(false, shape);
            assert_eq!(inline.0, (Err(-1), false, vec![]));
            assert!(inline.2.ends_with("checkpoint work#3|start bad#4|complete bad#4|resume main|join bad#4|loans-end|cancel work#3|join work#1|join work#2|suspend main|resume work#3|cancelled work#3|complete work#3|resume main|join work#3"), "{}", inline.2);
            assert_eq!(inline.1.len(), 1, "{:?}", inline.1);
            assert!(inline.1[0].contains("c one"));
            let pooled = reported(true, shape);
            assert!(pooled.0 .1, "c was not released past its checkpoint: the test did not reach the race");
            assert_eq!((pooled.0 .0, pooled.0 .2, pooled.1, pooled.2, pooled.3), (inline.0 .0, inline.0 .2, inline.1, inline.2, inline.3), "{ending:?}");
        }
    }

    /// pf's shape (D-2093): `a` fails after `b`, released early while the scheduler waits for `a`, has written and
    /// reached its checkpoint; the parent leaves the scope, and `b`, which the logical schedule never starts, records
    /// `not_started`. `ending` is how `b`'s first segment ends: `None` at its checkpoint, `Some(true)` a panic (a
    /// defect in the program), `Some(false)` a value.
    fn never_started(pooled: bool, ending: Option<bool>) -> (Result<i64, i64>, bool) {
        let (ran_tx, ran) = mpsc::channel::<()>();
        let ran_on = went_on_flag();
        let flag = ran_on.clone();
        let r = block_on(async move {
            let tasks = Scope::new();
            let a = launch_work(&tasks, pooled, move || async move {
                if signalled(pooled, &ran) {
                    std::thread::sleep(SETTLE);
                }
                Ok(-1)
            });
            let _b = launch_work(&tasks, pooled, move || async move {
                crate::records::log("info", "b step 0", "chatty");
                events(0, 5);
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = ran_tx.send(());
                match ending {
                    None => {
                        checkpoint().await?;
                        crate::records::log("info", "b finished", "chatty");
                        Ok(6)
                    }
                    Some(true) => stop(),
                    Some(false) => Ok(6),
                }
            });
            let x = tasks.join(a).await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<_, Cancelled>(Err(x))
        })
        .unwrap();
        (r, ran_on.load(std::sync::atomic::Ordering::SeqCst))
    }

    #[test]
    fn work_started_early_that_its_task_never_starts_is_dropped() {
        let _pool = shared();
        let shapes: [fn(bool) -> (Result<i64, i64>, bool); 3] = [|p| never_started(p, None), |p| never_started(p, Some(true)), |p| never_started(p, Some(false))];
        for (i, shape) in shapes.into_iter().enumerate() {
            let inline = reported(false, shape);
            assert_eq!(inline.0, (Err(-1), false));
            assert_eq!(inline.1, ["{\"function\":\"work\",\"kind\":\"task-lifecycle\",\"rule\":\"LANG-12-03\",\"state\":\"not_started\"}\n"]);
            assert_eq!(inline.3, (1, 0), "only the not_started record is counted");
            assert!(inline.2.ends_with("loans-end|cancel work#2|suspend main|cancelled work#2|complete work#2|resume main|join work#2"), "{}", inline.2);
            let pooled = reported(true, shape);
            assert!(pooled.0 .1, "shape {i}: b did not start early: the test did not reach the race");
            assert_eq!((pooled.0 .0, pooled.1, pooled.2, pooled.3), (inline.0 .0, inline.1, inline.2, inline.3), "shape {i}");
        }
    }

    #[test]
    fn work_that_does_not_go_ahead_unwinds_at_the_checkpoint_where_it_is_cancelled() {
        // D-3096 (review finding of 11 December): `c` stands for work holding a `defer`, a `cleanup` value or an
        // `Abandonable` one. While the scheduler waits for `b`, `c` must not go on past its checkpoint: when `d` fails the
        // scope and cancels `c` there, `c` unwinds at its turn, where its unwinding writes and abandons as on the
        // interpreter, and nothing after the checkpoint ever runs. Without `no_ahead` it runs on early (`passed`)
        use std::sync::atomic::Ordering::SeqCst;
        let _pool = shared();
        let (ready_tx, ready) = mpsc::channel::<()>();
        let (passed_tx, passed) = mpsc::channel::<()>();
        let (ran_on, unwound) = (went_on_flag(), went_on_flag());
        let (flag, unwinding) = (ran_on.clone(), unwound.clone());
        let r = within(150, move || {
            fresh();
            block_on(async move {
                let tasks = Scope::new();
                let _a = tasks.launch_blocking_pooled(move || async move {
                    if ready.recv_timeout(Duration::from_secs(60)).is_ok() {
                        std::thread::sleep(SETTLE);
                    }
                    Ok(1i64)
                });
                let _b = tasks.launch_blocking_pooled(move || async move { Ok(i64::from(passed.recv_timeout(Duration::from_secs(5)).is_ok())) });
                let _c = tasks
                    .launch_blocking_pooled(move || async move {
                        let _ = ready_tx.send(());
                        if checkpoint().await.is_err() {
                            unwinding.store(true, SeqCst);
                            return Err(Cancelled);
                        }
                        flag.store(true, SeqCst);
                        let _ = passed_tx.send(());
                        Ok(3i64)
                    })
                    .no_ahead();
                let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
                let x = tasks.join(d).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>(x)
            })
        });
        assert_eq!(r, Ok(Err(-1)));
        assert!(!ran_on.load(SeqCst), "work that does not go ahead ran past its checkpoint before its turn");
        assert!(unwound.load(SeqCst), "the work did not unwind at the checkpoint where it was cancelled");
    }

    #[test]
    fn executors_on_two_threads_never_share_an_identity() {
        // D-3165 (deep review of 11 December, P1-6.2): the serial was per thread, so the first executor of each thread
        // had the same identity, and a mutex would take one thread's holder for the other's
        let other = std::thread::spawn(next_serial).join().unwrap();
        let here = next_serial();
        assert_ne!(other, here);
        let many: Vec<u64> = (0..4).map(|_| std::thread::spawn(next_serial)).map(|t| t.join().unwrap()).collect();
        let distinct: std::collections::BTreeSet<u64> = many.iter().copied().chain([other, here]).collect();
        assert_eq!(distinct.len(), 6, "{many:?} {other} {here}");
    }

    #[test]
    fn a_place_is_free_as_soon_as_the_scope_that_waited_for_its_work_ends() {
        // D-3172: a pool thread gave its place back only after it had published how its work ended, so for a moment
        // after the scope ended the place was still taken, and work launched then found the pool full. The pause
        // after the end widens that moment; the place must be free before it
        use std::sync::atomic::Ordering::SeqCst;
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        crate::pool::force_parallel_workers(1);
        crate::pool::END_PAUSE_MS.store(400, SeqCst);
        let r = within(120, move || {
            fresh();
            let ended = block_on(async move {
                let tasks = Scope::new();
                let t = tasks.launch_parallel_pooled("one", move || async move { Ok(1i64) });
                let x = tasks.join(t).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>(x)
            });
            (ended, crate::pool::places_free(crate::pool::Kind::Parallel))
        });
        crate::pool::END_PAUSE_MS.store(0, SeqCst);
        crate::pool::force_parallel_workers(0);
        assert_eq!(r, (Ok(1), 1), "the place of work whose scope had ended was still taken");
    }

    #[test]
    fn a_place_is_free_as_soon_as_dropped_work_ended_on_a_defect() {
        // D-3172, the defect path (D-3097): the thread of dropped work that ended on a defect gave its place back
        // after publishing that end; once the scope has ended, its three places must all be free
        use std::sync::atomic::Ordering::SeqCst;
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        crate::pool::force_parallel_workers(3);
        crate::pool::END_PAUSE_MS.store(400, SeqCst);
        let (ready_tx, ready) = mpsc::channel::<()>();
        let (passed_tx, passed) = mpsc::channel::<()>();
        let r = within(200, move || {
            fresh();
            let first = block_on(async move {
                let tasks = Scope::new();
                let _a = tasks.launch_parallel_pooled("waits", move || async move {
                    if ready.recv_timeout(Duration::from_secs(60)).is_ok() {
                        std::thread::sleep(SETTLE);
                    }
                    Ok(1i64)
                });
                let _b = tasks.launch_parallel_pooled("waits", move || async move { Ok(i64::from(passed.recv_timeout(Duration::from_secs(5)).is_ok())) });
                let _c = tasks.launch_parallel_pooled("breaks", move || async move {
                    let _ = ready_tx.send(());
                    checkpoint().await?;
                    let _ = passed_tx.send(());
                    crate::pool::end_work(crate::pool::Ending::Defect);
                    Ok(3i64)
                });
                let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
                let x = tasks.join(d).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>(x)
            });
            (first, crate::pool::places_free(crate::pool::Kind::Parallel))
        });
        crate::pool::END_PAUSE_MS.store(0, SeqCst);
        crate::pool::force_parallel_workers(0);
        assert_eq!(r, (Ok(Err(-1)), 3), "a place of the scope's work was still taken when the scope ended");
    }

    #[test]
    fn a_thread_whose_dropped_work_ended_on_a_defect_gives_its_place_back() {
        // D-3097 (review finding of 11 December): `c` goes on past its checkpoint early and reaches a defect, whose
        // thread stops for good; the logical schedule cancels `c` at that checkpoint, so the run goes on. The CPU pool of
        // three must still have three places: the next three tasks finish only if all three run at once
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let _alone = POOL.write().unwrap_or_else(|e| e.into_inner());
        crate::pool::force_parallel_workers(3);
        let (ready_tx, ready) = mpsc::channel::<()>();
        let (passed_tx, passed) = mpsc::channel::<()>();
        let arrived = std::sync::Arc::new(AtomicUsize::new(0));
        let r = within(200, move || {
            fresh();
            let first = block_on(async move {
                let tasks = Scope::new();
                let _a = tasks.launch_parallel_pooled("waits", move || async move {
                    if ready.recv_timeout(Duration::from_secs(60)).is_ok() {
                        std::thread::sleep(SETTLE);
                    }
                    Ok(1i64)
                });
                let _b = tasks.launch_parallel_pooled("waits", move || async move { Ok(i64::from(passed.recv_timeout(Duration::from_secs(5)).is_ok())) });
                let _c = tasks.launch_parallel_pooled("breaks", move || async move {
                    let _ = ready_tx.send(());
                    checkpoint().await?;
                    let _ = passed_tx.send(());
                    crate::pool::end_work(crate::pool::Ending::Defect);
                    Ok(3i64)
                });
                let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
                let x = tasks.join(d).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>(x)
            });
            let second = block_on(async move {
                let tasks = Scope::new();
                let mut launched = Vec::new();
                for _ in 0..3 {
                    let arrived = arrived.clone();
                    launched.push(tasks.launch_parallel_pooled("meet", move || async move {
                        arrived.fetch_add(1, SeqCst);
                        let deadline = std::time::Instant::now() + Duration::from_secs(20);
                        while arrived.load(SeqCst) < 3 && std::time::Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Ok(i64::from(arrived.load(SeqCst) >= 3))
                    }));
                }
                let mut met = 0;
                for t in launched {
                    met += tasks.join(t).await?;
                }
                tasks.finish().await?;
                Ok::<_, Cancelled>(met)
            });
            (first, second)
        });
        crate::pool::force_parallel_workers(0);
        assert_eq!(r, (Ok(Err(-1)), Ok(3)), "the pool lost a place to the thread that stopped on a defect");
    }

    #[test]
    fn work_that_starts_at_its_turn_never_starts_early_nor_runs_when_its_task_never_starts() {
        // D-1809: work whose captures a task that never starts consumes is pooled from its turn: while the scheduler
        // waits for `a`, `b` stays unstarted, so when `a` fails the scope and `b` never starts, `b` never ran
        let _pool = shared();
        let ran = went_on_flag();
        let flag = ran.clone();
        let r = within(120, move || {
            fresh();
            block_on(async move {
                let tasks = Scope::new();
                let a = tasks.launch_blocking_pooled(move || async move {
                    // room for a wrong early start to happen
                    std::thread::sleep(SETTLE);
                    Ok(-1i64)
                });
                let _b = tasks
                    .launch_blocking_pooled(move || async move {
                        flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Ok(6i64)
                    })
                    .at_turn();
                let x = tasks.join(a).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>(x)
            })
        });
        assert_eq!(r, Ok(-1));
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "work that starts at its turn started early");
    }

    #[test]
    fn work_that_starts_at_its_turn_lets_later_work_run_beside_it() {
        // the first starts at its turn on a pool thread; the second starts while the scheduler waits for it: they meet
        let _pool = shared();
        let (to_b, from_a) = mpsc::channel();
        let (to_a, from_b) = mpsc::channel();
        let r = within(150, move || {
            fresh();
            block_on(async move {
                let tasks = Scope::new();
                let a = tasks.launch_blocking_pooled(move || async move { Ok(meet(to_b, from_b)) }).at_turn();
                let b = tasks.launch_blocking_pooled(move || async move { Ok(meet(to_a, from_a)) });
                let x = tasks.join(a).await?;
                let y = tasks.join(b).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>((x, y))
            })
        });
        assert_eq!(r, Ok((true, true)));
    }

    #[test]
    fn lock_blocking_waits_for_a_holder_running_on_another_thread() {
        // D-1809: two pooled pieces of work that run at once take one mutex in turn many times; each waits while the
        // other holds it, and neither ever meets `mutex.deadlock`
        let _pool = shared();
        let counter = std::sync::Arc::new(crate::Mutex::create(0i64));
        let (to_b, from_a) = mpsc::channel();
        let (to_a, from_b) = mpsc::channel();
        let bump = |counter: std::sync::Arc<crate::Mutex<i64>>, announce: mpsc::Sender<()>, other: mpsc::Receiver<()>| {
            move || async move {
                let met = meet(announce, other);
                let mut refused = 0i64;
                for _ in 0..2000 {
                    match counter.lock_blocking() {
                        Ok(g) => g.set(g.get() + 1),
                        Err(_) => refused += 1,
                    }
                }
                Ok((met, refused))
            }
        };
        let (a_counter, b_counter, total) = (counter.clone(), counter.clone(), counter.clone());
        let r = within(150, move || {
            fresh();
            block_on(async move {
                let tasks = Scope::new();
                let a = tasks.launch_blocking_pooled(bump(a_counter, to_b, from_b));
                let b = tasks.launch_blocking_pooled(bump(b_counter, to_a, from_a));
                let x = tasks.join(a).await?;
                let y = tasks.join(b).await?;
                tasks.finish().await?;
                Ok::<_, Cancelled>((x, y))
            })
        });
        assert_eq!(r, Ok(((true, 0), (true, 0))));
        assert_eq!(total.lock_blocking().map(|g| g.get()).ok(), Some(4000));
    }

    /// The fixtures' shape with `abandon` (D-2092): `a` parks between two segments; `c` starts early while the
    /// scheduler waits for `a`'s first, and goes on past its checkpoint to a second one while it waits for `a`'s
    /// second, after `d` has completed; then `main` abandons `c`, whose logical turn finds it cancelled at its first
    /// checkpoint. The dropped run waits at its second checkpoint, where it observes the cancellation and unwinds.
    fn abandoned_past_its_checkpoint(pooled: bool) -> (Result<i64, i64>, bool) {
        let (ready_tx, ready) = mpsc::channel::<()>();
        let (passed_tx, passed) = mpsc::channel::<()>();
        let ran_on = went_on_flag();
        let flag = ran_on.clone();
        let r = block_on(async move {
            let tasks = Scope::new();
            let a = launch_work(&tasks, pooled, move || async move {
                if signalled(pooled, &ready) {
                    std::thread::sleep(SETTLE);
                }
                checkpoint().await?;
                let _ = signalled(pooled, &passed);
                Ok(1)
            });
            let c = launch_work(&tasks, pooled, move || async move {
                crate::records::log("info", "c one", "late");
                let _ = ready_tx.send(());
                checkpoint().await?;
                crate::records::log("info", "c two", "late");
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = passed_tx.send(());
                checkpoint().await?;
                crate::records::log("info", "c three", "late");
                Ok(3)
            });
            let d = tasks.launch("bad", async { Ok::<Result<i64, i64>, Cancelled>(Err(-1)) });
            let x = tasks.join(a).await?;
            let y = tasks.join(d).await?;
            c.abandon().await?;
            trace_event("loans-end");
            tasks.finish().await?;
            Ok::<_, Cancelled>(y.map(|v| v + x))
        })
        .unwrap();
        (r, ran_on.load(std::sync::atomic::Ordering::SeqCst))
    }

    #[test]
    fn abandoned_work_that_went_on_is_dropped_and_unwinds_at_its_next_checkpoint() {
        let _pool = shared();
        let inline = reported(false, abandoned_past_its_checkpoint);
        assert_eq!(inline.0, (Err(-1), false));
        assert_eq!(inline.1.len(), 1, "{:?}", inline.1);
        assert!(inline.1[0].contains("c one"));
        assert!(inline.2.ends_with("cancel work#2|suspend main|resume work#2|cancelled work#2|complete work#2|resume main|join work#2|loans-end"), "{}", inline.2);
        let pooled = reported(true, abandoned_past_its_checkpoint);
        assert!(pooled.0 .1, "c was not released past its checkpoint: the test did not reach the race");
        assert_eq!((pooled.0 .0, pooled.1, pooled.2, pooled.3), (inline.0 .0, inline.1, inline.2, inline.3));
    }
}

#[cfg(test)]
mod serving_tests {
    use super::*;

    #[test]
    fn a_request_has_its_own_task_and_count_and_gives_the_sender_s_back() {
        let _outer = crate::stack::enter();
        let _again = crate::stack::enter();
        assert_eq!((crate::stack::depth(), running_task()), (2, "main".to_string()));
        {
            let _request = Serving::enter();
            assert_eq!((crate::stack::depth(), running_task()), (0, "request".to_string()));
            let _handler = crate::stack::enter();
            assert_eq!(crate::stack::depth(), 1);
            // an async handler's executor is the request's too
            assert_eq!(request(async { Ok::<_, Cancelled>(running_task()) }, None), Ok("request".to_string()));
        }
        assert_eq!((crate::stack::depth(), running_task()), (2, "main".to_string()));
    }
}
