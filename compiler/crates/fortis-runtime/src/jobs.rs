//! The host's job runner (Platform 5.5, jobs and schedules; v1.1, X-1410), the port of interpreter/jobs.py, step for
//! step, which the VM and native code share; tests/cases/jobs/runner.json is the arbiter. Jobs are kept in memory, in
//! the process (the owner's decision of 9 December 2026); `every:` and `cron:` are in UTC; a stop drops the runs
//! still waiting, with a record.
//!
//! `Core` is the runner's state, with time given to every step:
//!
//! - **A run** is one enqueued payload (`Queue[T].enqueue`, trigger `queue`) or one occurrence of a schedule (trigger
//!   `schedule`), with its ID, its attempt (from 1), the job time it falls due and the order of its first enqueueing.
//!   It waits until it is due and its job has a free slot (`concurrency:`); runs start in the order they fell due,
//!   ties in the order of first enqueueing.
//! - **A failure** with attempts left waits `min(backoff * 2^(n-1), maxBackoff)` after the n-th attempt, then runs
//!   again with the same payload and ID (`retrying`); otherwise the run has `failed`. A defect is not retried.
//! - **A schedule** falls due at each occurrence after the server starts; an occurrence is in progress from the moment
//!   it falls due until it succeeds or fails for the last time, and one that falls due while the previous is in
//!   progress is `skipped`. A host behind by several runs the latest and skips the others.
//! - **The bound** (`queue:`): past it `enqueue` fails `job.full`; once the host has begun to stop, `job.stopping`.
//! - **A stop** drops every waiting run, counted per job (`job.dropped`); runs in flight go on, unretried.
//!
//! `Runner` holds a core behind a lock for the host: a started server's (`manual`, a test's: nothing runs by itself,
//! and `run_jobs` and `advance` run what is due in job time, on the caller's thread, one at a time) or a served one's
//! (`work`, each of the host's job workers taking the next run due on the clock's time).

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

pub const FULL: &str = "job.full";
pub const STOPPING: &str = "job.stopping";
pub const TIMEOUT: &str = "job.timeout";
pub const UNFINISHED: &str = "job.unfinished";
pub const DROPPED: &str = "job.dropped";
pub const DEFECT: &str = "runtime.defect";
/// The most runs one `runJobs()` or `advance(by:)` runs, past which it fails `job.unfinished`.
pub const MAX_RUNS: usize = 10_000;
pub const STILL_RUNNING: &str = "job still running at the shutdown deadline";
pub const DROPPED_MESSAGE: &str = "waiting runs dropped at shutdown";

/// A job or schedule the head lists: its module-qualified name, whether it is a schedule, and its properties.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub name: String,
    pub schedule: bool,
    pub attempts: u32,
    pub backoff_ns: i128,
    pub max_backoff_ns: i128,
    pub timeout_ns: Option<i128>,
    pub concurrency: usize,
    pub queue: usize,
    pub every_ns: Option<i128>,
    pub cron: Option<String>,
}

