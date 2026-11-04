//! LR 10.4, 12.4, D-904: a caught failure is consumed before its handler leaves by another failure; D-907 and D-908:
//! the corrections for text into a refined newtype and for a discarded failure. Shared with Python.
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

fortis_testkit::case_tests!("obligations/caught_failures.json", check;
    caught_failure_replaced_unreported,
    caught_failure_reported_then_replaced,
    caught_failure_chained,
    caught_failure_propagated,
    caught_failure_matched,
    caught_failure_live_at_or_fail,
    caught_failure_consumed_before_or_fail,
    caught_failure_left_by_return,
    caught_failure_outer_live_in_inner_handler,
    discard_failure_lists_consumers,
    text_to_refined_newtype_two_steps,
    text_to_refined_newtype_corrected,
);
