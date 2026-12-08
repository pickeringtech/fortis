//! LR 6.5 (D-2131, D-2133): the shared table tests/cases/runtime/numeric_edges.json. Its `float32` rows run
//! `float::f32_op`, the VM's `Float32` arithmetic: the binary64 result rounded once to binary32, a signed infinity past
//! the largest; its `float32_text` rows run `float::of_text32`, the digits of a literal or a decoded number rounded
//! once, never through the binary64 nearest them. The interpreter runs every row in
//! tests/python/runtime_edges/test_numeric_edges.py; the `decode` rows run in fortis-vm's and fortis-native's
//! tests/numeric_edges.rs, and every row's behaviour end to end in conformance/programs/exec_in_numeric_edges.ft.
use fortis_runtime::float::{display32, f32_op, of_text32};
use fortis_testkit::Json;

fn f32_of(input: &Json, key: &str) -> f32 {
    of_text32(input.get(key).and_then(Json::as_str).unwrap()).unwrap()
}

fn check(input: &Json, expect: &Json) {
    let got = match input.get("op").and_then(Json::as_str).unwrap() {
        "float32" => {
            let op = input.get("operator").and_then(Json::as_str).unwrap().chars().next().unwrap();
            f32_op(op, f32_of(input, "a"), f32_of(input, "b"))
        }
        "float32_text" => f32_of(input, "text"),
        _ => return, // the codecs' rows: fortis-vm and fortis-native
    };
    assert_eq!(Some(display32(got).as_str()), expect.get("value").and_then(Json::as_str));
}

/// A `Float` reads a number of any size, rounded once, a signed infinity past the largest (D-2132).
#[test]
fn a_float_reads_any_number_once() {
    use fortis_runtime::float::of_text;
    assert_eq!(of_text(&"9".repeat(400)), Some(f64::INFINITY));
    assert_eq!(of_text(&format!("-{}", "9".repeat(5000))), Some(f64::NEG_INFINITY));
    assert_eq!(of_text("170141183460469231731687303715884105728"), Some(2f64.powi(127)));
    assert_eq!(of_text("-1e-400").map(f64::to_bits), Some((-0.0f64).to_bits()));
    assert_eq!(of_text("1x"), None);
}

/// Every number decoded into a `Float` or `Float32` is read from its text, so a negative zero written as an integer,
/// a fraction or with an exponent keeps its sign (D-2156; the interpreter read `-0`'s integer value).
#[test]
fn a_negative_zero_keeps_its_sign() {
    use fortis_runtime::float::of_text;
    for t in ["-0", "-0.0", "-0e0", "-0E+5", "-0.000e-3", "-1e-400"] {
        assert_eq!(of_text(t).map(f64::to_bits), Some((-0.0f64).to_bits()), "{t}");
    }
    for t in ["-0", "-0.0", "-0e0", "-0E+5", "-1e-60"] {
        assert_eq!(of_text32(t).map(f32::to_bits), Some((-0.0f32).to_bits()), "{t}");
    }
    for t in ["0", "0.0", "0e0", "1e-400"] {
        assert_eq!(of_text(t).map(f64::to_bits), Some(0), "{t}");
        assert_eq!(of_text32(t).map(f32::to_bits), Some(0), "{t}");
    }
}

/// Seeded: a binary32 tie, approached from either side by digits past the binary64's precision, reads as the
/// binary32 on that side, and the tie itself as the even one (D-2133). Rounding through the binary64 lands on the tie
/// from both sides and gives the even one every time.
#[test]
fn a_float32_tie_is_decided_by_the_digits() {
    let mut bits: u32 = 0x3f80_0000;
    for _ in 0..2_000 {
        bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) & 0x7f7f_fffe;
        let (lo, hi) = (f32::from_bits(bits), f32::from_bits(bits + 1));
        let tie = (lo as f64 + hi as f64) / 2.0; // exact: at most 25 significant bits
        // the tie's exact decimal digits, `digits` times ten to `scale`, the last digit not zero
        let full = format!("{tie:.200e}");
        let (m, e) = full.split_once('e').unwrap();
        let digits: String = m.trim_end_matches('0').trim_end_matches('.').chars().filter(char::is_ascii_digit).collect();
        let scale = e.parse::<i32>().unwrap() - (digits.len() as i32 - 1);
        let last = digits.as_bytes()[digits.len() - 1];
        let lower = format!("{}{}", &digits[..digits.len() - 1], (last - 1) as char);
        let pad = "9".repeat(23);
        let even = if bits % 2 == 0 { lo } else { hi };
        let read = |t: String| of_text32(&t).unwrap().to_bits();
        assert_eq!(read(format!("{digits}e{scale}")), even.to_bits(), "{full}");
        assert_eq!(read(format!("{digits}{}1e{}", "0".repeat(22), scale - 23)), hi.to_bits(), "{full}");
        assert_eq!(read(format!("{lower}{pad}e{}", scale - 23)), lo.to_bits(), "{full}");
        assert_eq!(format!("{lower}{pad}e{}", scale - 23).parse::<f64>().unwrap(), tie, "the binary64 is on the tie");
    }
}

