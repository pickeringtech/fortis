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

fortis_testkit::case_tests!("types/generic_soundness.json", check;
    rigid_return,
    binding,
    argument,
    field,
    optional,
    tuple,
    record,
    list,
    map_key,
    map_value,
    two_parameters,
    concrete_to_parameter,
    generic_class,
    generic_method,
    associated,
    bound,
    function_parameter,
    function_result,
    async_launder,
    identity,
    nested_identity,
    interface_async_sync,
    interface_sync_async,
    interface_async_async,
    interface_sync_sync,
    interface_contract,
    mixin_required,
    arithmetic,
    comparison,
    interpolation,
    matched,
    conversion,
    generic_interface,
    generic_mixin,
    derived_generic,
    bound_dynamic,
    unbounded_dynamic,
    inferred_conflict,
    expected_conflict,
    nested_optional,
    same_named_parameter,
    function_identity,
    mixin_contract,
    bounded_interpolation,
    bounded_comparison,
    transitive_comparison,
    unbounded_comparison,
    interpolate_list,
    interpolate_list_bounded,
    interpolate_derived,
    interpolate_derived_bounded
);
