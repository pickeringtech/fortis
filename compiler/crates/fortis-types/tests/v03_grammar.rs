//! v0.3 stream K, the grammar the owner's answers need (X-889 to X-892): each new form parses, and both checkers
//! judge it with exactly the records listed, so a form whose meaning is not implemented yet is refused once.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "v03.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/v03_grammar.json", check;
    dq1_is_class_fields,
    dq1_is_class_binding,
    dq1_is_class_each_arm,
    obs_omitted_required_is_all,
    obs_omitted_required_captured,
    obs_omitted_required_record,
    obs_explicit_none_unchanged,
    log_named_fields_accepted,
    log_two_messages_unchanged,
    state_is_a_name,
    application_entries_installed,
    requires_shareable_met,
    requires_shareable_unmet,
    head_prefixes_are_names
);
