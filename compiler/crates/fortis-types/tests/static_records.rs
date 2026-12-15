//! v0.9 K-a: shared static record rule identities and correction boundaries.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = if let Some(Json::Obj(modules)) = input.get("modules") {
        use std::sync::Arc;
        use fortis_names::{Libraries, Library, LibraryModule, resolver::Resolver};
        use fortis_types::{decls::{Session, DeclChecker}, typer::Typer};
        let mut lib = Library::new();
        for (name, source) in modules {
            let module = Arc::new(fortis_syntax::parse_module(source.as_str().unwrap()).unwrap());
            lib.modules.insert(name.clone(), Arc::new(LibraryModule::new(&format!("{name}.ft"), "sample", module, None)));
        }
        let libs = Libraries { libs: vec![lib] };
        let session = Session::new(&libs);
        let tree = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
        let mut resolver = Resolver::new(&libs.libs[0], "static.ft", false);
        let mut records = resolver.resolve_module(tree);
        let mut dc = DeclChecker::new(&session, 0, "static.ft", "main", "sample");
        dc.load(tree, false);
        dc.check();
        let mut typer = Typer::new(dc);
        typer.run(tree);
        records.extend(typer.dc.records);
        records
    } else { fortis_types::check::check_parsed(&parsed, "static.ft") };
    let code = expect.get("code").unwrap().as_str().unwrap();
    let record = records.iter().find(|r| r.code == code).unwrap_or_else(|| panic!("{records:?}"));
    if let Some(count) = expect.get("count").and_then(Json::as_i64) {
        assert_eq!(records.iter().filter(|r| r.code == code).count(), count as usize);
    }
    assert!(record.validate().is_empty(), "{record:?}");
    assert_eq!(record.rule, expect.get("rule").unwrap().as_str().unwrap());
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(record.message.contains(message), "{record:?}");
    }
    if let Some(Json::Obj(fields)) = expect.get("fields") {
        for (key, value) in fields { assert_eq!(record.fields.get(key), Some(value)); }
    }
    if expect.get("no_correction").is_some() { assert!(record.correction.is_none()); }
    if let Some(Json::Arr(want)) = expect.get("edits") {
        // the correction's edits, each where it applies and what it writes (the file left out)
        let got = record.correction.as_ref().and_then(|c| c.get("edits")).and_then(|e| e.as_arr()).cloned().unwrap_or_default();
        assert_eq!(got.len(), want.len(), "{record:?}");
        for (g, w) in got.iter().zip(want) {
            for key in ["line", "column", "end_line", "end_column", "replacement"] {
                assert_eq!(g.get(key), w.get(key), "{key} of {record:?}");
            }
        }
    }
}

fortis_testkit::case_tests!("diagnostics/static_records.json", check;
    unknown_value,
    unknown_type,
    unknown_contract,
    self_outside_method,
    missing_record_field,
    missing_member,
    missing_method,
    missing_associated,
    missing_error,
    missing_loop_label,
    shadowing_unchanged,
    private_signature,
    structural_signature,
    aspect_wrong_argument,
    missing_interface_method,
    immutable_local,
    immutable_parameter,
    unproved_add,
    unsupported_mut_closure,
    private_braced_import,
    private_module_member,
    private_method,
    missing_enum_variant,
    bad_message_payload,
    ordinary_argument_keeps_code,
    interface_receiver_and_parameter,
    reused_bad_aspect_specialisation,
    x1414_present_wildcard_moving_test_corrected_inside_the_reading,
    x1414_present_wildcard_place_corrected,
    x1415_empty_map_literal_names_map,
    x1379_empty_list_literal_names_list
);
