//! The jobs kit natively (`fortis.jobs`; Platform 5.5, X-1410): what the code the lowering generates for a head's
//! `jobs:` uses. A `Queue[T]` writes its payload's canonical wire text into its job's queue at once; a run's
//! `TaskContext` carries its ID, the job's name, the attempt and a logger whose records carry `job` and `run`. The runner
//! itself is fortis-runtime's (`fortis_runtime::jobs`), which the VM shares; the host runs a served application's jobs on
//! workers of its own, and a started one's when its test asks (`RunningServer::run_jobs`, `advance`).

use std::marker::PhantomData;
use std::sync::Arc;

pub use fortis_runtime::jobs::{Report, Run, Runner, Spec};

use crate::codec::Codec;
use crate::failure::{Failure, Outcome};
use crate::http::Logger;
use crate::show::Show;

/// The runner of an application's jobs, when its head lists some: a started server's (`manual`) waits for its test, in
/// job time from `now`; a served one's runs on the clock's time. Its gauges count into the process's registry.
pub fn runner(specs: Vec<Spec>, now: Option<crate::numeric::Timestamp>, manual: bool) -> Option<Arc<Runner>> {
    if specs.is_empty() {
        return None;
    }
    let now = now.map_or_else(fortis_runtime::jobs::wall_ns, |t| t.0 as i128);
    let metrics: fortis_runtime::server::Metrics = Arc::new(fortis_runtime::metrics::registry());
    Some(Arc::new(Runner::new(specs, now, manual, fortis_runtime::jobs::fresh_ids()).with_gauges(fortis_runtime::jobs::gauges_into(metrics))))
}

/// `Queue[T]` (Platform 5.5): the queue of the one job the head lists whose payload is `T`, minted for each request and
/// run that takes it.
pub struct Queue<T> {
    runner: Option<Arc<Runner>>,
    job: usize,
    payload: PhantomData<fn(T)>,
}

impl<T> Queue<T> {
    pub fn new(runner: Option<Arc<Runner>>, job: usize) -> Queue<T> {
        Queue { runner, job, payload: PhantomData }
    }
}

impl<T: Codec> Queue<T> {
    /// Writes the payload's wire text into the job's queue; fails `job.full` when the job already has its `queue:`
    /// bound of runs waiting, and `job.stopping` once the host has begun to stop.
    pub fn enqueue(&self, payload: T, origin: &'static str) -> Outcome<()> {
        // the payload's JSON wire text (Platform 4.5), which the run decodes by its job's payload type
        let text = crate::codec::to_json(&payload);
        let Some(runner) = &self.runner else { return Err(Failure::new(fortis_runtime::jobs::STOPPING, origin)) };
        runner.enqueue(self.job, Some(text), fortis_runtime::tracing::capture()).map_err(|code| Failure::new(code, origin))
    }
}

impl<T> Clone for Queue<T> {
    fn clone(&self) -> Self {
        Queue { runner: self.runner.clone(), job: self.job, payload: PhantomData }
    }
}

impl<T> std::fmt::Debug for Queue<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Queue({})", self.job)
    }
}

// the kit declares no fields of `Queue`, so it shows as the interpreter shows a class without fields
impl<T> Show for Queue<T> {
    fn show(&self) -> String {
        "Queue()".to_string()
    }
}

/// A run's context (LR 11.6), which the host mints for each run.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskContext {
    pub id: String,
    pub job: String,
    pub attempt: i64,
    pub log: Logger,
}

impl TaskContext {
    pub fn new(run: &str, job: &str, attempt: u32) -> TaskContext {
        TaskContext { id: run.to_string(), job: job.to_string(), attempt: attempt as i64, log: Logger::of_run(job, run) }
    }
}

impl Show for TaskContext {
    fn show(&self) -> String {
        format!("TaskContext(id: {}, job: {}, attempt: {}, log: {})", self.id, self.job, self.attempt, self.log.show())
    }
}

/// A run's payload, decoded from its wire text by the job's payload type; `None` when it does not decode, which only a
/// defect of the host could cause.
pub fn payload<T: Codec>(run: &Run, refine: &crate::codec::Refine) -> Option<T> {
    crate::codec::from_json_param(run.payload.as_deref().unwrap_or("null"), refine, false).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_writes_its_payloads_wire_text_and_a_full_one_fails() {
        let runner = Arc::new(Runner::new(vec![Spec { queue: 1, ..Spec::job("main.Book.send") }], 0, true, Box::new(|| "r".to_string())));
        let q: Queue<i64> = Queue::new(Some(runner.clone()), 0);
        assert!(q.enqueue(7, "t").is_ok());
        assert_eq!(q.enqueue(8, "t").err().map(|f| f.code.to_string()).as_deref(), Some("job.full"));
        let ran = runner.run_jobs(|run| { assert_eq!(run.payload.as_deref(), Some("7")); (None, false) }, |_| {}).unwrap();
        assert_eq!(ran.len(), 1);
        let none: Queue<i64> = Queue::new(None, 0);
        assert_eq!(none.enqueue(1, "t").err().map(|f| f.code.to_string()).as_deref(), Some("job.stopping"));
    }

    #[test]
    fn a_runs_context_carries_its_job_and_run_to_its_logger() {
        let c = TaskContext::new("r-1", "main.Book.send", 2);
        assert_eq!((c.id.as_str(), c.job.as_str(), c.attempt), ("r-1", "main.Book.send", 2));
        assert_eq!(c.log, Logger::of_run("main.Book.send", "r-1"));
    }
}
