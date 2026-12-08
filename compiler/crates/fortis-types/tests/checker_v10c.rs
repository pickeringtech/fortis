//! Shared case tables of v1.0 stream C: returned closures' summaries (LR 11.3; D-1509), observation frames at each
//! exit (LR 13; D-1447, D-1448, D-1449, D-1823) and type parameters named in a lambda (LR 8.2; D-1438).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

mod returned_closures {
    use super::check;
    fortis_testkit::case_tests!("effects/returned_closure_summary.json", check; factory_nested_callback, factory_wrapped_callback, generic_factory, method_factory, factory_through_two_calls, fn_mut_factory, factories_in_branches, parenthesised_factory, generic_pick_of_literals, named_callback_control, literal_keeps_its_summary);
}

mod observation_frames {
    use super::check;
    fortis_testkit::case_tests!("effects/observation_frames.json", check; returned_match, returned_if, bound_match, returned_match_missing_arm, returned_match_early_give, returned_if_missing_branch, bound_match_early_give, bound_if_one_branch, handler_return_after_body_capture, handler_return_capture_after_fail, handler_return_before_hook_fails, handler_return_after_hook_fails, handler_fails_again, defer_capture_at_return, defer_capture_at_fail, defer_capture_in_inner_block, defer_capture_on_some_paths, defer_capture_twice);
}

mod lambda_type_params {
    use super::check;
    fortis_testkit::case_tests!("names/lambda_type_params.json", check; lambda_parameter_names_type_parameter, nested_lambdas_and_type_arguments, lambda_parameter_names_undeclared_type);
}

mod lambda_value_summaries {
    use fortis_testkit::Json;
    // D-1581: a lambda value's summary carries its body's effects, not the facts of what the body returns (X-1257).
    fn summaries(input: &Json, expect: &Json) {
        let source = input.get("source").unwrap().as_str().unwrap();
        let parsed = fortis_syntax::parse_module(source).unwrap();
        let (_, text) = fortis_types::check::check_parsed_with(&parsed, "mopup.ft", |ty| fortis_types::effects::summaries_text(&ty.summaries));
        assert_eq!(text, expect.as_str().unwrap());
    }
    fortis_testkit::case_tests!("effects/lambda_value_summaries.json", summaries; lambda_result_allocates, lambda_returns_lambda, returned_nested_checkpoint);
}
