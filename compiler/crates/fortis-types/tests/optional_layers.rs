use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fields) = expect.get("fields") {
        assert_eq!(Json::Obj(records[0].fields.clone()), *fields);
    }
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/optional_layers.json", check;
one_test_keeps_inner_optional,
two_tests_reach_payload,
guard_keeps_inner_optional,
and_keeps_inner,
field_needs_second_test,
marked_needs_second_test,
present_payload_must_match,
present_null_cannot_supply_int,
present_payload_context
);

#[test]
fn presence_join_retains_only_common_proven_layers() {
    use fortis_types::intervals::Facts;
    fortis_testkit::forall(|rng| (rng.between(0, 16), rng.between(0, 16)), 200, Some(801), |(a, b)| {
        let mut x = Facts::default();
        let mut y = Facts::default();
        x.present.insert("x".into(), *a as usize);
        y.present.insert("x".into(), *b as usize);
        assert_eq!(x.join(&y).present.get("x").copied().unwrap_or(0), (*a).min(*b) as usize);
        assert_eq!(x.join(&y).present, y.join(&x).present);
        let mut joined = x.join(&y);
        joined.invalidate("x");
        assert!(joined.present.is_empty());
    });
}
