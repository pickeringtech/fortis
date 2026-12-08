//! v0.9 R11 (X-1207): the shape of feature tracing's `specs` and `features`, checked by the manifest reader
//! (tests/cases/names/manifest_tracing.json, shared with the reference's tests/python/feature_tracing/test_manifest.py).
use fortis_diag::Json;
use fortis_names::project::{read_manifest, trace_settings, Feature};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn feature(f: &Feature) -> Json {
    Json::obj([("name", Json::str(&f.name)), ("spec", Json::str(&f.spec)), ("modules", Json::strs(f.modules.clone()))])
}

fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-trace-keys-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("project.yaml");
    std::fs::write(&path, input.get("manifest").unwrap().as_str().unwrap()).unwrap();
    let read = read_manifest(&path);
    std::fs::remove_dir_all(&folder).unwrap();
    match expect.get("error").unwrap() {
        Json::Str(wanted) => {
            let error = read.err().map(|e| e.0).unwrap_or_default();
            assert!(error.contains(wanted.as_str()), "{error:?} lacks {wanted:?}");
        }
        _ => {
            let manifest = read.unwrap_or_else(|e| panic!("{}", e.0));
            let settings = trace_settings(&manifest).unwrap();
            assert_eq!(&Json::strs(settings.specs.clone()), expect.get("specs").unwrap());
            assert_eq!(&Json::Arr(settings.features.iter().map(feature).collect()), expect.get("features").unwrap());
        }
    }
}

fortis_testkit::case_tests!("names/manifest_tracing.json", check;
    no_tracing_keys, specs_list_and_features, specs_one_directory, specs_empty_list, empty_features_section,
    quoted_values_and_keys, keys_in_any_order_with_comment, specs_as_section, specs_absolute, specs_outside_the_package,
    specs_empty_name, features_inline, features_list, feature_name_upper_case, feature_name_dotted, duplicate_feature,
    feature_not_a_flow_map, feature_unbalanced, feature_two_level_block, feature_unknown_key, feature_duplicate_key,
    feature_lacks_spec, feature_lacks_modules, feature_spec_not_markdown, feature_spec_outside,
    feature_modules_not_a_list, feature_no_modules, feature_bad_module_path, feature_empty_segment,
    feature_module_twice, first_error_wins_specs_before_features
);
