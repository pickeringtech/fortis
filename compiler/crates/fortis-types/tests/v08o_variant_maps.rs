//! LR 6.9 (X-1173, D-1643): a variant map literal is checked against its enum where a VariantMap is expected (one
//! entry per variant, no unknown or repeated key, each value a V), an HTTP `responses:` map against the route's
//! result, and a variant-keyed literal where no VariantMap is expected is refused; both checkers judge each row.
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "variant_maps.ft");
    let actual = Json::Arr(records.iter().map(|record| record.to_json()).collect());
    assert_eq!(&actual, expect.get("records").unwrap(), "{records:?}");
}
fortis_testkit::case_tests!("types/v08o_variant_maps.json", check;
    complete,
    complete_any_order,
    missing_variant,
    unknown_variant,
    duplicate_variant,
    wrong_value,
    untyped_binding,
    other_type_expected,
    optional_expected,
    argument_missing,
    returned_missing,
    constant_missing,
    constant_complete,
    key_type_not_enum,
    read_by_variant,
    not_displayable,
    pure_drop_charges_contents,
    responses_without_fallback,
    responses_complete
);
