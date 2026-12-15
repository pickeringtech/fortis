//! X-1419: the mail kit's addresses, the checks a message passes and how it is written, fortis-runtime's mail.rs
//! against the shared tables tests/cases/mail/address.json and write.json, which tests/python/mail_kit/test_writing.py
//! reads too (its docstring says what a row holds).
use fortis_runtime::mail::{self, Draft, File, Mailbox, Payload};
use fortis_testkit::Json;

fn text<'a>(j: &'a Json, key: &str) -> &'a str {
    j.get(key).and_then(Json::as_str).unwrap_or_else(|| panic!("no `{key}`"))
}

fn mailbox(b: &Json) -> Mailbox {
    Mailbox { address: text(b, "address").into(), name: b.get("name").and_then(Json::as_str).map(String::from) }
}

fn mailboxes(m: &Json, key: &str) -> Vec<Mailbox> {
    m.get(key).and_then(Json::as_arr).map(|a| a.iter().map(mailbox).collect()).unwrap_or_default()
}

fn draft(m: &Json) -> Draft {
    let files = m.get("attachments").and_then(Json::as_arr).map(|a| a.iter().map(|f| File {
        name: text(f, "name").into(),
        content_type: text(f, "contentType").into(),
        content: match f.get("bytes").and_then(Json::as_arr) {
            Some(b) => b.iter().map(|x| match x { Json::Int(n) => *n as u8, _ => panic!("a byte") }).collect(),
            None => text(f, "content").as_bytes().to_vec(),
        },
    }).collect()).unwrap_or_default();
    Draft {
        sender: mailbox(m.get("sender").unwrap()),
        to: mailboxes(m, "to"),
        cc: mailboxes(m, "cc"),
        bcc: mailboxes(m, "bcc"),
        reply_to: m.get("replyTo").map(mailbox),
        subject: text(m, "subject").into(),
        text: text(m, "text").into(),
        html: m.get("html").and_then(Json::as_str).map(String::from),
        attachments: files,
        headers: m.get("headers").and_then(Json::as_arr).map(|a| a.iter().map(|h| {
            let p = h.as_arr().unwrap();
            (p[0].as_str().unwrap().to_string(), p[1].as_str().unwrap().to_string())
        }).collect()).unwrap_or_default(),
    }
}

fn written(input: &Json) -> Json {
    let m = input.get("message").unwrap();
    let int = |k: &str| match input.get(k) { Some(Json::Int(n)) => *n, _ => panic!("no `{k}`") };
    match mail::write(&draft(m), &mail::date(int("date")), &mail::message_id(Some(int("number") as u64), text(m.get("sender").unwrap(), "address"))) {
        Ok(w) => Json::Obj([("recipients".to_string(), Json::Arr(w.recipients.iter().map(|r| Json::str(r)).collect())), ("data".to_string(), Json::str(w.data))].into_iter().collect()),
        Err(r) => {
            let field = r.payload.iter().find_map(|(k, v)| match (k, v) { (&"field", Payload::Text(t)) => Some(t.clone()), _ => None }).unwrap_or_default();
            Json::Obj([("code".to_string(), Json::str(r.code)), ("field".to_string(), Json::str(field))].into_iter().collect())
        }
    }
}

