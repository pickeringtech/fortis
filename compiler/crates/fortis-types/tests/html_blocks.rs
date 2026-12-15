//! HTML safety and core elaboration are tested at the ordinary checker boundary.
fn check(source: &str) -> Vec<fortis_diag::Record> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let syntax = fortis_syntax::check::try_parse("html.ft", source, "module", 0);
                if !syntax.ok {
                    return syntax.records;
                }
                let p = syntax.parsed.unwrap();
                fortis_types::check::check_parsed(&p, "html.ft")
                    .into_iter()
                    .filter(|r| r.severity != "warning")
                    .collect()
            })
            .unwrap()
            .join()
            .unwrap()
    })
}
#[test]
fn scalar_block() {
    let r=check("import fortis.web.ssr { Html, Flow }\npure func page(s: String) Html[Flow] => ```html <p>${s}</p>```\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn generated_callbacks_preserve_source_closure_summaries_and_function_effects() {
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        for (hole, source_closure) in [("1", false), ("(pure fn(n: Int) Int => n)(1)", true)] {
            let source = format!("import fortis.web.ssr {{ Html, Flow }}\npure func page() Html[Flow] => ```html <p>${{{hole}}}</p>```\n");
            let parsed = fortis_syntax::parse_module(&source).unwrap();
            let (records, summaries) = fortis_types::check::check_parsed_with(&parsed, "html.ft", |ty| ty.summaries.clone());
            assert!(records.is_empty(), "{records:?}");
            assert_eq!(summaries.contains_key("closure"), source_closure);
            if source_closure {
                let plain = fortis_syntax::parse_module(&format!("pure func plain() Int => {hole}\n")).unwrap();
                let (records, original) = fortis_types::check::check_parsed_with(&plain, "plain.ft", |ty| ty.summaries["closure"].clone());
                assert!(records.is_empty(), "{records:?}");
                assert_eq!(summaries["closure"].show(), original.show());
            }
            assert!(summaries["function page"].effects.iter().any(|(effect, _)| effect == "alloc"));
        }
    }).unwrap().join().unwrap();
}
#[test]
fn inferred_category_uses_elements_not_comment_or_attribute_text() {
    let r = check("import fortis.web.ssr { Html, Flow }\npure func page() Html[Flow] { let value = ```html <!-- <form --> <p title=\"<form\">x</p>```\n return value }\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn private_hole_stays_private() {
    let r=check("import fortis.web.ssr { Html, Flow }\npure func page(s: String) Html[Flow] => ```html ${Html[Flow](content: s)}```\n");
    assert!(r.iter().any(|r| r.code == "E-NAM-004"), "{r:?}");
}
#[test]
fn no_binding() {
    let r = check("pure func page() => ```html <p>x</p>```\n");
    assert!(r.iter().any(|r| r.code == "E-EMB-001"), "{r:?}");
}
#[test]
fn escaped_lists_and_null() {
    let r=check("import fortis.web.ssr { Html, Flow }\npure func page(xs: List[String], s: String?) Html[Flow] => ```html <p>${xs}${s}${null}</p>```\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn hostile_string_class() {
    let r=check("import fortis.web.ssr { Html, Flow }\nclass String {}\npure func page(s: String) Html[Flow] => ```html <p>${s}</p>```\n");
    assert!(r.iter().any(|r| r.code == "E-EMB-004"), "{r:?}");
}
#[test]
fn category_conversions() {
    let r=check("import fortis.web.ssr { Html, Flow, Body, Phrasing }\npure func widen(h: Html[Phrasing]) Html[Body] => copy h\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn core_names_are_hygienic() {
    let r=check("import fortis.web.ssr { Html, Flow }\nclass String {}\nclass List {}\npure func page(n: Int) Html[Flow] => ```html <p>${n}</p>```\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn shared_source_cases() {
    use fortis_diag::Json;
    let mut failures = vec![];
    for case in fortis_testkit::read_cases("html/blocks.json") {
        let records = check(case.input.get("source").unwrap().as_str().unwrap());
        let actual = Json::Arr(
            records.iter().map(|r| Json::obj([
                ("code", Json::str(&r.code)),
                ("line", Json::Int(r.line as i64)),
                ("column", Json::Int(r.column as i64)),
                ("message", Json::str(&r.message)),
                ("fields", Json::Obj(r.fields.clone())),
            ])).collect(),
        );
        let want = case.expect.get("records").unwrap();
        if &actual != want {
            failures.push(format!(
                "{}: expected {}, got {}", case.name, want.to_line(), actual.to_line()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn original_private_field_in_hole_is_refused() {
    let r=check("import fortis.web.ssr { Html, Flow }\npure func page(h: Html[Flow]) Html[Flow] => ```html ${h.content}```\n");
    assert!(r.iter().any(|r| r.code == "E-NAM-004"), "{r:?}");
}
#[test]
fn aliases_are_hygienic() {
    let r=check("import fortis.web.ssr as web\nclass Html {}\nclass Flow {}\npure func page(n: Int) web.Html[web.Flow] => ```html <p>${n}</p>```\n");
    assert!(r.is_empty(), "{r:?}");
}
#[test]
fn literal_private_scalars_never_become_holes() {
    let literal: String = (0xf0000..=0x10ffff)
        .filter_map(char::from_u32)
        .chain(std::iter::once('\u{ffff}'))
        .collect();
    let nodes = fortis_types::html::verify(
        &[literal.clone(), String::new()],
        &["String".into()],
        "Flow",
    )
    .unwrap();
    assert!(matches!(&nodes[0],fortis_types::html::Part::Text(s) if s==&literal));
}
#[test]
fn a_read_hole_finishes_before_a_later_mutation() {
    let records=check("import fortis.web.ssr { Html, Flow }\nclass Sequence { value: String\n func next(editable self) String { self.value = \"after\"\n return \"changed\" } }\nfunc render() Html[Flow] { let mut s = Sequence(value: \"before\")\n return ```html <p>${s.value}${s.next()}${s.value}</p>``` }\n");
    assert!(records.is_empty(), "{records:?}");
}

#[test]
fn bare_cr_source_cases() {
    for row in fortis_testkit::read_cases("syntax/bare_cr.json") {
        assert!(check(row.input.as_str().unwrap()).is_empty(), "{}", row.name);
    }
}

/// D-2451: a module checked twice, as a package's check checks the pages module that an application `main` starts
/// reaches, reads in the second check the elaboration the first one cached. A hole whose type the module does not
/// import (`Html[Flow]` here, with `Flow` not imported) is named in it by a name the first check's table gave the
/// type, and the second check's table gives that name the same type.
#[test]
fn a_cached_elaboration_reads_its_types_in_a_second_check() {
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        let source = "import fortis.web.ssr { Body, Html }\npure func page() Html[Body] {\n  let part = ```html <p>x</p>```\n  let body: Html[Body] = ```html <div>${part}</div>```\n  return body\n}\n";
        let parsed = fortis_syntax::parse_module(source).unwrap();
        for check in ["first", "second"] {
            let records: Vec<_> = fortis_types::check::check_parsed(&parsed, "pages.ft").into_iter().filter(|r| r.severity != "warning").collect();
            assert!(records.is_empty(), "{check} check: {records:?}");
        }
    }).unwrap().join().unwrap();
}
