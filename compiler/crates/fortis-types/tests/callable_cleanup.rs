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

fortis_testkit::case_tests!("effects/callable_cleanup.json", check;
    owned_parameter,
    unclaimed_consumer,
    record_capture,
    list_callables,
    optional_callable,
    class_field,
    class_field_unclaimed,
    once_dropped,
    once_called,
    once_unclaimed,
    empty_environment,
    named_function,
    allocating_cleanup,
    loan_does_not_destroy,
    generic_consumer,
    generic_wrapper,
    record_parameter,
    nested_environment,
    temporary_environment,
    returned_environment,
    record_capture_unclaimed,
    list_callables_unclaimed,
    optional_callable_unclaimed,
    nested_environment_unclaimed,
    temporary_environment_unclaimed,
    returned_environment_unclaimed,
    opaque_field_return,
    variant_constructor_environment,
    local_field_overwrite,
    local_field_editable_escape,
    local_field_branch,
    local_field_generic_boundary,
    local_async_class,
    local_async_optional,
    local_async_generic_holder,
    local_async_try_class,
    local_async_try_optional,
    local_async_try_generic_holder,
);

#[test]
fn environment_join_and_identity() {
    use fortis_types::{effects::{Deferred, Summary}, future_effects::{join, facts}, types::{Type, ValueEffects, void}};
    use std::hash::{Hash, Hasher};
    fn destruction(bits: i64) -> Option<Box<Deferred>> {
        let mut destroy = Summary::default();
        for (i, effect) in ["alloc", "io", "mutate", "nondet", "block"].iter().enumerate() {
            if bits & (1 << i) != 0 { destroy.add(effect, "proved", None); }
        }
        Some(Box::new(Deferred { pool_params: Default::default(), pool_safe: false, poll: Summary::default(), destroy }))
    }
    fn same(a: &Option<Box<Deferred>>, b: &Option<Box<Deferred>>) {
        assert!(a.as_ref().unwrap().destroy.same_facts(&b.as_ref().unwrap().destroy));
    }
    fn hash(t: &Type) -> u64 { let mut h = std::collections::hash_map::DefaultHasher::new(); t.hash(&mut h); h.finish() }
    fortis_testkit::forall(|rng| [rng.between(0, 31), rng.between(0, 31), rng.between(0, 31)], 200, Some(811), |bits| {
        let [a, b, c] = bits.map(destruction);
        same(&join(&a, &a), &a);
        same(&join(&a, &b), &join(&b, &a));
        same(&join(&join(&a, &b), &c), &join(&a, &join(&b, &c)));
        let plain = Type::Fn { params: vec![], ret: Box::new(void()), kind: "fn".into(), modifiers: vec!["pure".into(), "noalloc".into()], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![], param_modes: vec![], failures: None, deferred: ValueEffects::default() };
        let mut carried = plain.clone(); carried.set_deferred(a);
        assert_eq!(plain, carried);
        assert_eq!(hash(&plain), hash(&carried));
        assert_eq!(format!("{plain:?}"), format!("{carried:?}"));
        assert!(facts(Some(&plain)).is_empty());
        assert!(!facts(Some(&carried)).is_empty());
    });
}

#[test]
fn only_value_environment_is_parameterised() {
    use fortis_types::{future_effects::{parameter_type, bind_parameters}, types::{Type, named_args, int, void}};
    let callback = Type::Fn { params: vec![], ret: Box::new(void()), kind: "fn".into(), modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![], param_modes: vec![], failures: None, deferred: Default::default() };
    let outer = Type::Fn { params: vec![named_args("Future", vec![int()])], ret: Box::new(callback), kind: "fn".into(), modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![], param_modes: vec![], failures: None, deferred: Default::default() };
    let value = Type::Tuple(vec![Type::Optional(Box::new(outer))]);
    let symbolic = parameter_type(&value, "work");
    let mut mapping = std::collections::BTreeMap::new(); bind_parameters(&symbolic, "work", &mut mapping);
    assert_eq!(mapping.keys().map(String::as_str).collect::<Vec<_>>(), ["$callable:work.0.inner"]);
    let (parameter, value) = mapping.into_iter().next().unwrap();
    let info = value.deferred().unwrap();
    assert!(info.poll.terms.is_empty());
    assert_eq!(info.destroy.terms.keys().cloned().collect::<Vec<_>>(), [(parameter, "destroy".into())]);
    let Type::Fn { params, ret, .. } = value else { unreachable!() };
    assert!(params[0].deferred().is_none()); assert!(ret.deferred().is_none());
}
