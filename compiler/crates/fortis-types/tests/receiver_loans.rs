//! D-1539: a from result keeps its receiver loan in the future environment.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, ()) = fortis_types::check::check_parsed_with(&parsed, "receiver.ft", |_| ());
    let actual: Vec<_> = records.iter().map(|r| r.to_json()).collect();
    assert_eq!(actual, *expect.get("records").unwrap().as_arr().unwrap());
}

fortis_testkit::case_tests!("effects/receiver_loans.json", check;
    from_receiver_inline,
    from_receiver_bound,
    from_receiver_tuple,
    from_receiver_record,
    from_receiver_if,
    from_receiver_match,
    from_receiver_test,
    from_receiver_self,
    from_receiver_blocking,
    from_receiver_detach,
    from_receiver_function,
    from_receiver_cooperative,
    from_receiver_owned,
);