impl Spec {
    /// A `@job` with the kit's defaults.
    pub fn job(name: &str) -> Spec {
        Spec { name: name.into(), schedule: false, attempts: 1, backoff_ns: 1_000_000_000, max_backoff_ns: 600_000_000_000, timeout_ns: None, concurrency: 1, queue: 1000, every_ns: None, cron: None }
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub id: String,
    pub job: usize,
    pub payload: Option<String>,
    pub attempt: u32,
    pub due: i128,
    pub seq: u64,
    pub trigger: &'static str,
    /// the trace context it was enqueued under: its span's parent
    pub parent: Option<crate::tracing::Context>,
}

/// What one step of a run came to: `succeeded`, `retrying` (with the wait), `failed` (with the code) or `skipped` (an
/// occurrence that never ran: no run).
#[derive(Clone, Debug)]
pub struct Ended {
    pub job: usize,
    pub outcome: &'static str,
    pub run: Option<Run>,
    pub failure: Option<String>,
    pub retry_ns: Option<i128>,
}

/// The wait after the `attempt`-th attempt failed: `backoff` doubled for each attempt before it, at most `maxBackoff`.
pub fn retry_wait(spec: &Spec, attempt: u32) -> i128 {
    let mut wait = spec.backoff_ns;
    for _ in 1..attempt {
        if wait >= spec.max_backoff_ns {
            break;
        }
        wait *= 2;
    }
    wait.min(spec.max_backoff_ns)
}

/// The schedule's first occurrence strictly after `after` (nanoseconds since the Unix epoch, UTC).
pub fn next_occurrence(spec: &Spec, after: i128) -> Option<i128> {
    if let Some(every) = spec.every_ns.filter(|e| *e > 0) {
        return Some((after.div_euclid(every) + 1) * every);
    }
    // the checkers' parser (crate::cron), which refuses a text that never fires when the program is checked
    let cron = crate::cron::parse(spec.cron.as_deref()?).ok()?;
    let seconds = i64::try_from(after.div_euclid(1_000_000_000)).ok()?;
    Some(cron.next_after(seconds) as i128 * 1_000_000_000)
}

/// The runner's state (the module comment); `Runner` holds it behind its lock.
pub struct Core {
    pub specs: Vec<Spec>,
    ids: Box<dyn FnMut() -> String + Send>,
    waiting: Vec<Run>,
    pub running: Vec<usize>,
    flight: Vec<Run>,
    in_progress: Vec<bool>,
    next_at: Vec<Option<i128>>,
    seq: u64,
    pub stopping: bool,
}

impl Core {
    pub fn new(specs: Vec<Spec>, now: i128, ids: Box<dyn FnMut() -> String + Send>) -> Core {
        let n = specs.len();
        let next_at = specs.iter().map(|s| if s.schedule { next_occurrence(s, now) } else { None }).collect();
        Core { specs, ids, waiting: vec![], running: vec![0; n], flight: vec![], in_progress: vec![false; n], next_at, seq: 0, stopping: false }
    }

    /// A payload's run, due now; or the failure's code (`job.full`, `job.stopping`).
    pub fn enqueue(&mut self, job: usize, payload: Option<String>, now: i128, parent: Option<crate::tracing::Context>) -> Result<(), &'static str> {
        if self.stopping {
            return Err(STOPPING);
        }
        if self.waiting_count(job) >= self.specs[job].queue {
            return Err(FULL);
        }
        self.seq += 1;
        let id = (self.ids)();
        self.waiting.push(Run { id, job, payload, attempt: 1, due: now, seq: self.seq, trigger: "queue", parent });
        Ok(())
    }

    /// The occurrences fallen due by `now`: the latest of each schedule's is queued unless one is in progress; every
    /// other is skipped.
    pub fn tick(&mut self, now: i128) -> Vec<Ended> {
        let mut out = vec![];
        if self.stopping {
            return out;
        }
        for j in 0..self.specs.len() {
            let mut due = vec![];
            let mut next = self.next_at[j];
            while let Some(t) = next.filter(|t| *t <= now) {
                due.push(t);
                next = next_occurrence(&self.specs[j], t);
            }
            let Some(&at) = due.last() else { continue };
            self.next_at[j] = next;
            for _ in 1..due.len() {
                out.push(Ended { job: j, outcome: "skipped", run: None, failure: None, retry_ns: None });
            }
            if self.in_progress[j] {
                out.push(Ended { job: j, outcome: "skipped", run: None, failure: None, retry_ns: None });
                continue;
            }
            self.in_progress[j] = true;
            self.seq += 1;
            let id = (self.ids)();
            self.waiting.push(Run { id, job: j, payload: None, attempt: 1, due: at, seq: self.seq, trigger: "schedule", parent: None });
        }
        out
    }

