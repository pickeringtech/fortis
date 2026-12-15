//! LR 6.4: call an intrinsic directly, with no program, checker or executor.
use fortis_mir::model::Program;
use fortis_testkit::Json;
use fortis_vm::{intrinsics, machine::Vm, value::Value};
fn normal(v: Value) -> Json {
    match v {
        Value::Int(n) => Json::Int(n as i64),
        Value::Str(s) => Json::str(&*s),
        Value::Failure(f) => {
            let f = f.borrow();
            Json::obj([
                ("code", Json::str(&*f.code)),
                (
                    "payload",
                    Json::obj(f.payload.iter().map(|(k, v)| (&**k, normal(v.clone())))),
                ),
            ])
        }
        _ => panic!("unexpected value"),
    }
}
fn check(d: &Json, expect: &Json) {
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let args = ["a", "b"]
        .iter()
        .map(|k| Value::Int(d.get(k).unwrap().as_i64().unwrap() as i128))
        .collect();
    let name = format!("Int.{}", d.get("op").unwrap().as_str().unwrap());
    let actual = intrinsics::call(&mut vm, &name, args).unwrap();
    assert_eq!(&normal(actual), expect);
}
#[test]
fn lr6_4_wrapping_add_sub_inverse() {
    fortis_testkit::forall(
        |r| (r.between(i64::MIN, i64::MAX), r.between(-100, 100)),
        200,
        None,
        |&(a, b)| {
            let prog = Program::default();
            let mut vm = Vm::new(&prog, "unit");
            let sum = intrinsics::call(
                &mut vm,
                "Int.wrappingAdd",
                vec![Value::Int(a as i128), Value::Int(b as i128)],
            )
            .unwrap();
            let back =
                intrinsics::call(&mut vm, "Int.wrappingSub", vec![sum, Value::Int(b as i128)])
                    .unwrap();
            assert_eq!(back.as_int(), Some(a as i128));
        },
    );
}

fortis_testkit::case_tests!("runtime/integers.json", check;
    lr6_4_add_0,
    lr6_4_add_1,
    lr6_4_add_2,
    lr6_4_add_3,
    lr6_4_add_4,
    lr6_4_add_5,
    lr6_4_add_6,
    lr6_4_add_7,
    lr6_4_sub_0,
    lr6_4_sub_1,
    lr6_4_sub_2,
    lr6_4_sub_3,
    lr6_4_sub_4,
    lr6_4_sub_5,
    lr6_4_sub_6,
    lr6_4_sub_7,
    lr6_4_mul_0,
    lr6_4_mul_1,
    lr6_4_mul_2,
    lr6_4_mul_3,
    lr6_4_mul_4,
    lr6_4_mul_5,
    lr6_4_mul_6,
    lr6_4_mul_7,
    lr6_4_div_pp,
    lr6_4_div_np,
    lr6_4_div_pn,
    lr6_4_div_nn,
    lr6_4_div_zero,
    lr6_4_div_zero_divisor,
    lr6_4_div_min_neg_one,
    lr6_4_div_large,
    lr6_4_rem_pp,
    lr6_4_rem_np,
    lr6_4_rem_pn,
    lr6_4_rem_nn,
    lr6_4_rem_zero,
    lr6_4_rem_zero_divisor,
    lr6_4_rem_min_neg_one,
    lr6_4_rem_large,
    lr6_4_shift_zero,
    lr6_4_shift_sign,
    lr6_4_shift_overflow,
    lr6_4_shift_negative,
    lr6_4_shift_width,
    lr6_4_shift_zero_large,
    reading_shift_right_negative,
    reading_shift_right_zero,
    reading_shift_right_last,
    reading_shift_right_negative_bits,
    reading_shift_right_large_bits
);

/// LR 6.4 (X-1377): every family operation of `Int` and each sized integer type on the shared table, whose
/// expectations conformance/tools/integer_families.py computes with Python's unbounded integers. Every row runs in
/// this one test: the table is generated, and its rows are not named one by one.
#[test]
fn x1377_integer_families_equal_unbounded_integers() {
    fn shown(v: Value) -> String {
        match v {
            Value::Int(n) => n.to_string(),
            Value::Failure(f) => {
                let f = f.borrow();
                let mut parts = vec![f.code.to_string()];
                let mut payload: Vec<_> = f.payload.iter().map(|(k, v)| format!("{k}={}", v.as_int().map_or_else(|| v.as_str().map(|s| s.to_string()).unwrap_or_default(), |n| n.to_string()))).collect();
                payload.sort();
                parts.extend(payload);
                parts.join(" ")
            }
            other => panic!("unexpected value {}", other.type_name()),
        }
    }
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let rows = fortis_testkit::read_cases("runtime/integer_families.json");
    assert!(rows.len() > 1000);
    for row in rows {
        let input = &row.input;
        let name = format!("{}.{}", input.get("type").and_then(Json::as_str).unwrap(), input.get("op").and_then(Json::as_str).unwrap());
        // every argument is an integer: an integer function's `pow` exponent too (X-1378)
        let args = input.get("args").and_then(Json::as_arr).unwrap().iter().map(|a| Value::Int(a.as_str().unwrap().parse::<i128>().unwrap())).collect();
        let actual = shown(intrinsics::call(&mut vm, &name, args).unwrap());
        assert_eq!(Some(actual.as_str()), row.expect.as_str(), "{}: {name}", row.name);
    }
}
