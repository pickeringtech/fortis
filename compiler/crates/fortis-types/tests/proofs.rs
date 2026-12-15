//! The first cut of proof inference (LR 6.3, 6.4, 6.13; X-1402): each program of tests/cases/proofs/rules.json gives the
//! checker's records as `[code, severity, line]`, the table tests/python/intervals/test_proofs.py reads too.

use fortis_diag::Json;

fn check(source: &str) -> Vec<fortis_diag::Record> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let syntax = fortis_syntax::check::try_parse("proofs.ft", source, "module", 0);
                if !syntax.ok {
                    return syntax.records;
                }
                fortis_types::check::check_parsed(&syntax.parsed.unwrap(), "proofs.ft")
            })
            .unwrap()
            .join()
            .unwrap()
    })
}

#[test]
fn shared_proof_cases() {
    let mut failures = vec![];
    for case in fortis_testkit::read_cases("proofs/rules.json") {
        let mut got: Vec<(String, String, i64)> = check(case.input.get("source").unwrap().as_str().unwrap())
            .iter()
            .map(|r| (r.code.to_string(), r.severity.to_string(), r.line as i64))
            .collect();
        got.sort();
        let mut want: Vec<(String, String, i64)> = case.expect.get("records").unwrap().as_arr().unwrap().iter().map(|r| {
            let r = r.as_arr().unwrap();
            (r[0].as_str().unwrap().to_string(), r[1].as_str().unwrap().to_string(), r[2].as_i64().unwrap())
        }).collect();
        want.sort();
        if got != want {
            failures.push(format!("{}: expected {want:?}, got {got:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let _ = Json::Null;
}
