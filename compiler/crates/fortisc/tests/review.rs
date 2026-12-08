//! v0.9 R5, R6: `fortisc review OLD NEW | BASE` and `fortisc view --review`, run as a user runs them, over the cases
//! of conformance/review (each has the two versions, the guarantee diff's records in the day-0 shape, and the views
//! they must render as).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use fortis_diag::Json;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().expect("the repository root")
}

fn case(name: &str) -> PathBuf {
    root().join("conformance/review").join(name)
}

fn fortisc(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(dir).args(args).output().unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

/// The OLD NEW arguments of a case: its two directories when they are packages, else its one file on each side.
fn sides(dir: &Path) -> Vec<String> {
    if dir.join("old/project.yaml").exists() {
        return vec!["old".into(), "new".into()];
    }
    let file = std::fs::read_dir(dir.join("old")).unwrap().next().unwrap().unwrap().file_name().into_string().unwrap();
    vec![format!("old/{file}"), format!("new/{file}")]
}

#[test]
fn each_case_renders_as_expected_and_its_json_is_the_records() {
    for name in ["line-price", "shop", "quiet"] {
        let dir = case(name);
        let s = sides(&dir);
        let base: Vec<&str> = vec!["review", &s[0], &s[1], "--records", "records.jsonl"];
        let plain = fortisc(&dir, &[base.as_slice(), &["--format", "text"]].concat());
        assert_eq!(plain.status.code(), Some(0), "{name}: {}", String::from_utf8_lossy(&plain.stderr));
        assert_eq!(text(&plain), read(&dir.join("expect.txt")), "{name}");
        let explained = fortisc(&dir, &[base.as_slice(), &["--plain", "--explain"]].concat());
        assert_eq!(text(&explained), read(&dir.join("expect-explain.txt")), "{name}");
        // through a pipe, with no format asked for, it prints the records as the batch tool does
        let piped = fortisc(&dir, &base);
        let records: String = read(&dir.join("records.jsonl")).lines().filter(|l| !l.trim().is_empty()).map(|l| format!("{l}\n")).collect();
        assert_eq!(text(&piped), records, "{name}");
    }
}

#[test]
fn the_explained_view_leads_with_authority_and_gives_each_reason_its_site() {
    let out = text(&fortisc(&case("line-price"), &["review", "old/prices.ft", "new/prices.ft", "--records", "records.jsonl", "--explain", "--plain"]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "prices.linePrice   prices.ft:8   exported, breaking");
    assert!(lines[1].starts_with("  authority  + Console") && lines[1].ends_with("8:27"), "{}", lines[1]);
    let groups: Vec<&str> = lines[1..5].iter().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(groups, ["authority", "effects", "failures", "claims"]);
}

#[test]
fn the_marker_view_dims_and_highlights_without_changing_a_line() {
    let dir = case("markers");
    let plain = fortisc(&dir, &["view", "--review", "ledger.ft"]);
    assert_eq!(plain.status.code(), Some(0));
    assert_eq!(text(&plain), read(&dir.join("expect.txt")));
    let source = read(&dir.join("ledger.ft"));
    let body: String = text(&plain).lines().map(|l| format!("{}\n", l.get(8..).unwrap_or(""))).collect();
    assert_eq!(body, source);
    let json = text(&fortisc(&dir, &["view", "--review", "--json", "ledger.ft"]));
    let line13 = json.lines().nth(12).unwrap();
    assert!(line13.contains("\"markers\": [[19, 8, \"exceptional\"]]"), "{line13}");
    assert_eq!(fortisc(&dir, &["view", "--review", "--decls", "ledger.ft"]).status.code(), Some(2));
    assert_eq!(fortisc(&dir, &["view", "--review", "nothing-here"]).status.code(), Some(2));
}

#[test]
fn a_file_that_does_not_parse_is_shown_without_markers_and_fails() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("review-unparsed");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("broken.ft"), "func f( {\n  let x = move y\n").unwrap();
    let out = fortisc(&dir, &["view", "--review", "broken.ft"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out), "     1  func f( {\n     2    let x = move y\n");
    assert!(String::from_utf8_lossy(&out.stderr).contains("does not parse"));
}

