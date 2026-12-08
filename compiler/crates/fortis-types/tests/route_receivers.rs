//! v0.3 R4, DQ7 (X-933; D-1027): every route reads the state through `self`. A route the head lists that takes
//! `editable self` or `owned self` is E-APP-002 at its entry, and an endpoint of the state's type that does is
//! E-APP-002 where it is declared. The case table is shared with the reference checker
//! (tests/python/head_elaboration/test_route_receivers.py).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "receivers.ft");
    let mut got: Vec<(String, i64, i64)> = records.iter().filter(|r| r.severity == "error").map(|r| (r.code.clone(), r.line as i64, r.column as i64)).collect();
    got.sort();
    let mut want: Vec<(String, i64, i64)> = expect
        .as_arr()
        .unwrap()
        .iter()
        .map(|r| {
            let r = r.as_arr().unwrap();
            (r[0].as_str().unwrap().to_string(), r[1].as_i64().unwrap(), r[2].as_i64().unwrap())
        })
        .collect();
    want.sort();
    assert_eq!(got, want, "{records:?}");
}

fortis_testkit::case_tests!("heads/route_receivers.json", check;
    dq7_read_self_route,
    dq7_editable_route,
    dq7_owned_route_without_aspect,
    dq7_editable_endpoint_in_group,
    dq7_editable_helper_is_no_endpoint,
    d1136_function_without_aspect,
    d1136_method_without_aspect,
    d1136_kit_endpoints_listed
);
