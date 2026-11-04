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

fortis_testkit::case_tests!("effects/intrinsic_transfers.json", check; list_clear, array_set, map_remove_key, guard_set, map_hash, set_equals, derived_decimal_equals, list_decimal_equals, generic_derived_equals, bound_generic_operation, external_bound_operation, bound_copy_cleanup, derived_int_equals, list_int_equals, user_decimal_identity, clear_trivial, borrowed_list_no_drop, known_unused_bound);

fn graph(input: &Json, expect: &Json) {
    let edges = input.get("edges").unwrap().as_arr().unwrap();
    let decimal = input.get("decimal").unwrap().as_arr().unwrap();
    let mut declarations = Vec::new();
    for (i, targets) in edges.iter().enumerate() {
        let mut fields = Vec::new();
        if decimal[i].as_bool().unwrap() { fields.push("value: Decimal".to_string()); }
        for (j, target) in targets.as_arr().unwrap().iter().enumerate() { fields.push(format!("next{j}: List[Node{}]", target.as_i64().unwrap())); }
        declarations.push(format!("class Node{i} derive Equatable {{ {} }}", fields.join("\n")));
    }
    let probes = (0..edges.len()).map(|i| format!("func probe{i}(a: Node{i}, b: Node{i}) Bool => a == b")).collect::<Vec<_>>().join("\n");
    for order in input.get("orders").unwrap().as_arr().unwrap() {
        let source = order.as_arr().unwrap().iter().map(|i| declarations[i.as_i64().unwrap() as usize].as_str()).collect::<Vec<_>>().join("\n") + "\n" + &probes;
        let parsed = fortis_syntax::parse_module(&source).unwrap();
        let (records, summaries) = fortis_types::check::check_parsed_with(&parsed, "graph.ft", |t| t.summaries.clone());
        assert!(records.is_empty(), "{records:?}");
        for (i, wanted) in expect.as_arr().unwrap().iter().enumerate() { assert_eq!(summaries[&format!("function probe{i}")].has("alloc"), wanted.as_bool().unwrap(), "order {order:?}, node {i}"); }
    }
}
mod graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/intrinsic_transfer_graphs.json", graph; seed_849_0, seed_849_1, seed_849_2, seed_849_3, seed_849_4);
}
