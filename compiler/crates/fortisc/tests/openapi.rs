//! `fortisc openapi` (Platform 4.4; X-1409, PLAT-04-11), through the command a user runs:
//!
//! - the golden documents (tests/cases/openapi/documents/): each service's document byte for byte, the same bytes on a
//!   second run, and `--check` holding a committed document to them;
//! - the type table (tests/cases/openapi/schemas.json): each Fortis type's JSON Schema, read from one program whose
//!   routes take a value of each;
//! - the refusals (tests/cases/openapi/refusals.json): each program `fortis check` accepts and the document cannot
//!   describe, with its `E-HTTP-006` records;
//! - the command's exit statuses: 0, 1 (a refusal, a failed check, a document behind) and 2 (an invalid invocation).
//!
//! `FORTIS_OPENAPI_WRITE=1` writes the golden documents instead of comparing them.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use fortis_openapi::write::J as Json;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// A loaded machine may take a while to check a showcase.
const LIMIT: Duration = Duration::from_secs(600);

fn fortisc(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.current_dir(root()).arg("openapi").args(args).arg("--format").arg("json");
    fortis_testkit::process::output_within(&mut c, LIMIT)
}

fn check(path: &Path) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.current_dir(root()).arg("check").arg(path).arg("--format").arg("json");
    fortis_testkit::process::output_within(&mut c, LIMIT)
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A scratch directory of its own, removed when dropped: two runs at once never share one.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("fortisc-openapi-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The golden documents: each name and the program it describes.
const GOLDEN: &[(&str, &str)] = &[
    ("http_dispatch_ok", "conformance/programs/http_dispatch_ok.ft"),
    ("showcase.persistent", "examples/showcase/v0.3.1-persistent-orders"),
    ("showcase.shop", "examples/showcase/v0.5.0-shop"),
    ("showcase.quotes", "examples/showcase/v0.7.0-quotes"),
    ("openapi.types", "conformance/packages/openapi.types"),
    ("openapi.auth", "conformance/packages/openapi.auth"),
    // an issuer's tokens: the 503 `auth.keys_unavailable` a problem on a page route too (D-2879)
    ("openapi.issuer", "conformance/packages/openapi.issuer"),
    // coerced parameters: the accepted types, each coercion named, its codes among the 422's (LR 8.5; X-1413)
    ("openapi.coercions", "conformance/programs/http_coerce_served.ft"),
];

fn documents() -> PathBuf {
    root().join("tests/cases/openapi/documents")
}

#[test]
fn every_golden_document_is_written_byte_for_byte_and_again_the_same() {
    let write = std::env::var("FORTIS_OPENAPI_WRITE").is_ok_and(|v| v == "1");
    for (name, program) in GOLDEN {
        let first = fortisc(&[program]);
        assert_eq!(first.status.code(), Some(0), "{program}: {}", text(&first.stderr));
        let second = fortisc(&[program]);
        assert_eq!(first.stdout, second.stdout, "{program}: a second run wrote other bytes");
        let golden = documents().join(format!("{name}.json"));
        if write {
            std::fs::write(&golden, &first.stdout).unwrap();
            continue;
        }
        let held = std::fs::read(&golden).unwrap_or_default();
        assert!(held == first.stdout, "{program}: the document is not {}; FORTIS_OPENAPI_WRITE=1 writes it", golden.display());
        // the document is JSON, and names the pinned version
        let doc = Json::parse(&text(&first.stdout)).unwrap();
        assert_eq!(doc.get("openapi").and_then(|v| v.as_str()), Some("3.1.1"));
        // the schemes listed are exactly those an operation names
        let mut named: Vec<String> = Vec::new();
        for (_, item) in doc.get("paths").and_then(|p| p.as_obj()).unwrap() {
            for (_, op) in item.as_obj().unwrap() {
                for alternative in op.get("security").and_then(|s| s.as_arr()).map_or(&[][..], |a| a.as_slice()) {
                    named.extend(alternative.as_obj().unwrap().iter().map(|(k, _)| k.clone()));
                }
            }
        }
        named.sort();
        named.dedup();
        let mut listed: Vec<String> = doc.get("components").and_then(|c| c.get("securitySchemes")).and_then(|s| s.as_obj()).map_or(vec![], |s| s.iter().map(|(k, _)| k.clone()).collect());
        listed.sort();
        assert_eq!(listed, named, "{program}: the schemes listed and the schemes the operations name");
    }
}

#[test]
fn check_holds_a_committed_document_to_the_program() {
    let (_, program) = GOLDEN[0];
    let golden = documents().join(format!("{}.json", GOLDEN[0].0));
    let held = fortisc(&[program, "--check", golden.to_str().unwrap()]);
    assert_eq!(held.status.code(), Some(0), "{}", text(&held.stderr));
    assert!(held.stdout.is_empty());
    let scratch = Scratch::new("check");
    let behind = scratch.file("openapi.json", &std::fs::read_to_string(&golden).unwrap().replace("\"3.1.1\"", "\"3.1.0\""));
    let stale = fortisc(&[program, "--check", behind.to_str().unwrap()]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(stale.stdout.is_empty());
    let line = text(&stale.stderr);
    assert!(line.contains("is not the OpenAPI document of Store") && line.contains(&format!("fortis openapi {program} --out ")), "{line}");
    // a file that is not there is behind too
    let missing = fortisc(&[program, "--check", scratch.0.join("none.json").to_str().unwrap()]);
    assert_eq!(missing.status.code(), Some(1));
    // --out writes the document, and nothing to standard output
    let out = scratch.0.join("written.json");
    let written = fortisc(&[program, "--out", out.to_str().unwrap()]);
    assert_eq!(written.status.code(), Some(0));
    assert!(written.stdout.is_empty());
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&golden).unwrap());
}

