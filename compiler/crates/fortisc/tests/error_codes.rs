//! An `error` declaration's `code` (LR 10.3; X-1364; D-2360, D-2361): the record and the suggested code of a declaration
//! without one, two errors of a package with the same code, and an empty code. Each row of
//! tests/cases/names/error_codes.json is written as files and checked by the command and by the workspace (the language
//! server's and the agent protocol's records), and every correction is made: the files must then read as `fixed` says
//! (shared with tests/python/diagnostic_records/test_error_codes.py).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use fortis_diag::{Json, Record};
use fortis_query_db::workspace::Workspace;
use fortis_syntax::error_codes::{apply, Edit};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new(files: &[(String, String)]) -> Scratch {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let dir = root.join("build").join(format!("error-codes-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        for (name, text) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Scratch(dir)
    }

    /// A record's file from the scratch directory on: a record names it whole, or from the checkout.
    fn named<'a>(&self, file: &'a str) -> &'a str {
        let own = format!("{}/", self.0.file_name().unwrap().to_str().unwrap());
        file.find(&own).map_or(file, |i| &file[i + own.len()..])
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The lines `fortisc check TARGET` prints, and its exit status.
fn command(target: &Path) -> (Vec<String>, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(target).output().unwrap();
    (String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect(), out.status.code())
}

fn lines(records: &[Record]) -> Vec<String> {
    records.iter().map(Record::to_json_line).collect()
}

fn texts(files: &Json) -> Vec<(String, String)> {
    let Json::Obj(files) = files else { panic!("files") };
    files.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect()
}

fn check(input: &Json, expect: &Json) {
    let files = texts(input.get("files").unwrap());
    let scratch = Scratch::new(&files);
    let target = scratch.0.join(input.get("check").unwrap().as_str().unwrap());
    let (printed, status) = command(&target);
    let records: Vec<Record> = printed.iter().map(|l| Record::from_json(&Json::parse(l).unwrap()).unwrap()).collect();
    let got = records.iter().map(|r| Json::strs([r.code.clone(), r.severity.to_string(), format!("{}:{}:{}", scratch.named(&r.file), r.line, r.column), r.message.clone()])).collect();
    assert_eq!(Json::Arr(got), *expect.get("records").unwrap());
    assert_eq!(status, Some(records.iter().any(|r| r.severity == "error") as i32));
    // the workspace gives the command's records: the whole package's, a file's outside every package, or one module's
    let held = match target.strip_prefix(scratch.0.join("shop")) {
        Ok(module) if !module.as_os_str().is_empty() => Workspace::open(&scratch.0.join("shop")).unwrap().module_records(&target, &fortis_diag::paths::shown(&target)).unwrap(),
        _ => Workspace::open(&target).unwrap().records(),
    };
    assert_eq!(lines(&held), printed);
    let mut edits: BTreeMap<String, Vec<Edit>> = BTreeMap::new();
    for e in records.iter().filter_map(|r| r.correction.as_ref()?.get("edits")?.as_arr()).flatten() {
        let at = |key: &str| e.get(key).unwrap().as_i64().unwrap() as usize;
        let file = scratch.named(e.get("file").unwrap().as_str().unwrap()).to_string();
        edits.entry(file).or_default().push(Edit { line: at("line"), column: at("column"), end_line: at("end_line"), end_column: at("end_column"), replacement: e.get("replacement").unwrap().as_str().unwrap().into() });
    }
    let fixed: Vec<(String, String)> = edits.iter().map(|(file, e)| (file.clone(), apply(&files.iter().find(|(name, _)| name == file).unwrap().1, e))).collect();
    assert_eq!(fixed, texts(expect.get("fixed").unwrap()));
}

fortis_testkit::case_tests!("names/error_codes.json", check;
    missing_before_a_message, missing_on_one_line, missing_with_a_payload, missing_in_empty_braces,
    missing_in_braces_on_two_lines, missing_with_no_braces, missing_keeps_comments, written_late_is_moved,
    written_late_on_one_line_has_no_edit, an_unknown_item_has_no_edit, unclosed_braces_have_no_edit, an_unquoted_code_is_not_a_missing_one,
    the_first_of_two_is_reported, a_taken_code_is_not_suggested, a_file_name_gives_the_module, a_file_name_without_a_letter,
    a_package_module_gives_its_whole_path, a_code_of_another_module_is_taken, one_module_of_the_package_alike,
    // two errors with one code, and an empty code (D-2361)
    a_duplicate_names_the_first, an_empty_code_is_given_the_suggestion, a_code_is_compared_as_it_is_written, warnings_follow_a_lone_files_errors,
    modules_are_taken_in_path_order, one_module_has_its_own_warnings, strict_lints_keep_them_warnings, a_dependency_is_another_package,
    // a package's `errors` module, where it keeps its exported errors by convention (X-1401)
    an_errors_module_gives_the_packages_name, a_folders_errors_module_leaves_errors_out, one_errors_module_of_the_package_alike,
    a_lone_errors_file_keeps_its_name, an_empty_code_in_the_errors_module_gives_the_packages_name,
    // a module whose error has no code past a keyword used as a name: the package's suggestion, as alone (D-3058)
    past_a_keyword_used_as_a_name
);

/// The daemon's database follows an edit of either module (D-2361): the warning is on the module whose text did not
/// change, so nothing that module holds says that its records are stale.
#[test]
fn the_warnings_follow_an_edit_of_another_module() {
    let error = |name: &str, code: &str| format!("export error {name} {{\n  code: \"{code}\"\n}}\n");
    let scratch = Scratch::new(&[
        ("shop/project.yaml".into(), "name: shop\nversion: 1.0.0\nexports: [api, orders]\n".into()),
        ("shop/src/api.ft".into(), error("A", "x.y")),
        ("shop/src/orders.ft".into(), error("B", "x.z")),
    ]);
    let (dir, api) = (scratch.0.join("shop"), scratch.0.join("shop/src/api.ft"));
    let mut ws = Workspace::open(&dir).unwrap();
    assert_eq!(ws.mode(), "incremental");
    let codes = |ws: &Workspace| ws.records().iter().map(|r| format!("{} {}:{}", r.code, scratch.named(&r.file), r.line)).collect::<Vec<_>>();
    assert_eq!(codes(&ws), Vec::<String>::new());
    for (text, want) in [
        (error("A", "x.z"), vec!["E-NAM-012 shop/src/orders.ft:2"]),
        (error("A", ""), vec!["E-NAM-013 shop/src/api.ft:2"]),
        ("error TooMany {}\n".to_string(), vec!["E-SYN-000 shop/src/api.ft:1"]),
        (error("A", "x.y"), vec![]),
    ] {
        ws.set_text(&api, &text).unwrap();
        assert_eq!(codes(&ws), want, "{text}");
        assert_eq!(ws.verify(), Vec::<String>::new(), "{text}");
        std::fs::write(&api, &text).unwrap();
        assert_eq!(lines(&ws.records()), command(&dir).0, "{text}");
    }
}

/// The commands that read a module otherwise refuse it with the code `check` suggests (X-1297): `fmt` reads the file, and
/// `trace` each module's text, and the package's codes are taken for both.
#[test]
fn fmt_and_trace_suggest_the_packages_code() {
    let scratch = Scratch::new(&[
        ("shop/project.yaml".into(), "name: shop\nversion: 1.0.0\nexports: [api]\n".into()),
        ("shop/src/api.ft".into(), "export error A {\n  code: \"billing.invoice.too_many\"\n}\n".into()),
        ("shop/src/billing/invoice.ft".into(), "error TooMany {}\n".into()),
    ]);
    let (dir, file) = (scratch.0.join("shop"), scratch.0.join("shop/src/billing/invoice.ft"));
    let want = Json::parse(&command(&dir).0[0]).unwrap().get("message").unwrap().as_str().unwrap().to_string();
    assert!(want.contains("`code: \"billing.invoice.too_many_2\"`"), "{want}");
    for args in [vec!["fmt", "--check", file.to_str().unwrap()], vec!["trace", dir.to_str().unwrap()]] {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(&args).output().unwrap();
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();      // `fmt` writes its refusal on the second
        let record = Json::parse(text.lines().find(|l| l.starts_with('{')).unwrap_or_else(|| panic!("{args:?}: {text}"))).unwrap();
        assert_eq!(record.get("message").unwrap().as_str(), Some(want.as_str()), "{args:?}");
    }
}
