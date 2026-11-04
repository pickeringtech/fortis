//! X-763: constant callable aspects lower outside a function-local scope.
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    // Use the same bounded debug-build stack as tests/rust/backend_fixture.rs.
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || check_here(input, expect)).unwrap().join().unwrap();
    });
}
fn check_here(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let lib = fortis_mir::build::LibIndex::default();
    let result = fortis_mir::build_source(source, "aspect.ft", &lib);
    let wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    if wanted.is_empty() { assert!(result.is_ok(), "{result:?}"); }
    else {
        let (records, _) = result.unwrap_err();
        let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
        actual.sort(); actual.dedup();
        assert_eq!(actual, wanted);
    }
}
fortis_testkit::case_tests!("effects/callback_blocking.json", check; direct, wrapper, chain, particular_argument, noalloc_does_not_exclude_block, pure_excludes_block, async_excludes_block, synchronous_allowed, capture_wrapper, method_wrapper, interface_wrapper, pool_callback, aspect_claimed, aspect_unclaimed, aspect_wrong_callback, aspect_absent_default, aspect_absent_argument, closure_name_in_other_function, closure_name_in_unrelated_function, closure_name_shadowed_by_lambda_parameter, closure_called_in_its_own_body);
