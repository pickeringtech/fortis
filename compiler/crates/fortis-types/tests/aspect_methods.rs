//! Platform 4.1, 4.5 (v0.3 R5, R10, R11, R20): the HTTP kit's validator, from the shared table
//! `tests/cases/http/endpoints.json` that `tests/python/http_kit/test_endpoints.py` reads too.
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

fortis_testkit::case_tests!("effects/aspect_methods.json", check; owned_after, owned_consumed_in_before, self_requires_receiver, order, edit, owned, handler, generic, needs_missing, needs_two, needs_contract, bad_arg, hook_pure_nondet, after_linear_fail, handler_drops, owned_interpolation_move);

#[test]
fn private_helper_arguments_use_the_aspects_scope() {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn_scoped(scope, || {
            let root = fortis_names::library::repo_root();
            let package = root.join("conformance/packages/hook.method.lexical");
            let records = fortis_types::check::check_package_dir(&package, package.parent().unwrap());
            let codes: std::collections::BTreeSet<_> = records.iter().filter(|r| r.severity == "error").map(|r| r.code.as_str()).collect();
            assert_eq!(codes, std::collections::BTreeSet::from(["E-TYP-040"]), "{records:?}");
        }).unwrap().join().unwrap()
    });
}
