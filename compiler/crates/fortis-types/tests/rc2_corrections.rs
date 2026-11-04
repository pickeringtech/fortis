//! D-922, D-926 and D-927: a type parameter named like a variant makes the bare variant ambiguous (LR 9.7), and each
//! correction E-EFF-060, E-OBL-005 and E-OBL-001 gives checks when applied as written; shared with
//! tests/python/typing_rules/test_rc2_corrections.py.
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
}

fortis_testkit::case_tests!("types/rc2_corrections.json", check;
    type_parameter_shadows_compared_variant,
    type_parameter_shadows_returned_variant,
    type_parameter_shadows_argument_variant,
    type_parameter_shadow_qualified_accepted,
    other_type_parameter_bare_variant_accepted,
    class_type_parameter_shadows_variant,
    open_failures_pure_names_match,
    open_failures_pure_repair_checks,
    open_failures_names_report,
    open_failures_report_repair_checks,
    caught_failure_pure_names_match,
    caught_failure_pure_report_refused,
    caught_failure_names_report,
    discarded_catch_failure_names_recover,
    discarded_arm_failure_names_no_recover,
    arm_failure_report_repair_checks,
    arm_failure_fail_repair_checks,
);
