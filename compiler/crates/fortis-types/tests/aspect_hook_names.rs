//! LR 11.8 (D-2368): a hook reaches its target through `needs` and `self` only, and every other name it writes is its
//! aspect module's, a constant that shares a target parameter's name included. From the shared table
//! `tests/cases/effects/aspect_hook_names.json` that `tests/python/effect_analysis/test_aspect_hook_names.py` reads too.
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

fortis_testkit::case_tests!("effects/aspect_hook_names.json", check;
    constant_beside_method_parameter,
    constant_beside_function_parameter,
    constant_beside_receiver_method_editable,
    needs_binding_is_the_parameter,
    target_only_name
);
