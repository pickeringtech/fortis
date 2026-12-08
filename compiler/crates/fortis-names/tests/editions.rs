//! Editions (LR 4.8; X-1244, X-1245): the manifest key, the edition line `migrate` writes, the forms an edition
//! retires, and per-package judgement. The tables are tests/cases/editions/*.json, which the reference checker's
//! tests/python/edition_rules/test_editions.py also reads.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use fortis_diag::Json;
use fortis_names::edition;
use fortis_names::project::{manifest_edition, read_manifest};
use fortis_names::resolve::{manifest_record, PackageSet};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()
}

fn manifest(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-editions-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("project.yaml");
    std::fs::write(&path, input.get("manifest").and_then(Json::as_str).unwrap()).unwrap();
    let judge = || match read_manifest(&path) {
        Ok(m) => Ok(manifest_edition(&m).unwrap()),
        Err(e) => Err(manifest_record(&e, &path.display().to_string())),
    };
    let result = if input.get("test_edition").and_then(Json::as_bool).unwrap() { edition::with_test_edition(judge) } else { judge() };
    std::fs::remove_dir_all(&folder).unwrap();
    match (result, expect.get("edition")) {
        (Ok(stated), Some(want)) => assert_eq!(Some(stated as i64), want.as_i64()),
        (Err(record), None) => {
            let shown = fortis_diag::paths::shown(path.strip_prefix(root()).unwrap_or(&path));
            let want = Json::parse(&expect.get("record").unwrap().to_line().replace("{manifest}", &shown)).unwrap();
            assert!(record.validate().is_empty());
            assert_eq!(record.to_json(), want);
        }
        (got, _) => panic!("expected {}, got {:?}", expect.to_line(), got.map_err(|r| r.to_json_line())),
    }
}

fortis_testkit::case_tests!("editions/manifest.json", manifest;
    absent_is_edition_one, stated_edition_one, quoted_edition_one, edition_two_unknown, leading_zero_refused,
    decimal_point_refused, word_refused, empty_value_refused, list_value_refused, stated_twice_refused,
    lr_example_with_its_comment, comment_after_a_quoted_edition, comment_after_a_tab, comments_after_every_key,
    hash_inside_quotes_is_the_value, hash_without_a_blank_is_the_value, comment_leaves_an_unknown_edition,
    stated_twice_with_the_test_edition, test_edition_two_known, test_edition_three_unknown
);

mod edition_line {
    use super::*;

    fn line(input: &Json, expect: &Json) {
        let text = input.get("manifest").and_then(Json::as_str).unwrap();
        let n = input.get("edition").and_then(Json::as_i64).unwrap() as u32;
        assert_eq!(edition::edition_line(text, n), expect.as_str().unwrap());
    }

    fortis_testkit::case_tests!("editions/edition_line.json", line;
        inserted_after_version, existing_value_replaced, same_edition_unchanged, line_endings_kept,
        comments_and_maps_kept, version_without_newline, trailing_comment_kept
    );
}

mod retired {
    use super::*;
    use fortis_syntax::view::N;

    fn retired(input: &Json, expect: &Json) {
        let parsed = fortis_syntax::parse_module(input.get("source").and_then(Json::as_str).unwrap()).unwrap();
        let entry = input.get("entry").and_then(Json::as_bool).unwrap();
        let n = input.get("edition").and_then(Json::as_i64).unwrap() as u32;
        let found: Vec<Json> = edition::retired_forms(N::new(&parsed.root, &parsed.toks), entry, n).into_iter()
            .map(|(t, _)| Json::Arr(vec![Json::Int(t.line as i64), Json::Int(t.col as i64)])).collect();
        assert_eq!(Json::Arr(found), *expect);
    }

    /// The end of the edit that removes a retired `export`: the blanks after it, up to the next token (D-2084).
    #[test]
    fn removal_takes_the_blanks_after_export() {
        for (source, want) in [("export func main() {}\n", 8), ("export   async func main() {}\n", 10), ("export\tfunc main() {}\n", 8)] {
            let parsed = fortis_syntax::parse_module(source).unwrap();
            let module = N::new(&parsed.root, &parsed.toks);
            let export = module.tokens()[0];
            assert_eq!(edition::removal_end(module, export), want, "{source:?}");
        }
    }

    fortis_testkit::case_tests!("editions/retired.json", retired;
        edition_one_retires_nothing, exported_entry_main, unexported_entry_main, main_of_another_module,
        other_exported_function, exported_try_main
    );
}

/// DEL-44's two-edition build fixture, met by the test-only edition (X-1245): tests/fixtures/editions.
mod two_editions {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        root().join("tests/fixtures/editions").join(name)
    }

    fn errors(name: &str) -> Vec<(String, String, String, usize, usize)> {
        let dir = fixture(name);
        let mut set = PackageSet::load(&dir, dir.parent().unwrap()).unwrap_or_else(|e| panic!("{}", e.0));
        set.run().into_iter().filter(|r| r.severity == "error")
            .map(|r| (r.code, r.rule, Path::new(&r.file).file_name().unwrap().to_string_lossy().to_string(), r.line, r.column)).collect()
    }

    #[test]
    fn each_module_is_judged_by_its_own_package_edition() {
        edition::with_test_edition(|| {
            assert_eq!(errors("edition2.app"), vec![]);
            let dir = fixture("edition2.app");
            let set = PackageSet::load(&dir, dir.parent().unwrap()).unwrap_or_else(|e| panic!("{}", e.0));
            let mut editions: Vec<(String, u32)> = set.packages.iter().map(|(_, p)| (p.name.clone(), p.edition)).collect();
            editions.sort();
            assert_eq!(editions, vec![("edition1.tool".to_string(), 1), ("edition2.app".to_string(), 2)]);
        });
    }

    #[test]
    fn the_retired_form_is_refused_in_an_edition_two_package() {
        let found = edition::with_test_edition(|| errors("edition2.retired"));
        assert_eq!(found, vec![("E-NAM-001".into(), "LANG-04-11".into(), "app.ft".into(), 4, 1)]);
    }

    /// The retired form's record carries the correction that removes `export` and the blank after it (D-2084).
    #[test]
    fn the_retired_form_has_the_correction_its_message_names() {
        let dir = fixture("edition2.retired");
        let records = edition::with_test_edition(|| {
            let mut set = PackageSet::load(&dir, dir.parent().unwrap()).unwrap_or_else(|e| panic!("{}", e.0));
            set.run()
        });
        let record = records.iter().find(|r| r.code == "E-NAM-001").expect("the retired form's record");
        let file = "tests/fixtures/editions/edition2.retired/src/app.ft";
        let want = format!(r#"{{"edits": [{{"column": 1, "end_column": 8, "end_line": 4, "file": "{file}", "line": 4, "replacement": ""}}], "kind": "remove `export`"}}"#);
        assert_eq!(record.correction.as_ref().map(Json::to_line), Some(Json::parse(&want).unwrap().to_line()));
    }

    #[test]
    fn without_the_test_edition_its_packages_are_refused() {
        let dir = fixture("edition2.app");
        let refused = PackageSet::load(&dir, dir.parent().unwrap()).err().expect("refused");
        assert!(refused.0.contains("`edition: 2` is not an edition this toolchain knows"), "{}", refused.0);
    }
}
