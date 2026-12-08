//! Platform 4.1: the literal proof uses the same cases as both runtime URL parsers.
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
}

fortis_testkit::case_tests!("http/local_paths.json", check;
    root,
    space,
    tab,
    bad_escape,
    short_escape,
    bare_percent,
    encoded_slash,
    c1,
    c1_start,
    c1_end,
    nbsp,
    backslash,
    authority,
    dot,
    query_fragment,
    unicode,
    nul,
    unit_separator,
    del,
    relative,
    https,
    https_c1,
    javascript
);
