use fortis_testkit::Json;

#[test]
fn failure_set_join_and_subset() {
    use fortis_types::types::FailureSet;
    fortis_testkit::forall(|rng| {
        std::array::from_fn::<_, 3, _>(|_| FailureSet {
            identities: (0..8).filter(|_| rng.between(0, 1) != 0).map(|i| format!("E{i}@sample")).collect(),
            open: rng.between(0, 1) != 0,
        })
    }, 200, Some(803), |[a, b, c]| {
        assert_eq!(a.join(a), *a);
        assert_eq!(a.join(b), b.join(a));
        assert_eq!(a.join(b).join(c), a.join(&b.join(c)));
        assert!(a.subset(&a.join(b)));
        assert_eq!(a.subset(b), b.open || !a.open && a.identities.is_subset(&b.identities));
    });
}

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
    if let Some(Json::Obj(rows)) = expect.get("failures") {
        for (label, want) in rows {
            let fs = &summaries[label].failures;
            let actual = Json::obj([("identities", Json::Arr(fs.identities.iter().map(Json::str).collect())), ("open", Json::Bool(fs.open))]);
            assert_eq!(&actual, want, "{label}");
        }
    }
    if let Some(Json::Obj(rows)) = expect.get("summaries") {
        for (label, effects) in rows {
            let actual: Vec<_> = summaries[label].effect_set().into_iter().collect();
            let wanted: Vec<_> = effects.as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
            assert_eq!(actual, wanted, "{label}");
        }
    }
}

fortis_testkit::case_tests!("effects/failure_sets.json", check;
constructor_expected_failure,
inferred_single,
inferred_empty,
written_exact,
written_superset,
written_missing,
written_non_error,
forward_chain,
mutual_recursion,
handled,
handler_replacement,
handler_propagation,
open_parameter,
open_bound_refused,
closed_exhaustive,
closed_missing,
open_match,
stored_outcome,
bounded_callback,
open_callback,
callback_bad_assignment,
generic_call,
bounded_interface,
interface_bad_implementation,
await_propagation,
fail_needs_failure,
interface_inferred_bad,
interface_inferred_good,
guarded_identity_not_cover,
closed_catchall_kept,
narrowed_is_binding,
handler_residual,
annotated_failure_retains_origin,
mutable_failure_open,
branch_failure_join,
branch_outcome_join,
bounded_lambda,
lambda_bad_bound,
contextual_fails_name,
qualified_nominal_match,
qualified_nominal_missing,
foreign_stays_open,
unwritten_module_stays_open,
annotate_preserves,
outcome_constructor_preserves,
outcome_map_preserves,
generic_identity_preserves,
annotate_spelling_not_identity,
outcome_return_without_origin_open,
mutable_callback_stays_open,
mutable_inferred_callback_accepts_other_failures,
aspect_observation_prepared,
aspect_unreachable_handler,
aspect_replaces_failures,
aspect_recovers_failures,
aspect_nontry_escape,
aspect_inner_handles_outer_before,
aspect_outer_handles_inner,
aspect_passes_failure_origin,
contract_forbids_failure_closes_set
);


fn graph(input: &Json, expect: &Json) {
    let header = (0..3).map(|i| format!("error E{i} {{ code: \"unit.e{i}\"\n}}" )).collect::<Vec<_>>().join("\n");
    let edges = input.get("edges").unwrap().as_arr().unwrap();
    let direct = input.get("direct").unwrap().as_arr().unwrap();
    let expected = expect.as_arr().unwrap();
    let declarations: Vec<_> = (0..3).map(|i| {
        let mut body: Vec<_> = direct[i].as_arr().unwrap().iter().map(|e| format!("if stop {{ fail E{}() }}", e.as_i64().unwrap())).collect();
        body.extend(edges[i].as_arr().unwrap().iter().map(|j| format!("discard node{}(stop) or fail", j.as_i64().unwrap())));
        format!("try func node{i}(stop: Bool) Int {{\n{}\nreturn 0\n}}", body.join("\n"))
    }).collect();
    for order in [[0,1,2], [0,2,1], [1,0,2], [1,2,0], [2,0,1], [2,1,0]] {
        let source = format!("{header}\n{}", order.iter().map(|i| declarations[*i].as_str()).collect::<Vec<_>>().join("\n"));
        let parsed = fortis_syntax::parse_module(&source).unwrap();
        let (records, summaries) = fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| t.summaries.clone());
        assert!(records.is_empty(), "{records:?}");
        for i in 0..3 {
            let want: std::collections::BTreeSet<_> = expected[i].as_arr().unwrap().iter().map(|j| format!("E{}@<single>/main", j.as_i64().unwrap())).collect();
            assert_eq!(summaries[&format!("function node{i}")].failures.identities, want);
            assert!(!summaries[&format!("function node{i}")].failures.open);
        }
    }
    let source = format!("{header}\n{}", declarations.join("\n"));
    for mask in 1..8 {
        let bound = (0..3).filter(|i| mask & (1 << i) != 0).map(|i| format!("E{i}")).collect::<Vec<_>>().join(", ");
        let written = format!("{source}\ntry func bounded(stop: Bool) Int fails {bound} => node0(stop) or fail");
        let parsed = fortis_syntax::parse_module(&written).unwrap();
        let records = fortis_types::check::check_parsed(&parsed, "effects.ft");
        let good = expected[0].as_arr().unwrap().iter().all(|j| mask & (1 << j.as_i64().unwrap()) != 0);
        let codes: std::collections::BTreeSet<_> = records.iter().map(|r| r.code.as_str()).collect();
        assert_eq!(codes, if good { std::collections::BTreeSet::new() } else { ["E-EFF-060"].into_iter().collect() }, "{records:?}");
    }
}
mod graphs {
    use super::*;
    fortis_testkit::case_tests!("effects/failure_graphs.json", graph; seed_1, seed_3, seed_5, seed_7, seed_13);
}
#[test]
fn failure_chain_uses_existing_worklist() {
    let mut source = "error A { code: \"unit.a\"\n}\n".to_string();
    for i in 0..80 {
        let body = if i < 79 { format!("return node{}() or fail", i + 1) } else { "fail A()".into() };
        source.push_str(&format!("try func node{i}() Int {{ {body} }}\n"));
    }
    let p = fortis_syntax::parse_module(&source).unwrap();
    let (records, (summary, count)) = fortis_types::check::check_parsed_with(&p, "effects.ft", |t| (t.summaries["function node0"].failures.clone(), t.summary_evaluations.values().sum::<usize>()));
    assert!(records.is_empty(), "{records:?}");
    assert_eq!(summary.identities, ["A@<single>/main".into()].into_iter().collect());
    assert!(count <= 160, "{count}");
}
