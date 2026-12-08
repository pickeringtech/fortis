//! D-1166: which hosts a client limited to loopback may reach (a test's `Network`, R13): the shared table
//! tests/cases/http/loopback_hosts.json, which tests/python/http_kit/test_loopback_hosts.py reads too.
use fortis_testkit::Json;

#[test]
fn every_loopback_host_row() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("http/loopback_hosts.json") {
        let host = row.input.get("host").and_then(Json::as_str).unwrap();
        let want = matches!(row.expect, Json::Bool(true));
        if fortis_runtime::client::loopback_host(host) != want {
            failed.push(format!("{}: {host} should be {}", row.name, if want { "loopback" } else { "not loopback" }));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
