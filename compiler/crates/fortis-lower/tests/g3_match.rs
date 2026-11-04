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
    let expected = input.get("trace").unwrap().as_arr().unwrap().iter().filter(|v| v.as_str() == Some("drop Token")).count();
    if let Some(order) = input.get("drop_order").and_then(Json::as_arr) {
        let mut at = 0;
        for text in order {
            let text = text.as_str().unwrap();
            at += lowered.main_rs[at..].find(text).unwrap_or_else(|| panic!("missing or misordered {text}: {}", lowered.main_rs)) + text.len();
        }
    }
    let emitted = lowered.main_rs.matches("rt::trace::event(\"drop Token\")").count();
    // A moved payload may leave a guarded drop of an empty slot. Runtime fixtures check that it stays silent.
    assert!(if expected == 0 { emitted == 0 } else { emitted >= expected }, "{}", lowered.main_rs);


}

fortis_testkit::case_tests!("runtime/g3_match.json", check;
    loan_statement,
    loan_expression,
    owned_statement,
    owned_expression,
    mixed_tuple,
    null_optional,
    owned_given,
    nested_fallback
);
