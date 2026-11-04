//! Shared runtime regressions: type facts reach MIR and survive VM execution.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
    if let Some(want) = input.get("reports") {
        let messages = observed.reports.iter().filter_map(|r| r.iter().find(|(k, _)| k == "message").map(|(_, v)| v.as_str())).collect::<Vec<_>>();
        assert_eq!(Json::strs(messages), *want);
    }
}

fortis_testkit::case_tests!("runtime/callables_b1.json", check;
    try_argument,
    try_record_alias,
    record_call,
    plain_record,
    generic_record,
    generic_move,
    return_choices,
    class_capture,
    dynamic_field,
    dynamic_list,
    associated_owner,
    plain_as_try,
    async_as_try,
    field_order,
    failure_once,
    async_failure_once,
    mutable_field_state,
    class_cleanup,
    record_capture_cleanup_order
);
