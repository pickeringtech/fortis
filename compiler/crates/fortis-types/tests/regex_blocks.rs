//! The regex binding at the ordinary checker boundary (LR 16.2; X-1405): tests/cases/regex/blocks.json, whose
//! records the Python checker gives too, record for record.
fn check(source: &str) -> Vec<fortis_diag::Record> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let syntax = fortis_syntax::check::try_parse("regex_shared.ft", source, "module", 0);
                if !syntax.ok {
                    return syntax.records;
                }
                let p = syntax.parsed.unwrap();
                fortis_types::check::check_parsed(&p, "regex_shared.ft").into_iter().filter(|r| r.severity != "warning").collect()
            })
            .unwrap()
            .join()
            .unwrap()
    })
}

#[test]
fn shared_source_cases() {
    use fortis_diag::Json;
    let mut failures = vec![];
    for case in fortis_testkit::read_cases("regex/blocks.json") {
        let records = check(case.input.get("source").unwrap().as_str().unwrap());
        let actual = Json::Arr(
            records
                .iter()
                .map(|r| {
                    Json::obj([
                        ("code", Json::str(&r.code)),
                        ("line", Json::Int(r.line as i64)),
                        ("column", Json::Int(r.column as i64)),
                        ("message", Json::str(&r.message)),
                        ("fields", Json::Obj(r.fields.clone())),
                    ])
                })
                .collect(),
        );
        let want = case.expect.get("records").unwrap();
        if &actual != want {
            failures.push(format!("{}: expected {}, got {}", case.name, want.to_line(), actual.to_line()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The elaboration is ordinary core code: its private calls are permitted by the mark alone, so the same text written
/// in source is refused (LR 3.8), and `fortis elaborate` prints it without the mark.
#[test]
fn elaboration_prints_core_code() {
    let source = "import fortis.regex { Regex }\npure func f(t: StringView, p: StringView) Bool => ```regex (?<a>x)${p}```.matches(t)\n";
    let (text, records) = fortis_types::html::elaborate_source(source, "regex_elaborate.ft");
    assert!(records.is_empty(), "{records:?}");
    assert!(text.contains("fortisRegexBlock"), "{text}");
    assert!(text.contains("fortisText ( ( p ) )"), "{text}");
}
