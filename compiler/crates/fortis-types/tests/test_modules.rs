//! R24 shared package loading and test-only import rules (X-815, X-816).
use fortis_diag::Json;
use fortis_names::{project, resolve};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);
fn check(input: &Json, expect: &Json) {
    let dir = std::env::temp_dir().join(format!("fortis-t3-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.yaml"), format!("name: shop\nversion: 1.0.0\n{}", input.get("manifest").and_then(Json::as_str).unwrap_or(""))).unwrap();
    if let Some(dirs) = input.get("dirs").and_then(Json::as_arr) {
        for d in dirs { std::fs::create_dir_all(dir.join(d.as_str().unwrap())).unwrap(); }
    }
    if let Json::Obj(files) = input.get("files").unwrap() {
        for (file, source) in files {
            let p = dir.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, source.as_str().unwrap()).unwrap();
        }
    }
    let search = dir.join("dependencies");
    if let Some(Json::Obj(dependencies)) = input.get("dependencies") {
        for (dep, files) in dependencies {
            if let Json::Obj(files) = files {
                for (file, source) in files {
                    let path = search.join(dep).join(file);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, source.as_str().unwrap()).unwrap();
                }
            }
        }
    }
    let records = project::with_test_modules(input.get("production") != Some(&Json::Bool(true)), || {
        match resolve::PackageSet::load(&dir, &search) {
            Err(e) => vec![resolve::manifest_record(&e, &dir.join("project.yaml").display().to_string())],
            Ok(mut ps) => {
                if let Some(modules) = input.get("modules") {
                    assert_eq!(Json::strs(ps.root().modules.keys().cloned()), *modules);
                }
                let mut checked = || {
                    let mut r = ps.run();
                    if !r.iter().any(|r| r.severity == "error") { r.extend(fortis_types::check::check_package_set(&ps)); }
                    r
                };
                if input.get("lint") == Some(&Json::Bool(true)) { fortis_names::resolver::with_import_lints(false, checked) } else { checked() }
            }
        }
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let codes = records.iter().map(|r| r.code.clone()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(Json::strs(codes), *expect.get("codes").unwrap(), "{:?}", records.iter().map(|r| r.to_json()).collect::<Vec<_>>());
    if let Some(bound) = expect.get("bound") {
        let uses: Vec<_> = records.iter().filter(|r| r.code == "E-TYP-120").collect();
        assert_eq!(uses.len(), 1, "{records:?}");
        assert_eq!(Json::Arr(vec![Json::Int(uses[0].line as i64), Json::Int(uses[0].column as i64)]), *bound);
        assert_eq!(uses[0].fields.get("import").and_then(Json::as_str), Some("shop.tests.limits"));
    }
    for r in records { assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().join(&r.file).starts_with(&dir), "{}", r.file); assert!(r.validate().is_empty(), "{}", r.to_json().to_line()); }
}
fortis_testkit::case_tests!("names/test_modules.json", check;
    black_box_and_shared_fixture,
    nested_test_path,
    production_excludes_invalid_tests,
    test_file_syntax_checked,
    folder_collision,
    empty_folder_collision,
    source_tests_folder_without_test_root,
    source_tests_module_is_distinct,
    private_name_rejected,
    private_member_rejected,
    test_import,
    property_import,
    examples_import,
    test_lambda_import,
    program_call_rejected,
    program_alias_rejected,
    program_signature_rejected,
    program_constant_rejected,
    program_lambda_rejected,
    program_interpolation_rejected,
    test_type_import,
    unused_test_import,
    helper_uses_other_test_module,
    helper_expect_stays_rejected,
    ignored_file_warning,
    ignored_nested_file_warning,
    warning_does_not_hide_error,
    nested_package_not_ignored_source,
    build_source_warned_metadata_ignored,
    root_import_test_only,
    root_import_program_rejected,
    test_module_cannot_be_entry,
    dotted_source_path_collision,
    program_projection_drops_tests,
    program_projection_without_test_folder,
    program_use_without_test_folder_rejected,
    member_examples_import,
    member_examples_type_import,
    ordinary_dependency_with_tests_prefix,
    program_error_pattern_rejected,
    program_qualified_pattern_rejected,
    test_pattern_import_counts_as_used,
    program_range_pattern_rejected,
    test_range_pattern_counts_as_used,
    variant_spelling_does_not_use_import,
    test_class_destructure_counts_as_used,
    test_class_match_counts_as_used,
    test_class_pattern_with_variant_spelling,
    program_class_pattern_rejected,
    refinement_parameter_ordinary_import,
    refinement_parameter_test_import,
    refinement_return_ordinary_import,
    refinement_return_test_import,
    refinement_field_ordinary_import,
    refinement_field_test_import,
    refinement_let_ordinary_import,
    refinement_let_test_import,
    refinement_alias_ordinary_import,
    refinement_alias_test_import,
    refinement_nested_ordinary_import,
    refinement_nested_test_import,
    refinement_conversion_ordinary_import,
    refinement_conversion_test_import,
    refinement_qualified_ordinary,
    refinement_qualified_test,
    refinement_identity,
    class_pattern_same_module,
    class_pattern_exported_fields,
    class_pattern_private_field_let,
    class_pattern_private_field_match,
    class_pattern_private_field_unnamed,
    class_pattern_private_field_positional,
    class_pattern_private_field_from_tests,
    program_projection_test_import_not_linted,
    checked_test_import_used_by_test,
    program_projection_ordinary_import_linted,
);
