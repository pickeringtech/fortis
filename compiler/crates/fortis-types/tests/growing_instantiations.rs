//! LR 6.10 (X-134): the instantiation-depth budget bounds a type that grows along its fields, never a written type (D-2562,
//! D-3051), in every walk of a type's parts at its type arguments (D-3110). Each case is capped, so a walk that grows
//! without end fails here rather than at the step's deadline. The shared table runs on both checkers
//! (tests/python/typing_rules/test_growing_instantiations.py).
use fortis_testkit::Json;
use std::time::Duration;

/// Seconds a case may take; each checks in well under one.
const CAP: u64 = 60;

fn codes(source: &str) -> Vec<String> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<String> = records.iter().map(|r| r.code.clone()).collect();
    actual.sort();
    actual.dedup();
    actual
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap().to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    // the check runs on a thread of its own, so a walk that never ends fails the case at the cap; the thread is left
    // to the process's end
    std::thread::Builder::new().stack_size(64 << 20).spawn(move || {
        let _ = tx.send(codes(&source));
    }).unwrap();
    let actual = rx.recv_timeout(Duration::from_secs(CAP)).unwrap_or_else(|_| panic!("the check ran past {CAP} s: a walk of a type's parts grows without end (D-3110)"));
    let mut wanted: Vec<String> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    wanted.sort();
    assert_eq!(actual, wanted);
}

fortis_testkit::case_tests!("types/growing_instantiations.json", check;
    grows_by_optional,
    grows_by_refined_list,
    class_grows_by_optional,
    derived_equality_grows,
    derived_display_grows,
    finite_list_nesting,
    finite_class_nesting,
    recursive_without_growth,
    finite_newtype_chain,
    d3110_error_payload_grows,
    d3110_derived_default_grows,
    d3110_request_parameter_grows,
    d3110_set_key_grows,
    d3110_constant_display_grows,
    d3110_callable_parameter_grows
);
