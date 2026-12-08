use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let text = input.get("text").unwrap().as_str().unwrap();
    assert_eq!(fortis_runtime::web::local_path(text), expect.get("local").unwrap().as_bool().unwrap());
    assert_eq!(fortis_runtime::web::safe_url(text), expect.get("safe").unwrap().as_bool().unwrap());
}
fortis_testkit::case_tests!("http/local_paths.json", check;
    root,
    space,
    tab,
    bad_escape,
    short_escape,
    bare_percent,
    encoded_slash,
    c1,
    c1_start,
    c1_end,
    nbsp,
    backslash,
    authority,
    dot,
    query_fragment,
    unicode,
    nul,
    unit_separator,
    del,
    relative,
    https,
    https_c1,
    javascript
);
