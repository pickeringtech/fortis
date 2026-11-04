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
fortis_testkit::case_tests!("testing/capabilities.json", check;
    clock,
    console,
    random,
    filesystem,
    environment,
    refuse_network,
    refuse_process,
    refuse_rawsql,
    refuse_secretaccess,
    refuse_supervisor,
    all_capabilities,
    table,
    examples,
    empty,
    duplicate,
    non_capability,
    optional,
    owned,
    default,
    lookalike,
    host_still_forbidden,
    property_authority,
    deadline,
    qualified,
    wrapper,
    printed_inside,
    printed_outside,
    printed_lookalike,
    printed_lambda_outside,
    printed_equality, duplicate_name, row_name, borrow_move, host_with_capability, printed_method_outside, printed_defer_outside
);