#[test]
fn invalid_invocations_exit_two() {
    let dir = case("shop");
    for args in [
        vec!["review"],
        vec!["review", "a", "b", "c"],
        vec!["review", "old", "missing"],
        vec!["review", "old", "new/src/main.ft"],
        vec!["review", "old", "new", "--format", "yaml"],
        vec!["review", "old", "new", "--tui"],
        vec!["review", "old", "new", "--records", "missing.jsonl"],
        vec!["review", "old", "new", "--records", "old/project.yaml"],
    ] {
        let out = fortisc(&dir, &args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    // outside a package, and with a revision git does not know
    assert_eq!(fortisc(&root().join("conformance"), &["review", "HEAD"]).status.code(), Some(2));
    let out = fortisc(&dir.join("new"), &["review", "no-such-revision-v09"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a git revision") || String::from_utf8_lossy(&out.stderr).contains("git"));
}

#[test]
fn without_records_it_shows_what_the_diff_says() {
    let dir = case("line-price");
    let diff = fortisc(&dir, &["diff", "old/prices.ft", "new/prices.ft", "--format", "json"]);
    let review = fortisc(&dir, &["review", "old/prices.ft", "new/prices.ft", "--format", "json"]);
    assert_eq!(review.status.code(), diff.status.code());
    assert_eq!(text(&review), text(&diff));
    if diff.status.code() == Some(2) {
        assert_eq!(String::from_utf8_lossy(&review.stderr), String::from_utf8_lossy(&diff.stderr), "the diff's refusal, passed on");
    }
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git").current_dir(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().is_ok_and(|o| o.status.success())
}

/// The environment that makes `dir` a process's temporary directory (`std::env::temp_dir`): TMPDIR on POSIX, TMP
/// (then TEMP) on Windows, which reads no TMPDIR (D-2225).
fn temporary(dir: &Path) -> [(&'static str, &Path); 3] {
    [("TMPDIR", dir), ("TMP", dir), ("TEMP", dir)]
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn a_git_revision_is_reviewed_against_the_working_tree() {
    if !git(Path::new("."), &["--version"]) {
        eprintln!("git is not installed; the BASE form is not tested here");
        return;
    }
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("review-base");
    let _ = std::fs::remove_dir_all(&work);
    let (repo, temp) = (work.join("repo"), work.join("tmp"));
    std::fs::create_dir_all(&temp).unwrap();
    copy_dir(&case("shop/old"), &repo.join("shop"));
    // a sibling package the shop does not depend on stays out of the review
    copy_dir(&case("shop/old"), &repo.join("other"));
    assert!(git(&repo, &["init", "-q", "-b", "main", "."]));
    assert!(git(&repo, &["add", "-A"]));
    assert!(git(&repo, &["-c", "user.name=review", "-c", "user.email=review@example.invalid", "commit", "-qm", "base"]));
    std::fs::remove_dir_all(repo.join("shop")).unwrap();
    copy_dir(&case("shop/new"), &repo.join("shop"));
    std::fs::write(repo.join("shop/scratch.log"), "ignored\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    let records = case("shop/records.jsonl");
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .current_dir(repo.join("shop/src"))
        .args(["review", "main", "--records", records.to_str().unwrap(), "--format", "text"])
        .envs(temporary(&temp))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let got = text(&out);
    let expected = read(&case("shop/expect.txt"));
    // the records name the case's paths, so only the line diff is the same as reviewing the two directories
    let lines_of = |s: &str| s[s.find("\nproject.yaml\n").expect("the manifest's hunk")..].to_string();
    assert_eq!(lines_of(&got), lines_of(&expected));
    assert!(!got.contains("scratch.log"), "git's ignored files stay out");
    assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0, "the revision's files are removed when the review ends");
    // D-1737: the records name no file in the removed directory: NEW's by its path in the package, BASE's as
    // `BASE:path`, as the view writes them
    let json = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .current_dir(repo.join("shop/src"))
        .args(["review", "main", "--format", "json"])
        .envs(temporary(&temp))
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0), "{}", String::from_utf8_lossy(&json.stderr));
    let records = String::from_utf8(json.stdout).unwrap();
    assert!(!records.is_empty() && !records.contains(temp.to_str().unwrap()), "{records}");
    let first = Json::parse(records.lines().next().unwrap()).unwrap();
    let file = first.get("file").and_then(Json::as_str).unwrap();
    assert!(file.starts_with("src/") || file == "project.yaml", "{file}");
    let old_file = first.get("old").and_then(|o| o.get("file")).and_then(Json::as_str).unwrap();
    assert!(old_file.starts_with("main:shop/"), "{old_file}");
}
