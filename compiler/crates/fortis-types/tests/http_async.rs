//! v0.7 async HTTP routes: authority permissions, observation schemas and the blocking rule.
//! Shared with tests/python/http_kit/test_async_check.py.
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

fortis_testkit::case_tests!("http/async.json", check;
    pool_keeps_public_api,
    pool_keeps_network_authority,
    async_route_forms,
    sync_route_forms,
    async_database_stays_blocking,
    async_observe_invalid_schema,
    async_observe_optional,
    async_observe_capture_before_await
);
