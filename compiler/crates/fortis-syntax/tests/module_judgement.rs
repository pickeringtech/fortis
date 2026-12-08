//! D-1767: a package module gets the judgement a lone file gets. A module that does not parse carries the file's
//! records in its `ModuleError` (`E-SYN-001` with its correction, `E-SYN-000` with its tokens), named by
//! `name_records`; one that parses is judged by `module_records` on its whole tree, its test syntax included when the
//! package's projection removed it. The package-level table is tests/cases/names/package_syntax.json.
use fortis_syntax::check::{judge_module, module_records, name_records};
use fortis_syntax::parse_module_located;
use fortis_testkit::Json;

fn without_files(records: &[fortis_diag::Record]) -> Vec<String> {
    let mut records = records.to_vec();
    name_records(&mut records, "x.ft");
    records.iter().map(|r| r.to_json_line()).collect()
}

#[test]
fn a_module_that_does_not_parse_carries_the_file_records() {
    for src in ["func main() {\n  let a = 1; let b = 2\n}\n", "func main() {\n  let x = = 1\n}\n", "func main() {\n  let match = 1\n}\n", "func main() {\n  let x = 1 ` 2\n}\n"] {
        let e = parse_module_located(src).err().expect("the module does not parse");
        assert!(!e.records.is_empty(), "{src:?}");
        assert_eq!(without_files(&e.records), without_files(&judge_module("lone.ft", src).records), "{src:?}");
    }
}

#[test]
fn name_records_names_the_record_and_its_edits() {
    let mut e = parse_module_located("func main() {\n  let a = 1; let b = 2\n}\n").err().unwrap();
    name_records(&mut e.records, "src/main.ft");
    let r = &e.records[0];
    assert_eq!((r.code.as_str(), r.file.as_str()), ("E-SYN-001", "src/main.ft"));
    let edits = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(Json::as_arr).unwrap();
    assert!(edits.iter().all(|e| e.get("file").and_then(Json::as_str) == Some("src/main.ft")));
}

#[test]
fn a_parsed_module_is_judged_after_its_grammar() {
    for (src, code) in [
        ("func f(a: Bool?, b: Bool) Bool {\n  return a ?? false || b\n}\n", "E-SYN-004"),
        ("noalloc pure func f() Int => 1\n", "E-SYN-014"),
        ("try func t() Int => 1\ntry func f() String {\n  return \"${t() or fail}\"\n}\n", "E-SYN-000"),
        ("func r(g: pure fn(Int) Int) Int => g(1)\nfunc f() String {\n  return \"${r(noalloc pure fn(n: Int) Int => n)}\"\n}\n", "E-SYN-014"),
    ] {
        let parsed = parse_module_located(src).expect("the grammar accepts it");
        let got = module_records("m.ft", &parsed, true);
        assert_eq!(got.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), vec![code], "{src:?}");
        assert_eq!(without_files(&got), without_files(&judge_module("lone.ft", src).records), "{src:?}");
    }
    assert!(module_records("m.ft", &parse_module_located("func f(a: Bool?, b: Bool) Bool => (a ?? false) || b\n").unwrap(), true).is_empty());
}

#[test]
fn a_projected_module_is_judged_whole() {
    let src = "func main() {\n}\n\ntest \"mixed\" {\n  let a: Bool? = null\n  expect (a ?? false || true)\n}\n";
    let mut parsed = parse_module_located(src).unwrap();
    // the run projection removes test syntax from the tree, as fortis-names' `program_tree` does
    fn strip(node: &mut fortis_syntax::Node) {
        node.children.retain(|c| !matches!(c, fortis_syntax::Child::Node(n) if n.name() == "testDecl"));
        for c in &mut node.children {
            if let fortis_syntax::Child::Node(n) = c { strip(n); }
        }
    }
    strip(&mut parsed.root);
    assert!(module_records("m.ft", &parsed, true).is_empty(), "the projected tree has no test");
    let got = module_records("m.ft", &parsed, false);
    assert_eq!(got.iter().map(|r| (r.code.as_str(), r.line)).collect::<Vec<_>>(), vec![("E-SYN-004", 6)]);
}
