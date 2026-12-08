//! The generated crate's Cargo.toml names the runtime's features (v0.3 R14, X-898): none for a program that does not
//! import `fortis.http`, so its manifest is unchanged, and `http` for one that does.

fn options(tests: bool) -> fortis_lower::Options {
    fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "fb_app".into(), file: "app.ft".into(), decl_files: vec![], tests }
}

#[test]
fn a_program_without_http_names_the_runtime_with_no_feature() {
    let m = fortis_lower::cargo_manifest(&options(false), &[]);
    assert!(m.contains("fortis-native = { path = \"../fortis-native\" }\n"), "{m}");
    assert!(!m.contains("features = ["), "{m}");
    assert!(m.contains("panic = \"abort\""), "{m}");
}

#[test]
fn a_program_importing_http_names_the_http_feature() {
    let m = fortis_lower::cargo_manifest(&options(false), &["http"]);
    assert!(m.contains("fortis-native = { path = \"../fortis-native\", features = [\"http\"] }\n"), "{m}");
    // the rest of the manifest is the same
    assert_eq!(m.replace(", features = [\"http\"]", ""), fortis_lower::cargo_manifest(&options(false), &[]));
}

#[test]
fn a_test_build_keeps_its_own_features_beside_the_runtimes() {
    let m = fortis_lower::cargo_manifest(&options(true), &["http"]);
    assert!(m.contains("features = [\"http\"]") && m.contains("default = [\"fortis_testing\"]") && m.contains("panic = \"unwind\""), "{m}");
}
