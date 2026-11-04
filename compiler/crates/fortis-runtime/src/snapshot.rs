//! Snapshot assertions (Language Reference 14, X-858 to X-861): `expect value matches snapshot "name"` compares a
//! value's text with a file the runner keeps, and `--update-snapshots` rewrites it. The VM and native code share
//! this module; the interpreter's `interpreter/snapshots.py` is its mirror, and the shared case table
//! `tests/cases/testing/snapshot_files.json` holds both to the same files and evidence.
//!
//! Where the files live (X-860): a single file's snapshots are in `snapshots/` beside it, named
//! `<file stem>.<name>.txt`; a package module's are in the package's `tests/snapshots/`, named
//! `<module>.<name>.txt`, where `<module>` is the module's dotted name under `src/`. A file holds the text in UTF-8
//! with `\n` line ends and one final newline. A missing file fails the test; it is never created implicitly.

use fortis_diag::Json;
use std::path::{Path, PathBuf};

/// The flag that rewrites every compared snapshot, on every runner.
pub const UPDATE_FLAG: &str = "--update-snapshots";
/// The most changed lines one failure's evidence lists; the rest are counted.
pub const DIFF_LIMIT: usize = 50;
/// The largest table (changed lines of the snapshot times changed lines of the value) a line diff searches; a larger
/// change is shown as every old line removed and every new line added.
pub const CELL_LIMIT: usize = 1_000_000;

/// Where one module's snapshots are, and whether this run rewrites them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    /// the folder that holds the files
    pub dir: PathBuf,
    /// the folder as evidence shows it: `snapshots` beside a single file, `tests/snapshots` in a package
    pub shown: String,
    /// the module's part of each file name: a single file's stem, or a package module's dotted name
    pub module: String,
    /// `--update-snapshots`: write each compared value, and pass
    pub update: bool,
}

impl Store {
    /// A single file's store: `snapshots/` beside the file, each name prefixed by the file's stem.
    pub fn for_file(file: &Path, update: bool) -> Store {
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default().join("snapshots");
        let module = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Store { dir, shown: "snapshots".into(), module, update }
    }

    /// A package module's store: the package's `tests/snapshots/`, each name prefixed by the module's name.
    pub fn for_package(root: &Path, module: &str, update: bool) -> Store {
        Store { dir: root.join("tests").join("snapshots"), shown: "tests/snapshots".into(), module: module.into(), update }
    }

    /// The file name of snapshot `name`.
    pub fn file_name(&self, name: &str) -> String {
        format!("{}.{name}.txt", self.module)
    }

    /// Compare `text` with snapshot `name`, or write it under `--update-snapshots`. `Err` holds the evidence of a
    /// failed comparison, without the assertion's position.
    pub fn check(&self, name: &str, text: &str) -> Result<(), Json> {
        let file = self.file_name(name);
        let path = self.dir.join(&file);
        let shown = format!("{}/{file}", self.shown);
        let wanted = format!("{text}\n");
        let found = std::fs::read(&path);
        if self.update {
            if found.as_deref().ok() == Some(wanted.as_bytes()) {
                return Ok(());
            }
            let written = std::fs::create_dir_all(&self.dir).and_then(|_| std::fs::write(&path, wanted.as_bytes()));
            return written.map_err(|_| evidence(&format!("cannot write snapshot {name}"), name, &shown, None));
        }
        let bytes = match found {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(evidence(&format!("no snapshot {name}; run `fortis test {UPDATE_FLAG}`"), name, &shown, None));
            }
            Err(_) => return Err(evidence(&format!("cannot read snapshot {name}"), name, &shown, None)),
        };
        let stored = String::from_utf8_lossy(&bytes);
        let stored = stored.strip_suffix('\n').unwrap_or(&stored);
        if stored == text {
            return Ok(());
        }
        Err(evidence(&format!("the text differs from snapshot {name}"), name, &shown, Some(diff(stored, text))))
    }
}

fn evidence(actual: &str, name: &str, shown: &str, diff: Option<Vec<String>>) -> Json {
    let mut fields = vec![
        ("actual", Json::str(actual)),
        ("expected", Json::str(format!("snapshot {name}"))),
        ("snapshot", Json::str(shown)),
    ];
    if let Some(d) = diff {
        fields.push(("diff", Json::Arr(d.into_iter().map(Json::Str).collect())));
    }
    Json::obj(fields)
}

/// The failure message of a snapshot assertion at `line`.`column`, which `testing::expectation_evidence` reads back.
pub fn message(line: u32, column: u32, evidence: &Json) -> String {
    format!("expect:{line}.{column}:snapshot={}", evidence.to_line())
}

/// The changed lines between the stored text and the value's text: `-N: line` for line N of the snapshot that the
/// value lacks, `+N: line` for line N of the value that the snapshot lacks, in order. A common first and last run
/// of lines is skipped; the rest is a longest-common-subsequence diff, ties removing before adding. At most
/// `DIFF_LIMIT` lines are listed, then `... K more`.
pub fn diff(old: &str, new: &str) -> Vec<String> {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let mut p = 0;
    while p < a.len() && p < b.len() && a[p] == b[p] {
        p += 1;
    }
    let mut s = 0;
    while s < a.len() - p && s < b.len() - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }
    let (am, bm) = (&a[p..a.len() - s], &b[p..b.len() - s]);
    let (n, m) = (am.len(), bm.len());
    let mut out = Vec::new();
    let removed = |i: usize| format!("-{}: {}", p + i + 1, am[i]);
    let added = |j: usize| format!("+{}: {}", p + j + 1, bm[j]);
    if n.saturating_mul(m) > CELL_LIMIT {
        out.extend((0..n).map(removed));
        out.extend((0..m).map(added));
    } else {
        // dp[i][j]: the longest common subsequence of am[i..] and bm[j..]
        let mut dp = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i][j] = if am[i] == bm[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if am[i] == bm[j] {
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                out.push(removed(i));
                i += 1;
            } else {
                out.push(added(j));
                j += 1;
            }
        }
        out.extend((i..n).map(removed));
        out.extend((j..m).map(added));
    }
    if out.len() > DIFF_LIMIT {
        let more = out.len() - DIFF_LIMIT;
        out.truncate(DIFF_LIMIT);
        out.push(format!("... {more} more"));
    }
    out
}

/// Whether `name` is a valid snapshot name: one or more ASCII letters, digits, `-`, `_` and `.`, beginning with a
/// letter or digit (X-858).
pub fn valid_name(name: &str) -> bool {
    name.chars().next().map_or(false, |c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_lists_changed_lines_in_order() {
        assert_eq!(diff("a\nb\nc", "a\nx\nc"), vec!["-2: b", "+2: x"]);
        assert_eq!(diff("a", "a\nb"), vec!["+2: b"]);
        assert_eq!(diff("a\nb", "b"), vec!["-1: a"]);
    }

    #[test]
    fn names() {
        assert!(valid_name("summary"));
        assert!(valid_name("v1.report-2_b"));
        assert!(!valid_name(""));
        assert!(!valid_name(".hidden"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("é"));
    }
}
