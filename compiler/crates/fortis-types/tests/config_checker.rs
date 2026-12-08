//! v0.3 stream C, `Config.load` (Platform 10.1; X-905): its type argument is the annotated binding it initialises,
//! and that type must be a configuration class; both checkers judge every form with exactly the records listed.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "config.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("config/checker.json", check;
    reference_program,
    or_recover_form,
    plain_initialiser_needs_or_fail,
    unannotated_binding_refused,
    argument_position_refused,
    not_a_class,
    enum_is_not_a_class,
    optional_is_not_a_class,
    generic_class_refused,
    list_field_refused,
    nested_field_refused,
    optional_section_refused,
    recursive_section_refused,
    secret_of_int_refused,
    float_refused,
    enum_field_refused,
    library_class_field_refused,
    first_bad_field_named
);
