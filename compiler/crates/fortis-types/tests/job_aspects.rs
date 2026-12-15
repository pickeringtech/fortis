//! The job kit's aspects and signatures (Platform 5.5; X-1410): E-JOB-001 and E-JOB-002, judged by both checkers over
//! tests/cases/jobs/aspects.json, which checker/jobs.py runs too; each row gives the records as [code, line, column,
//! property]. The module is read as `fortisc check` reads it, the head's elaboration first.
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
    check_as(input, expect, "job_aspects.ft");
}

fortis_testkit::case_tests!("jobs/aspects.json", check;
    job_with_its_payload,
    job_with_everything,
    retry_by_constructor,
    retry_constructor_backoff_above_max,
    every_not_a_constant,
    cron_not_a_literal,
    schedule_every_and_cron,
    schedule_both_timings,
    schedule_neither_timing,
    every_not_whole_seconds,
    every_below_a_second,
    cron_never_fires,
    cron_field_out_of_range,
    cron_both_days,
    cron_seconds_field,
    timeout_not_positive,
    backoff_above_max,
    backoff_not_positive,
    retry_unknown_field,
    retry_attempts_out_of_range,
    job_without_payload,
    job_payload_not_codec,
    job_payload_from_the_library,
    job_two_payloads,
    schedule_with_payload,
    job_takes_a_capability,
    job_takes_a_request_context,
    job_takes_two_task_contexts,
    job_returns_a_value,
    job_takes_editable_self,
    both_job_aspects,
    job_and_route,
    job_aspect_argument_of_wrong_type
);
