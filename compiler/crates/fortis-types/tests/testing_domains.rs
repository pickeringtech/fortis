use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed =
        fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect
        .get("codes")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}
fortis_testkit::case_tests!("testing/domains.json", check;
    bool,
    uint8,
    float,
    tuple,
    record,
    text,
    bytes,
    list,
    map,
    set,
    class,
    newtype,
    generic,
    enumeration,
    recursive,
    callable,
    authority,
    resource,
    view,
    never,
    uninhabited,
    length_budget,
    total_size_budget,
    combined_size_budget,
    bigint_unsupported,
    instant_unsupported
);
