//! LR 9.7, D-905: a compared bare variant takes its enum from the other operand, and uses the import that binds it.
use fortis_diag::Json;
use fortis_names::{project, resolve};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);
fn check(input: &Json, expect: &Json) {
    let dir = std::env::temp_dir().join(format!("fortis-bv-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\n").unwrap();
    if let Json::Obj(files) = input.get("files").unwrap() {
        for (file, source) in files {
            let p = dir.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, source.as_str().unwrap()).unwrap();
        }
    }
    let search = dir.join("dependencies");
    let records = project::with_test_modules(true, || match resolve::PackageSet::load(&dir, &search) {
        Err(e) => vec![resolve::manifest_record(&e, &dir.join("project.yaml").display().to_string())],
        Ok(mut ps) => {
            let mut checked = || {
                let mut r = ps.run();
                if !r.iter().any(|r| r.severity == "error") { r.extend(fortis_types::check::check_package_set(&ps)); }
                r
            };
            if input.get("lint") == Some(&Json::Bool(true)) { fortis_names::resolver::with_import_lints(false, checked) } else { checked() }
        }
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let codes = records.iter().map(|r| r.code.clone()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(Json::strs(codes), *expect.get("codes").unwrap(), "{:?}", records.iter().map(|r| r.to_json()).collect::<Vec<_>>());
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{:?}", records.iter().map(|r| r.to_json()).collect::<Vec<_>>());
    }
    for r in records { assert!(r.validate().is_empty(), "{}", r.to_json().to_line()); }
}
fortis_testkit::case_tests!("names/bare_variants.json", check;
    compared_enum_not_imported,
    compared_enum_import_is_used,
    compared_unknown_variant,
    compared_member_of_undeclared,
    argument_enum_not_imported,
    field_enum_not_imported,
    argument_enum_import_is_used,
    unused_enum_import_still_reported,
    same_spelling_other_enum_is_not_a_use,
    same_spelling_both_imported,
    ambiguous_enum_not_imported,
    ambiguous_enum_imported,
    ambiguous_enum_alias_imported,
    ambiguous_import_repair_checks,
    ambiguous_alias_repair_checks,
);
