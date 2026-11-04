#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}
fortis_testkit::case_tests!("runtime/optional_layers.json", check;
    absent,
    inner_absent,
    inner_present,
    assignment,
    binding,
    argument,
    return_value,
    field,
    list_element,
    generic_first,
    generic_wrap,
    map_get,
    coalesce,
    if_layers,
    if_inner,
    equality_print,
    grouped_injection,
    branch_injection,
    field_narrow,
    copy_narrow,
    optional_map,
    cursor,
    pop,
    map_remove,
    three_layers,
    guard_layers,
    joined_layers,
    text_layers,
    map_keys,
    lazy_inner,
    optional_field,
    cross_depth_equality,
    generic_equality,
    inferred_generic_join,
    outcome_layers,
    consuming_cursor,
    optional_outcome,
    list_lookup_layers,
    named_optional_null,
    optional_or_fail,
    null_context_binding_2,
    null_context_argument_2,
    null_context_return_2,
    null_context_field_2,
    null_context_list_2,
    null_context_wrap_2,
    null_context_first_2,
    null_context_fallback_2,
    null_context_match_2,
    null_context_binding_3,
    null_context_argument_3,
    null_context_return_3,
    null_context_field_3,
    null_context_list_3,
    null_context_wrap_3,
    null_context_first_3,
    null_context_fallback_3,
    null_context_match_3,
    null_context_binding_4,
    null_context_argument_4,
    null_context_return_4,
    null_context_field_4,
    null_context_list_4,
    null_context_wrap_4,
    null_context_first_4,
    null_context_fallback_4,
    null_context_match_4,
    map_null_depth_1,
    map_null_depth_2,
    map_null_depth_3,
    map_null_depth_3_same
);
#[test]
fn absence_layers_round_trip() {
    use fortis_vm::value::{Value, display};
    fortis_testkit::forall(|rng| rng.between(1, 64), 200, Some(800), |depth| {
        let mut value = Value::Null;
        for _ in 0..*depth { value = value.present(); }
        for _ in 0..*depth {
            assert!(matches!(value, Value::Present(_)));
            assert_eq!(display(&value), "null");
            value = value.optional_value();
        }
        assert!(matches!(value, Value::Null));
    });
}

#[test]
fn collection_presence_distinguishes_absent_elements() {
    use fortis_vm::{intrinsics, machine::Vm, value::{shared, OrderedMap, Value}};
    let program = fixture::build("func main() {}");
    let mut vm = Vm::new(&program, "unit.ft");
    let xs = Value::list(vec![Value::Null]);
    let present = intrinsics::call(&mut vm, "List.get", vec![xs.clone(), Value::Int(0)]).unwrap();
    assert!(matches!(present, Value::Present(_)));
    let absent = intrinsics::call(&mut vm, "List.get", vec![xs.clone(), Value::Int(1)]).unwrap();
    assert!(matches!(absent, Value::Null));
    let present = intrinsics::call(&mut vm, "List.pop", vec![xs]).unwrap();
    assert!(matches!(present, Value::Present(_)));
    let map = Value::Map(shared(OrderedMap::default()));
    intrinsics::call(&mut vm, "Map.set", vec![map.clone(), Value::Int(1), Value::Null]).unwrap();
    for name in ["Map.get", "Map.remove"] {
        let present = intrinsics::call(&mut vm, name, vec![map.clone(), Value::Int(1)]).unwrap();
        assert!(matches!(present, Value::Present(_)));
        let absent = intrinsics::call(&mut vm, name, vec![map.clone(), Value::Int(2)]).unwrap();
        assert!(matches!(absent, Value::Null));
    }
}

#[test]
fn equality_and_hash_preserve_absence_depth() {
    use fortis_vm::{machine::Vm, value::{freeze, Value}};
    let program = fixture::build("func main() {}");
    fortis_testkit::forall(|rng| (rng.between(0, 32), rng.between(0, 32)), 200, Some(800), |(a, b)| {
        let mut vm = Vm::new(&program, "unit.ft");
        let mut x = Value::Null;
        let mut y = Value::Null;
        for _ in 0..*a { x = x.present(); }
        for _ in 0..*b { y = y.present(); }
        assert_eq!(vm.equal(&x, &y).unwrap(), a == b);
        assert_eq!(freeze(&x).unwrap() == freeze(&y).unwrap(), a == b);
    });
}
