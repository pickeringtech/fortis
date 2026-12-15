//! The `application` head's `jobs:` (Platform 2.3, 5.5; X-1410): its schema (E-APP-001), its entries (E-APP-002), the
//! job counter it reserves (E-APP-004), its payloads and queues (E-APP-005) and the clock its `run` then requires, judged
//! by both checkers over tests/cases/heads/jobs.json, which checker/heads.py runs too.
use fortis_testkit::Json;

fn check_as(input: &Json, expect: &Json, file: &str) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let app = fortis_di::application::elaborate(source);
    let records: Vec<fortis_diag::Record> = if app.problems.is_empty() {
        let parsed = fortis_syntax::parse_module(&app.text).unwrap();
        // a record's line is the source's, as `fortisc check` gives it: the elaboration's origins map it back
        let mut records = fortis_types::check::check_parsed(&parsed, file);
        if let Some(origins) = &app.origins {
            for r in records.iter_mut() {
                r.line = origins.get(r.line - 1).copied().unwrap_or(r.line);
            }
        }
        records
    } else {
        app.problems.iter().map(|p| p.record(file)).collect()
    };
    let field = |r: &fortis_diag::Record, k: &str| r.fields.get(k).and_then(Json::as_str).map(str::to_string);
    let mut actual: Vec<Json> = records
        .iter()
        .map(|r| {
            let detail = field(r, "property").or_else(|| field(r, "entry")).unwrap_or_default();
            Json::Arr(vec![Json::str(&r.code), Json::Int(r.line as i64), Json::Int(r.column as i64), Json::str(&detail)])
        })
        .collect();
    actual.sort_by_key(|j| j.to_line());
    let mut wanted: Vec<Json> = expect.get("records").unwrap().as_arr().unwrap().to_vec();
    wanted.sort_by_key(|j| j.to_line());
    assert_eq!(actual, wanted, "{records:?}");
}

fn check(input: &Json, expect: &Json) {
    check_as(input, expect, "jobs_head.ft");
}

fortis_testkit::case_tests!("heads/jobs.json", check;
    head_with_jobs_runs_with_its_clock,
    head_with_jobs_needs_the_clock,
    head_without_jobs_keeps_its_optional_clock,
    jobs_empty_list,
    jobs_not_a_list,
    job_listed_twice,
    job_entry_without_job_aspect,
    job_entry_of_another_type,
    job_entry_associated_function,
    job_function_takes_the_state,
    job_entry_names_a_class,
    two_jobs_one_payload,
    route_queue_of_unlisted_job,
    route_queue_in_head_without_jobs,
    job_queue_of_unlisted_job,
    route_takes_task_context,
    job_queue_of_a_listed_job,
    job_counter_reserved_with_jobs,
    job_counter_free_without_jobs
);
