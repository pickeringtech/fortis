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
        if let Some(bound) = input.get("evaluation_bound") {
            let count: usize = typer.summary_evaluations.values().sum();
            assert!(count <= bound.as_i64().unwrap() as usize, "{count} evaluations");
        }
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

fortis_testkit::case_tests!("effects/mixin_worklist.json", check; forward, reverse, unclaimed, pure_helpers, same_spelled_helper, recursive_home_application);

fn check_graph(input: &Json, expect: &Json) {
    use std::collections::BTreeMap;
    let edges = input.get("edges").unwrap().as_arr().unwrap();
    let alloc = input.get("alloc").unwrap().as_arr().unwrap();
    let helpers: Vec<_> = edges.iter().enumerate().map(|(i, edges)| {
        let mut body = if alloc[i].as_bool() == Some(true) { "discard String.from(\"x\")\n".to_string() } else { String::new() };
        for edge in edges.as_arr().unwrap() { body.push_str(&format!("node{}()\n", edge.as_i64().unwrap())); }
        format!("func node{i}() {{\n{body}}}")
    }).collect();
    let methods = (0..helpers.len()).map(|i| format!("export func run{i}(self) {{ node{i}() }}")).collect::<Vec<_>>().join("\n");
    for a in 0..4 { for b in 0..4 { for c in 0..4 { for d in 0..4 {
        let order = [a, b, c, d];
        if order.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != 4 { continue; }
        let module = format!("{}\nexport mixin Worker {{\n{methods}\n}}", order.map(|i| helpers[i].clone()).join("\n"));
        let data = Json::Obj(BTreeMap::from([
            ("source".into(), Json::str("import helpers { Worker }\nclass Item with Worker {}\n")),
            ("modules".into(), Json::Obj(BTreeMap::from([("helpers".into(), Json::str(&module))]))),
            ("evaluation_bound".into(), Json::Int(24)),
        ]));
        let summaries = expect.as_arr().unwrap().iter().enumerate().map(|(i, row)| (format!("method Item.run{i}"),
            Json::Arr(if row.get("alloc").unwrap().as_bool() == Some(true) { vec![Json::str("alloc")] } else { vec![] }))).collect();
        check(&data, &Json::Obj(BTreeMap::from([("codes".into(), Json::Arr(vec![])), ("summaries".into(), Json::Obj(summaries))])));
    }}}}
}
mod graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/graphs.json", check_graph; seed_1, seed_2, seed_3, seed_5, seed_8, seed_13);
}
