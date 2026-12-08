//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: true,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    if let Some(line) = expect.get("line").and_then(Json::as_i64) {
        let col = expect.get("column").unwrap().as_i64().unwrap();
        assert!(lowered.main_rs.contains(&format!("expect:{line}.{col}:actual=failure")), "{}", lowered.main_rs);
    }

}

fortis_testkit::case_tests!("testing/assertion_runtime.json", check;
    failure, stored, success, wrong_error, conversion, unexpected_conversion,
    example, bad_example, member_example, lambda, table_declared_conversion,
    checked_arithmetic, unexpected_declared_conversion, unexpected_call, unexpected_int_operator, unexpected_decimal_operator, unexpected_unary_operator, unexpected_operator_under_expect,
    unexpected_int_compound_operator, unexpected_decimal_compound_operator
);

#[test]
fn production_build_excludes_attached_test_bodies() {
    let program = fixture::build("func main() {}\nexamples { test \"only in tests\" { let f = fn() { expect false }\n f() } }\n");
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(), crate_name: "examples".into(),
        file: "examples.ft".into(), decl_files: vec![], tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options).unwrap();
    assert!(!lowered.main_rs.contains("only in tests"));
    assert!(!lowered.main_rs.contains("// fortis: main::lambda@"));
}