#[test]
fn every_address_row() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("mail/address.json") {
        let t = text(&row.input, "text");
        let got = match mail::parse_address(t) {
            Ok(a) => a == t,
            Err(r) => {
                assert!(r.code == mail::BAD_ADDRESS && r.payload.is_empty(), "{}: the text is personal data, never kept", row.name);
                false
            }
        };
        if Json::Bool(got) != row.expect {
            failed.push(format!("{}: {t:?} gave {got}", row.name));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn every_writing_row() {
    let mut failed = Vec::new();
    let rows = fortis_testkit::read_cases("mail/write.json");
    assert!(rows.len() > 50);
    for row in rows {
        let got = written(&row.input);
        if got != row.expect {
            failed.push(format!("{}: gave {}", row.name, got.to_line()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn an_outbox_counts_only_what_it_keeps() {
    let outbox = mail::outbox();
    let s = mail::Settings { outbox: Some(outbox.clone()), ..mail::Settings::default() };
    let good = Draft { sender: Mailbox { address: "orders@shop.example".into(), name: None }, to: vec![Mailbox { address: "ada@example.com".into(), name: None }], subject: "Hi".into(), text: "Hi".into(), ..Draft::default() };
    let bad = Draft { to: vec![], ..good.clone() };
    mail::send(&s, &good, 0).unwrap();
    assert_eq!(mail::send(&s, &bad, 0).unwrap_err().code, mail::BAD_MESSAGE);
    mail::send(&s, &good, 0).unwrap();
    let ids: Vec<String> = mail::sent(&outbox).iter().map(|w| w.data.split("Message-ID: <").nth(1).unwrap()[..32].to_string()).collect();
    assert_eq!(ids, vec![format!("{:032x}", 1), format!("{:032x}", 2)]);
}

#[test]
fn a_message_past_the_limit_is_not_kept() {
    let outbox = mail::outbox();
    let s = mail::Settings { outbox: Some(outbox.clone()), max_size: 1024, ..mail::Settings::default() };
    let big = Draft { sender: Mailbox { address: "orders@shop.example".into(), name: None }, to: vec![Mailbox { address: "ada@example.com".into(), name: None }], subject: "Hi".into(), text: "x".repeat(2000), ..Draft::default() };
    let e = mail::send(&s, &big, 0).unwrap_err();
    assert_eq!((e.code, e.payload), (mail::TOO_LARGE, vec![("limit", Payload::Int(1024))]));
    assert!(mail::sent(&outbox).is_empty());
}

#[test]
fn a_server_mailers_ids_are_random() {
    let (a, b) = (mail::message_id(None, "orders@shop.example"), mail::message_id(None, "orders@shop.example"));
    assert_ne!(a, b);
    assert!(a.len() == 32 + "@shop.example".len() && a[..32].bytes().all(|c| c.is_ascii_hexdigit()) && a.ends_with("@shop.example"));
}

#[test]
fn settings() {
    let bad = |host: &str, security: mail::Security, user: Option<&str>, hello: &str| {
        mail::create(host, 587, security, user.map(String::from), user.map(|_| "secret".to_string()), hello, false, None).err().map(|r| r.payload)
    };
    let field = |f: &str| Some(vec![("field", Payload::Text(f.into()))]);
    assert_eq!(bad("127.0.0.1", mail::Security::Plain, Some("user"), "localhost"), field("login"));
    for host in ["", "smtp.example.com:587", "smtp://example.com", "a b"] {
        assert_eq!(bad(host, mail::Security::StartTls, None, "localhost"), field("host"), "{host}");
    }
    for name in ["localhost", "mail.example.com", "[192.0.2.1]", "[IPv6:2001:db8::1]"] {
        assert_eq!(bad("smtp.example.com", mail::Security::StartTls, None, name), None, "{name}");
    }
    for name in ["", "a b", "[192.0.2]", "[2001:db8::1]", "-bad.example"] {
        assert_eq!(bad("smtp.example.com", mail::Security::StartTls, None, name), field("hello"), "{name}");
    }
}

/// tests/cases/mail/settings.json, which tests/python/mail_kit/test_writing.py reads too: `Mailer.create`'s settings
/// made, or the field it refuses (D-2904, D-3075, D-3076).
#[test]
fn settings_table() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("mail/settings.json") {
        let i = &row.input;
        let security = mail::Security::of(text(i, "security"));
        let user = i.get("user").and_then(Json::as_str).map(String::from);
        let password = i.get("password").and_then(Json::as_str).map(String::from);
        let got = match mail::create(text(i, "host"), 587, security, user, password, text(i, "hello"), false, None) {
            Ok(_) => Json::Obj([("ok".to_string(), Json::Bool(true))].into_iter().collect()),
            Err(r) => {
                let field = r.payload.iter().find(|(k, _)| *k == "field").map(|(_, v)| match v { Payload::Text(t) => t.clone(), Payload::Int(n) => n.to_string() });
                Json::Obj([("field".to_string(), Json::str(field.unwrap_or_default()))].into_iter().collect())
            }
        };
        if got != row.expect {
            failed.push(format!("{}: gave {}", row.name, got.to_line()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
