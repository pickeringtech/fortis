//! LR 4.3 (D-1055): the modules a package may import after `fortis.`: the core modules and the kits' signature
//! modules, as a one-module program may. tests/python/name_rules/test_standard_modules.py reads the same table.
use fortis_names::library::{is_standard_module, standard_modules};
use fortis_names::CORE_MODULES;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let path: Vec<String> = input.as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
    assert_eq!(&Json::Bool(is_standard_module(&path)), expect, "{path:?}");
}

#[test]
fn core_modules_come_first_in_their_order() {
    let listed = standard_modules();
    assert_eq!(listed[..CORE_MODULES.len()].to_vec(), CORE_MODULES.iter().map(|s| s.to_string()).collect::<Vec<_>>());
}

#[test]
fn every_kit_signature_module_is_listed_once() {
    let listed = standard_modules();
    let mut unique = listed.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), listed.len());
    assert!(listed.contains(&"http.server".to_string()) && listed.contains(&"runtime".to_string()));
}

fortis_testkit::case_tests!("names/standard_modules.json", check;
    lr43_core_prelude,
    lr43_core_host,
    lr43_core_security,
    lr43_core_regex,
    lr43_core_numeric_math,
    lr43_core_numeric_math_too_deep,
    lr43_kit_http_server,
    lr43_kit_http_client,
    lr43_kit_runtime,
    lr43_kit_codec_json,
    lr43_kit_di_provenance,
    lr43_kit_prefix_only,
    lr43_kit_misspelt,
    lr43_kit_too_deep,
    lr43_core_too_deep,
    lr43_unknown,
    lr43_empty,
    lr43_case_matters
);
