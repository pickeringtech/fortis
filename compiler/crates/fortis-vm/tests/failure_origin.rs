//! D-57.1, D-57.3 (LR 10.3, 10.6): a runtime failure's record names the module, function and line where the failure
//! first appeared in the program, and cites LANG-10-07.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn origins(source: &str) -> Vec<fortis_diag::Json> {
    let program = fixture::build(source);
    let out = fortis_vm::run_main(&program, "origin.ft", &[], &Default::default());
    out.failure_lines.iter().map(|l| fortis_diag::Json::parse(l).unwrap()).collect()
}

fn origin(r: &fortis_diag::Json) -> (String, String, i64, String) {
    let o = r.get("origin").unwrap();
    let s = |k: &str| o.get(k).and_then(fortis_diag::Json::as_str).unwrap_or("").to_string();
    let line = match o.get("line") { Some(fortis_diag::Json::Int(n)) => *n, _ => -1 };
    (s("file"), s("function"), line, s("module"))
}

#[test]
fn a_declared_error_is_placed_at_its_constructor() {
    let recs = origins("error Bad {\n  code: \"o.bad\"\n}\n\ntry func half(n: Int) Int {\n  if n > 1 {\n    fail Bad()\n  }\n  return n\n}\n\ntry func main() {\n  let v = half(4) or fail\n  discard v\n}\n");
    assert_eq!(recs.len(), 1);
    assert_eq!(origin(&recs[0]), ("origin.ft".into(), "half".into(), 7, "main".into()));
    assert_eq!(recs[0].get("rule").and_then(fortis_diag::Json::as_str), Some("LANG-10-07"));
}

#[test]
fn a_library_failure_is_placed_at_the_program_expression_that_received_it() {
    let recs = origins("try func read(s: StringView) Int {\n  let n = s as Int or fail\n  return n\n}\n\ntry func main() {\n  let v = read(\"x\") or fail\n  discard v\n}\n");
    assert_eq!(recs.len(), 1);
    assert_eq!(origin(&recs[0]), ("origin.ft".into(), "read".into(), 2, "main".into()));
}
