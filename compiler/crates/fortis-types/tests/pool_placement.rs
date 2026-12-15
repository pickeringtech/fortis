//! E-INT-004 at check time (LR 4.1, 12.5; X-1451; D-3045, D-3046): fortis-types names the pool launches whose work
//! native code runs on the scheduler's thread, with the native build's reason, from the case table
//! tests/cases/pools/pool_placement.json that tests/python/native_build/test_pool_placement.py reads too.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "pools.ft");
    assert!(records.iter().all(|r| r.severity == "warning"), "{records:?}");
    let actual: Vec<(i64, String, String)> = records
        .iter()
        .filter(|r| r.code == "E-INT-004")
        .map(|r| {
            assert_eq!((r.severity, r.rule.as_str()), ("warning", "LANG-12-05"));
            let field = |k: &str| r.fields.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let reason = field("reproduction").split_once(": ").map(|x| x.1.to_string()).unwrap_or_default();
            (r.line as i64, field("pool"), reason)
        })
        .collect();
    let wanted: Vec<(i64, String, String)> = expect
        .get("warnings")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .map(|w| {
            let w = w.as_arr().unwrap();
            (w[0].as_i64().unwrap(), w[1].as_str().unwrap().to_string(), w[2].as_str().unwrap().to_string())
        })
        .collect();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("pools/pool_placement.json", check;
    pooled_parallel_work_is_named_by_none,
    a_scope_two_awaits_down,
    a_scope_wins_over_an_await_in_the_same_body,
    a_bound_future_is_not_followed,
    blocking_work_capturing_a_function_value,
    blocking_work_capturing_failure_and_cleanup_values_is_named_by_none,
    parallel_work_holding_a_shared_handle,
    blocking_work_capturing_a_mutex_handle,
    parallel_work_holding_a_mailer_or_an_outbox,
    a_type_parameter_inside_a_list_is_generic,
    a_method_is_judged_by_its_receiver,
    a_lambda_the_work_never_calls_is_not_its_body,
    a_shared_receiver_is_judged_before_its_dereference,
    a_field_capture_is_judged_by_its_field,
    parallel_work_holding_a_file_system,
    a_mixin_method_is_followed_in_its_class,
    a_type_parameter_inside_a_parameter_s_type_is_generic,
    blocking_work_capturing_a_mail_message_is_named_by_none,
    a_launch_in_a_mixin_method_is_named_from_its_class,
    blocking_work_that_is_not_the_lambda_written_at_the_launch);
