//! LR 6.5, 6.10 (D-2132, D-2133, D-2135): the shared table tests/cases/runtime/numeric_edges.json, whose `decode` rows
//! run here end to end on the VM, each as a program calling `T.fromText` on the row's text: a JSON number of any size
//! is rounded once into a `Float` or a `Float32` (the VM rounded a `Float32` through the binary64 nearest it), and a
//! `Timestamp` outside the signed 64-bit nanosecond range is refused (the VM wrapped it to another date). The other
//! rows run in fortis-runtime's tests/numeric_edges.rs, whose functions the VM calls.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn quoted(t: &str) -> String {
    format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
}

fn check(input: &Json, expect: &Json) {
    if input.get("op").and_then(Json::as_str) != Some("decode") {
        return;
    }
    let mut text = input.get("text").and_then(Json::as_str).unwrap().to_string();
    if let Some(r) = input.get("repeat").and_then(Json::as_arr) {
        text.push_str(&r[0].as_str().unwrap().repeat(r[1].as_i64().unwrap() as usize));
    }
    let typ = input.get("type").and_then(Json::as_str).unwrap();
    let (default, shown) = match typ {
        "Float" => ("0.0", "\"${v}\""),
        "Float32" => ("0.0f32", "\"${v}\""),
        "Int" => ("0", "\"${v}\""),
        "Duration" => ("0s", "\"${v.nanoseconds()}\""),
        "Timestamp" => ("Timestamp.epoch()", "v.toText()"),
        other => panic!("no decode of {other}"),
    };
    let source = format!(
        "import fortis.host {{ Console }}\n\nrecovers func main(console: Console) {{\n  let v = {typ}.fromText({}) catch f {{\n    report f\n    recover {default}\n  }}\n  console.print({shown})\n}}\n",
        quoted(&text)
    );
    let program = fixture::build(&source);
    let observed = fortis_vm::run_main(&program, "edge.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    match expect.get("value").and_then(Json::as_str) {
        Some(v) => {
            assert!(observed.failure_lines.is_empty(), "{:?}", observed.failure_lines);
            assert_eq!(observed.out, [v]);
        }
        None => {
            assert_eq!(observed.failure_lines.len(), 1, "{:?}", observed.out);
            let record = Json::parse(&observed.failure_lines[0]).unwrap();
            assert_eq!(record.get("code").and_then(Json::as_str), expect.get("code").and_then(Json::as_str));
            let want = expect.get("detail").and_then(Json::as_str).unwrap().replace("{number}", &text);
            let detail = record.get("payload").and_then(|p| p.get("detail")).and_then(Json::as_str);
            assert_eq!(detail, Some(want.as_str()));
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
