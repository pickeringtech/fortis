//! A program's own types named as the library's (`Scope`, `Shared`, `Mutex`, `VariantMap`, `ObservationSchema`) are
//! its own: they neither gain nor lose the library's treatment, which both checkers give by identity (D-3024). Both
//! checkers read the table: tests/python/typing_rules/test_builtin_names.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found: Vec<_> = fortis_types::check::check_parsed(&parsed, "builtin_names.ft").into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
}

fortis_testkit::case_tests!("types/builtin_names.json", check;
    d3024_user_scope_launches,
    d3024_user_shared_create_takes_fn_mut,
    d3024_user_mutex_create_takes_fn_mut,
    d3024_library_shared_create_refuses_fn_mut,
    d3024_user_variant_map_exported,
    d3024_library_variant_map_exported,
    d3024_user_observation_schema_argument,
);
