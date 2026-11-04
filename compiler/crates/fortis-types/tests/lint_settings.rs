use fortis_diag::Json;
use fortis_names::{project, resolve};
use fortis_types::api::WarningOptions;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);
fn check(input: &Json, expect: &Json) {
    let dir = std::env::temp_dir().join(format!("fortis-t6-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("project.yaml");
    std::fs::write(&path, format!("name: shop\nversion: 1.0.0\n{}", input.get("manifest").unwrap().as_str().unwrap())).unwrap();
    if let Some(Json::Obj(files)) = input.get("files") {
        for (file, source) in files {
            let target = dir.join(file);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, source.as_str().unwrap()).unwrap();
        }
    }
    match project::read_manifest(&path) {
        Err(error) => {
            let record = resolve::manifest_record(&error, &path.display().to_string());
            assert_eq!(record.code, expect.get("code").unwrap().as_str().unwrap());
            assert!(record.message.contains("lint"));
        }
        Ok(manifest) => {
            let flags: Vec<String> = input.get("flags").and_then(Json::as_arr).map(|v| v.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default();
            let (options, _) = WarningOptions::parse(&flags).unwrap();
            let options = options.with_project(project::lint_settings(&manifest).unwrap());
            if let Some(diagnostics) = expect.get("diagnostics") {
                let (options, _) = WarningOptions::parse(&flags).unwrap();
                let records = fortis_types::check::check_package_dir_linted(&dir, &dir, &options);
                let mut actual: Vec<_> = records.iter().map(|r| vec![r.code.clone(), r.severity.to_string()]).collect();
                actual.sort();
                assert_eq!(Json::Arr(actual.into_iter().map(Json::strs).collect()), *diagnostics, "{records:?}");
            } else {
                assert_eq!(Json::Arr(vec![Json::Bool(options.strict), Json::Bool(options.local)]), *expect.get("settings").unwrap());
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
fortis_testkit::case_tests!("names/lint_settings.json", check;
absent,
empty,
baseline,
strict,
enable,
both,
empty_enable,
quoted,
bad_section,
section_list,
unknown_key,
unknown_level,
bool_level,
list_level,
unknown_lint,
scalar_enable,
bool_enable,
quoted_enable,
bad_list,
nested,
override_baseline,
override_strict,
override_enable,
unused_default,
unused_strict,
unused_override,
test_module_strict,
test_module_local,
src_module_local,
refinement_strict,
inferred_claims,
duplicate_level,
duplicate_section,
unused_strict_and_local
);
