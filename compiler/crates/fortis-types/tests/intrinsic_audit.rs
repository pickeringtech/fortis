use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, summaries) = if let Some(Json::Obj(modules)) = input.get("modules") {
        use std::sync::Arc;
        use fortis_names::{Libraries, Library, LibraryModule};
        use fortis_types::{decls::{Session, DeclChecker}, typer::Typer};
        let mut lib = Library::new();
        for (name, source) in modules {
            let module = Arc::new(fortis_syntax::parse_module(source.as_str().unwrap()).unwrap());
            lib.modules.insert(name.clone(), Arc::new(LibraryModule::new(&format!("{name}.ft"), "sample", module, None)));
        }
        let libs = Libraries { libs: vec![lib] };
        let session = Session::new(&libs);
        let tree = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
        let mut dc = DeclChecker::new(&session, 0, "effects.ft", "main", "");
        dc.load(tree, false);
        dc.check();
        let mut typer = Typer::new(dc);
        typer.run(tree);
        (typer.dc.records, typer.summaries)
    } else { fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| t.summaries.clone()) };
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(site) = expect.get("site") {
        let hits: Vec<_> = records.iter().filter(|r| r.code == "E-EFF-001" && r.line == site.as_i64().unwrap() as usize).collect();
        assert!(!hits.is_empty(), "{records:?}");
        assert!(hits.iter().any(|r| r.message.contains(expect.get("argument").unwrap().as_str().unwrap()) && r.message.contains(expect.get("effect").unwrap().as_str().unwrap()) && r.message.contains("drop the claim")), "{hits:?}");
    }
    if let Some(Json::Obj(rows)) = expect.get("summaries") {
        for (label, effects) in rows {
            let actual: Vec<_> = summaries[label].effect_set().into_iter().collect();
            let wanted: Vec<_> = effects.as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
            assert_eq!(actual, wanted, "{label}");
        }
    }
}

fortis_testkit::case_tests!("effects/intrinsic_audit.json", check; array_filled, decimal_add, decimal_sub, decimal_mul, decimal_div, decimal_rem, decimal_round, decimal_from_float, decimal_literal, decimal_compare, decimal_equals, decimal_scale, int_add, int_sub, int_mul, int_div, int_shiftleft, int_shiftright, int_wrapping, bounded_failure, empty_failure, atomicint_load, atomicbool_load, list_at, string_slice, string_scalar_at, parse_int, parse_bool, parse_decimal, parse_refined, refined_conversion, legacy_validate, checked_operator, prelude_duration_add, prelude_duration_seconds, prelude_timestamp_add, file_close, file_drop, file_read_io, file_write_io, file_borrow, local_file_identity, console_first_write, diagnostic_log, diagnostic_report, filesystem_subtree, decimal_pattern, diagnostic_event);

#[test]
fn inventory_matches_shared_metadata() {
    use fortis_types::effects::{library_summary, lowering_allocates};
    let path = fortis_names::library::repo_root().join("reference/library/intrinsic-audit.json");
    let doc = Json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let rows = doc.get("operations").unwrap().as_arr().unwrap();
    assert!(rows.len() >= 190);
    for row in rows {
        let text = |key: &str| row.get(key).unwrap().as_str();
        let strings = |key: &str| row.get(key).unwrap().as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let summary = library_summary(text("module"), text("owner"), text("name").unwrap(), &strings("modifiers"), row.get("authority").unwrap().as_bool().unwrap(), text("receiver"), &strings("authority_parameters").into_iter().collect());
        assert_eq!(summary.effect_set().into_iter().collect::<Vec<_>>(), strings("effects"));
        assert_eq!(summary.footprint.into_iter().collect::<Vec<_>>(), strings("footprint"));
        assert!(row.get("interpreter_registered").unwrap().as_bool().unwrap());
    }
    for pattern in ["decimal_literal", "Decimal.equals", "Decimal.compare", "failure_payload"] { assert!(lowering_allocates(pattern)); }
    assert!(!lowering_allocates("Int.wrappingAdd"));
}
