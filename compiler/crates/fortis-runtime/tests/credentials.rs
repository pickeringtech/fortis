//! v0.3 R19 (X-929): the headers a request's `Credentials` hold, by the dispatcher's rule, over the table
//! `tests/python/http_kit/test_credentials.py` reads too (tests/cases/http/credentials.json); and which requests a
//! backend asks its authenticator about (`needs_caller`).
use fortis_runtime::dispatch::{credential_headers, needs_caller, Kind, Route, Segment};
use fortis_testkit::Json;

fn pairs(j: &Json) -> Vec<(String, String)> {
    j.as_arr().unwrap().iter().map(|p| {
        let p = p.as_arr().unwrap();
        (p[0].as_str().unwrap().to_string(), p[1].as_str().unwrap().to_string())
    }).collect()
}

fn check(input: &Json, expect: &Json) {
    assert_eq!(credential_headers(&pairs(input)), pairs(expect));
}

fortis_testkit::case_tests!("http/credentials.json", check;
    names_in_lower_case,
    a_name_sent_twice_is_joined,
    values_are_kept_as_sent,
    only_ascii_letters_are_lowered,
    no_headers,
);

fn route(path: &str, auth: bool) -> Route {
    Route {
            limits: Default::default(), page: false, upload: false,
        method: "GET".into(),
        template: format!("/{path}"),
        segments: vec![Segment::Literal(path.into())],
        kind: Kind::Handler,
        params: vec![],
        status: 200,
        responses: vec![],
        failures: vec![],
        auth,
        scopes: vec![],
    }
}

#[test]
fn needs_caller_only_for_a_route_with_auth() {
    let routes = vec![route("orders", true), route("about", false)];
    assert!(needs_caller(&routes, "GET", "/orders?page=2"));
    assert!(!needs_caller(&routes, "GET", "/about"));
    assert!(!needs_caller(&routes, "POST", "/orders"));
    assert!(!needs_caller(&routes, "GET", "/nothing"));
    assert!(!needs_caller(&routes, "GET", "/a/../orders"));
}