    /// The next run to start at `now`: due, of a job with a free slot, the earliest due, then the first enqueued.
    pub fn take(&mut self, now: i128) -> Option<Run> {
        if self.stopping {
            return None;
        }
        let best = self
            .waiting
            .iter()
            .enumerate()
            .filter(|(_, r)| r.due <= now && self.running[r.job] < self.specs[r.job].concurrency)
            .min_by_key(|(_, r)| (r.due, r.seq))
            .map(|(i, _)| i)?;
        let run = self.waiting.remove(best);
        self.running[run.job] += 1;
        self.flight.push(run.clone());
        Some(run)
    }

    /// A run taken and not started goes back to wait, as it was.
    pub fn put_back(&mut self, run: Run) {
        self.running[run.job] = self.running[run.job].saturating_sub(1);
        self.flight.retain(|r| !(r.id == run.id && r.attempt == run.attempt));
        self.waiting.push(run);
    }

    /// A run's attempt ended at `now`, with the failure's code or None.
    pub fn finish(&mut self, run: &Run, now: i128, failure: Option<String>, defect: bool) -> Ended {
        self.running[run.job] = self.running[run.job].saturating_sub(1);
        if let Some(i) = self.flight.iter().position(|r| r.id == run.id && r.attempt == run.attempt) {
            self.flight.remove(i);
        }
        let spec = &self.specs[run.job];
        let Some(code) = failure else {
            self.in_progress[run.job] = false;
            return Ended { job: run.job, outcome: "succeeded", run: Some(run.clone()), failure: None, retry_ns: None };
        };
        if !defect && run.attempt < spec.attempts && !self.stopping {
            let wait = retry_wait(spec, run.attempt);
            self.waiting.push(Run { attempt: run.attempt + 1, due: now + wait, ..run.clone() });
            return Ended { job: run.job, outcome: "retrying", run: Some(run.clone()), failure: Some(code), retry_ns: Some(wait) };
        }
        self.in_progress[run.job] = false;
        Ended { job: run.job, outcome: "failed", run: Some(run.clone()), failure: Some(code), retry_ns: None }
    }

    /// The first instant after `now` at which something falls due: a retry, or a schedule's occurrence; none once
    /// stopping.
    pub fn next_event(&self, now: i128) -> Option<i128> {
        if self.stopping {
            return None;
        }
        self.waiting.iter().map(|r| r.due).chain(self.next_at.iter().flatten().copied()).filter(|t| *t > now).min()
    }

    /// Begin to stop: the scheduler stops, and each job's waiting runs are dropped, (job, count) for each that had
    /// some, in the head's order.
    pub fn stop(&mut self) -> Vec<(usize, usize)> {
        self.stopping = true;
        let out = (0..self.specs.len()).map(|j| (j, self.waiting_count(j))).filter(|(_, n)| *n > 0).collect();
        self.waiting.clear();
        out
    }

    pub fn waiting_count(&self, job: usize) -> usize {
        self.waiting.iter().filter(|r| r.job == job).count()
    }

    pub fn in_flight(&self) -> Vec<Run> {
        self.flight.clone()
    }
}

/// One step the runner reports, as the record, the metrics and a test's `JobRun` see it.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub name: String,
    pub outcome: &'static str,
    pub attempt: u32,
    pub code: Option<String>,
    pub trigger: &'static str,
    pub run: Option<String>,
    pub duration_ns: Option<i128>,
    pub retry_ns: Option<i128>,
}

fn report(core: &Core, e: Ended, duration_ns: Option<i128>) -> Report {
    let name = core.specs[e.job].name.clone();
    match e.run {
        None => Report { name, outcome: "skipped", attempt: 1, code: None, trigger: "schedule", run: None, duration_ns: None, retry_ns: None },
        Some(r) => Report { name, outcome: e.outcome, attempt: r.attempt, code: e.failure, trigger: r.trigger, run: Some(r.id), duration_ns, retry_ns: e.retry_ns },
    }
}

impl Report {
    /// The run's `job` record (records::job).
    pub fn record(&self) -> (String, String) {
        crate::records::job(&self.name, self.trigger, self.outcome, self.run.as_deref(), self.run.as_ref().map(|_| self.attempt as i64), self.duration_ns, self.code.as_deref(), self.retry_ns)
    }
}

