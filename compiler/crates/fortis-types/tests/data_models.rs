//! D1: model grammar and refusal share their oracle with the reference checker (X-970).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source);
    if !expect.get("parse").unwrap().as_bool().unwrap() {
        assert!(parsed.is_err(), "{source}");
        return;
    }
    let parsed = parsed.unwrap();
    let root = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
    let head = root.find("headBlock").unwrap();
    let entries: Vec<_> = head.child_nodes("modelMember").iter().map(|n| n.kids()[0].name().unwrap()).collect();
    let wanted: Vec<_> = expect.get("entries").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(entries, wanted);

}

fortis_testkit::case_tests!("data/models.json", check;
    columns_defaults_methods,
    key_is_contextual,
    empty_is_validator_work,
    counts_are_validator_work,
    method_block_aspects_examples,
    no_prefix,
    no_parameters,
    uppercase_name,
    no_key_default,
    no_cleanup,
    no_trivial,
    no_export_column,
    no_relations,
    no_timestamps,
    table_is_literal,
    table_raw
);
