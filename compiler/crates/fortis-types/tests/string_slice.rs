//! LR 6.6 (the owner's decision of 10 December 2026, review Q7): `String` has `slice` and `scalarAt` with
//! `StringView`'s signatures and failures; `slice` is a view of the string (`from self`), so it cannot outlive its
//! owner, and each outcome is handled as any is. Shared with tests/python/text/test_string_slice.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found = fortis_types::check::check_parsed(&parsed, "slice.ft");
    let mut actual: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{found:?}");
}

fortis_testkit::case_tests!("text/string_slice.json", check;
    field_slice_and_scalar_at,
    slice_a_parameter_from_it,
    scalar_at_a_local,
    slice_of_a_temporary_dangles,
    slice_without_its_origin,
    slice_outcome_dropped,
    scalar_at_outcome_as_a_scalar,
);
