use fortis_testkit::Json;
use fortis_types::api;

fn analyse(input: &Json) -> (std::collections::BTreeMap<String, api::ApiFn>, Vec<fortis_diag::Record>) {
    let strict = input.get("strict").and_then(Json::as_bool).unwrap_or(false);
    let local = input.get("local").and_then(Json::as_bool).unwrap_or(false);
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, (exported, warnings)) = if let Some(Json::Obj(modules)) = input.get("modules") {
        use std::sync::Arc;
        use fortis_names::{Libraries, Library, LibraryModule};
        use fortis_types::{decls::{Session, DeclChecker}, typer::Typer};
        let mut lib = Library::new();
        for (name, source) in modules {
            let module = Arc::new(fortis_syntax::parse_module(source.as_str().unwrap()).unwrap());
            lib.modules.insert(name.clone(), Arc::new(LibraryModule::new(&format!("{name}.ft"), "sample", module, None)));
        }
        let libs = Libraries { libs: vec![lib] };
        let session = Session::new(&libs);
        let tree = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
        let mut dc = DeclChecker::new(&session, 0, "effects.ft", "main", "");
        dc.load(tree, false);
        dc.check();
        let mut typer = Typer::new(dc);
        typer.run(tree);
        (typer.dc.records.clone(), (api::exported_typer(&typer), api::lints(&typer, tree, strict, local)))
    } else { fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| (api::exported_typer(t), api::lints(t, fortis_syntax::view::N::new(&parsed.root, &parsed.toks), strict, local))) };
    assert!(records.is_empty(), "{records:?}");
    (exported, warnings)
}

fn check(input: &Json, expect: &Json) {
    let (new, mut records) = analyse(input);
    if let Some(old) = input.get("old") {
        let mut before = input.clone();
        if let Json::Obj(fields) = &mut before { fields.insert("source".into(), old.clone()); if let Some(modules) = input.get("old_modules") { fields.insert("modules".into(), modules.clone()); } }
        records.extend(api::compare(&analyse(&before).0, &new, "effects.ft"));
    }
    let mut actual: Vec<_> = records.iter().map(|r| {
        assert_eq!(r.severity, "warning");
        format!("{}:{}", r.code, r.fields.get("violating_effect").and_then(Json::as_str).unwrap())
    }).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("warnings").unwrap().as_arr().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("effects/warnings.json", check;
removes_pure,
removes_noalloc,
adds_type_modifiers,
strengthens,
contract_is_written,
contract_removed,
private_ignored,
public_method,
new_removed_ignored,
strict_empty,
baseline_empty,
strict_one_claim,
strict_alloc,
strict_authority,
strict_callback_unknown,
strict_pure_callback,
strict_interface_no_body,
local_mutation,
local_off,
local_nested,
editable_is_not_local_binding,
imported_contract,
contract_versions_resolve_separately,
strict_observed_noalloc,
strict_generated_head
);

fn check_options(input: &Json, expect: &Json) {
    let args: Vec<_> = input.as_arr().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    let result = api::WarningOptions::parse(&args);
    if let Some(error) = expect.as_str() { assert_eq!(result.unwrap_err(), error); }
    else {
        let (opts, rest) = result.unwrap();
        assert_eq!(Json::Arr(vec![opts.baseline.map_or(Json::Null, Json::str), Json::Bool(opts.strict), Json::Bool(opts.local), Json::Arr(rest.into_iter().map(Json::str).collect())]), *expect);
    }
}
mod options {
    use super::*;
    fortis_testkit::case_tests!("effects/warning_options.json", check_options; default, all, baseline, missing, missing_next_flag, bad_level, bad_lint);
}
