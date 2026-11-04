use fortis_testkit::Json;
fn check(data: &Json, expect: &Json) {
    let text = data.get("text").unwrap().as_str().unwrap();
    let delimiter = data.get("delimiter").unwrap().as_str().unwrap();
    let actual = fortis_runtime::text::split_once(text, delimiter).map(|(a,b)| Json::strs([a,b])).unwrap_or(Json::Null);
    assert_eq!(&actual, expect);
}
fortis_testkit::case_tests!("text/split_once.json", check; first, missing, empty, empty_both, empty_delimiter, start, end, unicode, overlap, nul);
