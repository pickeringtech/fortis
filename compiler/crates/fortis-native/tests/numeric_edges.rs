//! LR 6.5, 6.10 (D-2132, D-2133, D-2135): the shared table tests/cases/runtime/numeric_edges.json, whose `decode` rows
//! run here through fortis-native's codec, as a native program's `T.fromText` does: a JSON number of any size is
//! rounded once into a `Float` or a `Float32`, a signed infinity past it (natively an integer past `i128` was positive
//! infinity whatever its sign and size); an integer type, a `Duration` and a `Timestamp` refuse what they cannot hold.
//! The interpreter runs every row in tests/python/runtime_edges/test_numeric_edges.py, the VM in
//! fortis-vm/tests/numeric_edges.rs, and fortis-runtime's `float::of_text` in its own tests/numeric_edges.rs.
use fortis_native::codec::{from_text, Codec, Refine};
use fortis_native::failure::{Dyn, Failure};
use fortis_native::{Duration, Timestamp};
use fortis_testkit::Json;

fn text(input: &Json) -> String {
    let mut t = input.get("text").and_then(Json::as_str).unwrap().to_string();
    if let Some(r) = input.get("repeat").and_then(Json::as_arr) {
        t.push_str(&r[0].as_str().unwrap().repeat(r[1].as_i64().unwrap() as usize));
    }
    t
}

fn shown<T: Codec>(v: &T) -> String {
    let mut out = String::new();
    v.enc_text(&mut out);
    out
}

fn result(typ: &str, t: &str) -> Result<String, Failure> {
    let r = &Refine::NONE;
    Ok(match typ {
        "Float" => fortis_native::float::display(from_text::<f64>(t, r, "unit")?),
        "Float32" => fortis_native::float::display32(from_text::<f32>(t, r, "unit")?),
        "Int" => from_text::<i64>(t, r, "unit")?.to_string(),
        "Duration" => from_text::<Duration>(t, r, "unit")?.0.to_string(),
        "Timestamp" => shown(&from_text::<Timestamp>(t, r, "unit")?),
        other => panic!("no decode of {other}"),
    })
}

fn check(input: &Json, expect: &Json) {
    if input.get("op").and_then(Json::as_str) != Some("decode") {
        return; // the arithmetic and text rows run in fortis-runtime, whose functions native code calls
    }
    let t = text(input);
    match result(input.get("type").and_then(Json::as_str).unwrap(), &t) {
        Ok(v) => assert_eq!(Some(v.as_str()), expect.get("value").and_then(Json::as_str), "{expect:?}"),
        Err(f) => {
            assert_eq!(Some(f.code), expect.get("code").and_then(Json::as_str), "{:?}", f.payload);
            let detail = f.payload.iter().find(|(k, _)| *k == "detail").map(|(_, v)| match v {
                Dyn::Str(s) => s.clone(),
                other => panic!("detail {other:?}"),
            });
            let want = expect.get("detail").and_then(Json::as_str).unwrap().replace("{number}", &t);
            assert_eq!(detail.as_deref(), Some(want.as_str()));
        }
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
