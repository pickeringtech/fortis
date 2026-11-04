//! R30 (X-856): `fmt --claims` writes the claims the effect report proposes, and nothing else. The case table is
//! shared with tests/python/formatting/test_claims.py, which checks both versions with the reference checker.
use fortis_fmt::claims;
use fortis_testkit::Json;

fn names(j: &Json) -> Vec<String> {
    j.as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let all = matches!(input.get("all"), Some(Json::Bool(true)));
    let added = claims::add(source, fortis_fmt::Unit::Alone("claims.ft"), all).unwrap();
    assert_eq!(added.text, expect.get("output").unwrap().as_str().unwrap());
    assert_eq!(added.written.iter().map(|r| r.name.clone()).collect::<Vec<_>>(), names(expect.get("added").unwrap()));
    assert_eq!(added.left.iter().map(|r| r.name.clone()).collect::<Vec<_>>(), names(expect.get("left").unwrap()));
    // idempotent: the result proposes nothing more it can write
    let again = claims::add(&added.text, fortis_fmt::Unit::Alone("claims.ft"), all).unwrap();
    assert_eq!(again.text, added.text);
    assert!(again.written.is_empty());
    // the result is laid out as the formatter lays it out
    assert_eq!(fortis_fmt::format(&added.text).unwrap(), added.text);
}

fortis_testkit::case_tests!("formatting/claims.json", check;
private_only_by_default, all_includes_exported, canonical_order, after_a_contract, never_an_implementation,
a_use_that_cannot_take_the_claim, observed_gets_pure_only, nothing_to_add, an_exported_method);
