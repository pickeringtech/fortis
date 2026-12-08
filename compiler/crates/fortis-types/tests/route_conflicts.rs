//! Platform 4.1 over the `application` head's `routes:` (X-901): two routes from different entries that match one
//! request are E-HTTP-001 at the later entry; a group's own conflict stays the group's. The case table is shared with
//! the reference checker (tests/python/head_elaboration/test_route_conflicts.py).
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "routes.ft");
    let mut got: Vec<(String, i64, i64)> = records.iter().filter(|r| r.code.starts_with("E-HTTP")).map(|r| (r.code.clone(), r.line as i64, r.column as i64)).collect();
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
    assert!(records.iter().all(|r| r.code == "E-HTTP-001"), "{records:?}");
}

fortis_testkit::case_tests!("heads/route_conflicts.json", check;
    x901_two_entries_conflict,
    x901_entry_and_group_conflict,
    x901_one_group_is_the_groups_own,
    x901_methods_and_domains_apart,
    d1158_operations_after_a_route_conflict,
    d1158_operations_before_a_route_conflict,
    d1158_operations_in_a_group_conflict,
    d1158_operations_apart_accepted
);
