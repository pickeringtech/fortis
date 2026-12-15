//! X-1419: the mail kit's SMTP session, fortis-runtime's smtp.rs against the shared table tests/cases/mail/smtp.json
//! and the scripted server (tests/python/mail_kit/scripted_smtp.py, started here as a process of its own for each row),
//! the table interpreter/smtp.py passes (tests/python/mail_kit/test_smtp.py says what a row holds). So the VM and native
//! code send the same commands as the interpreter and meet every reply alike.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use fortis_diag::Json;
use fortis_runtime::egress::Hosts;
use fortis_runtime::mail::{self, Payload, Security, Settings, Written};
use fortis_runtime::smtp;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// The scripted server for one row, which takes one connection and then prints what it read.
struct Scripted {
    child: Child,
    out: BufReader<ChildStdout>,
    port: u16,
}

impl Scripted {
    fn start(case: &str) -> Scripted {
        let mut child = Command::new(fortis_testkit::process::python())
            .arg("-I")
            .arg(root().join("tests/python/mail_kit/scripted_smtp.py"))
            .arg(case)
            .current_dir(root())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the scripted server");
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let port = Json::parse(line.trim()).ok().and_then(|j| j.get("port").and_then(Json::as_i64)).expect("the scripted server's port") as u16;
        Scripted { child, out, port }
    }

    /// What the server read, once its script ended.
    fn sent(mut self) -> Json {
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        let _ = self.child.wait();
        Json::parse(line.trim()).ok().and_then(|j| j.get("sent").cloned()).unwrap_or(Json::Arr(vec![]))
    }
}

fn s<'a>(j: &'a Json, k: &str) -> Option<&'a str> {
    j.get(k).and_then(Json::as_str)
}

fn authority() -> String {
    let index = Json::parse(&std::fs::read_to_string(root().join("tests/fixtures/tls/material.json")).unwrap()).unwrap();
    std::fs::read_to_string(root().join("tests/fixtures/tls").join(s(&index, "authority").unwrap())).unwrap()
}

fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn run(name: &str, input: &Json) -> Json {
    let scripted = input.get("script").and_then(Json::as_arr).is_some_and(|a| !a.is_empty()).then(|| Scripted::start(name));
    let given_port = input.get("port").and_then(Json::as_i64);
    let port = match &scripted {
        Some(sc) => sc.port,
        None => given_port.map(|p| p as u16).unwrap_or_else(|| if s(input, "connect") == Some("closed") { closed_port() } else { 25 }),
    };
    let login = input.get("login").and_then(Json::as_arr).map(|l| (l[0].as_str().unwrap().to_string(), l[1].as_str().unwrap().to_string()));
    let hosts = input.get("hosts").and_then(Json::as_arr).map(|a| Hosts::narrow(None, &a.iter().map(|t| t.as_str().unwrap().to_string()).collect::<Vec<_>>()).unwrap());
    let timeout_ms = input.get("timeoutMs").and_then(Json::as_i64).unwrap_or(60_000);
    let settings = Settings {
        host: s(input, "host").unwrap_or("127.0.0.1").into(),
        port,
        security: Security::of(s(input, "security").unwrap()),
        user: login.as_ref().map(|l| l.0.clone()),
        password: login.as_ref().map(|l| l.1.clone()),
        hello: s(input, "hello").unwrap_or("localhost").into(),
        loopback: true,
        hosts,
        timeout_ns: timeout_ms as i128 * 1_000_000,
        trust: if input.get("trust") == Some(&Json::Bool(false)) { vec![] } else { vec![authority()] },
        ..Settings::default()
    };
    let m = input.get("message").unwrap();
    let written = Written {
        sender: s(m, "sender").unwrap().into(),
        recipients: m.get("recipients").and_then(Json::as_arr).unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect(),
        subject: String::new(),
        text: String::new(),
        html: None,
        attachments: vec![],
        data: s(m, "data").unwrap().into(),
        message_id: String::new(),
    };
    let outcome: Vec<(String, Json)> = match smtp::session(&settings, &written) {
        Ok(()) => vec![("outcome".into(), Json::str("sent"))],
        Err(r) => {
            let shown = given_port.is_none().then(|| port.to_string());
            let payload = r.payload.iter().map(|(k, v)| (k.to_string(), match v {
                Payload::Text(t) => Json::str(match &shown { Some(p) => t.replace(p.as_str(), "PORT"), None => t.clone() }),
                Payload::Int(n) => Json::Int(*n),
            })).collect();
            vec![("code".into(), Json::str(r.code)), ("payload".into(), Json::Obj(payload))]
        }
    };
    let sent = scripted.map_or(Json::Arr(vec![]), Scripted::sent);
    Json::Obj(std::iter::once(("sent".to_string(), sent)).chain(outcome).collect())
}

#[test]
fn every_session_row() {
    let mut failed = Vec::new();
    let rows = fortis_testkit::read_cases("mail/smtp.json");
    assert!(rows.len() > 40);
    for row in rows {
        let got = run(&row.name, &row.input);
        if got != row.expect {
            failed.push(format!("{}: gave {}", row.name, got.to_line()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn dot_stuffing() {
    assert_eq!(smtp::dot_stuffed("a\r\n.b\r\n..\r\n"), b"a\r\n..b\r\n...\r\n.\r\n".to_vec());
}

#[test]
fn a_login_never_goes_with_plain() {
    assert_eq!(mail::create("127.0.0.1", 25, Security::Plain, Some("orders".into()), Some("s3cret".into()), "localhost", true, None).unwrap_err().code, mail::BAD_SETTINGS);
}

/// `send` through a server's mailer is counted under its server and outcome; a message that fails its checks is not
/// (Platform 6.6), as tests/python/mail_kit/test_smtp.py's span and series test says for the interpreter.
#[test]
fn a_send_is_counted_under_its_outcome() {
    use fortis_runtime::mail::{Draft, Mailbox};
    let draft = Draft { sender: Mailbox { address: "orders@shop.example".into(), name: None }, to: vec![Mailbox { address: "ada@example.com".into(), name: None }], subject: "Hi".into(), text: "Hi".into(), ..Draft::default() };
    for (case, ok) in [("plain_to_a_relay", true), ("greeting_refused_for_good", false)] {
        let server = Scripted::start(case);
        let settings = Settings { host: "127.0.0.1".into(), port: server.port, security: Security::Plain, loopback: true, ..Settings::default() };
        assert_eq!(mail::send(&settings, &draft, 0).is_ok(), ok, "{case}");
        server.sent();
    }
    let unsent = Draft { to: vec![], ..draft.clone() };
    assert_eq!(mail::send(&Settings { host: "127.0.0.1".into(), port: 1, security: Security::Plain, loopback: true, ..Settings::default() }, &unsent, 0).unwrap_err().code, mail::BAD_MESSAGE);
    let text = fortis_runtime::metrics::registry().exposition();
    assert!(text.contains("mail_send_duration_seconds_count{server_address=\"127.0.0.1\",outcome=\"sent\"} 1\n"), "{text}");
    assert!(text.contains("mail_send_duration_seconds_count{server_address=\"127.0.0.1\",outcome=\"rejected\"} 1\n"), "{text}");
    assert_eq!(text.matches("mail_send_duration_seconds_count").count(), 2, "{text}");
}
