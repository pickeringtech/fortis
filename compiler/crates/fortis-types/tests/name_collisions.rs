//! D-1137: names that would collide once spelt as a key, a counter or a label (Platform 6.6, 10.1). A configuration
//! class with two fields of one key (`aB` and `a_b`) is not one (E-TYP-040); a `record` gives each field once
//! (E-TYP-130); the head's metrics have distinct counters outside the host's `http_` families, and each schema's labels
//! are distinct (E-APP-004). The case table is shared with the reference checker
//! (tests/python/head_elaboration/test_name_collisions.py).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "collisions.ft");
    let mut got: Vec<(String, i64, i64)> = records.iter().filter(|r| r.severity == "error").map(|r| (r.code.clone(), r.line as i64, r.column as i64)).collect();
    got.sort();
    let mut want: Vec<(String, i64, i64)> = expect
        .as_arr()
        .unwrap()
        .iter()
        .map(|r| {
            let r = r.as_arr().unwrap();
            (r[0].as_str().unwrap().to_string(), r[1].as_i64().unwrap(), r[2].as_i64().unwrap())
        })
        .collect();
    want.sort();
    assert_eq!(got, want, "{records:?}");
}

#[test]
fn snake_case_spells_as_the_runtimes_do() {
    for (name, want) in [("aB", "a_b"), ("a_b", "a_b"), ("poolSize", "pool_size"), ("OrderPlaced", "order_placed"), ("HTTPServer", "httpserver"), ("v2Count", "v2_count"), ("Foo_Bar", "foo_bar"), ("x", "x")] {
        assert_eq!(fortis_types::literals::snake_case(name), want, "{name}");
    }
}

fortis_testkit::case_tests!("heads/name_collisions.json", check;
    config_keys_collide,
    config_nested_keys_collide,
    config_keys_distinct,
    record_field_twice,
    record_fields_once,
    metric_counters_collide,
    metric_labels_collide,
    metric_in_http_family,
    metric_names_distinct
);
