use fortis_testkit::Json;
fn check(data: &Json, expect: &Json) {
    let text = data.get("text").unwrap().as_str().unwrap();
    let value = fortis_native::convert::parse_refined::<i64>(text, i64::MIN as i128, i64::MAX as i128, Some(1), Some(9), "unit");
    let actual = match value { Ok(n) => n.to_string(), Err(f) => { assert_eq!(f.origin, "unit"); f.code.into() } };
    assert_eq!(actual, expect.as_str().unwrap());
}
fortis_testkit::case_tests!("runtime/reading.json", check; low, high, below, above, invalid, base_overflow, huge, negative);
