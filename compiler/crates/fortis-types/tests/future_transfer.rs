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
    if let Some(message) = expect.get("message") { assert!(records.iter().any(|r| r.message.contains(message.as_str().unwrap())), "{records:?}"); }
    if let Some(Json::Obj(rows)) = expect.get("summaries") {
        for (label, effects) in rows {
            let actual: Vec<_> = summaries[label].effect_set().into_iter().collect();
            let wanted: Vec<_> = effects.as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
            assert_eq!(actual, wanted, "{label}");
        }
    }
}

fortis_testkit::case_tests!("effects/future_transfer.json", check; construct, discard_cold, await_direct, await_stored, await_annotated, await_returned, generic_identity, generic_poll, generic_poll_clean, argument_allocation, branch_joins, creation_retains_generic_claim, cold_owned_cleanup, returned_constructor_cleanup, generic_async_block, function_value_poll, foreign_future, foreign_future_clean, returned_branch_clean, join_poll, join_clean, future_parameter_claim, future_does_not_grant_authority, borrowed_field_diagnostic, opaque_field_permissions, opaque_field_recovers, dynamic_construction_allocates, static_construction_inline, branch_joins_reverse, optional_branch_poll, foreign_future_passthrough, foreign_future_passthrough_poll, async_failure_closed, async_failure_poll_alloc);


fn check_graph(input: &Json, expect: &Json) {
    let edges = input.get("edges").unwrap().as_arr().unwrap();
    let alloc = input.get("alloc").unwrap().as_arr().unwrap();
    let declarations: Vec<_> = edges.iter().enumerate().map(|(i, targets)| {
        let allocation = if alloc[i].as_bool() == Some(true) { "discard String.from(\"x\")\n" } else { "" };
        let branches = targets.as_arr().unwrap().iter().map(|j| format!("if which {{ return node{}(false) }}", j.as_i64().unwrap())).collect::<Vec<_>>().join("\n");
        format!("async func leaf{i}() Int {{\n{allocation}return 0\n}}\nfunc node{i}(which: Bool) Future[Int] {{\n{branches}\nreturn leaf{i}()\n}}")
    }).collect();
    for a in 0..4 { for b in 0..4 { for c in 0..4 { for d in 0..4 {
        let order = [a, b, c, d];
        if order.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != 4 { continue; }
        let source = order.map(|i| declarations[i].clone()).join("\n");
        let parsed = fortis_syntax::parse_module(&source).unwrap();
        let (records, (summaries, count)) = fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| (t.summaries.clone(), t.summary_evaluations.values().sum::<usize>()));
        assert!(records.is_empty(), "seed {:?}, {order:?}: {records:?}", input.get("seed"));
        for (i, expected) in expect.as_arr().unwrap().iter().enumerate() {
            let summary = &summaries[&format!("function node{i}")];
            assert!(summary.effects.is_empty());
            let facts = fortis_types::future_effects::facts(summary.returned.as_ref());
            let poll = &facts[""].poll;
            assert_eq!(poll.effect_set().into_iter().collect::<Vec<_>>(), if expected.get("alloc").unwrap().as_bool() == Some(true) { vec!["alloc".to_string()] } else { vec![] }, "seed {:?}, {order:?}, {i}", input.get("seed"));
        }
        assert!(count <= 40, "eight bodies, one allocation bit: {count} evaluations");
    }}}}
}
mod graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/graphs.json", check_graph; seed_1, seed_2, seed_3, seed_5, seed_8, seed_13);
}

#[test]
fn future_join_laws() {
    use fortis_types::{effects::{Deferred, Summary}, future_effects::{join, facts}, types::{named_args, int, Type}};
    fn deferred(bits: i64) -> Option<Box<Deferred>> {
        let mut summaries = [Summary::default(), Summary::default()];
        for (i, effect) in ["alloc", "io", "mutate", "block"].iter().enumerate() {
            for phase in 0..2 { if bits & (1 << (i + 4 * phase)) != 0 { summaries[phase].add(effect, "proved", None); } }
        }
        Some(Box::new(Deferred { pool_params: Default::default(), pool_safe: false, poll: summaries[0].clone(), destroy: summaries[1].clone() }))
    }
    fn same(a: &Option<Box<Deferred>>, b: &Option<Box<Deferred>>) {
        let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
        assert!(a.poll.same_facts(&b.poll) && a.destroy.same_facts(&b.destroy));
    }
    fortis_testkit::forall(|rng| [rng.between(0, 255), rng.between(0, 255), rng.between(0, 255)], 200, Some(764), |bits| {
        let [a, b, c] = bits.map(deferred);
        same(&join(&a, &a), &a);
        same(&join(&a, &b), &join(&b, &a));
        same(&join(&join(&a, &b), &c), &join(&a, &join(&b, &c)));
        same(&join(&None, &a), &a);
        let plain = named_args("Future", vec![int()]);
        let Type::Named(mut n) = plain.clone() else { unreachable!() };
        n.deferred = a;
        let carried = Type::Named(n);
        assert_eq!(plain, carried);
        assert_eq!(format!("{plain:?}"), format!("{carried:?}"));
        assert!(facts(Some(&plain)).is_empty());
        assert!(!facts(Some(&carried)).is_empty());
    });
}

#[test]
fn nested_parameter_binding() {
    use fortis_types::{future_effects::{parameter_type, bind_parameters}, types::{Type, named_args, int, void}};
    let value = Type::Tuple(vec![Type::Optional(Box::new(named_args("Future", vec![int()]))), named_args("Task", vec![void()])]);
    let symbolic = parameter_type(&value, "work");
    let mut mapping = std::collections::BTreeMap::new();
    bind_parameters(&symbolic, "work", &mut mapping);
    assert_eq!(mapping.keys().map(String::as_str).collect::<Vec<_>>(), ["$future:work.0.inner", "$future:work.1"]);
    for (parameter, value) in mapping {
        let Type::Named(n) = value else { unreachable!() };
        let info = n.deferred.unwrap();
        assert!(info.poll.terms.contains_key(&(parameter.clone(), "poll".into())));
        assert!(info.destroy.terms.contains_key(&(parameter, "destroy".into())));
    }
}
