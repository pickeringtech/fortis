//! R5, X-822: an owned binding's cleanup is charged only at the exits, unwinds and code-running statements it may
//! still be owned at; every other exit and unwind kind stays charged.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, _summaries) = if let Some(Json::Obj(modules)) = input.get("modules") {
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
    let actual: Vec<_> = records.iter().map(|r| r.to_json()).collect();
    assert_eq!(actual, *expect.get("records").unwrap().as_arr().unwrap());
}

fortis_testkit::case_tests!("effects/deferred_cancellation.json", check;
    defer_future,
    defer_future_helper,
    defer_outcome,
    defer_outcome_helper,
    defer_linear,
    defer_linear_helper,
    defer_tx,
    defer_tx_helper,
    before_future,
    before_future_helper,
    before_outcome,
    before_outcome_helper,
    before_linear,
    before_linear_helper,
    before_tx,
    before_tx_helper,
    after_future,
    after_future_helper,
    after_outcome,
    after_outcome_helper,
    after_linear,
    after_linear_helper,
    after_tx,
    after_tx_helper,
    defer_consumed_before_exit,
    defer_nested_live_outer,
    defer_later_outer_obligation,
    defer_give,
    defer_fallthrough,
    defer_non_cancelling,
    defer_cold_call,
    after_non_cancelling,
    before_non_cancelling,
    defer_break,
    defer_continue
);
