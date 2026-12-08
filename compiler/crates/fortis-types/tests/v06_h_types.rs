use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(target) = expect.get("actual_type") {
        let targets: Vec<_> = records.iter().filter(|r| r.code == "E-TYP-172").collect();
        assert!(!targets.is_empty(), "{records:?}");
        assert!(targets.iter().all(|r| r.fields.get("actual_type") == Some(target)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/v06_h_types.json", check;
    parameter_class,
    result_class,
    field_class,
    variant_class,
    alias_class,
    argument_class,
    constructor_class,
    implements_class,
    where_class,
    lambda_class,
    pattern_class,
    parameter_refinement,
    result_refinement,
    field_refinement,
    variant_refinement,
    alias_refinement,
    argument_refinement,
    constructor_refinement,
    implements_refinement,
    where_refinement,
    lambda_refinement,
    pattern_refinement,
    infer_concrete_dynamic,
    infer_dynamic,
    substitute_refinement,
    valid_forward_interface,
    constructor_ineligible,
    implements_ineligible,
    where_ineligible,
    infer_dynamic_parent,
    infer_refinement_base,
    infer_dynamic_nested,
    forward_class,
    infer_implementation_block,
    dynamic_unsolved_lambda,
    dynamic_caller_parameter
);
