//! LR 6.5 (D-2003): a `Float` displays as its shortest round-trip digits, and `Decimal.fromFloat` rounds them: of the
//! fewest digits that read back as the value, the nearest, and of two equally near, the one whose last digit is even.
//! The shared table tests/cases/runtime/float_shortest.json (tests/tools/generate_float_shortest.py) holds every exact
//! tie the generator finds among small multiples of powers of two, with their negations and neighbours, the lopsided
//! intervals at powers of two and the edges of both widths; the interpreter's
//! tests/python/evaluation/test_v08r11_runtime_fixes.py reads it too, so the backends agree row for row.
use fortis_runtime::float;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let bits = u64::from_str_radix(input.get("bits").and_then(Json::as_str).unwrap().trim_start_matches("0x"), 16).unwrap();
    let digits = expect.get("digits").and_then(Json::as_str).unwrap();
    let display = expect.get("display").and_then(Json::as_str).unwrap();
    match input.get("width").and_then(Json::as_i64) {
        Some(64) => {
            let x = f64::from_bits(bits);
            assert_eq!(float::shortest_e(x), digits);
            assert_eq!(float::repr_digits(x), digits);
            assert_eq!(float::display(x), display);
            // the digits read back as the value
            assert_eq!(digits.parse::<f64>().unwrap().to_bits(), x.to_bits());
        }
        Some(32) => {
            let x = f32::from_bits(bits as u32);
            assert_eq!(float::shortest_e32(x), digits);
            assert_eq!(float::display32(x), display);
            assert_eq!(digits.parse::<f32>().unwrap().to_bits(), x.to_bits());
        }
        other => panic!("width {other:?}"),
    }
}

fortis_testkit::case_tests!("runtime/float_shortest.json", check;
    tie_two_pow_minus_25,
    tie_two_pow_minus_25_negative,
    tie_two_pow_minus_25_next_up,
    tie_two_pow_minus_25_next_down,
    tie_1_two_pow_m24,
    tie_1_two_pow_m24_negative,
    tie_3_two_pow_m24,
    tie_3_two_pow_m24_negative,
    tie_5_two_pow_m23,
    tie_5_two_pow_m23_negative,
    tie_7_two_pow_m23,
    tie_7_two_pow_m23_negative,
    tie_9_two_pow_m23,
    tie_9_two_pow_m23_negative,
    tie_11_two_pow_m23,
    tie_11_two_pow_m23_negative,
    tie_13_two_pow_m23,
    tie_13_two_pow_m23_negative,
    tie_15_two_pow_m23,
    tie_15_two_pow_m23_negative,
    min_subnormal,
    max_subnormal,
    min_normal,
    max_finite,
    two_pow_53,
    two_pow_54,
    one_e23,
    one_e22,
    one_e16,
    one_e_minus_7,
    point_one_plus_point_two,
    one_third,
    hundred,
    zero,
    negative_zero,
    five_hundredths,
    two_point_six_seven_five,
    big_integer,
    two_pow_minus_1022_next_up,
    f32_tie_1_two_pow_m12,
    f32_tie_1_two_pow_m12_negative,
    f32_tie_3_two_pow_m11,
    f32_tie_3_two_pow_m11_negative,
    f32_tie_5_two_pow_m11,
    f32_tie_5_two_pow_m11_negative,
    f32_tie_7_two_pow_m11,
    f32_tie_7_two_pow_m11_negative,
    f32_point_one,
    f32_min_subnormal,
    f32_max_finite,
    f32_two_pow_24,
    f32_min_normal,
    f32_two_pow_minus_25,
    f32_one_third,
    f32_negative_zero,
    f32_two_pow_90,
);

/// D-2003: `Decimal.fromFloat` rounds the same digits on every backend: the review's value at scales 24, 27 and 28,
/// its negative, and the even neighbour that half-up formatting missed.
#[test]
fn from_float_rounds_the_even_tie_digits() {
    use fortis_runtime::{Decimal, Rounding};
    let x = 2.9802322387695312e-8f64;
    for (scale, want) in [(24i128, "0.000000029802322387695312"), (27, "0.000000029802322387695312000"), (28, "0.0000000298023223876953120000")] {
        for mode in ["HalfEven", "HalfAwayFromZero", "TowardZero", "AwayFromZero"] {
            let got = Decimal::from_float(x, scale, Rounding::from_name(mode).unwrap()).unwrap().to_string();
            assert_eq!(got, want, "{mode} at {scale}");
            let neg = Decimal::from_float(-x, scale, Rounding::from_name(mode).unwrap()).unwrap().to_string();
            assert_eq!(neg, format!("-{want}"), "{mode} at {scale}");
        }
    }
    let rounded = Decimal::from_float(x, 23, Rounding::from_name("HalfEven").unwrap()).unwrap().to_string();
    assert_eq!(rounded, "0.00000002980232238769531");
}

/// Seeded property (D-2003): for any finite binary64, the digits read back as it, no shorter digits do, and the
/// digits are the nearest of their length that read back.
#[test]
fn shortest_digits_are_shortest_and_nearest() {
    let mut rng = fortis_testkit::Rng::new(2003);
    for _ in 0..20000 {
        let x = f64::from_bits(rng.next_u64());
        if !x.is_finite() {
            continue;
        }
        let s = float::shortest_e(x);
        assert_eq!(s.parse::<f64>().unwrap().to_bits(), x.to_bits(), "{s}");
        let n = s.split('e').next().unwrap().bytes().filter(u8::is_ascii_digit).count();
        if n > 1 {
            let shorter = format!("{:.*e}", n - 2, x);
            assert_ne!(shorter.parse::<f64>().unwrap().to_bits(), x.to_bits(), "{shorter} is shorter than {s}");
        }
        let nearest = format!("{:.*e}", n - 1, x);
        if nearest.parse::<f64>().unwrap().to_bits() == x.to_bits() {
            assert_eq!(s, nearest);
        }
    }
}
