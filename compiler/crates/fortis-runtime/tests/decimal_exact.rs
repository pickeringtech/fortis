//! LR 6.5 (D-1685, D-1688): every `Decimal` step is exact. The shared table tests/cases/runtime/decimal_exact.json holds
//! 29-digit comparisons, roundings at the coefficient's limit, operations whose exact result needs rescaling, and
//! `fromFloat` of floats past the range; the interpreter's tests/python/evaluation/test_v08r9_runtime_fixes.py reads it
//! too, so the two implementations agree row for row.
use fortis_runtime::{Decimal, Rounding};
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let op = input.get("op").and_then(Json::as_str).unwrap();
    let args: Vec<&str> = input.get("args").and_then(Json::as_arr).unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    let d = |s: &str| Decimal::parse(s).unwrap();
    let mode = |s: &str| Rounding::from_name(s).unwrap();
    let got = match op {
        "compare" => Ok(format!("{:?}", d(args[0]).cmp(&d(args[1])))),
        "round" => d(args[0]).round(args[1].parse().unwrap(), mode(args[2])).map(|v| v.to_string()),
        "fromFloat" => Decimal::from_float(args[0].parse().unwrap(), args[1].parse().unwrap(), mode(args[2])).map(|v| v.to_string()),
        "add" => d(args[0]).add(&d(args[1])).map(|v| v.to_string()),
        "sub" => d(args[0]).sub(&d(args[1])).map(|v| v.to_string()),
        "mul" => d(args[0]).mul(&d(args[1])).map(|v| v.to_string()),
        "div" => d(args[0]).div(&d(args[1])).map(|v| v.to_string()),
        "rem" => d(args[0]).rem(&d(args[1])).map(|v| v.to_string()),
        other => panic!("unknown op {other}"),
    };
    match (got, expect.as_str()) {
        (Ok(v), Some(want)) => assert_eq!(v, want),
        (Err(e), None) => assert_eq!(Some(e.code()), expect.get("code").and_then(Json::as_str)),
        (got, _) => panic!("{got:?}, expected {expect:?}"),
    }
}

fortis_testkit::case_tests!("runtime/decimal_exact.json", check;
    compare_29_digits,
    compare_29_digits_scaled,
    compare_negative_29_digits,
    compare_scale_28,
    compare_signed_zero,
    round_max_scale_0,
    round_max_scale_1,
    round_29_digits_half_up,
    round_29_digits_half_even,
    round_away_from_zero,
    round_toward_zero,
    round_half_away,
    round_negative_max_away,
    add_29_digits,
    add_overflow,
    add_rescaled,
    sub_29_digits,
    sub_negative_overflow,
    mul_rounded,
    mul_max,
    mul_overflow,
    div_third,
    div_two_thirds,
    div_29_digits,
    div_zero,
    rem_29_digits,
    rem_negative,
    rem_29_digits_scaled,
    rem_zero,
    from_float_huge,
    from_float_too_wide,
    from_float_wide,
    from_float_shortest_digits,
    from_float_tenth,
    from_float_negative_zero,
    from_float_subnormal,
    from_float_negative
);
