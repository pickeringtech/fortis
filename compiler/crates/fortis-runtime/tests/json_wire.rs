//! Platform 4.5 (v0.3 R7; X-903, X-904): the JSON wire rules, request bodies and problems, from the shared table
//! `tests/cases/json/wire.json` that `tests/python/json_wire/test_wire_rules.py` reads too.
use fortis_runtime::json;
use fortis_testkit::Json;

fn int(j: &Json) -> Option<i128> {
    match j {
        Json::Int(v) => Some(*v as i128),
        _ => None,
    }
}

fn text(j: &Json) -> String {
    j.as_str().unwrap().to_string()
}

fn outcome<T>(r: Result<T, json::Invalid>, ok: impl Fn(T) -> Json) -> Json {
    match r {
        Ok(v) => ok(v),
        Err(e) => Json::obj([("error", Json::str(e.code))]),
    }
}

fn pairs(v: Vec<(String, Option<String>)>) -> Json {
    Json::Arr(v.into_iter().map(|(k, x)| Json::Arr(vec![Json::str(&k), x.map_or(Json::Null, |x| Json::str(&x))])).collect())
}

fn check(input: &Json, expect: &Json) {
    let got = match input.get("op").unwrap().as_str().unwrap() {
        "int_text" => Json::str(&json::int_text(int(input.get("n").unwrap()).unwrap())),
        "int_from_number" => outcome(json::int_from_number(int(input.get("n").unwrap()), "n"), |n| Json::Int(n as i64)),
        "int_from_string" => outcome(json::int_from_string(&text(input.get("text").unwrap()), matches!(input.get("wide"), Some(Json::Bool(true)))), |n| Json::Int(n as i64)),
        "is_wide" => Json::Bool(json::is_wide(int(input.get("lo").unwrap()), int(input.get("hi").unwrap()))),
        "base64url_encode" => {
            let data: Vec<u8> = input.get("bytes").unwrap().as_arr().unwrap().iter().map(|b| int(b).unwrap() as u8).collect();
            Json::str(&json::base64url_encode(&data))
        }
        "base64url_decode" => match json::base64url_decode(&text(input.get("text").unwrap())) {
            Some(b) => Json::Arr(b.into_iter().map(|x| Json::Int(x as i64)).collect()),
            None => Json::Null,
        },
        "split_object" => outcome(json::split_object(&text(input.get("text").unwrap())), |m| pairs(m.into_iter().map(|(k, v)| (k, Some(v))).collect())),
        "bind_body" => {
            let params: Vec<json::BodyParam> = input.get("params").unwrap().as_arr().unwrap().iter().map(|p| {
                let p = p.as_arr().unwrap();
                json::BodyParam { name: text(&p[0]), optional: matches!(p[1], Json::Bool(true)), whole: matches!(p[2], Json::Bool(true)) }
            }).collect();
            outcome(json::bind_body(&text(input.get("text").unwrap()), &params), pairs)
        }
        _ => {
            let parameter = input.get("parameter").and_then(|p| p.as_str()).map(|p| p.to_string());
            Json::str(&json::problem(int(input.get("status").unwrap()).unwrap() as u16, &text(input.get("code").unwrap()), &text(input.get("request").unwrap()), parameter.as_deref()))
        }
    };
    assert_eq!(&got, expect);
}

fortis_testkit::case_tests!("json/wire.json", check;
    int_text_small,
    int_text_negative,
    int_text_safe_edge,
    int_text_negative_safe_edge,
    int_text_beyond_safe,
    int_text_negative_beyond_safe,
    int_number_safe,
    int_number_beyond_safe,
    int_number_zero,
    int_string_wide,
    int_string_wide_negative,
    int_string_narrow,
    int_string_safe_value,
    int_string_leading_zero,
    int_string_plus,
    int_string_space,
    int_string_minus_zero,
    wide_int64,
    wide_unbounded,
    narrow_int32,
    narrow_safe_edges,
    wide_one_past,
    b64_empty_encode,
    b64_empty_decode,
    b64_one_encode,
    b64_one_decode,
    b64_two_encode,
    b64_two_decode,
    b64_three_encode,
    b64_three_decode,
    b64_four_encode,
    b64_four_decode,
    b64_url_chars_encode,
    b64_url_chars_decode,
    b64_padding_refused,
    b64_standard_alphabet_refused,
    b64_bad_length,
    b64_trailing_bits_refused,
    split_empty,
    split_members,
    split_whitespace,
    split_escaped_key,
    split_duplicate,
    split_not_object,
    split_trailing,
    split_unterminated,
    split_missing_colon,
    split_too_deep,
    bind_fields,
    bind_optional_absent,
    bind_missing_required,
    bind_unknown_member,
    bind_empty_body_optional,
    bind_empty_body_required,
    bind_no_params_empty_object,
    bind_no_params_member,
    bind_whole_body,
    bind_whole_body_empty,
    bind_not_object,
    problem_unprocessable,
    problem_no_parameter,
    problem_escapes,
    problem_unknown_status,
    split_object_bad_escape_in_a_skipped_value,
    split_object_unpaired_surrogate_key,
    split_object_lone_high_surrogate_value,
    split_object_lone_low_surrogate_value,
    split_object_unpaired_surrogate_value,
    split_object_signed_hex_escape,
    split_object_spaced_hex_escape,
    split_object_surrogate_pair
);
