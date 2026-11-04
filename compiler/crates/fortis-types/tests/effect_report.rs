//! R30: the effect report's rows (X-855), from the case table tests/python/effect_analysis/test_effect_report.py
//! also runs; and the rows' text.
use fortis_testkit::Json;
use fortis_types::effect_report::{self, Row};

fn strings(j: &Json) -> Vec<String> {
    j.as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let (records, rows) = fortis_types::check::check_parsed_with(&parsed, "report.ft", |ty| effect_report::rows(ty, "report.ft"));
    let rejected = records.iter().any(|r| r.severity == "error");
    assert_eq!(rejected, matches!(expect.get("rejected"), Some(Json::Bool(true))), "{records:?}");
    let rows = if rejected { Vec::new() } else { rows };
    let wanted = expect.get("rows").unwrap().as_arr().unwrap();
    assert_eq!(rows.len(), wanted.len(), "{rows:?}");
    for (r, w) in rows.iter().zip(wanted) {
        let int = |k: &str| w.get(k).unwrap().as_i64().unwrap() as usize;
        let flag = |k: &str| matches!(w.get(k), Some(Json::Bool(true)));
        assert_eq!(r.name, w.get("name").unwrap().as_str().unwrap());
        assert_eq!((r.line, r.column, r.exported, r.implements), (int("line"), int("column"), flag("exported"), flag("implements")), "{}", r.name);
        assert_eq!(r.inferred, strings(w.get("inferred").unwrap()), "{}", r.name);
        assert_eq!(r.written, strings(w.get("written").unwrap()), "{}", r.name);
        assert_eq!(r.could_be, strings(w.get("could_be").unwrap()), "{}", r.name);
        assert_eq!(r.adds, strings(w.get("adds").unwrap()), "{}", r.name);
        assert_eq!(r.file, "report.ft");
    }
}

fortis_testkit::case_tests!("effects/report.json", check;
preview, contract_partial, contract_whole, written_already, pure_but_allocates, authority_parameter, dependent_operation,
observed, interface_member, implement_block, mixin_requirement, exported, lambda_excluded, callback, async_function,
enum_method, rejected);

fn row(name: &str, file: &str, inferred: &[&str], written: &[&str], adds: &[&str]) -> Row {
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut could_be = v(written);
    could_be.extend(v(adds));
    could_be.sort_by_key(|c| ["pure", "noalloc", "async", "try", "recovers"].iter().position(|m| m == c));
    Row { file: file.into(), line: 1, column: 1, name: name.into(), exported: false, implements: false, inferred: v(inferred), written: v(written), could_be, adds: v(adds) }
}

#[test]
fn the_preview_layout() {
    let rows = [row("parseLine", "m.ft", &["fail"], &["try"], &["pure"]), row("total", "m.ft", &[], &[], &["pure", "noalloc"]), row("save", "m.ft", &["io", "fail"], &["try"], &[])];
    assert_eq!(effect_report::text(&rows),
        "parseLine   inferred {fail}       written try   could be: pure try\n\
         total       inferred {}           written -     could be: pure noalloc\n\
         save        inferred {io, fail}   written try   (as written)\n");
}

#[test]
fn several_files_are_named() {
    let rows = [row("f", "a.ft", &[], &[], &[]), row("g", "b.ft", &[], &[], &[])];
    assert_eq!(effect_report::text(&rows), "a.ft\nf   inferred {}   written -   (as written)\n\nb.ft\ng   inferred {}   written -   (as written)\n");
    assert_eq!(effect_report::text(&[]), "");
}

#[test]
fn a_row_record_has_the_reference_keys() {
    let json = row("f", "a.ft", &["alloc"], &[], &["pure"]).json();
    let Json::Obj(fields) = json else { panic!() };
    assert_eq!(fields.keys().cloned().collect::<Vec<_>>(), ["adds", "column", "could_be", "exported", "file", "implements", "inferred", "kind", "line", "name", "written"]);
}
