//! Multipart form bodies (Platform 4.2, Uploads; X-1408): the shared tables drive fortis-runtime's multipart.rs as they
//! drive interpreter/multipart.py.
use fortis_runtime::multipart::{self, NoBoundary, Outgoing};
use fortis_testkit::Json;

fn hex(s: &str) -> Vec<u8> { (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect() }
fn to_hex(b: &[u8]) -> String { b.iter().map(|c| format!("{c:02x}")).collect() }

fn body(segments: &Json) -> Vec<u8> {
    let mut out = vec![];
    for s in segments.as_arr().unwrap() {
        match s.as_str() { Some(t) => out.extend_from_slice(t.as_bytes()), None => out.extend(hex(s.get("hex").unwrap().as_str().unwrap())) }
    }
    out
}

/// What the table writes for a row: the refusal, or the parts.
fn parsed(input: &Json) -> Json {
    let headers = vec![("Content-Type".to_string(), input.get("contentType").unwrap().as_str().unwrap().to_string())];
    let b = match multipart::boundary(&headers) {
        Ok(b) => b,
        Err(NoBoundary::Unsupported) => return Json::obj([("refused", Json::str("unsupported"))]),
        Err(NoBoundary::Bad) => return Json::obj([("refused", Json::str("bad"))]),
    };
    let bytes = body(input.get("body").unwrap());
    let Some(parts) = multipart::parse(&bytes, &b) else { return Json::obj([("refused", Json::str("bad"))]) };
    let rows = parts.iter().map(|p| match &p.file_name {
        None => Json::obj([("name", Json::str(&p.name)), ("text", Json::str(p.text.clone().unwrap()))]),
        Some(f) => {
            let mut row = vec![("name", Json::str(&p.name)), ("fileName", Json::str(f)), ("file", Json::str(multipart::file_name(f))),
                ("mediaType", Json::str(multipart::media_type(p.content_type.as_deref())))];
            match std::str::from_utf8(p.data) { Ok(t) => row.push(("content", Json::str(t))), Err(_) => row.push(("hex", Json::str(to_hex(p.data)))) }
            if p.absent() { row.push(("absent", Json::Bool(true))); }
            Json::obj(row)
        }
    }).collect();
    Json::obj([("parts", Json::Arr(rows))])
}

#[test]
fn every_body_of_the_shared_table() {
    let rows = fortis_testkit::read_cases("forms/multipart.json");
    assert!(rows.len() > 80);
    for row in rows {
        let got = parsed(&row.input);
        match row.expect.get("count").and_then(Json::as_i64) {
            Some(n) => assert_eq!(got.get("parts").and_then(Json::as_arr).map(Vec::len), Some(n as usize), "{}", row.name),
            None => assert_eq!(got, row.expect, "{}", row.name),
        }
    }
}

#[test]
fn every_signature_of_the_shared_table() {
    for row in fortis_testkit::read_cases("forms/signatures.json") {
        let got = multipart::detected_type(&hex(row.input.get("hex").unwrap().as_str().unwrap()));
        assert_eq!(got.map(Json::str).unwrap_or(Json::Null), *row.expect.get("type").unwrap(), "{}", row.name);
    }
}

#[test]
fn limits_are_written_in_whole_units() {
    for (n, text) in [(5242880, "5 MiB"), (1048576, "1 MiB"), (1024, "1 KiB"), (1536, "1536 bytes"), (3072, "3 KiB"), (1000, "1000 bytes"), (1, "1 byte"), (0, "0 bytes")] {
        assert_eq!(multipart::limit_text(n), text);
    }
}

#[test]
fn an_encoded_body_parses_back() {
    let parts = vec![
        Outgoing { name: "title".into(), file_name: None, media_type: String::new(), data: b"a\"b\r\nc".to_vec() },
        Outgoing { name: "file".into(), file_name: Some("x\".csv".into()), media_type: "text/csv".into(), data: b"--fortis-form-0\r\n".to_vec() },
    ];
    let (kind, body) = multipart::encode(&parts);
    assert_eq!(kind, "multipart/form-data; boundary=fortis-form-1");
    let b = multipart::boundary(&[("Content-Type".into(), kind)]).unwrap();
    let got: Vec<_> = multipart::parse(&body, &b).unwrap().into_iter().map(|p| (p.name, p.file_name, p.data.to_vec())).collect();
    assert_eq!(got, vec![("title".into(), None, b"a\"b\r\nc".to_vec()), ("file".into(), Some("x\".csv".into()), b"--fortis-form-0\r\n".to_vec())]);
}

#[test]
fn the_client_writes_the_shared_tables_bytes() {
    for row in fortis_testkit::read_cases("http/multipart_client.json") {
        let parts: Vec<Outgoing> = row.input.get("parts").unwrap().as_arr().unwrap().iter().map(|p| Outgoing {
            name: p.get("name").unwrap().as_str().unwrap().into(),
            file_name: p.get("fileName").and_then(Json::as_str).map(str::to_string),
            media_type: p.get("mediaType").and_then(Json::as_str).unwrap_or("").into(),
            data: p.get("content").or(p.get("text")).unwrap().as_str().unwrap().as_bytes().to_vec(),
        }).collect();
        let (kind, body) = multipart::encode(&parts);
        assert_eq!(kind, row.expect.get("contentType").unwrap().as_str().unwrap(), "{}", row.name);
        assert_eq!(String::from_utf8(body.clone()).unwrap(), row.expect.get("body").unwrap().as_str().unwrap(), "{}", row.name);
        let b = multipart::boundary(&[("Content-Type".into(), kind)]).unwrap();
        let got: Vec<_> = multipart::parse(&body, &b).unwrap().into_iter().map(|p| (p.name, p.file_name, p.data.to_vec())).collect();
        assert_eq!(got, parts.into_iter().map(|p| (p.name, p.file_name, p.data)).collect::<Vec<_>>(), "{}", row.name);
    }
}
