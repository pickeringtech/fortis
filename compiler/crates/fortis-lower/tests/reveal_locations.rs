//! D-1370: native call sites retain module and class identity, including indirect calls.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn direct_and_indirect_reveal_origins_are_qualified() {
    let source = concat!(include_str!("../../../../conformance/packages/exec.reveal.locations/src/bbb.ft"),
        "\nfunc main() {}\n");
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "reveal".into(),
        file: "src/app.ft".into(), decl_files: vec![], tests: false };
    let lowered = fortis_lower::lower(&program, &options).unwrap();
    for key in ["main::function show", "main::method Box.open", "main::lambda@14:15", "main::function indirect"] {
        assert!(lowered.main_rs.contains(key), "missing {key}");
    }
}
