//! Shared runtime regressions: type facts reach MIR and survive VM execution.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
    if let Some(want) = input.get("reports") {
        let messages = observed.reports.iter().filter_map(|r| r.iter().find(|(k, _)| k == "message").map(|(_, v)| v.as_str())).collect::<Vec<_>>();
        assert_eq!(Json::strs(messages), *want);
    }
}

fortis_testkit::case_tests!("runtime/backends_b2.json", check;
    nested_true_true,
    nested_false_true,
    nested_true_false,
    nested_false_false,
    expression,
    explicit,
    lambda,
    generic,
    match_layers,
    nested_read_temporary
);

#[test]
fn success_layers_preserve_inner_failure() {
    use fortis_vm::value::{shared, FailureVal, Value};
    fortis_testkit::forall(|rng| rng.between(1, 64), 200, Some(793), |depth| {
        let mut value = Value::Failure(shared(FailureVal { identity: "b2.Bad".into(), code: "b2.bad".into(), payload: vec![], origin: "".into(), module: "".into(), line: 0, message: "".into(), cause: None, annotations: vec![] }));
        for _ in 0..*depth { value = value.success(); }
        for _ in 0..*depth {
            assert!(matches!(value, Value::Success(_)));
            assert!(!value.is_failure());
            value = value.outcome_value();
        }
        assert!(value.is_failure());
    });
}

#[test]
fn collect_consumes_one_success_layer_and_preserves_outer_failure() {
    use fortis_vm::{intrinsics, machine::Vm, value::{shared, FailureVal, Value}};
    let program = fixture::build("func main() {}");
    let mut vm = Vm::new(&program, "unit.ft");
    let failure = Value::Failure(shared(FailureVal { identity: "b2.Bad".into(), code: "b2.bad".into(), payload: vec![], origin: "".into(), module: "".into(), line: 0, message: "".into(), cause: None, annotations: vec![] }));
    let result = intrinsics::call(&mut vm, "Outcome.collect", vec![Value::list(vec![failure.clone().success()])]).unwrap();
    let Value::List(items) = result else { panic!("outer collection must succeed"); };
    assert!(items.borrow()[0].is_failure());
    let result = intrinsics::call(&mut vm, "Outcome.collect", vec![Value::list(vec![failure.clone().success(), failure])]).unwrap();
    assert!(result.is_failure());
}
