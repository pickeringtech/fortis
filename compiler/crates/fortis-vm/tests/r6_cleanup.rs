#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
const CASES: &[(&str, &str)] = &[
    ("exec_r6_scope_joined_cold_parent", include_str!("../../../../conformance/programs/exec_r6_scope_joined_cold_parent.ft")),
    ("exec_r6_scope_awaited_parent", include_str!("../../../../conformance/programs/exec_r6_scope_awaited_parent.ft")),
    ("exec_r6_scope_abandoned_parent", include_str!("../../../../conformance/programs/exec_r6_scope_abandoned_parent.ft")),
    ("exec_r6_scope_joined_parent", include_str!("../../../../conformance/programs/exec_r6_scope_joined_parent.ft")),

    ("exec_r6_scope_completed_body_defect", include_str!("../../../../conformance/programs/exec_r6_scope_completed_body_defect.ft")),
    ("exec_r6_scope_local_cleanup_defect", include_str!("../../../../conformance/programs/exec_r6_scope_local_cleanup_defect.ft")),
    ("exec_r6_borrowed_result", include_str!("../../../../conformance/programs/exec_r6_borrowed_result.ft")),
    ("exec_r6_handler_defect", include_str!("../../../../conformance/programs/exec_r6_handler_defect.ft")),
    ("exec_r6_function_observed_escaping", include_str!("../../../../conformance/programs/exec_r6_function_observed_escaping.ft")),
    ("exec_r6_function_observed_mapped", include_str!("../../../../conformance/programs/exec_r6_function_observed_mapped.ft")),
    ("exec_r6_function_plain_escaping", include_str!("../../../../conformance/programs/exec_r6_function_plain_escaping.ft")),
    ("exec_r6_function_plain_mapped", include_str!("../../../../conformance/programs/exec_r6_function_plain_mapped.ft")),
    ("exec_r6_method_observed_escaping", include_str!("../../../../conformance/programs/exec_r6_method_observed_escaping.ft")),
    ("exec_r6_method_observed_mapped", include_str!("../../../../conformance/programs/exec_r6_method_observed_mapped.ft")),
    ("exec_r6_method_plain_escaping", include_str!("../../../../conformance/programs/exec_r6_method_plain_escaping.ft")),
    ("exec_r6_method_plain_mapped", include_str!("../../../../conformance/programs/exec_r6_method_plain_mapped.ft")),
    ("exec_r6_result_cleanup_defect", include_str!("../../../../conformance/programs/exec_r6_result_cleanup_defect.ft")),
    ("exec_r6_scope_body_defect", include_str!("../../../../conformance/programs/exec_r6_scope_body_defect.ft")),
    ("exec_r6_scope_cleanup_observed", include_str!("../../../../conformance/programs/exec_r6_scope_cleanup_observed.ft")),
    ("exec_r6_scope_cleanup_plain", include_str!("../../../../conformance/programs/exec_r6_scope_cleanup_plain.ft")),
    ("exec_r6_scope_external_cancel", include_str!("../../../../conformance/programs/exec_r6_scope_external_cancel.ft")),
    ("exec_r6_scope_two_defects", include_str!("../../../../conformance/programs/exec_r6_scope_two_defects.ft")),
    ("exec_r7_join_cancel_first_child", include_str!("../../../../conformance/programs/exec_r7_join_cancel_first_child.ft")),
    ("exec_r7_join_cancel_second_child", include_str!("../../../../conformance/programs/exec_r7_join_cancel_second_child.ft")),
    ("exec_r7_join_cancel_both_children", include_str!("../../../../conformance/programs/exec_r7_join_cancel_both_children.ft")),
    ("exec_r7_join_child_defect_named", include_str!("../../../../conformance/programs/exec_r7_join_child_defect_named.ft")),
];

#[test]
fn weave_records_preserve_lifetimes_and_outcomes() {
    for (name, source) in CASES {
        let program = fixture::build(source);
        let out = fortis_vm::run_main(&program, "weave.ft", &[], &Default::default());
        assert_eq!(out.exit_code, if source.starts_with("// execute: defect:") { 3 } else if source.starts_with("// execute: fail:") { 1 } else { 0 }, "{name}: {}", out.text);
        assert_eq!(out.text, source.lines().find_map(|s| s.strip_prefix("// execute: ")).unwrap(), "{name}");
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
