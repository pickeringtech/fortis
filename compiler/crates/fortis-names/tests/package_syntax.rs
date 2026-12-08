//! D-1757 (X-1226), D-1767: a package module is judged as a lone file is, on both checkers, however it is reached:
//! its modifiers (E-SYN-014), operator families (E-SYN-004), interpolation holes, `;` (E-SYN-001) and parse failures,
//! each record with the file's fields and correction, one record per module in package and module order
//! (tests/cases/names/package_syntax.json, shared with the reference's
//! tests/python/diagnostic_records/test_package_syntax.py).
use fortis_diag::Json;
use fortis_names::project::with_test_modules;
use fortis_names::resolve::PackageSet;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-l9-syntax-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let root = folder.join("shop");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("project.yaml"), input.get("manifest").unwrap().as_str().unwrap()).unwrap();
    if let Some(Json::Obj(files)) = input.get("files") {
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text.as_str().unwrap()).unwrap();
        }
    }
    // `projection: run` loads the package as `run` and `build` do, without its test syntax (D-1767)
    let whole = input.get("projection").and_then(|p| p.as_str()) != Some("run");
    let records: Vec<_> = with_test_modules(whole, || PackageSet::load(&root, &folder).unwrap().run()).into_iter().filter(|r| r.code.starts_with("E-SYN")).collect();
    std::fs::remove_dir_all(&folder).unwrap();
    let got: Vec<Json> = records.iter().map(|r| {
        let file = &r.file[r.file.find("shop/").unwrap() + 5..];
        let edits = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(|e| e.as_arr()).cloned().unwrap_or_default();
        for e in &edits {
            assert_eq!(e.get("file").and_then(|f| f.as_str()), Some(r.file.as_str()));
        }
        let replacement = edits.first().and_then(|e| e.get("replacement").cloned()).unwrap_or(Json::Null);
        let found = r.fields.get("found_token").cloned().unwrap_or(Json::Null);
        Json::obj([("code", Json::str(&r.code)), ("file", Json::str(file)), ("line", Json::Int(r.line as i64)), ("column", Json::Int(r.column as i64)), ("found", found), ("replacement", replacement)])
    }).collect();
    assert_eq!(Json::Arr(got), *expect.get("records").unwrap());
}

fortis_testkit::case_tests!("names/package_syntax.json", check;
    misordered_head,
    repeated_word,
    misordered_lambda_in_body,
    one_record_per_module_in_order,
    test_module_judged,
    canonical_heads_accepted,
    parse_failure_still_first,
    // the rest of a file's judgement, however the module is reached (D-1764, D-1767, D-1910)
    operator_families_judged, hole_handling_an_outcome_judged, hole_awaiting_judged, hole_modifiers_judged_at_source_column,
    hole_operator_families_judged, semicolon_between_statements_corrected, semicolon_at_line_end_deleted,
    parse_failure_names_its_tokens, keyword_as_identifier_judged, test_body_judged_in_the_run_projection,
    test_module_hole_judged, each_module_judged_in_order,
    // a `;` inside an expression gets no correction (D-1769)
    semicolon_in_a_hole_has_no_correction, semicolon_ending_a_hole_is_deleted, semicolon_in_an_argument_list_has_no_correction
);
