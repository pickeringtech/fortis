//! LR 12.5, 12.7 (D-1612; X-1149): the pool judges the value that is the blocking work, its environment proof carried
//! through wrappers, not only a lambda written inside its argument. Shared with Python.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
    if let Some(replacement) = expect.get("replacement").and_then(Json::as_str) {
        // the marker's edit makes the place parse: a tuple's element is rewritten, not prefixed (D-1593)
        let edits: Vec<_> = records.iter().filter_map(|r| r.to_json().get("correction").cloned()).collect();
        assert!(edits.iter().any(|c| c.get("edits").and_then(Json::as_arr).is_some_and(|es| es.iter().any(|e| e.get("replacement").and_then(Json::as_str) == Some(replacement)))), "{edits:?}");
    }
}

fortis_testkit::case_tests!("effects/blocking_work.json", check;
    wrapper_nonshareable,
    wrapper_nested,
    compose_nonshareable,
    compose_made_inside,
    field_work,
    no_lambda,
    literal_capture_nonshareable,
    pick_ok,
    nested_pick_ok,
    compose_ok,
    compose_shared_capture_ok,
    literal_ok,
);
