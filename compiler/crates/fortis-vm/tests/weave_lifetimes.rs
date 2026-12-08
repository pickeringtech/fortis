#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/weave_lifetimes.rs"]
mod cases;

#[test]
fn weave_records_preserve_lifetimes_and_outcomes() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        let out = fortis_vm::run_main(&program, "weave.ft", &[], &Default::default());
        assert_eq!(out.exit_code, if name.contains("cleanup_defect") { 3 } else { 0 }, "{name}: {}", out.text);
        let expected = source.lines().find_map(|s| s.strip_prefix("// reports: ")).unwrap();
        let records: Vec<_> = out.reports.iter().map(|r| {
            if let Some((_, json)) = r.iter().find(|(k,_)| k == "__test_json") {
                fortis_diag::Json::parse(json).unwrap()
            } else {
                fortis_diag::Json::obj(r.iter().map(|(k,v)| (k.as_str(), if k == "fields" && v.starts_with('{') {
                    fortis_diag::Json::parse(v).unwrap()
                } else { fortis_diag::Json::Str(v.clone()) })))
            }
        }).collect();
        assert_eq!(records.len(), expected.split('|').count(), "{name}: {:?}", out.reports);
        for (record, want) in records.iter().zip(expected.split('|')) {
            let (kind, fields) = want.split_once(':').unwrap();
            assert_eq!(record.get("kind").and_then(|v| v.as_str()), Some(kind), "{name}: {record:?}");
            for pair in fields.split(',') {
                let (key, value) = pair.split_once('=').unwrap_or(("code", pair));
                if kind == "observation-frame" && key == "value" && !fortis_runtime::telemetry::diagnostic_values() { continue; }
                let actual = record.get(key).or_else(|| record.get("fields").and_then(|f| f.get(key)));
                assert_eq!(actual.and_then(|v| v.as_str()), Some(value), "{name}: {record:?}");
            }
        }
    }
}