#[test]
fn an_invalid_invocation_is_exit_status_2_and_a_refused_program_1() {
    let (_, program) = GOLDEN[0];
    let scratch = Scratch::new("usage");
    let out = scratch.0.join("a.json");
    for args in [vec![program, "--out", out.to_str().unwrap(), "--check", out.to_str().unwrap()], vec![], vec![program, program], vec!["no/such/program.ft"], vec![program, "--colour"], vec![program, "--out"]] {
        let o = fortisc(&args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", text(&o.stderr));
        assert!(o.stdout.is_empty(), "{args:?}");
    }
    // no head: nothing to describe
    let plain = scratch.file("plain.ft", "func main() {\n}\n");
    let o = fortisc(&[plain.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o.stderr).contains("declares no application head"));
    // a program the check refuses: its records on standard error, no document
    let wrong = scratch.file("wrong.ft", "func main() {\n  let x: Int = \"no\"\n}\n");
    let o = fortisc(&[wrong.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
    let first = text(&o.stderr).lines().next().map(|l| Json::parse(l).unwrap()).unwrap();
    assert_eq!(first.get("code").and_then(|c| c.as_str()), Some("E-TYP-040"));
}

#[test]
fn a_program_of_two_heads_names_the_one_it_describes() {
    let program = "conformance/packages/exec.two.applications";
    let o = fortisc(&[program]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o.stderr));
    assert!(text(&o.stderr).contains("--application NAME"));
    let heads: Vec<String> = text(&o.stderr).split('(').nth(1).unwrap_or("").split(')').next().unwrap_or("").split(", ").map(String::from).collect();
    assert!(heads.len() >= 2, "{heads:?}");
    for head in &heads {
        let o = fortisc(&[program, "--application", head]);
        assert_eq!(o.status.code(), Some(0), "{head}: {}", text(&o.stderr));
        let doc = Json::parse(&text(&o.stdout)).unwrap();
        assert_eq!(doc.get("info").and_then(|i| i.get("title")).and_then(|t| t.as_str()), Some(head.as_str()));
    }
    let o = fortisc(&[program, "--application", "Nothing"]);
    assert_eq!(o.status.code(), Some(2));
}

fn table(name: &str) -> Json {
    Json::parse(&std::fs::read_to_string(root().join("tests/cases/openapi").join(name)).unwrap()).unwrap()
}

#[test]
fn each_refusal_is_e_http_006_from_the_command_alone() {
    let scratch = Scratch::new("refusals");
    for case in table("refusals.json").as_arr().unwrap() {
        let name = case.get("name").and_then(|n| n.as_str()).unwrap();
        let program = scratch.file(&format!("{name}.ft"), case.get("source").and_then(|s| s.as_str()).unwrap());
        // `fortis check` accepts it (the owner's decision of 9 December, Q1.3)
        let checked = check(&program);
        assert_eq!(checked.status.code(), Some(0), "{name}: {}", text(&checked.stdout));
        let o = fortisc(&[program.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(1), "{name}");
        assert!(o.stdout.is_empty(), "{name}");
        let got: Vec<Json> = text(&o.stderr).lines().map(|l| Json::parse(l).unwrap()).collect();
        let field = |g: &Json, key: &str| g.get("fields").and_then(|f| f.get(key)).cloned();
        let want = case.get("records").and_then(|r| r.as_arr()).unwrap();
        assert_eq!(got.len(), want.len(), "{name}: {}", text(&o.stderr));
        for (g, w) in got.iter().zip(want) {
            assert_eq!(g.get("code").and_then(|c| c.as_str()), Some("E-HTTP-006"), "{name}");
            assert_eq!(g.get("rule").and_then(|c| c.as_str()), Some("PLAT-04-11"), "{name}");
            for key in ["line", "column"] {
                assert_eq!(g.get(key), w.get(key), "{name}: {key}");
            }
            for key in ["endpoint", "route", "subject"] {
                assert_eq!(field(g, key).as_ref(), w.get(key), "{name}: {key}");
            }
            let message = g.get("message").and_then(|m| m.as_str()).unwrap_or("");
            assert!(message.contains(w.get("says").and_then(|s| s.as_str()).unwrap()), "{name}: {message}");
        }
    }
}

/// The type table's program: one route per row, each taking a `value` of the row's type.
fn table_program(t: &Json) -> String {
    let rows = t.get("rows").and_then(|r| r.as_arr()).unwrap();
    let mut s = String::from("import fortis.host { Network }\nimport fortis.http.server { PublicApi, post }\n\n");
    s.push_str(t.get("declarations").and_then(|d| d.as_str()).unwrap());
    s.push_str("\nexport class Rows {\n  n: Int\n");
    for (i, row) in rows.iter().enumerate() {
        let ty = row.get("type").and_then(|t| t.as_str()).unwrap();
        let lenient = if row.get("lenient").is_some() { ", lenient: { value: true }" } else { "" };
        s.push_str(&format!("\n  @post(\"/rows/{i}\"{lenient})\n  PublicApi func row{i}(self, value: {ty}) Int => 1\n"));
    }
    s.push_str("}\n\napplication Table {\n  state: Rows\n  routes: [");
    s.push_str(&(0..rows.len()).map(|i| format!("Rows.row{i}")).collect::<Vec<_>>().join(", "));
    s.push_str("]\n}\n\ntry func main(network: Network) {\n  Table.run(network, state: Rows(n: 1)) or fail\n}\n");
    s
}

#[test]
fn each_type_has_the_schema_of_its_wire_text() {
    let t = table("schemas.json");
    let scratch = Scratch::new("schemas");
    let program = scratch.file("table.ft", &table_program(&t));
    let o = fortisc(&[program.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let doc = Json::parse(&text(&o.stdout)).unwrap();
    for (i, row) in t.get("rows").and_then(|r| r.as_arr()).unwrap().iter().enumerate() {
        let ty = row.get("type").and_then(|t| t.as_str()).unwrap();
        let op = doc.get("paths").and_then(|p| p.get(&format!("/rows/{i}"))).and_then(|p| p.get("post")).unwrap();
        let body = op.get("requestBody").and_then(|b| b.get("content")).and_then(|c| c.get("application/json")).and_then(|c| c.get("schema")).unwrap();
        // a class parameter takes the whole body; any other is the body's member `value`
        let got = if row.get("whole").is_some() { body.clone() } else { body.get("properties").and_then(|p| p.get("value")).cloned().unwrap() };
        assert!(got.same(row.get("schema").unwrap()), "{ty}: {}", got.line());
    }
    let components = doc.get("components").and_then(|c| c.get("schemas")).unwrap();
    for (name, want) in t.get("components").and_then(|c| c.as_obj()).unwrap() {
        assert!(components.get(name).is_some_and(|c| c.same(want)), "component {name}: {}", components.get(name).map_or(String::new(), |c| c.line()));
    }
}
