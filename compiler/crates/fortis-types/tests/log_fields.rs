//! v0.3 stream C, named log fields (LR 13, Q8; X-889): a log statement takes one message, then named fields, each
//! Encodable and never a secret, and both checkers judge every form with exactly the records listed.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "log_fields.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/log_fields.json", check;
    fields_accepted,
    every_level_takes_fields,
    optional_and_text_fields,
    encodable_class_field,
    secret_field_refused,
    nested_secret_refused,
    class_without_codec_refused,
    authority_field_refused,
    duplicate_field_refused,
    positional_after_message_refused,
    named_message_refused,
    no_message_refused,
    field_expression_checked,
    pure_function_cannot_log_fields,
    logger_message_only,
    logger_fields_accepted,
    logger_request_log_fields,
    logger_secret_field_refused,
    logger_nested_secret_refused,
    logger_duplicate_field_refused,
    logger_positional_after_message_refused,
    logger_named_message_refused,
    logger_field_expression_checked,
    hand_written_secret_refused,
    hand_written_nested_secret_refused,
    hand_written_payload_secret_refused,
    hand_written_closure_refused,
    hand_written_plain_accepted,
    hand_written_generic_secret_refused,
    hand_written_secret_canonical_text_refused,
    hand_written_secret_bound_refused,
    d1921_fail_field_accepted,
    d1921_fail_field_of_a_logger_accepted,
    d1921_fail_field_outside_try_refused,
    d1921_secret_after_a_fail_field_refused,
    d1921_class_named_never_refused
);
