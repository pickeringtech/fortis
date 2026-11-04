//! Snapshot assertions (LR 14, X-858, X-861): the line diff and the names, on the tables the interpreter also runs.
use fortis_runtime::snapshot::{diff, valid_name, Store};
use fortis_testkit::Json;

fn diffs(input: &Json, expect: &Json) {
    let got = diff(input.get("old").unwrap().as_str().unwrap(), input.get("new").unwrap().as_str().unwrap());
    let wanted: Vec<String> = expect.as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    assert_eq!(got, wanted);
}
mod diff_table {
    use super::*;
    fortis_testkit::case_tests!("testing/snapshot_diff.json", diffs;
        changed_line, added_line, removed_line, appended, removed_first, all_different, moved_line, empty_to_text,
        blank_line_added, capped
    );
}

fn names(input: &Json, expect: &Json) {
    assert_eq!(valid_name(input.as_str().unwrap()), expect.as_bool().unwrap());
}
mod name_table {
    use super::*;
    fortis_testkit::case_tests!("testing/snapshot_names.json", names;
        plain, digits_first, punctuation, empty, dot_first, dash_first, space, slash, backslash, non_ascii, dot_dot
    );
}

#[test]
fn store_locations() {
    let single = Store::for_file(std::path::Path::new("a/report.ft"), false);
    assert_eq!((single.dir.as_path(), single.shown.as_str(), single.file_name("s")), (std::path::Path::new("a/snapshots"), "snapshots", "report.s.txt".to_string()));
    let package = Store::for_package(std::path::Path::new("pkg"), "orders.report", true);
    assert_eq!((package.dir.as_path(), package.shown.as_str(), package.file_name("s")), (std::path::Path::new("pkg/tests/snapshots"), "tests/snapshots", "orders.report.s.txt".to_string()));
}

#[test]
fn update_flag() {
    let o = fortis_runtime::testing::Options::parse(&["--update-snapshots".to_string()], "fortis test".into(), "vm").unwrap();
    assert!(o.update_snapshots);
}

#[test]
fn evidence_round_trips_through_the_failure_message() {
    let e = Json::obj([("actual", Json::str("no snapshot s")), ("expected", Json::str("snapshot s")), ("snapshot", Json::str("snapshots/u.s.txt"))]);
    let back = fortis_runtime::testing::expectation_evidence(&fortis_runtime::snapshot::message(4, 10, &e));
    assert_eq!(back.get("line"), Some(&Json::Int(4)));
    assert_eq!(back.get("column"), Some(&Json::Int(10)));
    assert_eq!(back.get("snapshot"), e.get("snapshot"));
}

#[test]
fn diff_is_empty_only_for_equal_text() {
    let mut r = fortis_testkit::Rng::new(0);
    for _ in 0..200 {
        let mut text = || (0..r.between(0, 7)).map(|_| ["a", "b", "c"][r.between(0, 2) as usize]).collect::<Vec<_>>().join("\n");
        let (old, new) = (text(), text());
        assert_eq!(diff(&old, &new).is_empty(), old == new, "{old:?} {new:?}");
    }
}
