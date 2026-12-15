//! LR 6.7 (X-1160, X-1400): `Map.of` and `OrderedMap.of` judge their keys at the call. A key the checker can see
//! written twice is E-TYP-070; at a linear value, a key it cannot see is E-OBL-003.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "keys.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("obligations/known_keys.json", check;
map_of_literal_twice,
map_of_text_and_const_twice,
ordered_of_spellings_twice,
map_of_negative_twice,
map_of_bool_twice,
map_of_variant_twice,
map_of_linear_computed_key,
map_of_linear_entry_not_written,
ordered_of_linear_twice,
map_of_escaped_text_is_computed,
map_of_linear_known_keys_accepted,
map_of_computed_keys_accepted,
map_of_distinct_spellings_accepted,
set_of_item_twice,
set_of_linear_member,
set_of_computed_items_accepted,
map_of_bare_variant_twice,
set_of_bare_variant_twice,
map_of_linear_bare_variants_accepted,
map_literal_twice,
map_literal_bare_variant_twice,
map_literal_linear_computed_key,
map_literal_linear_known_keys_accepted,
map_literal_computed_keys_accepted,
constant_map_literal_twice,
constant_map_literal_accepted
);