/// Fresh run IDs: 32 hexadecimal digits from the system's random source, as a request's (X-887).
#[cfg(feature = "http")]
pub fn fresh_ids() -> Box<dyn FnMut() -> String + Send> {
    Box::new(crate::server::fresh_id)
}

/// UTC nanoseconds since the Unix epoch: a served host's job time.
pub fn wall_ns() -> i128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128)
}

struct State {
    core: Core,
    /// a started server's job time, which only `advance` moves
    now: i128,
}

/// A core behind its lock, for the host (the module comment). What a run does is the caller's: `execute(run)` runs one
/// attempt and gives the failure's code or None, and whether it was a defect; `emit(report)` writes its record and
/// counts it.
pub struct Runner {
    state: Mutex<State>,
    changed: Condvar,
    /// a started server's: nothing runs by itself, and job time is the driver's
    pub manual: bool,
    /// told each job's runs waiting and running whenever they change: its two gauges
    gauges: Option<Gauges>,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Runner({:?})", self.names())
    }
}

/// What a runner tells of each job's runs waiting and running: the job's name and the two counts.
pub type Gauges = Box<dyn Fn(&str, i64, i64) + Send + Sync>;

impl Runner {
    pub fn new(specs: Vec<Spec>, now: i128, manual: bool, ids: Box<dyn FnMut() -> String + Send>) -> Runner {
        Runner { state: Mutex::new(State { core: Core::new(specs, now, ids), now }), changed: Condvar::new(), manual, gauges: None }
    }

    /// The same runner, telling `gauges` of each job's runs waiting and running whenever they change.
    pub fn with_gauges(mut self, gauges: Gauges) -> Runner {
        self.gauges = Some(gauges);
        self
    }

