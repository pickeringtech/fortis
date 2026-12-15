//! D-1182, D-2330 (LR 4.4, 9.2): a factory-only class, one with a field that is not exported and an exported
//! associated function that makes it, is constructed only in its own module: elsewhere its constructor is E-NAM-004,
//! and the record's correction writes its factory (`Client.create(…)`, `Sqlite.open(…)`, `Ticket.issue(…)`) with the
//! arguments as written. Shared with tests/python/name_rules/test_factory_classes.py.
use fortis_diag::Record;
use fortis_testkit::Json;

fn records(source: &str) -> Vec<Record> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed(&parsed, "factory.ft")
}

/// The source with each edit (on one line, as these are) applied, the last first.
fn apply(source: &str, edits: &[Json]) -> String {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut edits: Vec<(usize, usize, usize, String)> = edits
        .iter()
        .map(|e| {
            let n = |k: &str| e.get(k).and_then(Json::as_i64).unwrap() as usize;
            (n("line"), n("column"), n("end_column"), e.get("replacement").and_then(Json::as_str).unwrap().to_string())
        })
        .collect();
    edits.sort();
    for (line, column, end, replacement) in edits.into_iter().rev() {
        let chars: Vec<char> = lines[line - 1].chars().collect();
        lines[line - 1] = chars[..column - 1].iter().collect::<String>() + &replacement + &chars[end - 1..].iter().collect::<String>();
    }
    lines.join("\n")
}

fn sorted_codes(found: &[Record]) -> Vec<String> {
    let mut codes: Vec<String> = found.iter().map(|r| r.code.clone()).collect();
    codes.sort();
    codes
}

fn strings(json: &Json) -> Vec<String> {
    let mut out: Vec<String> = json.as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    out.sort();
    out
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let found = records(source);
    assert_eq!(sorted_codes(&found), strings(expect.get("codes").unwrap()), "{found:?}");
    let corrections: Vec<&Json> = found.iter().filter_map(|r| r.correction.as_ref()).collect();
    let Some(replacement) = expect.get("replacement").and_then(Json::as_str) else {
        assert!(corrections.is_empty(), "{found:?}");
        return;
    };
    assert_eq!(corrections.len(), 1, "{found:?}");
    let edits = corrections[0].get("edits").unwrap().as_arr().unwrap();
    assert_eq!(edits[0].get("replacement").and_then(Json::as_str).unwrap(), replacement);
    let fixed = apply(source, edits);
    let after = records(&fixed);
    assert!(after.iter().all(|r| r.code != "E-NAM-004"), "{fixed}: {after:?}");
    // every correction is checked once applied, so none can leave a program that does not check (the reviews of 10
    // December)
    assert_eq!(sorted_codes(&after), strings(expect.get("after").unwrap()), "{fixed}: {after:?}");
}

fortis_testkit::case_tests!("names/factory_classes.json", check;
    sqlite_constructed_with_arguments,
    sqlite_constructed_with_named_arguments,
    sqlite_constructed_through_an_alias,
    sqlite_constructed_bare,
    sqlite_constructed_then_continued,
    sqlite_opened,
    client_constructed,
    client_constructed_bare,
    client_spread_no_correction,
    client_made,
    tls_constructed,
    running_server_constructed_no_correction,
    application_constructed,
    public_problem_constructed,
    authenticator_constructed_no_correction,
    own_factory_only_class_constructs_in_its_module,
    own_class_with_open_constructed,
    shared_constructed,
    shared_of_an_authority_constructed,
    shared_made,
    mutex_constructed,
    weak_constructed_no_correction,
    atomic_int_constructed,
    builder_constructed,
    file_constructed_no_correction,
    path_constructed,
    secret_constructed_no_correction,
    postgres_constructed,
    postgres_constructed_bare,
    postgres_opened,
    int_constructed,
    int8_constructed,
    int_with_an_argument_no_correction,
    string_constructed,
    bool_constructed,
    decimal_constructed,
    float_constructed,
    list_constructed,
    list_constructed_with_items,
    map_constructed,
    set_constructed,
    duration_constructed_no_correction,
    private_field_of_a_core_type_not_spread,
    private_field_of_a_kit_class_not_spread,
    own_private_fields_spread,
    router_constructed,
    http_status_constructed,
    failure_map_constructed,
    lenient_set_constructed,
    sessions_constructed,
    safe_html_constructed,
    safe_html_of_ssr_constructed,
    flow_constructed,
    phrasing_constructed,
    items_constructed,
    rows_constructed,
    body_constructed,
    mailer_constructed,
    outbox_constructed,
);
