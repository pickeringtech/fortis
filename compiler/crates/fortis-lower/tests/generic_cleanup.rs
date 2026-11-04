//! D-771, D-862: native lowering destroys a type parameter's value explicitly, in its owner's turn, through the
//! runtime's generic drop, and a class with cleanup claims that drop's announcement (the runtime's unit tests check
//! the claim; the corpus fixtures run the shapes natively).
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
    let lowered = fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    let want = input.get("generic_drops").unwrap().as_i64().unwrap() as usize;
    let emitted = lowered.main_rs.matches("rt::trace::drop_generic(").count();
    assert!(emitted >= want, "expected {want} generic drops: {}", lowered.main_rs);
    assert!(lowered.main_rs.contains("rt::trace::announce_generic(::std::any::type_name::<Self>(), \"drop Resource\");"), "{}", lowered.main_rs);
}

fortis_testkit::case_tests!("runtime/generic_cleanup.json", check; direct_parameter, parameter_order, present_optional, absent_optional, holder_field_silent, list_elements_silent, generic_local_order, moved_on_one_path);
