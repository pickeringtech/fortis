//! LR 8.4 and 11.3: a lambda writes `recovers` when it discharges a failure unreported (D-51.7), shared with Python.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
    // the record's correction writes `recovers ` into the head that lacks it: before a lambda's `fn`, or before `func`;
    // none for a lambda passed where a function type that is not `recovers` is expected, which would refuse it (D-2012)
    if expect.get("corrected").and_then(Json::as_bool) == Some(false) {
        assert!(records.iter().all(|r| r.correction.is_none()), "{records:?}");
        return;
    }
    for r in records.iter().filter(|r| r.code == "E-EFF-001") {
        let correction = r.to_json().get("correction").cloned().unwrap_or_else(|| panic!("no correction: {}", r.to_json().to_line()));
        let edit = &correction.get("edits").unwrap().as_arr().unwrap()[0];
        assert_eq!(edit.get("replacement").and_then(Json::as_str), Some("recovers "), "{}", r.to_json().to_line());
        let line = source.lines().nth(edit.get("line").unwrap().as_i64().unwrap() as usize - 1).unwrap();
        let rest = &line[edit.get("column").unwrap().as_i64().unwrap() as usize - 1..];
        let head = if r.message.starts_with("lambda") { "fn" } else { "func" };
        assert!(rest.starts_with(head), "{line:?} at {}", r.to_json().to_line());
    }
}

fortis_testkit::case_tests!("effects/lambda_recovers.json", check;
    passed_to_callback_unwritten,
    given_to_map_unwritten,
    bound_and_called_unwritten,
    block_catch_unwritten,
    calls_recovers_function_unwritten,
    written_enclosing_unwritten,
    written_both,
    written_once_both,
    written_to_plain_parameter,
    written_to_recovers_parameter,
    written_to_recovers_parameter_caller_unwritten,
    reported_then_recovered,
    propagated_try_lambda,
    blocking_work_unwritten,
);
