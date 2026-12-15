//! LR 9.9 (X-1403): extension methods, judged by both checkers from one case table (tests/cases/types/extensions.json):
//! targets, members, names, reach, the refined receiver's proof, `editable self` invariance, and what an extension is
//! not.
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "extensions.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(actual, wanted, "{records:?}");
}
fortis_testkit::case_tests!("types/extensions.json", check;
    accept_refined_literal,
    unproved_receiver,
    narrowed_receiver,
    refined_parameter_receiver,
    interface_target,
    type_parameter_target,
    associated_member,
    field_member,
    core_member_clash,
    private_member_clash,
    overlap_in_module,
    distinct_targets,
    newtype_does_not_reach_base,
    base_does_not_reach_newtype,
    string_reaches_view,
    list_reaches_view_read_only,
    view_reach_by_argument_type,
    editable_invariant,
    editable_exact,
    length_refined_editable,
    not_an_implementation,
    type_parameter_reaches_none,
    pure_caller,
    name_as_function,
    extend_is_a_name,
    exported_member_private_target);
