//! LR 6.4: exact checked results and failure payloads.
use fortis_native::{
    failure::{Dyn, Failure},
    numeric::*,
};
use fortis_testkit::Json;
fn failure(f: Failure) -> Json {
    Json::obj([
        ("code", Json::str(f.code)),
        (
            "payload",
            Json::obj(f.payload.into_iter().map(|(k, v)| {
                (
                    k,
                    match v {
                        Dyn::Int(n) => Json::Int(n as i64),
                        Dyn::Str(s) => Json::str(s),
                        _ => panic!("unexpected payload"),
                    },
                )
            })),
        ),
    ])
}
fn check(d: &Json, expect: &Json) {
    let a = d.get("a").unwrap().as_i64().unwrap();
    let b = d.get("b").unwrap().as_i64().unwrap();
    let result = match d.get("op").unwrap().as_str().unwrap() {
        "add" => int_add(a, b),
        "sub" => int_sub(a, b),
        "mul" => int_mul(a, b),
        "div" => int_div(a, b),
        "rem" => int_rem(a, b),
        "shiftLeft" => int_shift_left(a, b),
        "shiftRight" => int_shift_right(a, b),
        op => panic!("unknown {op}"),
    };
    assert_eq!(&result.map(Json::Int).unwrap_or_else(failure), expect);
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

/// LR 6.4 (X-1377): every family operation of `Int` and each sized integer type, through its own module of
/// `numeric` over its own Rust type, on the shared table, whose expectations conformance/tools/integer_families.py
/// computes with Python's unbounded integers. Every row runs in this one test: the table is generated, and its rows
/// are not named one by one.
#[test]
fn x1377_integer_families_equal_unbounded_integers() {
    fn shown_failure(f: Failure) -> String {
        let mut parts = vec![f.code.to_string()];
        let mut payload: Vec<_> = f
            .payload
            .into_iter()
            .map(|(k, v)| match v {
                Dyn::Int(n) => format!("{k}={n}"),
                Dyn::Str(s) => format!("{k}={s}"),
                _ => panic!("unexpected payload"),
            })
            .collect();
        payload.sort();
        parts.extend(payload);
        parts.join(" ")
    }
    macro_rules! family {
        ($module:ident, $t:ty, $op:expr, $args:expr, $abs:expr) => {{
            use fortis_native::numeric::$module as m;
            let args: &[&str] = $args;
            let value = |i: usize| -> $t { args[i].parse().unwrap() };
            let checked = |r: Result<$t, Failure>| r.map(|v| v.to_string()).unwrap_or_else(shown_failure);
            match $op {
                "add" => checked(m::add(value(0), value(1))),
                "sub" => checked(m::sub(value(0), value(1))),
                "mul" => checked(m::mul(value(0), value(1))),
                "div" => checked(m::div(value(0), value(1))),
                "rem" => checked(m::rem(value(0), value(1))),
                "shiftLeft" => checked(m::shift_left(value(0), value(1))),
                "shiftRight" => checked(m::shift_right(value(0), value(1))),
                "wrappingAdd" => m::wrapping_add(value(0), value(1)).to_string(),
                "wrappingSub" => m::wrapping_sub(value(0), value(1)).to_string(),
                "wrappingMul" => m::wrapping_mul(value(0), value(1)).to_string(),
                "saturatingAdd" => m::saturating_add(value(0), value(1)).to_string(),
                "saturatingSub" => m::saturating_sub(value(0), value(1)).to_string(),
                "saturatingMul" => m::saturating_mul(value(0), value(1)).to_string(),
                // the integer functions (X-1378): `abs` a signed type's only, `pow`'s exponent an `Int`
                "abs" => checked(($abs)(value(0))),
                "min" => m::min(value(0), value(1)).to_string(),
                "max" => m::max(value(0), value(1)).to_string(),
                "clamp" => m::clamp(value(0), value(1), value(2)).to_string(),
                "pow" => checked(m::pow(value(0), args[1].parse().unwrap())),
                op => panic!("unknown {op}"),
            }
        }};
    }
    let rows = fortis_testkit::read_cases("runtime/integer_families.json");
    assert!(rows.len() > 1000);
    for row in rows {
        let input = &row.input;
        let ty = input.get("type").and_then(Json::as_str).unwrap();
        let op = input.get("op").and_then(Json::as_str).unwrap();
        let args: Vec<&str> = input.get("args").and_then(Json::as_arr).unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        fn unsigned<T>(_: T) -> Result<T, Failure> {
            panic!("an unsigned type declares no abs")
        }
        let actual = match ty {
            "Int" => family!(int, i64, op, &args, fortis_native::numeric::int::abs),
            "Int8" => family!(int8, i8, op, &args, fortis_native::numeric::int8::abs),
            "Int16" => family!(int16, i16, op, &args, fortis_native::numeric::int16::abs),
            "Int32" => family!(int32, i32, op, &args, fortis_native::numeric::int32::abs),
            "Int64" => family!(int64, i64, op, &args, fortis_native::numeric::int64::abs),
            "UInt8" => family!(uint8, u8, op, &args, unsigned::<u8>),
            "UInt16" => family!(uint16, u16, op, &args, unsigned::<u16>),
            "UInt32" => family!(uint32, u32, op, &args, unsigned::<u32>),
            "UInt64" => family!(uint64, u64, op, &args, unsigned::<u64>),
            "UInt" => family!(uint, u64, op, &args, unsigned::<u64>),
            other => panic!("unknown type {other}"),
        };
        assert_eq!(Some(actual.as_str()), row.expect.as_str(), "{}: {ty}.{op}({})", row.name, args.join(", "));
    }
}
