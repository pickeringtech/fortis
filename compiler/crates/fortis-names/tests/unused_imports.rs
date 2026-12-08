//! LR 4.3-4.5: resolve names against in-memory module signatures.
use std::collections::BTreeMap;
use std::sync::Arc;
use fortis_names::{Library, library::LibraryModule, resolver::Resolver};
use fortis_syntax::{parse_module, view::N};
use fortis_testkit::Json;
fn library() -> Library {
    let rows = fortis_testkit::read_cases("names/modules.json");
    let Json::Obj(sources) = &rows[0].input else { panic!("modules") };
    let modules: BTreeMap<_,_> = sources.iter().map(|(name,src)| {
        let parsed = Arc::new(parse_module(src.as_str().unwrap()).unwrap());
        (name.clone(), Arc::new(LibraryModule::new(name, "fortis", parsed, None)))
    }).collect();
    Library { modules, test_modules: Default::default(), test_files: Default::default() }
}
fn check(input: &Json, expect: &Json) {
    let lib = library();
    let parsed = parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let mut resolver = Resolver::new(&lib, "unit.ft", false);
    resolver.resolve_module(N::new(&parsed.root, &parsed.toks));
    let records = resolver.unused_imports(input.get("strict") == Some(&Json::Bool(true)));
    let actual = Json::Arr(records.iter().map(|r| {
        assert!(r.validate().is_empty());
        assert_eq!((r.line, r.column), (1, 8));
        Json::obj([("code", Json::str(&r.code)), ("severity", Json::str(r.severity)),
            ("name", r.fields.get("name").unwrap().clone()),
            ("module", r.fields.get("candidates").unwrap().as_arr().unwrap()[0].clone())])
    }).collect());
    assert_eq!(&actual, expect);
}
fortis_testkit::case_tests!("names/unused_imports.json", check;
    unused_alias,
    used_alias,
    used_type,
    used_qualified_type,
    partial_members,
    used_interpolation,
    literal_not_use,
    member_not_use,
    parameter_identity,
    strict_unused,
    prelude_implicit,
    used_constructor,
    used_contract,
    used_contract_capability,
    contract_capability_other_unused,
    used_failure_bound,
    used_aspect,
    used_member_aspect,
    used_aspect_argument,
    used_failure_map_key,
    used_member_failure_map_key,
    annotation_record_label_not_use,
    annotation_upper_label_not_use,
    used_application_caller,
    used_application_caller_alias,
    used_application_entries,
    used_named_annotation_argument,
    custom_failures_label_not_use,
    used_aspect_specialisation_head,
    used_aspect_specialisation_argument
);

#[test]
fn lint_collection_preserves_checking_and_restores_nested_scope() {
    use fortis_names::resolver::with_import_lints;
    let run = || {
        let lib = library();
        let parsed = parse_module("import acme.items\nfunc f() {}").unwrap();
        Resolver::new(&lib, "unit.ft", false).resolve_module(N::new(&parsed.root, &parsed.toks))
    };
    assert!(run().is_empty());
    assert_eq!(with_import_lints(false, run)[0].severity, "warning");
    assert_eq!(with_import_lints(true, run)[0].severity, "error");
    let outer = with_import_lints(false, || {
        assert_eq!(with_import_lints(true, run)[0].severity, "error");
        run()
    });
    assert_eq!(outer.len(), 1);
    assert_eq!(outer[0].severity, "warning");
    assert!(run().is_empty());
}

#[test]
fn explicit_package_collection_does_not_leak_into_outer_lints() {
    use fortis_names::resolver::{with_import_lints, without_import_lints};
    let records = with_import_lints(true, || without_import_lints(|| {
        let lib = library();
        let parsed = parse_module("import fortis.text\nfunc main() {}\n").unwrap();
        let mut resolver = Resolver::new(&lib, "unit.ft", false);
        resolver.resolve_module(N::new(&parsed.root, &parsed.toks));
        vec![]
    }));
    assert!(records.is_empty());
}

#[test]
fn html_binding_uses_one_import_anchor() {
    let mut lib = library();
    let parsed = Arc::new(parse_module("export class Html {}\nexport class Flow {}\nexport class Body {}\n").unwrap());
    lib.modules.insert("fortis.web.ssr".into(), Arc::new(LibraryModule::new("fortis.web.ssr", "fortis", parsed, None)));
    for (imports, expected) in [("Flow, Html, Body", vec!["Flow", "Body"]), ("Flow, Body", vec!["Body"])] {
        let parsed = parse_module(&format!("import fortis.web.ssr {{ {imports} }}\nfunc f() => ```html <p>x</p>```\n")).unwrap();
        let mut resolver = Resolver::new(&lib, "unit.ft", false);
        assert!(resolver.resolve_module(N::new(&parsed.root, &parsed.toks)).is_empty());
        let records = resolver.unused_imports(false);
        let actual: Vec<_> = records.iter().map(|r| r.fields["name"].as_str().unwrap()).collect();
        assert_eq!(actual, expected);
    }
}
