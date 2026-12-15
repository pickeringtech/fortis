use std::collections::BTreeSet;
use fortis_testkit::Json;
use fortis_types::effect_worklist::Worklist;

fn graph(input: &Json, expect: &Json) {
    let edges: Vec<Vec<usize>> = input.get("edges").unwrap().as_arr().unwrap().iter()
        .map(|r| r.as_arr().unwrap().iter().map(|v| v.as_i64().unwrap() as usize).collect()).collect();
    let seeds: BTreeSet<_> = input.get("seeds").unwrap().as_arr().unwrap().iter().map(|v| v.as_i64().unwrap() as usize).collect();
    let mut expected: Vec<BTreeSet<usize>> = (0..edges.len()).map(|i| if seeds.contains(&i) { BTreeSet::from([i]) } else { BTreeSet::new() }).collect();
    loop {
        let before = expected.clone();
        for (i, targets) in edges.iter().enumerate() {
            for &j in targets { let value = expected[j].clone(); expected[i].extend(value); }
        }
        if before == expected { break; }
    }
    for order in [(0..edges.len()).collect::<Vec<_>>(), (0..edges.len()).rev().collect()] {
        let mut solver = Worklist::default();
        for _ in &order { solver.add(); }
        let mut actual = vec![BTreeSet::new(); edges.len()];
        while let Some(job) = solver.next() {
            let i = order[job];
            solver.begin(job);
            let mut out = if seeds.contains(&i) { BTreeSet::from([i]) } else { BTreeSet::new() };
            for &j in &edges[i] { solver.read(j); out.extend(actual[j].clone()); }
            solver.publish(i, out != actual[i]);
            actual[i] = out;
            solver.finish();
        }
        assert_eq!(actual, expected);
        assert!(solver.evaluations.iter().sum::<usize>() <= expect.get("bound").unwrap().as_i64().unwrap() as usize, "{:?}", solver.evaluations);
        for (i, targets) in edges.iter().enumerate() {
            if targets.is_empty() { assert_eq!(solver.evaluations[order.iter().position(|j| *j == i).unwrap()], 1); }
        }
    }
}

fortis_testkit::case_tests!("effects/worklist.json", graph; long_chain, cycle_with_tail, disconnected, seed_757);

#[test]
fn new_dependency_after_discovery_is_scheduled() {
    let mut w = Worklist::default();
    let (a, b) = (w.add(), w.add());
    assert_eq!(w.next(), Some(a));
    w.begin(a); w.read("b"); w.publish("a", false); w.finish();
    assert_eq!(w.next(), Some(b));
    w.begin(b); w.publish("b", true); w.finish();
    assert_eq!(w.next(), Some(a));
    w.begin(a); w.read("b"); w.read("c"); w.publish("a", true); w.finish();
    let c = w.add();
    assert_eq!(w.next(), Some(c));
    w.begin(c); w.publish("c", true); w.finish();
    assert_eq!(w.next(), Some(a));
    w.begin(a); w.read("b"); w.read("c"); w.publish("a", true); w.finish();
    assert_eq!(w.next(), None);
}

#[test]
fn long_chain_checks_only_changed_callers() {
    let source = (0..80).map(|i| format!("func node{i}() Void {{ {} }}", if i < 79 { format!("node{}()", i+1) } else { "discard String.from(\"x\")".into() })).collect::<Vec<_>>().join("\n");
    let parsed = fortis_syntax::parse_module(&source).unwrap();
    let (records, (summaries, evaluations)) = fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| (t.summaries.clone(), t.summary_evaluations.clone()));
    assert!(records.is_empty(), "{records:?}");
    assert!(evaluations.values().sum::<usize>() <= 159, "{evaluations:?}");
    for i in 0..80 { assert!(summaries[&format!("function node{i}")].effect_set().contains("alloc")); }
}

#[test]
fn metadata_is_loaded_once_per_process() {
    assert!(std::ptr::eq(fortis_types::effects::parametric_data(), fortis_types::effects::parametric_data()));
}

#[test]
fn ledger_summary_work_is_bounded() {
    let root = fortis_names::library::repo_root();
    let mut ps = fortis_names::resolve::PackageSet::load(&root.join("examples/apps/ledger"), &root.join("examples/apps")).unwrap();
    assert!(ps.run().is_empty());
    let (records, counts) = fortis_types::check::check_package_set_typed(&ps, |t, _tree, _, _| {
        (t.summary_evaluations.values().sum::<usize>(), t.summary_evaluations.len())
    });
    assert!(records.is_empty(), "{records:?}");
    // Imported cancellation bodies are included in the scheduled declaration count.
    // 14 modules under src/ (errors.ft holds the package's errors, X-1401) and 3 test-only modules under tests/
    // (fixtures, books, reports)
    assert_eq!(counts.len(), 17);
    for (module, (evaluations, units)) in counts {
        assert!(evaluations <= 2 * units, "{module}: {evaluations} evaluations for {units} declarations");
    }
}
