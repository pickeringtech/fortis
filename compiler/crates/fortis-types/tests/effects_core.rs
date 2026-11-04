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

fortis_testkit::case_tests!("effects/core.json", check;
    forward_chain,
    reverse_chain,
    mutual_recursion,
    long_allocation,
    interface_unclaimed,
    interface_pure,
    callback_pure_allocates,
    callback_claimed,
    plain_mut_callback,
    cleanup_nested,
    cleanup_list,
    cleanup_generic,
    cleanup_loan,
    cleanup_unbounded,
    generic_drop_instantiated,
    mut_callback_shared_argument,
    mut_callback_immutable_argument,
    nested_cleanup_authority,
    claimed_fallback,
    record_field_call_io,
    record_field_call_pure,
    record_field_call_try,
    record_field_call_try_handled,
    record_field_call_recovers,
    record_field_call_result,
    record_field_call_missing,
    record_field_call_not_function
);

fn check_graph(input: &Json, expect: &Json) {
    let edges = input.get("edges").unwrap().as_arr().unwrap();
    let alloc = input.get("alloc").unwrap().as_arr().unwrap();
    let parametric = input.get("parametric").and_then(Json::as_bool) == Some(true);
    let declarations: Vec<_> = edges.iter().enumerate().map(|(i, targets)| {
        if parametric {
            let mut source = format!("noalloc func node{i}[T{i}](value: T{i}) Void where T{i} implements Work {{\n");
            if alloc[i].as_bool() == Some(true) { source.push_str("value.work()\n"); }
            for target in targets.as_arr().unwrap() { source.push_str(&format!("node{}(value)\n", target.as_i64().unwrap())); }
            source.push('}');
            return source;
        }
        let mut source = format!("func node{i}(value: editable Cell) Void {{\n");
        if alloc[i].as_bool() == Some(true) { source.push_str("discard String.from(\"x\")\n"); }
        if input.get("writes").unwrap().as_arr().unwrap()[i].as_bool() == Some(true) { source.push_str("value.n = 1\n"); }
        for target in targets.as_arr().unwrap() { source.push_str(&format!("node{}(editable value)\n", target.as_i64().unwrap())); }
        source.push('}'); source
    }).collect();
    // Exhaust every declaration order for each seeded graph, including cycles and disconnected nodes.
    for a in 0..4 { for b in 0..4 { for c in 0..4 { for d in 0..4 {
        let order = [a, b, c, d];
        if order.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != 4 { continue; }
        let head = if parametric { "interface Work { func work(self) Void }" } else { "class Cell { export n: Int }" };
        let source = format!("{head}\n{}", order.map(|i| declarations[i].clone()).join("\n"));
        let parsed = fortis_syntax::parse_module(&source).unwrap();
        let (records, summaries) = fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| t.summaries.clone());
        assert!(records.is_empty(), "seed {:?}, order {order:?}: {records:?}", input.get("seed"));
        for (i, expected) in expect.as_arr().unwrap().iter().enumerate() {
            if parametric {
                use std::collections::BTreeMap;
                let summary = &summaries[&format!("function node{i}")];
                assert!(summary.effects.is_empty(), "seed {:?}, order {order:?}, node {i}", input.get("seed"));
                let wanted = if expected.get("alloc").unwrap().as_bool() == Some(true) {
                    BTreeMap::from([((format!("T{i}"), "work".into()), BTreeMap::from([("alloc".into(), "noalloc".into())]))])
                } else { BTreeMap::new() };
                assert_eq!(summary.terms, wanted, "seed {:?}, order {order:?}, node {i}", input.get("seed"));
                continue;
            }
            let effects: Vec<_> = summaries[&format!("function node{i}")].effect_set().into_iter().collect();
            let wanted: Vec<String> = if expected.get("alloc").unwrap().as_bool() == Some(true) { vec!["alloc".into()] } else { vec![] };
            assert_eq!(effects, wanted, "seed {:?}, order {order:?}, node {i}", input.get("seed"));
            let footprint: Vec<_> = summaries[&format!("function node{i}")].footprint.iter().map(String::as_str).collect();
            assert_eq!(footprint, if expected.get("write").unwrap().as_bool() == Some(true) { vec!["value"] } else { vec![] });
        }
    }}}}
}

mod graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/graphs.json", check_graph; seed_1, seed_2, seed_3, seed_5, seed_8, seed_13);
}

mod parametric {
    use super::*;
    fortis_testkit::case_tests!("effects/parametric.json", check; unbounded_claim, plain_actual, pure_actual_bad, allocation_actual_bad, pure_allocation_allowed, noalloc_io_allowed, renamed_term_bad, nested_term_bad, generic_value_bad, generic_value_good, generic_value_forwarded_bad, contract_actual_bad, contract_forbids_bad, bound_method_bad, bound_method_held, bound_method_good, comparison_bad, comparison_good, interface_member_instantiation_bad, module_forwarded_bad, module_forwarded_good, module_bound_bad, module_cycle_bad, interface_specialisation_bad, interface_specialisation_good, interface_forwarded_bad, generic_lambda_bad, library_fold_bad, inherited_bound_bad, display_bound_bad, hash_bound_bad);
}

mod parametric_graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/parametric_graphs.json", check_graph; seed_1, seed_2, seed_3);
}

#[test]
fn parametric_library_metadata_matches_sources() {
    let root = fortis_names::library::repo_root();
    let text = std::fs::read_to_string(root.join("reference/library/parametric-effects.json")).unwrap();
    let data = fortis_diag::Json::parse(&text).unwrap();
    let fortis_diag::Json::Obj(sources) = data.get("sources").unwrap() else { panic!("sources") };
    assert!(!sources.is_empty());
    for (path, hash) in sources {
        assert_eq!(fortis_names::sha256::sha256(&std::fs::read(root.join(path)).unwrap()), hash.as_str().unwrap(), "regenerate with python3 -I checker/parametric.py --write: {path}");
    }
}
