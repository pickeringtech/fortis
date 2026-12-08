//! LR 14: attached tests and expected failures retain their records through MIR and the VM.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let output = fortis_vm::run_tests(&program, "unit.ft", &Default::default());
    let count = |key| expect.get(key).unwrap().as_i64().unwrap();
    assert_eq!(output.text, format!("{} passed, {} failed", count("passed"), count("failed")), "{:?}", output.reports);
    if let Some(actual) = expect.get("actual").and_then(Json::as_str) {
        let records = format!("{:?}", output.reports);
        assert!(records.contains(actual), "{records}");
        assert!(records.contains(expect.get("expected").unwrap().as_str().unwrap()), "{records}");
    }
    if expect.get("line").is_some() {
        let result = fortis_vm::testing::run(&program, "unit.ft", &Default::default());
        let ev = result.records.iter().find(|r| r.get("status").and_then(Json::as_str) == Some("fail")).unwrap().get("evidence").unwrap();
        for key in ["line", "column"] { assert_eq!(ev.get(key), expect.get(key)); }
    }
    let wire = fortis_mir::json::program(&program);
    let round = fortis_mir::json::de_program(&wire).unwrap();
    assert_eq!(fortis_mir::json::program(&round), wire);
}
fortis_testkit::case_tests!("testing/assertion_runtime.json", check;
    failure,
    stored,
    success,
    wrong_error,
    conversion,
    unexpected_conversion,
    example,
    bad_example,
    member_example,
    lambda,
    table_declared_conversion,
    checked_arithmetic,
    unexpected_declared_conversion,
    unexpected_call, unexpected_int_operator, unexpected_decimal_operator, unexpected_unary_operator, unexpected_operator_under_expect,
    unexpected_int_compound_operator, unexpected_decimal_compound_operator
);

#[test]
fn matching_errors_uses_identity_when_public_codes_coincide() {
    let source = "error First {\n code: \"first.error\"\n}\nerror Second {\n code: \"second.error\"\n}\ntry func first() Int { fail First() }\ntest \"different\" { expect first() fails Second }";
    let mut program = fixture::build(source);
    for def in &mut program.types {
        if let fortis_mir::TypeKind::Error { code, .. } = &mut def.kind { *code = "shared.code".into(); }
    }
    for function in &mut program.functions {
        for statement in function.body.iter_mut().flat_map(|body| &mut body.stmts) {
            if let fortis_mir::StmtKind::Expect { failure: Some(code), .. } = &mut statement.kind {
                *code = "shared.code".into();
            }
        }
    }
    let out = fortis_vm::run_tests(&program, "unit.ft", &Default::default());
    assert_eq!(out.text, "0 passed, 1 failed");
}
