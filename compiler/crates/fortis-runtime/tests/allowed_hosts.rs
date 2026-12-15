//! D-1061, X-1359: which hosts a `Network` narrowed by `allowHosts` reaches, fortis-runtime's egress.rs against the
//! shared table tests/cases/http/allowed_hosts.json, which tests/python/http_kit/test_allowed_hosts.py reads too (its
//! docstring says what a row holds).
use fortis_runtime::client::{self, Settings};
use fortis_runtime::egress::{self, Hosts};
use fortis_testkit::Json;

fn texts(list: &Json) -> Vec<String> {
    list.as_arr().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect()
}

/// `true` or `false`, or the index of the entry the last list is refused for.
fn observed(lists: &Json, host: &str) -> Result<bool, usize> {
    let mut hosts: Option<Hosts> = None;
    for list in lists.as_arr().unwrap() {
        hosts = Some(Hosts::narrow(hosts.as_ref(), &texts(list)).map_err(|bad| bad.0)?);
    }
    // a list kept as text, as the VM keeps it, is the same list
    let again = hosts.as_ref().map(|h| Hosts::narrow(None, &h.texts()).expect("a list's texts are hosts"));
    assert_eq!(again, hosts);
    Ok(egress::permits(hosts.as_ref(), host))
}

#[test]
fn every_allowed_host_row() {
    let mut failed = Vec::new();
    let rows = fortis_testkit::read_cases("http/allowed_hosts.json");
    assert!(rows.len() > 100);
    for row in rows {
        let host = row.input.get("host").and_then(Json::as_str).unwrap();
        let want = match &row.expect {
            Json::Bool(b) => Ok(*b),
            bad => Err(bad.get("bad").and_then(Json::as_i64).unwrap() as usize),
        };
        let got = observed(row.input.get("lists").unwrap(), host);
        if got != want {
            failed.push(format!("{}: {host:?} gave {got:?}, not {want:?}", row.name));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn a_network_never_narrowed_reaches_every_host() {
    for host in ["api.example.com", "127.0.0.1", "2130706433", "::1"] {
        assert!(egress::permits(None, host), "{host}");
    }
}

#[test]
fn a_refusal_shows_a_host_and_nothing_else() {
    assert_eq!(egress::shown("API.example.com"), "API.example.com");
    for text in ["user:secret@api.example.com", "https://api.example.com/?key=secret", ""] {
        assert_eq!(egress::shown(text), "");
    }
}

fn refused(settings: &Settings, target: &str) -> (&'static str, String) {
    let r = client::request(settings, "POST", target, &[("Authorization".into(), "Bearer secret".into())], "secret").unwrap_err();
    assert_eq!(r.payload.iter().map(|(k, _)| *k).collect::<Vec<_>>(), ["host"]);
    (r.code, r.payload[0].1.clone())
}

/// A listener on loopback that a refused host names sees no connection.
#[test]
fn a_refused_host_is_never_connected_to() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = |hosts: &[&str]| Settings { hosts: Some(Hosts::narrow(None, hosts).unwrap()), ..Settings::default() };
    for (hosts, host) in [(vec!["localhost"], "127.0.0.1"), (vec!["127.0.0.1"], "localhost"), (vec!["127.0.0.1"], "2130706433"), (vec!["127.0.0.1"], "127.1"), (vec![], "127.0.0.1")] {
        assert_eq!(refused(&settings(&hosts), &format!("http://{host}:{port}/")), ("network.not_allowed", format!("{host}:{port}")));
    }
    let base = Settings { hosts: Some(Hosts::narrow::<&str>(None, &[]).unwrap()), ..Settings::server(port, false) };
    assert_eq!(refused(&base, "/path"), ("network.not_allowed", format!("127.0.0.1:{port}")));
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn the_list_comes_before_a_tests_loopback() {
    let settings = Settings { loopback: true, hosts: Some(Hosts::narrow(None, &["api.example.com"]).unwrap()), ..Settings::default() };
    assert_eq!(refused(&settings, "http://localhost/").0, "network.not_allowed");
    assert_eq!(refused(&settings, "http://api.example.com/").0, "network.unreachable");
}

/// D-3134: the name every TLS client sends and checks drops the dot that may end a name, as the interpreter's does.
#[test]
fn a_name_is_checked_without_its_final_dot() {
    for (host, name) in [("mail.example.com.", "mail.example.com"), ("mail.example.com", "mail.example.com"), ("localhost.", "localhost"), ("127.0.0.1", "127.0.0.1"), ("::1", "::1")] {
        assert_eq!(fortis_runtime::egress::tls_name(host), name, "{host}");
    }
}
