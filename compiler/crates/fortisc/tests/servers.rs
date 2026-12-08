//! v0.9 R9, R10: `fortisc lsp` and `fortisc mcp` give `fortisc check DIR`'s records, through the commands
//! themselves over their standard input and output, on three corpus packages: one with package dependencies, one
//! with an architecture record and one with project lint settings (conformance/tools/lsp_check.py and mcp_check.py
//! run every package).
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use fortis_diag::Json;

const PACKAGES: [&str; 3] = ["acme.app", "architecture.application-adapter", "t6.lint.strict"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()
}

fn checked(dir: &Path) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(dir).output().unwrap();
    let mut lines: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(|l| Json::parse(l).unwrap().to_line()).collect();
    lines.sort();
    lines
}

fn first_module(dir: &Path) -> PathBuf {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir.join("src")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "ft")).collect();
    found.sort();
    found.remove(0)
}

fn frame(m: &Json) -> Vec<u8> {
    let body = m.to_line();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

fn read_frame(r: &mut impl BufRead) -> Option<Json> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            length = v.trim().parse().ok();
        }
    }
    let mut body = vec![0; length?];
    r.read_exact(&mut body).ok()?;
    Json::parse(&String::from_utf8(body).ok()?).ok()
}

/// A client's URI for a file: `file:///srv/a/b.ft`, and on Windows `file:///C:/a/b.ft`, as Python's `Path.as_uri`
/// writes it (D-2220).
fn uri(p: &Path) -> String {
    let path = p.display().to_string().replace('\\', "/");
    format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" })
}

#[test]
fn the_language_server_publishes_the_check_records() {
    let root = root();
    let mut input = Vec::new();
    let msg = |id: Option<i64>, method: &str, params: Json| {
        let mut m = vec![("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)];
        if let Some(id) = id {
            m.push(("id", Json::Int(id)));
        }
        Json::obj(m)
    };
    input.extend(frame(&msg(Some(1), "initialize", Json::obj([("capabilities", Json::obj(Vec::<(String, Json)>::new()))]))));
    input.extend(frame(&msg(None, "initialized", Json::obj(Vec::<(String, Json)>::new()))));
    for (i, p) in PACKAGES.iter().enumerate() {
        let module = first_module(&root.join("conformance/packages").join(p));
        let text = std::fs::read_to_string(&module).unwrap();
        let td = Json::obj([("uri", Json::str(uri(&module))), ("languageId", Json::str("fortis")), ("version", Json::Int(1)), ("text", Json::str(text))]);
        input.extend(frame(&msg(None, "textDocument/didOpen", Json::obj([("textDocument", td)]))));
        // a request is answered after the changes before it are checked and published
        input.extend(frame(&msg(Some(10 + i as i64), "textDocument/documentSymbol", Json::obj([("textDocument", Json::obj([("uri", Json::str(uri(&module)))]))]))));
        input.extend(frame(&msg(None, "textDocument/didClose", Json::obj([("textDocument", Json::obj([("uri", Json::str(uri(&module)))]))]))));
    }
    input.extend(frame(&msg(Some(2), "shutdown", Json::Null)));
    input.extend(frame(&msg(None, "exit", Json::Null)));
    let mut child = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("lsp").current_dir(&root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    // the diagnostics shown for each URI when each package's request is answered
    let mut shown: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut per_package = Vec::new();
    while let Some(m) = read_frame(&mut out) {
        if m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics") {
            let p = m.get("params").unwrap();
            let data = p.get("diagnostics").and_then(Json::as_arr).unwrap().iter().map(|d| d.get("data").unwrap().to_line()).collect();
            shown.insert(p.get("uri").and_then(Json::as_str).unwrap().to_string(), data);
        } else if m.get("id").and_then(Json::as_i64).is_some_and(|id| id >= 10) {
            let mut all: Vec<String> = shown.values().flatten().cloned().collect();
            all.sort();
            per_package.push(all);
        }
    }
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert_eq!(per_package.len(), PACKAGES.len());
    for (p, got) in PACKAGES.iter().zip(per_package) {
        let want = checked(&root.join("conformance/packages").join(p));
        assert!(!want.is_empty(), "{p}");
        assert_eq!(got, want, "{p}");
    }
    // every package closed: nothing shown
    assert!(shown.values().all(Vec::is_empty), "{shown:?}");
}

#[test]
fn the_mcp_check_tool_gives_the_check_records() {
    let root = root();
    for p in PACKAGES {
        let dir = root.join("conformance/packages").join(p);
        let mut child = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("mcp").arg(&dir).current_dir(&root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"initialize\", \"params\": {{\"protocolVersion\": \"2025-06-18\", \"capabilities\": {{}}, \"clientInfo\": {{\"name\": \"t\", \"version\": \"1\"}}}}}}").unwrap();
        writeln!(stdin, "{{\"jsonrpc\": \"2.0\", \"method\": \"notifications/initialized\"}}").unwrap();
        writeln!(stdin, "{{\"jsonrpc\": \"2.0\", \"id\": 2, \"method\": \"tools/call\", \"params\": {{\"name\": \"check\", \"arguments\": {{}}}}}}").unwrap();
        drop(stdin);
        let lines: Vec<Json> = BufReader::new(child.stdout.take().unwrap()).lines().map(|l| Json::parse(&l.unwrap()).unwrap()).collect();
        assert_eq!(child.wait().unwrap().code(), Some(0), "{p}");
        assert_eq!(lines.len(), 2, "{p}");
        let content = lines[1].get("result").and_then(|r| r.get("structuredContent")).unwrap();
        let mut got: Vec<String> = content.get("records").and_then(Json::as_arr).unwrap().iter().map(Json::to_line).collect();
        got.sort();
        assert_eq!(got, checked(&dir), "{p}");
        assert_eq!(content.get("snapshot").and_then(Json::as_str).map(str::len), Some(64), "{p}");
    }
}
