//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    if source.contains("dynamic fn") {
        assert!(lowered.audit.dynamic_closures > 0, "explicit dynamic creation must box");
    } else {
        assert_eq!(lowered.audit.boxed_closures, 0, "ordinary callable storage must stay inline");
        assert!(!lowered.main_rs.contains("Box<dyn Fn"));
    }
    if source.contains("Box[Int].answer") {
        assert!(lowered.main_rs.contains("::<i64>::answer("), "written owner arguments must survive");
    }

}

fortis_testkit::case_tests!("runtime/callables_matrix.json", check;
    plain_argument,
    plain_return,
    plain_local,
    plain_record,
    plain_class,
    plain_tuple,
    plain_list,
    plain_optional,
    plain_generic_holder,
    try_argument,
    try_return,
    try_local,
    try_record,
    try_class,
    try_tuple,
    try_list,
    try_optional,
    try_generic_holder,
    async_argument,
    async_return,
    async_local,
    async_record,
    async_class,
    async_tuple,
    async_list,
    async_optional,
    async_generic_holder,
    async_try_argument,
    async_try_return,
    async_try_local,
    async_try_record,
    async_try_class,
    async_try_tuple,
    async_try_list,
    async_try_optional,
    async_try_generic_holder,
    mut_argument,
    mut_return,
    mut_local,
    mut_record,
    mut_class,
    mut_tuple,
    mut_list,
    mut_optional,
    mut_generic_holder,
    once_argument,
    once_return,
    once_local,
    once_record,
    once_tuple,
    once_list,
    once_optional,
    dynamic_argument,
    dynamic_return,
    dynamic_local,
    dynamic_record,
    dynamic_class,
    dynamic_tuple,
    dynamic_list,
    dynamic_optional,
    dynamic_generic_holder,
    generic_argument,
    generic_return,
    generic_local,
    generic_record,
    generic_class,
    generic_tuple,
    generic_list,
    generic_optional,
    generic_generic_holder,
    once_class,
    once_generic_holder
);
