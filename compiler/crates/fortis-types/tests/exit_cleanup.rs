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

fortis_testkit::case_tests!("effects/exit_cleanup.json", check;
    expression_body_move,
    every_return_moves,
    local_then_returned,
    constructor_field,
    present_optional,
    null_exit_owns,
    end_of_body_owns,
    call_before_move,
    checkpoint_before_move,
    call_in_same_statement,
    fail_exit_owns,
    or_fail_unwind,
    break_exit_owns,
    continue_exit_owns,
    assignment_overwrites,
    pattern_binding,
    match_binding,
    discarded_temporary,
    lambda_capture,
    interpolation_runs_code,
    trivial_local_at_return,
    cleanup_at_return_unwinds,
    cleanup_at_inner_block_end,
    fresh_let_tuple,
    fresh_let_call,
    fresh_let_constructor,
    fresh_match_tuple,
    fresh_match_optional,
    fresh_match_enum,
    fresh_for_iterable,
    fresh_field_at_unwind,
    fresh_argument_at_unwind,
    fresh_item_at_unwind,
    fresh_unwind_before_value,
    fresh_parts_without_cleanup,
    fresh_record_field_at_unwind,
    fresh_record_generic_at_unwind,
    fresh_record_without_exit,
    fresh_argument_at_return,
    fresh_argument_at_break,
    fresh_argument_at_continue,
    fresh_argument_inner_loop_break,
    fresh_match_field,
    fresh_for_field,
    fresh_field_read,
    fresh_field_compare,
    fresh_editable_receiver,
    fresh_null_compare,
    fresh_not_equal,
    fresh_field_argument,
    place_field_read,
    fresh_field_moved_out,
    place_element_receiver,
    inflight_outcome_at_or_fail,
    inflight_outcome_tuple_at_or_fail,
    inflight_outcome_at_return,
    inflight_outcome_handed_on,
);
