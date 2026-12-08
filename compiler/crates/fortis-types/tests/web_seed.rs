//! The v0.4 seed uses ordinary declaration resolution; keep the shared cases in both checkers.
#[test]
fn seed_signatures() {
    for case in fortis_testkit::read_cases("web/seed.json") {
        let parsed = fortis_syntax::parse_module(case.input.get("source").unwrap().as_str().unwrap()).unwrap();
        let records = fortis_types::check::check_parsed(&parsed, "web_seed.ft");
        let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
        actual.sort();
        let mut expected: Vec<_> = case.expect.get("codes").unwrap().as_arr().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        expected.sort();
        assert_eq!(actual, expected, "{}: {records:?}", case.name);
    }
}

#[test]
fn http_imports_no_web_package() {
    let path = fortis_names::library::repo_root().join("reference/library/kits/fortis.http.server.ft");
    let source = std::fs::read_to_string(path).unwrap();
    let parsed = fortis_syntax::parse_module(&source).unwrap();
    assert!(fortis_names::features::imported_modules(&parsed).is_empty());
}

#[test]
fn prefix_features() {
    use fortis_names::features::module_feature;
    for module in ["fortis.web.ssr", "fortis.web.forms"] {
        assert_eq!(module_feature(module), Some("web"));
    }
    assert_eq!(module_feature("fortis.security.sessions"), module_feature("fortis.data"));
}

#[test]
fn api_credentials_import_no_data_package() {
    let path = fortis_names::library::repo_root().join("reference/library/security.ft");
    let source = std::fs::read_to_string(path).unwrap();
    let parsed = fortis_syntax::parse_module(&source).unwrap();
    assert_eq!(fortis_names::features::imported_modules(&parsed), vec!["fortis.host"]);
}
