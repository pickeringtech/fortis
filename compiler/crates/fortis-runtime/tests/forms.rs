use fortis_runtime::web;
use fortis_testkit::Json;
/// A table's parts (X-1408): a text field, or a file with its name, declared type and content.
fn parts(rows: &Json, contents: &[Vec<u8>]) -> Vec<fortis_runtime::multipart::Part<'static>> {
    rows.as_arr().unwrap().iter().zip(contents).map(|(r, data)| {
        let data: &'static [u8] = Box::leak(data.clone().into_boxed_slice());
        let text = r.get("text").and_then(Json::as_str).map(str::to_string);
        fortis_runtime::multipart::Part { name: r.get("name").unwrap().as_str().unwrap().into(), file_name: r.get("fileName").and_then(Json::as_str).map(str::to_string),
            content_type: r.get("contentType").and_then(Json::as_str).map(str::to_string), data, text }
    }).collect()
}
fn check(input: &Json, expected: &Json) {
    let fields = input.get("fields").unwrap().clone();
    let got = match input.get("parts") {
        Some(rows) => {
            let contents: Vec<Vec<u8>> = rows.as_arr().unwrap().iter().map(|r| r.get("text").or(r.get("content")).unwrap().as_str().unwrap().as_bytes().to_vec()).collect();
            let limit = input.get("fileLimit").and_then(Json::as_i64).map(|n| n as usize);
            let mut got = web::decode_parts(&fields, &parts(rows, &contents), limit);
            let values = got.values.as_arr().unwrap().iter().zip(&got.files).map(|(v, f)| match f {
                Some(u) => Json::obj([("name", Json::str(&u.name)), ("mediaType", Json::str(&u.media_type)), ("content", Json::str(String::from_utf8(u.bytes.clone()).unwrap()))]),
                None => v.clone(),
            }).collect();
            got.values = Json::Arr(values);
            got
        }
        None => web::decode(&fields, input.get("body").unwrap().as_str().unwrap()).unwrap(),
    };
    assert_eq!(&got.values, expected.get("values").unwrap());
    assert_eq!(&got.text, expected.get("text").unwrap());
    assert_eq!(&got.errors, expected.get("errors").unwrap());
    assert!(!got.state.contains("unrepeatable"));
    if let Some(markup) = expected.get("markup").and_then(Json::as_str) { assert_eq!(web::input_markup(&got.state, "x", "Field"), markup); }
}
fortis_testkit::case_tests!("forms/decode.json", check;
    string_valid,
    string_short,
    string_missing,
    string_unicode,
    string_long,
    string_minimum,
    string_maximum,
    integer_valid,
    integer_range,
    integer_bad,
    integer_leading_zero,
    integer_space,
    integer_negative_zero,
    integer_unicode,
    integer_overflow,
    integer_minimum,
    integer_maximum,
    bool_present,
    bool_empty,
    bool_absent,
    enum_valid,
    enum_case,
    optional_missing,
    optional_empty,
    optional_bool_empty,
    optional_invalid,
    secret_valid, secret_refined_min, secret_refined_max, secret_refined_short, secret_refined_long,
    secret_missing,
    secret_repeated,
    duplicate,
    unknown_ignored,
    hostile,
    upload_valid, upload_missing, upload_empty_input, upload_optional_missing, upload_optional_empty_input, upload_optional_valid,
    upload_text_part, upload_repeated, upload_repeated_with_empty_input, upload_too_large, upload_at_limit, upload_limit_kib,
    upload_limit_zero, upload_file_for_text, upload_text_literal, upload_name_made_safe, upload_with_fields, upload_unknown_dropped,
    upload_checkbox_and_integer
);
#[test]
fn escaping() {
    assert_eq!(web::escape("&<>\0\r\"'😀", false), "&amp;&lt;&gt;�&#13;\"'😀");
    assert_eq!(web::escape("&<>\0\r\"'😀", true), "&amp;&lt;&gt;�&#13;&quot;&#39;😀");
}
#[test]
fn malformed_encoding() {
    for s in ["x=%", "x=%GG", "x=%ff", "%ff=x"] {
        assert!(web::decode(&Json::Arr(vec![]), s).is_err());
    }
}
#[test]
fn input_markup() {
    let fields = Json::parse(r#"[{"name":"x","kind":"string","lo":"1","hi":"80"}]"#).unwrap();
    let decoded = web::decode(&fields, "x=").unwrap();
    assert_eq!(web::input_markup(&decoded.state, "x", "Name <&"),
        r#"<label for="x">Name &lt;&amp;</label><input id="x" name="x" type="text" value="" required aria-invalid="true" aria-describedby="x-error"><span id="x-error">Enter 1 to 80 characters</span>"#);
}
#[test]
fn urls() {
    for s in ["/a?x=1#b", "https://example.test", "HTTP://example.test", "mailto:a@b", "./a", "?a", "#a", "//example.test"] { assert!(web::safe_url(s), "{s}"); }
    for s in ["javascript:alert(1)", "JaVaScRiPt:alert(1)", " data:x", "java\nscript:x", "vbscript:x", "ftp://a", "/\\a", "\0/a", "/bad%"] { assert!(!web::safe_url(s), "{s}"); }
    for s in ["/", "/a?b#c", "/%2fexample.test"] { assert!(web::local_path(s), "{s}"); }
    for s in ["//evil", "/\\evil", "https://a", " /x", "/x\r\nLocation:x"] { assert!(!web::local_path(s), "{s}"); }
}

#[test]
fn documents_and_errors() {
    assert_eq!(web::document("<p>body</p>", "<&\0\r"), "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>&lt;&amp;�&#13;</title></head><body><p>body</p></body></html>");
    assert!(web::error_document(404, "bad.<&").contains("<h1>404</h1><p>bad.&lt;&amp;</p>"));
}
#[test]
fn media_types() {
    for value in ["application/x-www-form-urlencoded", "Application/X-Www-Form-Urlencoded; charset=UTF-8", "application/x-www-form-urlencoded; charset=\"UTF-8\""] { assert!(web::media_type(&[("Content-Type".into(), value.into())])); }
    for value in ["application/json", "application/x-www-form-urlencoded; charset=latin1"] { assert!(!web::media_type(&[("Content-Type".into(), value.into())])); }
    assert!(!web::media_type(&[]));
    assert!(!web::media_type(&vec![("Content-Type".into(), "application/x-www-form-urlencoded".into()); 2]));
}

#[test]
fn redirect_location() {
    assert_eq!(web::location("/café/東京?x=%2f"), "/caf%C3%A9/%E6%9D%B1%E4%BA%AC?x=%2f");
}

#[test]
fn shared_media_types() {
    for row in fortis_testkit::read_cases("forms/media_types.json") {
        assert_eq!(web::media_type(&[("Content-Type".into(), row.input.as_str().unwrap().into())]), row.expect.as_bool().unwrap(), "{}", row.name);
    }
}

/// A download's headers, from the table tests/python/web_runtime/test_forms.py reads too (Platform 4.2; X-1408).
#[test]
fn download_headers_shared_table() {
    for row in fortis_testkit::read_cases("http/downloads.json") {
        let got: Vec<String> = web::download_headers(row.input.get("mediaType").unwrap().as_str().unwrap(), row.input.get("name").and_then(Json::as_str))
            .into_iter().map(|(k, v)| format!("{k}: {v}")).collect();
        let want: Vec<String> = row.expect.as_arr().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert_eq!(got, want, "{}", row.name);
    }
}
