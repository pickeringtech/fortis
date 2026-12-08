//! LR 13: capture belongs to the observed body; hooks and closures may record an explicit schema.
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

fortis_testkit::case_tests!("effects/aspect_hook_observation.json", check; function_before_capture, function_before_capture_unobserved, function_before_record, function_after_capture, function_after_capture_unobserved, function_after_record, function_failure_capture, function_failure_capture_unobserved, function_failure_record, method_before_capture, method_before_capture_unobserved, method_before_record, method_after_capture, method_after_capture_unobserved, method_after_record, method_failure_capture, method_failure_capture_unobserved, method_failure_record, function_body_lambda_capture, function_body_helper_lambda_capture, function_body_nested_lambda_capture, function_body_lambda_record, function_body_capture_beside_lambda, function_before_lambda_capture, function_before_nested_lambda_capture, function_before_lambda_record, generic_function_before_lambda_capture, function_after_lambda_capture, function_after_nested_lambda_capture, function_after_lambda_record, generic_function_after_lambda_capture, function_failure_lambda_capture, function_failure_nested_lambda_capture, function_failure_lambda_record, generic_function_failure_lambda_capture, method_body_lambda_capture, method_body_helper_lambda_capture, method_body_nested_lambda_capture, method_body_lambda_record, method_body_capture_beside_lambda, method_before_lambda_capture, method_before_nested_lambda_capture, method_before_lambda_record, method_after_lambda_capture, method_after_nested_lambda_capture, method_after_lambda_record, method_failure_lambda_capture, method_failure_nested_lambda_capture, method_failure_lambda_record);
