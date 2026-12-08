//! The password column's storage permission belongs only to emitted model code.
#[test]
fn password_checks() {
    for case in fortis_testkit::read_cases("web/password_checks.json") {
        // a package's files are written, so in the host's temporary directory: a Windows host has no `/tmp`
        let path = &std::env::temp_dir().join(format!("fortis-password-{}-{}.ft", std::process::id(), case.name));
        let file = path.display().to_string();
        let records = if let Some(fortis_diag::Json::Obj(files)) = case.input.get("files") {
            let dir = path.with_extension("");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\n").unwrap();
            for (file, source) in files {
                let path = dir.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, source.as_str().unwrap()).unwrap();
            }
            let mut ps = fortis_names::resolve::PackageSet::load(&dir, &dir.join("dependencies")).unwrap();
            let mut records = ps.run();
            if !records.iter().any(|r| r.severity == "error") {
                records.extend(fortis_types::check::check_package_set(&ps));
            }
            std::fs::remove_dir_all(&dir).unwrap();
            records
        } else {
            let source = case.input.get("source").unwrap().as_str().unwrap();
            let text = fortis_di::source_text(path, source.into());
            let mut records = fortis_di::records(path);
            if records.is_empty() {
                let parsed = fortis_syntax::parse_module(&text).unwrap();
                records = fortis_types::check::check_parsed(&parsed, &file);
            }
            records
        };
        fortis_di::forget(path);
        let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
        actual.sort();
        let mut expected: Vec<_> = case.expect.get("codes").unwrap().as_arr().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        expected.sort();
        assert_eq!(actual, expected, "{}: {records:?}", case.name);
    }
}

#[test]
fn storage_is_text_and_copied_elaboration_is_refused() {
    let source = "import fortis.security { PasswordHash }\nmodel Account { table: \"accounts\"\nkey id: Int\npassword: PasswordHash\n}\n";
    let file = format!("/tmp/fortis-password-storage-{}.ft", std::process::id());
    let path = std::path::Path::new(&file);
    let model = fortis_di::models::elaborate_at(source, Some(path));
    assert!(model.problems.is_empty(), "{:?}", model.problems);
    let statements = fortis_di::models::statements(&model.models[0], &[]);
    assert!(statements["createTable"].contains("\"password\" TEXT NOT NULL"));
    assert!(statements["find"].contains("\"columns\":[\"Int\",\"String\"]"));
    let emitted = fortis_di::source_text(path, source.into());
    let copied = fortis_di::source_text(path, emitted);
    let parsed = fortis_syntax::parse_module(&copied).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, &file);
    assert!(records.iter().any(|r|r.code == "E-TYP-090"), "{records:?}");
    fortis_di::forget(path);
}
