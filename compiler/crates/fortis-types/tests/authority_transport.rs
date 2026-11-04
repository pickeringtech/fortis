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

fortis_testkit::case_tests!("effects/authority_transport.json", check; captured_callback, callback_wrapper, stored_callback, interface_callback, interface_receiver, interface_exclusion, pure_callback, local_diagnostic, lambda_wrong_authority, lambda_right_authority, receiver_capture, opaque_environment_cleanup, generic_cleanup_exclusion, callable_cleanup_exclusion, generic_cleanup_wrapper, empty_cleanup_exclusion, cleanup_specialised_value, cleanup_interface_specialisation, foreign_cleanup_exclusion, foreign_generic_cleanup_exclusion, foreign_loan_exclusion);

fn permissions(input: &Json, expect: &Json) {
    use fortis_types::effects::Summary;
    let parts: Vec<_> = input.as_arr().unwrap().iter().map(|p| Summary {
        authorities: p.get("exact").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        authority_exclusions: p.get("except").unwrap().as_arr().map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect()),
        ..Summary::default()
    }).collect();
    let (a, b, c) = (&parts[0], &parts[1], &parts[2]);
    let join = |a: &Summary, b: &Summary| { let mut s = a.clone(); s.imports(b, None, &[]); s };
    assert!(join(a, a).same_facts(a));
    assert!(join(a, b).same_facts(&join(b, a)));
    let result = join(&join(a, b), c);
    assert!(result.same_facts(&join(a, &join(b, c))));
    for (n, expected) in expect.as_arr().unwrap().iter().enumerate() {
        assert_eq!(result.may_use_authority(&format!("A{n}")), expected.as_bool().unwrap());
    }
}
mod laws {
    use super::*;
    fortis_testkit::case_tests!("effects/authority_permissions.json", permissions; seed_812_0, seed_812_1, seed_812_2, seed_812_3, seed_812_4, seed_812_5, seed_812_6, seed_812_7, seed_812_8, seed_812_9, seed_812_10, seed_812_11, seed_812_12, seed_812_13, seed_812_14, seed_812_15, seed_812_16, seed_812_17, seed_812_18, seed_812_19, seed_812_20, seed_812_21, seed_812_22, seed_812_23);
}
