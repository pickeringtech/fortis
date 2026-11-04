use fortis_testkit::Json;
fn check(data: &Json, expect: &Json) {
    let text = data.get("text").unwrap().as_str().unwrap();
    let value = fortis_vm::convert::convert("parse_refined:StringView:Int:1:9", fortis_vm::value::Value::str(text)).unwrap();
    let actual = match value { fortis_vm::value::Value::Int(n) => n.to_string(), fortis_vm::value::Value::Failure(f) => f.borrow().code.to_string(), v => panic!("{v:?}") };
    assert_eq!(actual, expect.as_str().unwrap());
}
fortis_testkit::case_tests!("runtime/reading.json", check; low, high, below, above, invalid, base_overflow, huge, negative);
