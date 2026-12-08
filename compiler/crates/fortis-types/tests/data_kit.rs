//! D1 kit signatures, activation ownership and the callers of the fixed transaction statements.
fn check_table(path: &str) {
    for case in fortis_testkit::read_cases(path) {
        let source = case.input.get("source").unwrap().as_str().unwrap();
        let parsed = fortis_syntax::parse_module(source).unwrap();
        let records = fortis_types::check::check_parsed(&parsed, "data.ft");
        let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
        actual.sort();
        let mut wanted: Vec<_> = case.expect.get("codes").unwrap().as_arr().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        wanted.sort();
        assert_eq!(actual, wanted, "{}: {records:?}", case.name);
    }
}

#[test]
fn kit_signatures() { check_table("data/kit.json"); }

#[test]
fn fixed_statement_callers() { check_table("data/statements.json"); }

#[test]
fn http_error_maps_pass_strict_check() {
    let path = fortis_names::library::repo_root().join("conformance/programs/http_failure_imports_used.ft");
    let source = std::fs::read_to_string(&path).unwrap();
    let parsed = fortis_syntax::parse_module(&source).unwrap();
    let records = fortis_names::resolver::with_import_lints(true, ||
        fortis_types::check::check_parsed(&parsed, path.to_str().unwrap()));
    assert!(records.is_empty(), "{records:?}");
}
