//! Platform 5.5 (jobs and schedules; X-1410): the host's job runner on event rows: the order runs start in, the queue
//! bound and the slots, the retries' waits, a schedule's occurrences (skipped while one is in progress, the latest when
//! behind, nothing caught up), a stop, and a test's driver (`runJobs()`, `advance(by:)`) in job time.
//! `tests/python/jobs/test_runner.py` reads the same table (tests/cases/jobs/runner.json).
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fortis_runtime::jobs::*;
use fortis_testkit::Json;

fn int(j: &Json) -> i128 {
    match j {
        Json::Int(v) => *v as i128,
        _ => panic!("not an integer: {j:?}"),
    }
}

fn opt_int(j: Option<&Json>) -> Option<i128> {
    j.filter(|x| !matches!(x, Json::Null)).map(int)
}

fn spec(j: &Json) -> Spec {
    let mut s = Spec::job(j.get("name").and_then(Json::as_str).unwrap());
    s.schedule = j.get("kind").and_then(Json::as_str) == Some("schedule");
    s.attempts = opt_int(j.get("attempts")).unwrap_or(1) as u32;
    s.backoff_ns = opt_int(j.get("backoff_ns")).unwrap_or(s.backoff_ns);
    s.max_backoff_ns = opt_int(j.get("max_backoff_ns")).unwrap_or(s.max_backoff_ns);
    s.timeout_ns = opt_int(j.get("timeout_ns"));
    s.concurrency = opt_int(j.get("concurrency")).unwrap_or(1) as usize;
    s.queue = opt_int(j.get("queue")).unwrap_or(1000) as usize;
    s.every_ns = opt_int(j.get("every_ns"));
    s.cron = j.get("cron").and_then(Json::as_str).map(str::to_string);
    s
}

fn text_or_null(s: Option<&str>) -> Json {
    s.map_or(Json::Null, Json::str)
}

fn shown(r: &Report) -> Json {
    Json::Arr(vec![Json::str(&r.name), Json::Int(r.attempt as i64), Json::str(r.outcome), text_or_null(r.code.as_deref())])
}

/// A run's script: each entry the result of one run in order, the last repeated; an entry may enqueue first.
fn scripted<'a>(runner: &'a Runner, script: &'a [Json]) -> impl FnMut(&Run) -> (Option<String>, bool) + 'a {
    let mut at = 0;
    move |_run: &Run| {
        let entry = if script.is_empty() { Json::Null } else { script[at.min(script.len() - 1)].clone() };
        at += 1;
        let result = match &entry {
            Json::Obj(_) => {
                for e in entry.get("enqueue").and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default() {
                    let e = e.as_arr().unwrap();
                    let _ = runner.enqueue(int(&e[0]) as usize, e[1].as_str().map(str::to_string), None);
                }
                entry.get("result").cloned().unwrap_or(Json::Null)
            }
            other => other.clone(),
        };
        match result.as_str() {
            Some("!defect") => (Some(DEFECT.to_string()), true),
            Some(code) => (Some(code.to_string()), false),
            None => (None, false),
        }
    }
}

