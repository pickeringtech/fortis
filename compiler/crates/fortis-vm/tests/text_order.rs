//! D-1755 (LR 10.3, 13; X-1227): a record's text lists its named fields in declaration order on every runner: a
//! failure's payload in the order its error declares them, however the call orders its arguments, and a log's fields
//! in the order its statement writes them. `fortis_vm::records` gives `fortis run --vm` each record with that order,
//! as the test runner gives `fortisc test`.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

const SOURCE: &str = "error Bad {\n  code: \"l.bad\"\n  payload { zeta: Int, alpha: String, mid: Int }\n}\n\ntry func main() {\n  log.info(\"step\", zeta: 2, alpha: \"a\", mid: 1)\n  log.warn(\"again\", mid: 1, alpha: \"a,zeta=9\", zeta: 2)\n  let v = 3\n  if v > 2 {\n    fail Bad(alpha: \"x,mid=1\", mid: 4, zeta: v)\n  }\n}\n";

fn strs(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|x| x.to_string()).collect()
}

/// Observations carry their fields only when the telemetry plan permits them (`FORTIS_TELEMETRY`), which is read once
/// per process: every test here sets it first.
fn permit() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| std::env::set_var("FORTIS_TELEMETRY", "permit-all"));
}

#[test]
fn records_carry_their_text_order() {
    permit();
    let program = fixture::build(SOURCE);
    let out = fortis_vm::run_main(&program, "order.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 1, "{}", out.text);
    let recs = fortis_vm::records(&out);
    let orders: Vec<(String, Option<Vec<String>>)> = recs.iter().map(|(r, o)| (r.get("kind").and_then(fortis_diag::Json::as_str).unwrap_or("").to_string(), o.clone())).collect();
    assert_eq!(orders, vec![
        ("log".to_string(), Some(strs(&["zeta", "alpha", "mid"]))),
        ("log".to_string(), Some(strs(&["mid", "alpha", "zeta"]))),
        ("runtime-failure".to_string(), Some(strs(&["zeta", "alpha", "mid"]))),
    ]);
}

#[test]
fn a_failure_payload_is_held_in_declaration_order() {
    permit();
    let program = fixture::build(SOURCE);
    let out = fortis_vm::run_main(&program, "order.ft", &[], &Default::default());
    let flat = out.reports.iter().find(|r| r.iter().any(|(k, v)| k == "kind" && v == "runtime-failure")).unwrap();
    let payload = flat.iter().find(|(k, _)| k == "payload").map(|(_, v)| v.as_str()).unwrap();
    assert_eq!(payload, "zeta=3,alpha=x,mid=1,mid=4");
}

/// D-1915, D-1917: every kind of runtime record is written as the interpreter writes it, its named fields in their text
/// order and a program's control characters escaped (the table interpreter/records.py `render` also reads).
fn check_text(input: &fortis_testkit::Json, expect: &fortis_testkit::Json) {
    let order: Option<Vec<String>> = match input.get("order") {
        Some(fortis_testkit::Json::Arr(keys)) => Some(keys.iter().map(|k| k.as_str().unwrap().to_string()).collect()),
        _ => None,
    };
    let got = fortis_vm::render::record_text(input.get("record").unwrap(), order.as_deref());
    assert_eq!(fortis_testkit::Json::str(got), *expect);
}

mod record_text_table {
    use super::check_text;
    fortis_testkit::case_tests!("runtime/record_text.json", check_text;
        audit,
        observation_frame_in_capture_order,
        observation_frame_withheld,
        observation_event_escaped,
        observation_event_bare,
        log_fields_in_statement_order,
        log_escaped,
        log_of_a_request,
        access_failed,
        access_escaped_request,
        defect,
        buffer_overflow,
        task_lifecycle,
        task_completion,
        runtime_failure_in_declaration_order,
        runtime_failure_escaped,
        test_result_pass,
        test_result_case,
        test_result_escaped,
        test_result_snapshot_diff,
        test_result_error,
        property_failure,
        // X-1295, D-1960, D-1961, D-1962
        property_failure_in_parameter_order,
        property_failure_nested_inputs,
        log_line_separators,
        test_result_line_separators,
        observation_event_line_separators,
        runtime_failure_code_escaped,
        // X-1410
        job_retrying,
        job_skipped,
        log_of_a_run
    );
}

const OBSERVED: &str = "error Bad {\n  code: \"l.bad\"\n  payload { zeta: Int, alpha: String }\n}\n\nobservation Trace {\n  alpha: Int                         required: all\n  zeta: Int                          required: all\n}\n\nobservation Ev {\n  alpha: String<scalars: 0..64>      required: all\n  zeta: Int                          required: all\n}\n\n@observe(Trace)\nfunc work() Int {\n  capture zeta = 2\n  capture alpha = 1\n  return 0\n}\n\ntry func main() {\n  discard work()\n  record Ev(zeta: 5, alpha: \"a,zeta=9\\tq\")\n  log.info(\"step\", zeta: 2, alpha: \"a\\nwarn: forged\")\n  let v = 3\n  if v > 2 {\n    fail Bad(alpha: \"x\\ny\", zeta: v)\n  }\n}\n";

#[test]
fn every_record_of_a_run_is_written_as_the_interpreter_writes_it() {
    // `fortis run --vm --format text` (D-1915): an observation frame and event in capture order, never as JSON, and
    // every value a program supplies escaped (D-1917)
    permit();
    let program = fixture::build(OBSERVED);
    let out = fortis_vm::run_main(&program, "obs.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 1, "{}", out.text);
    let text: Vec<String> = fortis_vm::records(&out).iter().map(|(r, o)| fortis_vm::render::record_text(r, o.as_deref())).collect();
    assert_eq!(text, vec![
        "frame Trace of work [success]: zeta=2, alpha=1".to_string(),
        "event Ev: zeta=5, alpha=a,zeta=9\\tq".to_string(),
        "info: step (zeta: 2, alpha: a\\nwarn: forged)".to_string(),
        "failure l.bad in main at obs.ft:29 (zeta: 3, alpha: x\\ny)".to_string(),
    ]);
}

#[test]
fn the_harness_line_escapes_values_and_keeps_a_log_s_order() {
    // `fortisc vm F --stdout`'s `record:` lines (D-1916): a value never breaks the line, a log's fields in their order
    permit();
    let program = fixture::build(OBSERVED);
    let out = fortis_vm::run_main(&program, "obs.ft", &[], &Default::default());
    let lines: Vec<String> = out.reports.iter().map(fortis_vm::render::harness_line).collect();
    assert!(lines.iter().all(|l| !l.chars().any(char::is_control)), "{lines:?}");
    let log = lines.iter().find(|l| l.starts_with("kind=log")).unwrap();
    assert!(log.contains("fields={\"zeta\": \"2\", \"alpha\": \"a\\nwarn: forged\"}; field_order=zeta,alpha"), "{log}");
    let failure = lines.iter().find(|l| l.starts_with("kind=runtime-failure")).unwrap();
    assert!(failure.contains("payload=zeta=3,alpha=x\\ny;"), "{failure}");
    let event = lines.iter().find(|l| l.starts_with("kind=observation-event")).unwrap();
    assert!(event.ends_with("fields=zeta=5,alpha=a,zeta=9\\tq"), "{event}");
}

#[test]
fn an_observation_s_fields_keep_their_capture_order_exactly() {
    // a value holding `,` and `=` cannot move a key (X-1227's exact match, applied to observations)
    let rec: fortis_vm::machine::Record = vec![("kind".into(), "observation-event".into()), ("schema".into(), "Ev".into()),
        ("fields".into(), "zeta=a,alpha=1,alpha=b,zeta=2".into())];
    let json = fortis_diag::Json::parse("{\"fields\": {\"alpha\": \"b,zeta=2\", \"zeta\": \"a,alpha=1\"}, \"kind\": \"observation-event\", \"schema\": \"Ev\"}").unwrap();
    assert_eq!(fortis_vm::text_order(&rec, &json), Some(vec!["zeta".to_string(), "alpha".to_string()]));
    let withheld: fortis_vm::machine::Record = vec![("kind".into(), "observation-frame".into()), ("fields".into(), String::new())];
    let json = fortis_diag::Json::parse("{\"fields\": {}, \"kind\": \"observation-frame\"}").unwrap();
    assert_eq!(fortis_vm::text_order(&withheld, &json), Some(vec![]));
}
