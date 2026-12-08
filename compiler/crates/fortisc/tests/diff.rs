//! v0.9 R3: `fortisc diff OLD NEW` over the semantic-diff corpus (conformance/diff). Every expected record is valid
//! against reference/schemas/review.schema.json by fortis-diag's validator (conformance/tools/diff_check.py judges
//! the same files with the reference's), a case gives its expected records and the text rendered from them, a
//! version that does not check gives `fortisc check`'s records and status 1, and an invalid invocation status 2.
use std::path::{Path, PathBuf};
use std::process::Command;

use fortis_diag::{validate_review, Json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn fortisc(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).current_dir(root()).output().unwrap()
}

fn cases() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root().join("conformance/diff")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    out.sort();
    out
}

#[test]
fn every_expected_record_is_valid() {
    let mut seen = 0;
    for case in cases() {
        let Ok(text) = std::fs::read_to_string(case.join("expect.jsonl")) else { continue };
        let records: Vec<Json> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| Json::parse(l).unwrap()).collect();
        assert_eq!(records.last().and_then(|r| r.get("kind")).and_then(Json::as_str), Some("diff-summary"), "{}", case.display());
        for r in &records {
            assert!(validate_review(r).is_empty(), "{}: {:?} {}", case.display(), validate_review(r), r.to_line());
            seen += 1;
        }
    }
    assert!(seen > 40, "the corpus has {seen} records");
}

#[test]
fn the_plan_example_gives_its_records_and_text() {
    let (old, new) = ("conformance/diff/line-price/old/prices.ft", "conformance/diff/line-price/new/prices.ft");
    let out = fortisc(&["diff", old, new, "--explain", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0));
    let want = std::fs::read_to_string(root().join("conformance/diff/line-price/expect.jsonl")).unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), want);
    let records: Vec<Json> = want.lines().map(|l| Json::parse(l).unwrap()).collect();
    let text = fortisc(&["diff", old, new, "--explain", "--format", "text"]);
    assert_eq!(String::from_utf8(text.stdout).unwrap(), fortis_types::diff::text(&records));
    // the groups in order, authority first (R3)
    let groups: Vec<&str> = records.iter().filter_map(|r| r.get("group").and_then(Json::as_str)).collect();
    assert_eq!(groups, ["authority", "effects", "failures", "claims", "api"]);
}

#[test]
fn a_version_that_does_not_check_gives_its_records() {
    let (old, new) = ("conformance/diff/bad-new/old/broken.ft", "conformance/diff/bad-new/new/broken.ft");
    let out = fortisc(&["diff", old, new, "--format", "json"]);
    let check = fortisc(&["check", "--format", "json", new]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(out.stdout, check.stdout);
}

#[test]
fn invalid_invocations_exit_two() {
    let old = "conformance/diff/line-price/old/prices.ft";
    for args in [vec!["diff"], vec!["diff", old], vec!["diff", old, "conformance/diff/line-price/new"], vec!["diff", old, old, "--format", "yaml"]] {
        let out = fortisc(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn a_package_diff_reads_its_layers() {
    let out = fortisc(&["diff", "conformance/diff/architecture/old", "conformance/diff/architecture/new", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    let layer = text.lines().map(|l| Json::parse(l).unwrap()).find(|r| r.get("declaration").and_then(Json::as_str) == Some("pricing")).unwrap();
    assert_eq!(layer.get("change").and_then(Json::as_str), Some("changed"));
    assert_eq!(layer.get("compatibility").and_then(Json::as_str), Some("none"));
}

/// X-1292 (Grok W 1): a file that is a module of a package is named by its path there, on each side, so comparing a
/// moved module's two files gives what comparing the two packages gives: a removal and an addition. A file in no
/// package keeps the new file's name on both sides.
#[test]
fn a_package_module_compared_as_files_keeps_its_path() {
    let case = "conformance/diff/renamed-module";
    let package = fortisc(&["diff", &format!("{case}/old"), &format!("{case}/new"), "--explain", "--format", "json"]);
    let files = fortisc(&["diff", &format!("{case}/old/src/pricing.ft"), &format!("{case}/new/src/prices.ft"), "--explain", "--format", "json"]);
    assert_eq!(files.status.code(), Some(0), "{}", String::from_utf8_lossy(&files.stderr));
    let rows = |o: &std::process::Output| -> Vec<String> {
        String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.contains("\"guarantee\"")).map(str::to_string).collect()
    };
    assert_eq!(rows(&files), rows(&package));
    assert!(rows(&files).iter().any(|r| r.contains("\"declaration\": \"pricing.total\"")));
}
