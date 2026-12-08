//! R5, X-822: an owned binding's cleanup is charged only at the exits, unwinds and code-running statements it may
//! still be owned at; every other exit and unwind kind stays charged.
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

fortis_testkit::case_tests!("effects/concurrency.json", check;
    checkpoint_direct,
    checkpoint_indirect,
    checkpoint_transitive,
    checkpoint_method,
    checkpoint_callback,
    checkpoint_opaque_callback,
    checkpoint_dynamic,
    checkpoint_generic,
    checkpoint_cold_future,
    checkpoint_no_unwind,
    checkpoint_after_consume,
    pool_bound,
    pool_receiver,
    pool_tuple,
    pool_record,
    pool_if,
    pool_match,
    pool_generic,
    pool_editable,
    pool_owned_bound,
    pool_opaque,
    pool_nested_closure,
    checkpoint_named_value,
    checkpoint_record_callback,
    checkpoint_inflight,
    checkpoint_linear_map,
    checkpoint_safe_map,
    checkpoint_in_test,
    pool_in_test,
    pool_owned_closure,
    pool_factory,
    checkpoint_cross_module,
    checkpoint_abandonable,
    checkpoint_async_generic,
    await_async_generic,
    pool_mixed_branch,
    pool_literal_optional,
    checkpoint_generic_loop,
    checkpoint_generic_inflight,
    checkpoint_generic_inflight_callback,
    checkpoint_generic_inflight_safe,
    await_generic_inflight,
    checkpoint_returned_closure,
    checkpoint_returned_callback,
    checkpoint_returned_callback_safe,
    checkpoint_returned_future,
    checkpoint_returned_nested,
    checkpoint_returned_field,


);

#[test]
fn cancellation_facts_import_and_fixed_point_key() {
    use fortis_types::effects::Summary;
    use fortis_types::types::Type;
    let mut a = Summary::default();
    let mut b = Summary { cancels: true, ..Summary::default() };
    b.cancel_params.insert("$callable:work".into());
    b.cancel_guards.push((Type::TypeParam("T".into()), false, b.cancel_params.clone()));
    assert!(!a.same_facts(&b));
    a.imports(&b, None, &[]);
    assert!(a.same_facts(&b));
    a.imports(&b, None, &[]);
    assert!(a.same_facts(&b));
}

#[test]
fn environment_join_needs_both_proofs() {
    use fortis_types::effects::{Deferred, Summary};
    use fortis_types::future_effects::join;
    let safe = Some(Box::new(Deferred { pool_params: Default::default(), pool_safe: true, poll: Summary::default(), destroy: Summary::default() }));
    let unknown = Some(Box::new(Deferred { pool_params: Default::default(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() }));
    assert!(join(&safe, &safe).unwrap().pool_safe);
    assert!(!join(&safe, &unknown).unwrap().pool_safe);
}

#[test]
fn parameter_proofs_wait_on_their_arguments() {
    // D-1612: a parameter's value is pool-safe pending its argument; a join keeps every parameter it waits on
    use fortis_types::effects::{Deferred, Summary};
    use fortis_types::future_effects::{join, parameter_type};
    use fortis_types::typer::Typer;
    use fortis_types::types::Type;
    let fn_once = |deferred: Option<Box<Deferred>>, kind: &str| Type::Fn { deferred: fortis_types::types::ValueEffects(deferred), failures: None, capture_origins: vec![], params: vec![], ret: Box::new(fortis_types::types::int()), kind: kind.into(), modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), param_modes: vec![] };
    let work = parameter_type(&fn_once(None, "fn once"), "work");
    let d = work.deferred().unwrap().clone();
    assert!(d.pool_safe);
    assert_eq!(d.pool_params, ["$callable:work".to_string()].into_iter().collect());
    assert_eq!(Typer::env_proof(&work), Some(d.pool_params.clone()));
    let other = Some(Box::new(Deferred { pool_params: ["$callable:other".to_string()].into_iter().collect(), pool_safe: true, poll: Summary::default(), destroy: Summary::default() }));
    let both = join(&Some(Box::new(d)), &other).unwrap();
    assert!(both.pool_safe);
    assert_eq!(both.pool_params.len(), 2);
    let whole = Some(Box::new(Deferred { pool_safe: true, ..Deferred::default() }));
    assert!(Typer::env_proof(&fn_once(whole.clone(), "fn mut")).is_none());
    assert_eq!(Typer::env_proof(&fn_once(whole, "fn once")), Some(Default::default()));
}
