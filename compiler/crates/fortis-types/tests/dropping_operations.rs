//! LR 10.7 (X-1177, X-1181; D-1660): a prelude collection operation that may drop an element is E-OBL-003 at a linear
//! type, for `Map`, `OrderedMap`, `Set`, `List`, `Array` and the fixed collections alike.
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

fortis_testkit::case_tests!("obligations/dropping_operations.json", check;
map_set_linear_value,
map_set_linear_key,
map_remove_linear_key,
ordered_set_linear_value,
ordered_set_linear_key,
ordered_remove_linear_key,
set_add_linear,
set_remove_linear,
list_set_linear,
array_set_linear,
nested_linear_value,
tuple_linear_value,
optional_linear_value,
class_linear_key,
class_linear_value,
alias_receiver,
field_receiver,
generic_forwarder,
fixed_map_unchanged,
map_replace_linear_key,
ordered_replace_linear_key,
map_replace_result_dropped,
map_replace_result_discarded,
ordered_replace_result_wildcard,
map_replace_linear_value_accepted,
plain_replace_unused,
map_add_linear_key,
ordered_add_linear_value,
map_add_abandonable_accepted,
map_add_outcome_accepted,
map_add_outcome_of_linear,
set_replace_result_dropped,
set_replace_linear_accepted,
set_take_fresh_probe,
set_take_linear_accepted,
plain_values_accepted,
plain_list_set_accepted,
linear_list_push_accepted,
linear_map_read_accepted
);
