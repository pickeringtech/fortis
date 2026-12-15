//! The package's version reaches the trace resource of a native program (Platform 6.6; X-1412): the generated `main`
//! sets it before anything runs, and a program that is a single file is left as it was.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered() -> fortis_lower::Lowered {
    let program = fixture::build("func main() {\n}\n");
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "version".into(), file: "version.ft".into(), decl_files: vec![], tests: false };
    fortis_lower::lower(&program, &options).expect("safe lowering")
}

#[test]
fn a_package_sets_its_version_first_in_main() {
    let main = fortis_lower::with_service_version(lowered(), Some("0.5.0")).main_rs;
    let at = main.rfind("\nfn main() {\n").expect("a main");
    assert!(main[at..].starts_with("\nfn main() {\n    rt::set_service_version(\"0.5.0\");\n    rt::stack::run("), "{}", &main[at..]);
    assert_eq!(main.matches("set_service_version").count(), 1);
}

#[test]
fn a_single_file_is_unchanged() {
    let before = lowered().main_rs;
    assert_eq!(fortis_lower::with_service_version(lowered(), None).main_rs, before);
    assert!(!before.contains("set_service_version"));
}