fortis_testkit::case_tests!("runtime/numeric_edges.json", check;
    lr6_5_f32_mul_overflow,
    lr6_5_f32_mul_overflow_negative,
    lr6_5_f32_add_overflow,
    lr6_5_f32_sub_overflow_negative,
    lr6_5_f32_div_overflow,
    lr6_5_f32_add_below_threshold,
    lr6_5_f32_add_past_threshold,
    lr6_5_f32_mul_underflow,
    lr6_5_f32_mul_underflow_negative,
    lr6_5_f32_div_by_zero,
    lr6_5_f32_div_zero_by_zero,
    lr6_5_f32_sub_infinities,
    lr6_5_f32_text_above_tie,
    lr6_5_f32_text_on_tie_to_even,
    lr6_5_f32_text_below_tie,
    lr6_5_f32_text_on_tie_up_to_even,
    lr6_5_f32_text_below_odd_tie,
    lr6_5_f32_text_below_overflow_threshold,
    lr6_5_f32_text_on_overflow_threshold,
    lr6_5_f32_text_just_below_threshold,
    lr6_5_f32_text_above_subnormal_tie,
    lr6_5_f32_text_below_subnormal_tie,
    lr6_5_f32_text_on_subnormal_tie,
    lr6_5_f32_text_overflow,
    lr6_5_f32_text_overflow_negative,
    lr6_5_f32_text_underflow_negative,
    lr6_10_float_wide_integer,
    lr6_10_float_wide_integer_negative,
    lr6_10_float_past_python_digit_limit,
    lr6_10_float_past_i128,
    lr6_10_float_ten_to_sixty,
    lr6_10_float_ten_to_sixty_negative,
    lr6_10_float_exponent_overflow,
    lr6_10_float_exponent_underflow_negative,
    lr6_10_float32_wide_integer,
    lr6_10_float32_wide_integer_negative,
    lr6_10_float32_integer_tie,
    lr6_10_float32_i128_max,
    lr6_10_float32_wide_below_threshold,
    lr6_10_float32_wide_on_threshold,
    lr6_10_float32_text_above_tie,
    lr6_10_float32_text_below_threshold,
    lr6_10_float32_exponent_overflow,
    lr6_10_int_past_i128,
    lr6_10_int_past_python_digit_limit,
    lr6_10_duration_wide,
    lr6_10_timestamp_latest,
    lr6_10_timestamp_past_latest,
    lr6_10_timestamp_earliest,
    lr6_10_timestamp_before_earliest,
    lr6_10_timestamp_year_9999,
    lr6_10_timestamp_year_1,
    lr6_10_float_negative_zero_integer,
    lr6_10_float_negative_zero_fraction,
    lr6_10_float_negative_zero_exponent,
    lr6_10_float_negative_zero_signed_exponent,
    lr6_10_float_positive_zero_integer,
    lr6_10_float32_negative_zero_integer,
    lr6_10_float32_negative_zero_fraction,
    lr6_10_float32_negative_zero_exponent,
    lr6_10_float32_negative_underflow,
    lr6_10_float32_positive_zero_integer,
    lr6_10_int_negative_zero,
    lr6_10_duration_negative_zero,
    lr6_5_f32_text_negative_zero_integer,
    lr6_5_f32_text_negative_zero_exponent
);
