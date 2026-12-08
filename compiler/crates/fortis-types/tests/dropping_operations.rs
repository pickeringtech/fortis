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
plain_values_accepted,
plain_list_set_accepted,
linear_list_push_accepted,
linear_map_read_accepted
);
