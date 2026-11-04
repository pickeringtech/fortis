use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let records = if let Some(package) = input.get("package") {
        fortis_types::plans::check_path(&fortis_names::library::repo_root().join(package.as_str().unwrap()))
    } else {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    fortis_types::plans::check(&parsed, "policy.ft")
    };
    assert_eq!(records.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect::<Vec<_>>(), "{records:?}");
    for record in records {
        assert_eq!(record.line, expect.get("line").unwrap().as_i64().unwrap() as usize);
        assert!(record.message.contains("observation frame") && record.message.contains("drop `noalloc`"));
    }
}
fortis_testkit::case_tests!("effects/observation_plans.json", check; empty, trivial, allocating, async_empty, ordinary, contract, method, associated, shadow, dependency, failure_capture);
