//! X-950 (W4): where a host listens, over the table interpreter/intrinsics.py's `listen_address` shares
//! (tests/cases/http/listen.json): loopback unless the call names another IPv4 or IPv6 literal, and loopback for a
//! test's `Network` whatever it names; anything that is no IP literal is None (`runtime.port_unavailable`).
use fortis_runtime::lifecycle::listen_address;
use fortis_testkit::Json;

#[test]
fn every_row_of_the_shared_table() {
    let rows = fortis_testkit::read_cases("http/listen.json");
    let failures: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let loopback = r.input.get("loopback").and_then(Json::as_bool).unwrap();
            let address = r.input.get("address").and_then(Json::as_str).unwrap();
            let got = listen_address(loopback, address).map_or(Json::Null, |a| Json::str(&a.to_string()));
            (got != r.expect).then(|| format!("{}: got {}, expected {}", r.name, got.to_line(), r.expect.to_line()))
        })
        .collect();
    assert!(failures.is_empty(), "{} of {} rows differ:\n{}", failures.len(), rows.len(), failures.join("\n"));
}
