//! LR 10.7 (D-1890): a generic function whose `editable` parameter holds its type parameter `T` by value may drop one,
//! so it is E-OBL-003 to instantiate it at a linear type unless it declares `T: linear`, for every shape (a list, a map,
//! a class field, a nested list, a method's own parameter); `wipe[Int]` stays legal. A generic class's or enum's own
//! `T` is judged the same way at each member, by the owner's `T: linear` (D-2010): an associated call, explicit or
//! inferred, a constructor expression or variant (a temporary included), and a function value.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("obligations/generic_holders.json", check;
clear_at_linear,
map_clear_at_linear,
discarded_pop_at_linear,
index_overwrite_at_linear,
nested_list_set_at_linear,
ordered_map_set_at_linear,
map_remove_at_linear,
class_field_at_linear,
tuple_element_at_linear,
method_at_linear,
linear_forwarder,
class_value_at_linear,
clear_at_int_accepted,
unconstrained_forwarder_accepted,
declared_linear_accepted,
read_loan_accepted,
owner_parameter_unchanged,
bare_editable_accepted,
optional_editable_accepted,
function_value_editable,
function_value_callback,
function_value_owned,
function_value_at_int_accepted,
owner_explicit_editable,
owner_inferred_editable,
owner_constructor_temporary,
owner_owned_parameter,
owner_function_value_explicit,
owner_function_value_inferred,
owner_by_value_result,
owner_callback_result,
owner_constructor_in_chain,
owner_variant_in_chain,
owner_derived_default_in_chain,
owner_nested_linear,
owner_linear_forwarder,
owner_beside_own_parameter,
owner_standard_class_in_chain,
owner_declared_linear_accepted,
owner_lending_members_accepted,
owner_at_int_accepted
);
