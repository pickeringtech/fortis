//! LR 6.7, 6.9 (X-1173, X-1174): the VM's `OrderedMap` against the shared operation sequences, a seeded sequence
//! of operations against a sorted model, equality by `compare`, and `VariantMap.get`.
use fortis_mir::model::Program;
use fortis_testkit::Json;
use fortis_vm::{
    intrinsics,
    machine::Vm,
    sync::Rc,
    value::{shared, EnumVal, RecordVal, Value},
};

fn normal(v: &Value) -> Json {
    match v {
        Value::Void | Value::Null => Json::Null,
        Value::Int(n) => Json::Int(*n as i64),
        Value::Bool(b) => Json::Bool(*b),
        Value::Present(x) => normal(x),
        Value::Map(m) => Json::Arr(m.borrow().entries.iter().map(|(k, v)| Json::Arr(vec![normal(k), normal(v)])).collect()),
        _ => panic!("unexpected value {v:?}"),
    }
}

fn int(j: &Json) -> Value {
    Value::Int(j.as_i64().unwrap() as i128)
}

fn check(d: &Json, expect: &Json) {
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let recv = intrinsics::call(&mut vm, "OrderedMap.default", vec![]).unwrap();
    for row in d.get("initial").unwrap().as_arr().unwrap() {
        let p = row.as_arr().unwrap();
        intrinsics::call(&mut vm, "OrderedMap.set", vec![recv.clone(), int(&p[0]), int(&p[1])]).unwrap();
    }
    let mut results = vec![];
    for op in d.get("ops").unwrap().as_arr().unwrap() {
        let a = op.as_arr().unwrap();
        let mut vals = vec![recv.clone()];
        vals.extend(a[1..].iter().map(int));
        let got = intrinsics::call(&mut vm, &format!("OrderedMap.{}", a[0].as_str().unwrap()), vals).unwrap();
        results.push(normal(&got));
    }
    assert_eq!(&Json::obj([("results", Json::Arr(results)), ("items", normal(&recv))]), expect);
}

fortis_testkit::case_tests!("collections/ordered_maps.json", check;
    lr6_7_ordered_empty_key_m2,
    lr6_7_ordered_empty_key_0,
    lr6_7_ordered_empty_key_1,
    lr6_7_ordered_empty_key_5,
    lr6_7_ordered_empty_key_8,
    lr6_7_ordered_empty_inserts_in_key_order,
    lr6_7_ordered_one_key_m2,
    lr6_7_ordered_one_key_0,
    lr6_7_ordered_one_key_1,
    lr6_7_ordered_one_key_5,
    lr6_7_ordered_one_key_8,
    lr6_7_ordered_one_inserts_in_key_order,
    lr6_7_ordered_descending_key_m2,
    lr6_7_ordered_descending_key_0,
    lr6_7_ordered_descending_key_1,
    lr6_7_ordered_descending_key_5,
    lr6_7_ordered_descending_key_8,
    lr6_7_ordered_descending_inserts_in_key_order,
    lr6_7_ordered_shuffled_key_m2,
    lr6_7_ordered_shuffled_key_0,
    lr6_7_ordered_shuffled_key_1,
    lr6_7_ordered_shuffled_key_5,
    lr6_7_ordered_shuffled_key_8,
    lr6_7_ordered_shuffled_inserts_in_key_order,
    lr6_7_ordered_replaced_key_m2,
    lr6_7_ordered_replaced_key_0,
    lr6_7_ordered_replaced_key_1,
    lr6_7_ordered_replaced_key_5,
    lr6_7_ordered_replaced_key_8,
    lr6_7_ordered_replaced_inserts_in_key_order
);

#[test]
fn lr6_7_operations_keep_a_sorted_model() {
    fortis_testkit::forall(
        |rng| (0..rng.between(0, 40)).map(|_| (rng.between(0, 1) == 0, rng.between(-6, 6), rng.between(0, 99))).collect::<Vec<_>>(),
        200,
        None,
        |steps| {
            let prog = Program::default();
            let mut vm = Vm::new(&prog, "unit");
            let m = intrinsics::call(&mut vm, "OrderedMap.default", vec![]).unwrap();
            let mut model = std::collections::BTreeMap::new();
            for (set, k, v) in steps {
                if *set {
                    intrinsics::call(&mut vm, "OrderedMap.set", vec![m.clone(), Value::Int(*k as i128), Value::Int(*v as i128)]).unwrap();
                    model.insert(*k as i64, *v as i64);
                } else {
                    let got = intrinsics::call(&mut vm, "OrderedMap.remove", vec![m.clone(), Value::Int(*k as i128)]).unwrap();
                    assert_eq!(normal(&got), model.remove(&(*k as i64)).map(Json::Int).unwrap_or(Json::Null));
                }
                let want = Json::Arr(model.iter().map(|(k, v)| Json::Arr(vec![Json::Int(*k), Json::Int(*v)])).collect());
                assert_eq!(normal(&m), want);
            }
        },
    );
}

#[test]
fn lr6_7_equality_finds_keys_by_compare() {
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let a = intrinsics::call(&mut vm, "OrderedMap.default", vec![]).unwrap();
    let b = intrinsics::call(&mut vm, "OrderedMap.default", vec![]).unwrap();
    for k in [3, 1, 2] {
        intrinsics::call(&mut vm, "OrderedMap.set", vec![a.clone(), Value::str(&format!("k{k}")), Value::Int(k)]).unwrap();
    }
    for k in [1, 2, 3] {
        intrinsics::call(&mut vm, "OrderedMap.set", vec![b.clone(), Value::str(&format!("k{k}")), Value::Int(k)]).unwrap();
    }
    assert!(vm.equal(&a, &b).unwrap());
    intrinsics::call(&mut vm, "OrderedMap.set", vec![b.clone(), Value::str("k2"), Value::Int(0)]).unwrap();
    assert!(!vm.equal(&a, &b).unwrap());
    // a view key finds a text key
    let got = intrinsics::call(&mut vm, "OrderedMap.containsKey", vec![a.clone(), Value::str("k1")]).unwrap();
    assert!(matches!(got, Value::Bool(true)));
}

#[test]
fn lr6_9_variant_map_get_reads_by_variant_name() {
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let map = Value::Record(shared(RecordVal::new(vec![(Rc::from("Found"), Value::Int(200)), (Rc::from("NotFound"), Value::Int(404))], Default::default())));
    let variant = |name: &str| Value::Enum(Rc::new(EnumVal { ty: Rc::from("Lookup"), variant: Rc::from(name), fields: vec![] }));
    let got = intrinsics::call(&mut vm, "VariantMap.get", vec![map.clone(), variant("NotFound")]).unwrap();
    assert!(matches!(got, Value::Int(404)));
    let got = intrinsics::call(&mut vm, "VariantMap.get", vec![map.clone(), variant("Found")]).unwrap();
    assert!(matches!(got, Value::Int(200)));
    assert!(intrinsics::call(&mut vm, "VariantMap.get", vec![map, variant("Gone")]).is_err());
}
