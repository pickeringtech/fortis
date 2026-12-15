//! LR 6.11 and 12.7: a generic class, enum or newtype is copyable and shareable at its type arguments (X-1381,
//! D-2556). The shared table runs on both checkers (tests/python/typing_rules/test_copyability.py).
use fortis_testkit::Json;
use fortis_types::decls::named_of_decl;
use fortis_types::types::named;

fn codes(source: &str) -> Vec<String> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<String> = records.iter().map(|r| r.code.clone()).collect();
    actual.sort();
    actual.dedup();
    actual
}

fn check(input: &Json, expect: &Json) {
    let actual = codes(input.get("source").unwrap().as_str().unwrap());
    let mut wanted: Vec<String> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    wanted.sort();
    assert_eq!(actual, wanted);
}

fortis_testkit::case_tests!("types/copyability.json", check;
    capture_copy_atomic,
    capture_copy_shared,
    capture_share_guard,
    share_guard_other_name,
    share_at_arguments,
    box_int,
    box_atomic,
    nested_instantiation,
    plain_class_generic_field,
    generic_enum,
    generic_enum_not_copyable,
    deque_string,
    deque_shared,
    sorted_set_int,
    bound_any_name,
    unbound_parameter,
    linear_argument,
    linear_parameter_at_int,
    filter_at_instantiation,
    filled_at_instantiation,
    self_holding_enum,
    self_holding_generic_enum,
    d3113_shared_kit_handles_copy,
    d3113_single_owner_file,
    d3113_single_owner_running_server,
    d3113_single_owner_test_issuer,
    d3113_authenticator_holds_a_closure,
    d3113_program_class_named_file,
    d3115_secret_of_a_resource,
    d3115_secret_of_text,
    d3115_secret_of_a_parameter_unbounded,
    d3115_secret_of_a_copyable_parameter,
);

/// A type that holds itself at an ever larger argument is judged to the instantiation budget (6.10) and is then
/// neither copyable nor shareable: the judgement ends. A deep instantiation within the budget is judged at its
/// arguments. The reference checker's twin is test_copyability.py's `InstantiationBudget`.
/// `name` applied, `depth` times over, to a core type `inner` (`Box[Box[Int]]` for depth 2), judged in the module
/// `source` declares, whose own type `name` is.
fn judged(source: &str, name: &str, depth: usize, inner: &str) -> (bool, bool) {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed_with(&parsed, "budget.ft", |ty| {
        let d = ty.dc.table.get(name).expect("the source declares the type").clone();
        let t = (0..depth).fold(named(inner), |t, _| named_of_decl(&d, vec![t]));
        (ty.dc.is_copyable(&t), ty.dc.is_shareable(&t))
    })
    .1
}

#[test]
fn a_type_that_holds_itself_at_a_larger_argument_ends_not_copyable() {
    let chain = "enum Chain[T] {\n  End\n  Link(value: T, next: Chain[List[T]])\n}\n";
    assert_eq!(judged(chain, "Chain", 1, "Int"), (false, false));
}

#[test]
fn a_deep_instantiation_within_the_budget_is_judged() {
    let boxed = "class Box[T] {\n  export value: T\n}\n";
    assert_eq!(judged(boxed, "Box", 4, "Int"), (true, true));
    assert_eq!(judged(boxed, "Box", 4, "AtomicInt"), (false, true));
}
