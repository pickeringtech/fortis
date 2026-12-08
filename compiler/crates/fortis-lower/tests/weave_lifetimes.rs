#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/weave_lifetimes.rs"]
mod cases;

#[test]
fn observed_wrappers_register_before_body_and_finish_after_it() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "weave".into(), file: "weave.ft".into(), decl_files: vec![], tests: false };
        let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
        if name.contains("cleanup_defect_body") {
            assert!(code.contains("__frame.capture(\"value\""), "{name}: captures remain available at a cleanup defect");
        }
        if name.contains("unobserved") { continue; }
        let start = code.find("rt::records::ObservationFrame::new(").unwrap();
        let call = code[start..].find("let __r = ").unwrap() + start;
        let finish = code.find("__frame.finish(").unwrap();
        assert!(start < call && call < finish, "{name}");
    }
}
