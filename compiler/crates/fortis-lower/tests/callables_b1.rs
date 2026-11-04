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

fortis_testkit::case_tests!("runtime/callables_b1.json", check;
    try_argument,
    try_record_alias,
    record_call,
    plain_record,
    generic_record,
    generic_move,
    return_choices,
    class_capture,
    dynamic_field,
    dynamic_list,
    associated_owner,
    plain_as_try,
    async_as_try,
    field_order,
    failure_once,
    async_failure_once,
    mutable_field_state,
    class_cleanup,
    record_capture_cleanup_order
);

#[test]
fn record_storage_keeps_written_cleanup_order() {
    let p = fixture::build("class Token { n: Int\n cleanup(editable self) { log.info(\"drop\") } }\nfunc value() { let r = { z: Token(n: 1), a: Token(n: 2) } }");
    let o = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "b1".into(), file: "b1.ft".into(), decl_files: vec![], tests: false };
    // Make the helper reachable without giving its local record an artificial type annotation.
    let mut p = p;
    p.entry = Some(p.functions.iter().find(|f| f.label == "function value").unwrap().name.clone());
    let r = fortis_lower::lower(&p, &o).unwrap();
    assert!(r.main_rs.contains("pub z: __F1, pub a: __F0"));
}

#[test]
fn associated_owner_arguments_reach_their_type_declarations() {
    let p = fixture::build("class Marker {}\nclass Box[T] { export func answer() Int => 7 }\nfunc value() Int => Box[Marker].answer()");
    let mut p = p;
    p.entry = Some(p.functions.iter().find(|f| f.label == "function value").unwrap().name.clone());
    let o = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "b1".into(), file: "b1.ft".into(), decl_files: vec![], tests: false };
    let r = fortis_lower::lower(&p, &o).unwrap();
    assert!(r.main_rs.contains("pub struct __ft_4d61726b6572"));
}
