use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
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

fortis_testkit::case_tests!("types/fixed_collections.json", check;
list_noalloc,
map_noalloc,
copy_noalloc,
map_copy_noalloc,
keys_copy_effect,
values_copy_effect,
capacity_not_length,
current_count_proof,
key_requires_equatable,
key_no_hash,
text_read_key,
zero_capacity,
capacity_requires_integer,
map_capacity_requires_integer,
cleanup_is_charged,
linear_push,
linear_replace,
linear_map_value,
linear_map_key,
linear_remove_key,
derive_default,
derive_default_array_still_refused,
list_iteration_noalloc,
view_noalloc,
map_iteration_noalloc
);