fn check(input: &Json, expect: &Json) {
    let specs: Vec<Spec> = input.get("jobs").and_then(Json::as_arr).unwrap().iter().map(spec).collect();
    let start = int(input.get("start").unwrap());
    let counter = Arc::new(Mutex::new(0));
    let ids = {
        let c = counter.clone();
        Box::new(move || {
            let mut n = c.lock().unwrap();
            *n += 1;
            format!("r{n}")
        })
    };
    // the core's own steps and the driver's share one core, as the Python runner's do
    let runner = Runner::new(specs, start, true, ids);
    let mut taken: HashMap<String, Run> = HashMap::new();
    let mut results = vec![];
    for e in input.get("events").and_then(Json::as_arr).unwrap() {
        let e = e.as_arr().unwrap();
        let op = e[0].as_str().unwrap();
        let r = match op {
            "enqueue" => {
                let payload = e[2].as_str().map(str::to_string);
                let r = if matches!(e[3], Json::Null) { runner.enqueue(int(&e[1]) as usize, payload, None) } else { runner.with_core(|core| core.enqueue(int(&e[1]) as usize, payload, int(&e[3]), None)) };
                match r {
                    Ok(()) => Json::Null,
                    Err(code) => Json::str(code),
                }
            }
            "take" => match runner.with_core(|core| core.take(int(&e[1]))) {
                Some(run) => {
                    let j = Json::Arr(vec![Json::str(&run.id), Json::Int(run.job as i64), Json::Int(run.attempt as i64), Json::str(run.trigger), text_or_null(run.payload.as_deref())]);
                    taken.insert(run.id.clone(), run);
                    j
                }
                None => Json::Null,
            },
            "finish" => {
                let run = taken[e[1].as_str().unwrap()].clone();
                let defect = e.get(4) == Some(&Json::Bool(true));
                let ended = runner.with_core(|core| core.finish(&run, int(&e[2]), e[3].as_str().map(str::to_string), defect));
                Json::Arr(vec![Json::str(ended.outcome), text_or_null(ended.failure.as_deref()), ended.retry_ns.map_or(Json::Null, |w| Json::Int(w as i64))])
            }
            "tick" => Json::Arr(runner.with_core(|core| core.tick(int(&e[1]))).iter().map(|x| Json::Arr(vec![Json::Int(x.job as i64), Json::str(x.outcome)])).collect()),
            "next" => runner.with_core(|core| core.next_event(int(&e[1]))).map_or(Json::Null, |t| Json::Int(t as i64)),
            "stop" => Json::Arr(runner.with_core(|core| core.stop()).iter().map(|(j, n)| Json::Arr(vec![Json::Int(*j as i64), Json::Int(*n as i64)])).collect()),
            "waiting" => Json::Int(runner.with_core(|core| core.waiting_count(int(&e[1]) as usize)) as i64),
            "running" => Json::Int(runner.with_core(|core| core.running[int(&e[1]) as usize]) as i64),
            "flight" => {
                let mut ids: Vec<String> = runner.in_flight().into_iter().map(|r| r.id).collect();
                ids.sort();
                Json::Arr(ids.iter().map(|i| Json::str(i)).collect())
            }
            "retry_wait" => Json::Int(retry_wait(&runner.spec(int(&e[1]) as usize), int(&e[2]) as u32) as i64),
            "run_jobs" => match runner.run_jobs(scripted(&runner, e[1].as_arr().unwrap()), |_| {}) {
                Ok(rs) => Json::Arr(rs.iter().map(shown).collect()),
                Err(code) => Json::str(code),
            },
            "advance" => match runner.advance(int(&e[1]), scripted(&runner, e[2].as_arr().unwrap()), |_| {}) {
                Ok(rs) => Json::Arr(rs.iter().map(shown).collect()),
                Err(code) => Json::str(code),
            },
            "now" => Json::Int(runner.now() as i64),
            other => panic!("unknown event {other}"),
        };
        results.push(r);
    }
    assert_eq!(Json::Arr(results), *expect.get("results").unwrap());
}

fortis_testkit::case_tests!("jobs/runner.json", check;
    runs_start_in_the_order_they_were_enqueued,
    past_its_queue_bound_enqueue_fails_job_full,
    concurrency_bounds_the_runs_of_a_job_at_once,
    each_job_has_its_own_slots,
    the_wait_doubles_from_backoff_up_to_max_backoff,
    a_failure_with_attempts_left_runs_again_after_its_wait,
    a_defect_is_not_retried,
    a_waiting_retry_counts_against_the_queue_bound,
    a_retry_due_with_a_new_run_starts_first,
    a_run_enqueued_before_a_retry_falls_due_starts_first,
    every_falls_due_on_the_epoch_multiples_after_the_start,
    nothing_before_the_start_is_caught_up,
    an_occurrence_while_the_previous_is_in_progress_is_skipped,
    an_occurrence_waiting_to_start_is_in_progress,
    behind_by_several_the_latest_runs_and_the_others_are_skipped,
    a_stop_drops_the_waiting_runs_and_refuses_new_ones,
    a_stop_with_nothing_waiting_drops_nothing,
    run_jobs_runs_what_is_due_and_what_it_enqueues,
    a_retry_not_yet_due_waits_for_advance,
    advance_runs_each_occurrence_at_its_instant,
    advance_skips_an_occurrence_while_a_retry_waits,
    advance_by_zero_runs_what_is_due_now,
    job_time_starts_at_the_clock_of_the_start,
    a_job_that_enqueues_itself_forever_is_unfinished,
    a_defect_in_a_run_is_failed_and_the_driver_goes_on,
    cron_falls_due_at_its_instants_in_utc
);
