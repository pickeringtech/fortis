#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/observation_weave.rs"]
mod cases;

#[test]
fn frame_belongs_to_outer_completion() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        let out = fortis_vm::run_main(&program, "weave.ft", &[], &Default::default());
        assert_eq!(out.exit_code, 0, "{name}: {}", out.text);
        let frames: Vec<_> = out.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "kind" && v == "observation-frame")).collect();
        assert_eq!(frames.len(), 1, "{name}: {:?}", out.reports);
        assert_eq!(if name.contains("failure_value") { out.reports.first() } else { out.reports.last() }, Some(frames[0]), "{name}: frame follows hooks and precedes caller");
        let field = |key| frames[0].iter().find(|(k,_)| k == key).unwrap().1.as_str();
        let expected = source.lines().find(|l| l.starts_with("// reports")).unwrap();
        assert!(expected.contains(&format!("outcome={},", field("outcome"))), "{name}: {expected} {:?}", frames[0]);
        assert_eq!(field("function"), "visit");
        let json = fortis_diag::Json::parse(field("__test_json")).unwrap();
        let fields = json.get("fields").unwrap();
        if name.contains("before_") || name.contains("failure_value") || !fortis_runtime::telemetry::diagnostic_values() { assert_eq!(*fields, fortis_diag::Json::obj([] as [(&str, fortis_diag::Json); 0])); }
        else { assert_eq!(fields.get("value").and_then(fortis_diag::Json::as_str), Some("42")); }
        assert!(field("start").parse::<u128>().unwrap() > 0);
        assert!(field("duration").parse::<u128>().is_ok());
    }
}
