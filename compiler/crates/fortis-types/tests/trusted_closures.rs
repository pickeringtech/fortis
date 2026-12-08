//! LANG-11-04 (D-1760): `trusted` declares a standard package's bodiless operation; on a program's lambda or function
//! type it is E-EFF-001 at the word, as on a program's function, in tree order (tests/cases/effects/trusted_closures.json,
//! shared with the reference's tests/python/effect_analysis/test_trusted_closures.py).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "trusted.ft");
    let trusted = |r: &&fortis_diag::Record| r.code == "E-EFF-001" && r.fields.get("violating_effect").and_then(|v| v.as_str()) == Some("trusted");
    let got: Vec<Json> = records.iter().filter(trusted).map(|r| Json::Arr(vec![Json::str(&r.code), Json::Int(r.line as i64), Json::Int(r.column as i64), r.fields.get("witness_path").cloned().unwrap_or(Json::Null)])).collect();
    assert_eq!(Json::Arr(got), *expect.get("records").unwrap(), "{records:?}");
    if expect.get("records").unwrap().as_arr().unwrap().is_empty() {
        assert!(records.is_empty(), "{records:?}");
    }
}

fortis_testkit::case_tests!("effects/trusted_closures.json", check;
    trusted_lambda,
    trusted_function_type_parameter,
    trusted_in_a_nested_type,
    trusted_lambda_argument,
    trusted_inferred_lambda,
    trusted_function_type_in_let,
    lambda_and_type_in_tree_order,
    pure_lambda_and_type_accepted,
    // inside an interpolation hole, after the module's tree (D-1768)
    trusted_lambda_in_a_hole,
    trusted_lambda_in_a_nested_hole,
    trusted_function_type_in_a_hole,
    module_tree_then_holes,
    pure_lambda_in_a_hole_accepted
);