    fn changed_gauges(&self, s: &State) {
        if let Some(g) = &self.gauges {
            for (j, spec) in s.core.specs.iter().enumerate() {
                g(&spec.name, s.core.waiting_count(j) as i64, s.core.running[j] as i64);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn time(&self, s: &State) -> i128 {
        if self.manual { s.now } else { wall_ns() }
    }

    pub fn names(&self) -> Vec<String> {
        self.lock().core.specs.iter().map(|s| s.name.clone()).collect()
    }

    pub fn spec(&self, job: usize) -> Spec {
        self.lock().core.specs[job].clone()
    }

    /// `Queue[T].enqueue(payload)`: the payload's canonical wire text, waiting from now.
    pub fn enqueue(&self, job: usize, payload: Option<String>, parent: Option<crate::tracing::Context>) -> Result<(), &'static str> {
        let mut s = self.lock();
        let now = self.time(&s);
        let r = s.core.enqueue(job, payload, now, parent);
        if r.is_ok() {
            self.changed_gauges(&s);
            self.changed.notify_all();
        }
        r
    }

    /// A job's runs waiting and running, for its gauges.
    pub fn gauges(&self, job: usize) -> (i64, i64) {
        let s = self.lock();
        (s.core.waiting_count(job) as i64, s.core.running[job] as i64)
    }

    /// A step on the core itself, under the lock (the shared table's rows step it at times they give).
    pub fn with_core<T>(&self, f: impl FnOnce(&mut Core) -> T) -> T {
        f(&mut self.lock().core)
    }

    /// The job time of a started server.
    pub fn now(&self) -> i128 {
        self.lock().now
    }

    fn due<E, R>(&self, execute: &mut E, emit: &mut R, out: &mut Vec<Report>) -> Result<(), &'static str>
    where
        E: FnMut(&Run) -> (Option<String>, bool),
        R: FnMut(&Report),
    {
        loop {
            let (skipped, run) = {
                let mut s = self.lock();
                let now = s.now;
                let skipped: Vec<Report> = s.core.tick(now).into_iter().map(|e| report(&s.core, e, None)).collect();
                let run = match s.core.take(now) {
                    // put back as it was: the call fails, and the run is still due
                    Some(r) if out.iter().filter(|x| x.outcome != "skipped").count() >= MAX_RUNS => {
                        s.core.put_back(r);
                        return Err(UNFINISHED);
                    }
                    run => run,
                };
                self.changed_gauges(&s);
                (skipped, run)
            };
            for r in skipped {
                emit(&r);
                out.push(r);
            }
            let Some(run) = run else { return Ok(()) };
            out.push(self.attempt(&run, execute, emit));
        }
    }

    /// One attempt of a run taken from the core: run by `execute`, ended at the job time (a started server's) or the
    /// clock's, and reported through `emit`. It runs in a span of its own when tracing is on (Platform 6.6):
    /// `INTERNAL`, named `job` and the job's name, a child of the span that enqueued it, or a new trace for a schedule's
    /// run; its record carries that trace.
    fn attempt<E, R>(&self, run: &Run, execute: &mut E, emit: &mut R) -> Report
    where
        E: FnMut(&Run) -> (Option<String>, bool),
        R: FnMut(&Report),
    {
        use crate::tracing::{self, Attribute as A};
        let (name, timeout_ns) = {
            let s = self.lock();
            (s.core.specs[run.job].name.clone(), s.core.specs[run.job].timeout_ns)
        };
        // `timeout:`, by Platform 4.1's rule for a route's deadline: the backend reads it while the run runs
        let deadline = timeout_ns.map(|t| std::time::Instant::now() + Duration::from_nanos(t.max(0) as u64));
        let _deadline = crate::request_limits::activate(deadline);
        let _outer = tracing::activate(run.parent.clone());
        let mut span = tracing::start(&format!("job {name}"), 1, vec![
            ("fortis.job.name".into(), A::String(name.clone())),
            ("fortis.job.attempt".into(), A::Int(run.attempt as i64)),
            ("fortis.job.trigger".into(), A::String(run.trigger.into())),
        ], run.parent.clone());
        let started = std::time::Instant::now();
        let (mut failure, defect) = execute(run);
        // a run past its deadline fails `job.timeout`, its result discarded, and is retried as any failure is
        if failure.is_none() && deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            failure = Some(TIMEOUT.to_string());
        }
        if let (Some(span), Some(code)) = (span.as_mut(), failure.as_deref()) {
            span.error(code);
        }
        let r = {
            let mut s = self.lock();
            let now = self.time(&s);
            let e = s.core.finish(run, now, failure, defect);
            self.changed_gauges(&s);
            self.changed.notify_all();
            report(&s.core, e, Some(started.elapsed().as_nanos() as i128))
        };
        emit(&r);
        drop(span);
        r
    }

    /// `runJobs()`: every run due at the job time, those they enqueue included, until none is due.
    pub fn run_jobs<E, R>(&self, mut execute: E, mut emit: R) -> Result<Vec<Report>, &'static str>
    where
        E: FnMut(&Run) -> (Option<String>, bool),
        R: FnMut(&Report),
    {
        let mut out = vec![];
        self.due(&mut execute, &mut emit, &mut out)?;
        Ok(out)
    }

    /// `advance(by:)`: job time moves forward by `by_ns`, stopping at each instant something falls due on the way, and
    /// what is due at each is run; then what is due at the end.
    pub fn advance<E, R>(&self, by_ns: i128, mut execute: E, mut emit: R) -> Result<Vec<Report>, &'static str>
    where
        E: FnMut(&Run) -> (Option<String>, bool),
        R: FnMut(&Report),
    {
        let mut out = vec![];
        let target = self.lock().now + by_ns.max(0);
        loop {
            let at = {
                let s = self.lock();
                s.core.next_event(s.now)
            };
            match at {
                Some(at) if at <= target => {
                    self.lock().now = at;
                    self.due(&mut execute, &mut emit, &mut out)?;
                }
                _ => break,
            }
        }
        self.lock().now = target;
        self.due(&mut execute, &mut emit, &mut out)?;
        Ok(out)
    }

    /// One of a served host's job workers: it takes the next run due on the clock's time, runs it and reports it,
    /// sleeping until the next instant something falls due or an enqueue or an ended run wakes it, until the host
    /// begins to stop.
    pub fn work<E, R>(&self, mut execute: E, mut emit: R)
    where
        E: FnMut(&Run) -> (Option<String>, bool),
        R: FnMut(&Report),
    {
        loop {
            let (skipped, run) = {
                let mut s = self.lock();
                loop {
                    if s.core.stopping {
                        return;
                    }
                    let now = wall_ns();
                    let skipped: Vec<Report> = s.core.tick(now).into_iter().map(|e| report(&s.core, e, None)).collect();
                    let run = s.core.take(now);
                    if !skipped.is_empty() || run.is_some() {
                        self.changed_gauges(&s);
                        break (skipped, run);
                    }
                    let wait = s.core.next_event(now).map_or(Duration::from_secs(3600), |at| Duration::from_nanos((at - now).clamp(1_000_000, 3_600_000_000_000) as u64));
                    s = self.changed.wait_timeout(s, wait).unwrap_or_else(|e| e.into_inner()).0;
                }
            };
            for r in &skipped {
                emit(r);
            }
            let Some(run) = run else { continue };
            self.attempt(&run, &mut execute, &mut emit);
        }
    }

    /// Begin to stop: (job, count) for each job whose waiting runs were dropped; the workers end once their runs do.
    pub fn stop(&self) -> Vec<(usize, usize)> {
        let mut s = self.lock();
        let dropped = s.core.stop();
        self.changed_gauges(&s);
        self.changed.notify_all();
        dropped
    }

    pub fn stopping(&self) -> bool {
        self.lock().core.stopping
    }

    pub fn in_flight(&self) -> Vec<Run> {
        self.lock().core.in_flight()
    }

    /// After `stop`: wait until no run is in flight, or `timeout`; those still running.
    pub fn wait_idle(&self, timeout: Duration) -> Vec<Run> {
        let until = std::time::Instant::now() + timeout;
        let mut s = self.lock();
        while !s.core.flight.is_empty() {
            let now = std::time::Instant::now();
            if now >= until {
                break;
            }
            s = self.changed.wait_timeout(s, (until - now).min(Duration::from_millis(50))).unwrap_or_else(|e| e.into_inner()).0;
        }
        s.core.in_flight()
    }

    /// The records of a stop: one `warn` per job whose waiting runs were dropped (`job.dropped`, with the count).
    pub fn dropped_records(&self, dropped: &[(usize, usize)]) -> Vec<(String, String)> {
        let s = self.lock();
        dropped.iter().map(|(j, n)| crate::records::job_log("warn", DROPPED_MESSAGE, "host", &[("reason", DROPPED), ("count", &n.to_string())], &s.core.specs[*j].name, None)).collect()
    }

    /// The record that names a run still running at the shutdown deadline.
    pub fn still_running(&self, run: &Run) -> (String, String) {
        let s = self.lock();
        crate::records::job_log("error", STILL_RUNNING, "host", &[], &s.core.specs[run.job].name, Some(&run.id))
    }
}

/// A run's step reported by a host: its `job` record through `record`, and its count and the job's gauges in `metrics`.
pub fn emit(r: &Report, metrics: &crate::metrics::Registry, record: &dyn Fn(&str, &str)) {
    let (json, text) = r.record();
    record(&json, &text);
    metrics.job_ended(&r.name, r.outcome, r.duration_ns);
}

/// The gauges of a runner whose host counts into `metrics`.
pub fn gauges_into(metrics: std::sync::Arc<dyn AsRef<crate::metrics::Registry> + Send + Sync>) -> Gauges {
    Box::new(move |name, waiting, running| metrics.as_ref().as_ref().job_gauges(name, waiting, running))
}

/// A test's `runJobs()` (`by` None) or `advance(by:)` on a started server's runner, each run one attempt of the
/// handlers' `run_job`: what ran, in order, or `job.unfinished`.
pub fn drive<H: crate::dispatch::Handlers>(runner: &Runner, h: &mut H, by: Option<i128>, metrics: &crate::metrics::Registry, record: &dyn Fn(&str, &str)) -> Result<Vec<Report>, &'static str> {
    let execute = |run: &Run| h.run_job(run.job, run);
    let emitted = |r: &Report| emit(r, metrics, record);
    match by {
        None => runner.run_jobs(execute, emitted),
        Some(by) => runner.advance(by, execute, emitted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Box<dyn FnMut() -> String + Send> {
        let mut n = 0;
        Box::new(move || {
            n += 1;
            format!("r{n}")
        })
    }

    #[test]
    fn a_served_runner_runs_what_is_enqueued_on_its_workers_and_stops() {
        let runner = std::sync::Arc::new(Runner::new(vec![Spec { concurrency: 2, ..Spec::job("m.send") }], 0, false, ids()));
        let ran = std::sync::Arc::new(Mutex::new(vec![]));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let (runner, ran) = (runner.clone(), ran.clone());
                std::thread::spawn(move || runner.work(|r| { ran.lock().unwrap().push(r.payload.clone().unwrap()); (None, false) }, |_| {}))
            })
            .collect();
        for i in 0..5 {
            runner.enqueue(0, Some(i.to_string()), None).unwrap();
        }
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while ran.lock().unwrap().len() < 5 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(runner.stop(), vec![]);
        assert!(runner.wait_idle(Duration::from_secs(20)).is_empty());
        for w in workers {
            w.join().unwrap();
        }
        let mut got = ran.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["0", "1", "2", "3", "4"]);
        assert_eq!(runner.enqueue(0, Some("6".into()), None), Err(STOPPING));
    }

    #[test]
    fn a_run_past_its_timeout_fails_job_timeout_and_is_retried() {
        let runner = Runner::new(vec![Spec { attempts: 2, timeout_ns: Some(50_000_000), ..Spec::job("m.send") }], 0, true, ids());
        runner.enqueue(0, Some("1".into()), None).unwrap();
        let ran = runner.run_jobs(|_| { std::thread::sleep(Duration::from_millis(300)); (None, false) }, |_| {}).unwrap();
        assert_eq!(ran.iter().map(|r| (r.outcome, r.code.as_deref())).collect::<Vec<_>>(), vec![("retrying", Some(TIMEOUT))]);
        let quick = Runner::new(vec![Spec { timeout_ns: Some(10_000_000_000), ..Spec::job("m.send") }], 0, true, ids());
        quick.enqueue(0, Some("1".into()), None).unwrap();
        let ran = quick.run_jobs(|_| (None, false), |_| {}).unwrap();
        assert_eq!(ran.iter().map(|r| (r.outcome, r.code.as_deref())).collect::<Vec<_>>(), vec![("succeeded", None)]);
    }

    #[test]
    fn the_records_of_a_stop_name_each_job_and_its_count() {
        let runner = Runner::new(vec![Spec::job("m.send")], 0, true, ids());
        runner.enqueue(0, Some("1".into()), None).unwrap();
        runner.enqueue(0, Some("2".into()), None).unwrap();
        let dropped = runner.stop();
        assert_eq!(dropped, vec![(0, 2)]);
        let (json, text) = &runner.dropped_records(&dropped)[0];
        assert_eq!(json, "{\"fields\":{\"count\":\"2\",\"reason\":\"job.dropped\"},\"function\":\"host\",\"job\":\"m.send\",\"kind\":\"log\",\"level\":\"warn\",\"message\":\"waiting runs dropped at shutdown\",\"rule\":\"LANG-13-04\"}");
        assert_eq!(text, "warn: waiting runs dropped at shutdown (reason: job.dropped, count: 2) [job m.send]");
    }
}
