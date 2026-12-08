//! The `application` head's `metrics:` entry (X-930; v0.3 R12): only a listed schema is counted, and its labels must
//! have finite domains (`E-APP-004` at the entry); both checkers judge every row of tests/cases/heads/metrics.json
//! with exactly the records listed. The module is read as the elaboration writes it, as `fortisc check` reads it: a
//! malformed head is reported by the kit's records alone.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let app = fortis_di::application::elaborate(source);
    let records: Vec<fortis_diag::Record> = if app.problems.is_empty() {
        let parsed = fortis_syntax::parse_module(&app.text).unwrap();
        fortis_types::check::check_parsed(&parsed, "metrics_head.ft")
    } else {
        app.problems.iter().map(|p| p.record("metrics_head.ft")).collect()
    };
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("heads/metrics.json", check;
    finite_labels_counted,
    no_metrics_entry,
    empty_metrics_list,
    sixty_four_values,
    byte_refined,
    string_label_refused,
    unrefined_int_refused,
    sixty_five_values_refused,
    optional_label_refused,
    payload_enum_refused,
    first_bad_label_named,
    not_a_schema_refused,
    unknown_schema_is_the_resolvers,
    unlisted_schema_may_be_unbounded,
    not_a_list_refused,
    lower_case_entry_refused,
    schema_listed_twice,
    telemetry_dropped_counter_reserved,
    telemetry_dropped_snake_counter_reserved,
    other_telemetry_counter_permitted
);
