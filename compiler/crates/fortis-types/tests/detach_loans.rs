//! D-1572/D-1591, D-1593 to D-1595, D-1598, D-1840: async receivers and arguments retain loans through launch and detach.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, ()) = fortis_types::check::check_parsed_with(&parsed, "detach.ft", |_| ());
    let actual: Vec<_> = records.iter().map(|r| r.to_json()).collect();
    assert_eq!(actual, *expect.get("records").unwrap().as_arr().unwrap());
}

fortis_testkit::case_tests!("effects/detach_loans.json", check;
    bound, job, pattern, chained, closure, generic, owned, owned_job,
    arg_bound, arg_method, arg_generic, arg_second, arg_third, arg_labelled, arg_pattern, arg_record, arg_tuple, arg_parameter, arg_job, arg_move, arg_copy, arg_value, arg_capability,
    arg_tuple_job, arg_record_job, arg_pattern_job, arg_parameter_job,
    arg_pattern_tuple, arg_pattern_tuple_job, arg_pattern_record, arg_pattern_record_job,
    k4_elem_receiver, k4_elem_arg, k4_elem_param, k4_elem_loan, k4_elem_nested,
    k4_move_tuple, k4_move_record, k4_move_loan, k4_chain, k4_chain_job, k4_chain_generic,
    k4_present, k4_present_bound, k4_owned_self_loan, k4_owned_self_move_loan,
    k4_copy_tuple, k4_present_owned, k4_owned_self_copy_awaited, k4_elem_cooperative,
);
