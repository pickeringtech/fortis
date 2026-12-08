//! X-1298: the lockfile's text is read by the one table of what a line, a blank and a character are
//! (fortis_syntax::characters): a control character, and a key or a package written twice, are refused with a record at
//! their line (tests/cases/names/lockfile_text.json, shared with the reference's
//! tests/python/diagnostic_records/test_lockfile_text.py).
use fortis_names::lock::{load_records, Pins};
use fortis_testkit::Json;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-a3-lock-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    std::fs::write(folder.join("fortis.lock"), input.get("lock").unwrap().as_str().unwrap()).unwrap();
    let records = load_records(&folder, folder.parent().unwrap(), Pins::Packages, false);
    std::fs::remove_dir_all(&folder).unwrap();
    let got = Json::Arr(records.iter().map(|r| Json::Arr(vec![Json::str(&r.code), Json::Int(r.line as i64), Json::str(&r.message)])).collect());
    assert_eq!(&got, expect);
}

fortis_testkit::case_tests!("names/lockfile_text.json", check;
    lock_reads, lock_reads_crlf, lock_reads_blank_and_comment_lines, lock_unicode_blanks_trimmed,
    lock_repeated_root, lock_repeated_root_same_value, lock_repeated_stdlib, lock_repeated_schema,
    lock_repeated_packages_section, lock_repeated_key_with_spacing, lock_repeated_package,
    lock_control_character, lock_control_character_in_comment, lock_lone_carriage_return, lock_line_separator,
    lock_indented_line_outside_packages_at_its_line, lock_wrong_schema_at_line_one
);
