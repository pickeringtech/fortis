use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fields) = expect.get("fields") {
        assert_eq!(Json::Obj(records[0].fields.clone()), *fields);
    }
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("testing/examples_failures.json", check;
    contextual_bindings,
    contextual_call,
    examples_function,
    examples_constant,
    examples_newtype,
    examples_class,
    examples_enum,
    examples_error,
    examples_interface,
    examples_mixin,
    examples_contract,
    examples_aspect,
    examples_observation,
    examples_call,
    examples_scope,
    examples_generic,
    examples_method,
    examples_no_self,
    examples_cases,
    examples_property,
    fails_any,
    fails_named,
    fails_grouped,
    fails_stored,
    fails_annotated,
    fails_conversion,
    implied_conversion,
    implied_conversion_expect,
    fails_total,
    fails_bool,
    fails_non_error,
    fails_unknown,
    fails_twice,
    fails_outside,
    fails_lambda,
    fails_linear_success,
    test_no_self,
    table_declared_conversion,
    fails_table_total,
    fails_table_total_conversion,
    checked_arithmetic,
    examples_member_constant,
    examples_enum_member,
    examples_conversion,
    examples_member_generic,
    fails_total_arithmetic,
);

#[test]
fn failure_assertions_record_a_handled_obligation() {
    let source = "error Bad {\n code: \"test.bad\"\n}\ntry func bad() Int { fail Bad() }\ntest \"stored\" { let outcome = bad()\n expect outcome fails }";
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, facts) = fortis_types::check::check_parsed_with(&parsed, "unit.ft", |ty| ty.ir_out.clone());
    assert!(records.is_empty(), "{records:?}");
    let fact = facts.iter().flat_map(|f| &f.obligations).find(|o| o.place == "outcome").unwrap();
    assert_eq!(fact.closes, vec![(6, "handled".into())]);
}
