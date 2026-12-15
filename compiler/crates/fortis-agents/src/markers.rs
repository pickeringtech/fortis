//! The part's markers in `AGENTS.md` (the design's 3.2, 3.6; X-1416): where the generated part is, what `--check`
//! says of the file, and what `--write` makes of it.
//!
//! - A `BEGIN` line starts `<!-- BEGIN fortis agents v1` and ends `-->`; an `END` line is `<!-- END fortis agents -->`;
//!   spaces around either are ignored. A file holds at most one `BEGIN`, followed later by exactly one `END`.
//! - A line inside a fenced code block is never a marker, so a page that shows the markers in a fence is no pack.
//! - Every other line that starts `<!-- BEGIN fortis agents` or `<!-- END fortis agents`, a `BEGIN` of another format,
//!   a `BEGIN` without its `END` and an `END` without its `BEGIN` make the file malformed: `--check` and `--write`
//!   name the line and change nothing.
//! - Line ends are compared as line feeds; `--write` writes the file's own (CR LF when its first line ends so), and
//!   keeps every byte outside the markers.

use std::io::Write;
use std::path::Path;

/// The format this toolchain writes.
pub const FORMAT: &str = "v1";
/// The first line of the part.
pub const BEGIN: &str = "<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->";
/// The last line of the part.
pub const END: &str = "<!-- END fortis agents -->";
const BEGIN_PREFIX: &str = "<!-- BEGIN fortis agents";
const END_PREFIX: &str = "<!-- END fortis agents";

/// Where a file's part is: the 0-based indexes of its `BEGIN` and `END` lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub begin: usize,
    pub end: usize,
}

/// Why a file's markers cannot be read: the 1-based line, and what is wrong there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Malformed {
    pub line: usize,
    pub message: String,
}

/// The file's lines, each without its line end (`\n` or `\r\n`). A last line with no line end is a line.
pub fn lines(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if text.ends_with('\n') || text.is_empty() {
        out.pop();
    }
    out
}

/// A fence's opening: its character and its length (CommonMark: three or more backticks or tildes, up to three spaces
/// of indentation).
fn fence(line: &str) -> Option<(char, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let c = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = rest.chars().take_while(|x| *x == c).count();
    (n >= 3 && !(c == '`' && rest[n..].contains('`'))).then_some((c, n))
}

/// The part's span in `text`, None when it has no `BEGIN` line, or why its markers are malformed.
pub fn find(text: &str) -> Result<Option<Span>, Malformed> {
    let mut open: Option<(char, usize)> = None;
    let (mut begin, mut end): (Option<usize>, Option<usize>) = (None, None);
    for (i, raw) in lines(text).iter().enumerate() {
        if let Some((c, n)) = open {
            let closes = fence(raw).is_some_and(|(d, m)| d == c && m >= n && raw.trim().chars().all(|x| x == c));
            if closes {
                open = None;
            }
            continue;
        }
        if let Some(f) = fence(raw) {
            open = Some(f);
            continue;
        }
        let line = raw.trim();
        let at = i + 1;
        if line.starts_with(BEGIN_PREFIX) {
            let version = line[BEGIN_PREFIX.len()..].trim_start().split(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").trim_end_matches("-->");
            if !line.ends_with("-->") || version.is_empty() || !version.starts_with('v') || !version[1..].chars().all(|c| c.is_ascii_digit()) || version.len() < 2 {
                return Err(Malformed { line: at, message: "a BEGIN fortis agents line that is not `<!-- BEGIN fortis agents v1 ... -->`".into() });
            }
            if version != FORMAT {
                return Err(Malformed { line: at, message: format!("a BEGIN fortis agents line of format {version}, written by another Fortis; this one writes {FORMAT}") });
            }
            if let Some(first) = begin {
                return Err(Malformed { line: at, message: format!("a second BEGIN fortis agents line (the first is at line {})", first + 1) });
            }
            begin = Some(i);
        } else if line.starts_with(END_PREFIX) {
            if line != END {
                return Err(Malformed { line: at, message: format!("an END fortis agents line that is not exactly `{END}`") });
            }
            if begin.is_none() {
                return Err(Malformed { line: at, message: "an END fortis agents line with no BEGIN line before it".into() });
            }
            if let Some(first) = end {
                return Err(Malformed { line: at, message: format!("a second END fortis agents line (the first is at line {})", first + 1) });
            }
            end = Some(i);
        }
    }
    match (begin, end) {
        (None, _) => Ok(None),
        (Some(b), None) => Err(Malformed { line: b + 1, message: "a BEGIN fortis agents line with no END line after it".into() }),
        (Some(b), Some(e)) => Ok(Some(Span { begin: b, end: e })),
    }
}

/// The part a file holds, from its `BEGIN` line to its `END` line, each line ended by a line feed. The marker lines
/// are read as this toolchain writes them: the spaces around them, and the words of a `BEGIN` line after its format,
/// are for people and not compared.
pub fn part_of(text: &str, span: Span) -> String {
    let all = lines(text);
    let mut out = format!("{BEGIN}\n");
    for l in &all[span.begin + 1..span.end] {
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// What `--check` finds in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Current,
    /// the first line that differs (1-based, in the file), and the difference
    Stale { line: usize, diff: String },
    Absent,
    Malformed(Malformed),
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Current => "current",
            State::Stale { .. } => "stale",
            State::Absent => "absent",
            State::Malformed(_) => "malformed",
        }
    }
}

/// The state of a file's text (None: no file) against the part generated now.
pub fn state(text: Option<&str>, generated: &str) -> State {
    let Some(text) = text else { return State::Absent };
    match find(text) {
        Err(m) => State::Malformed(m),
        Ok(None) => State::Absent,
        Ok(Some(span)) => {
            let held = part_of(text, span);
            if held == generated {
                State::Current
            } else {
                let (line, diff) = diff(&held, generated, span.begin + 1);
                State::Stale { line, diff }
            }
        }
    }
}

/// The file's line end: CR LF when its first line ends so, else LF.
fn line_end(text: &str) -> &'static str {
    match text.find('\n') {
        Some(i) if i > 0 && text.as_bytes()[i - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

/// The file's text with `generated` (lines each ended by a line feed) in place of its part, or after its last line
/// and one blank line when it has none; every byte outside the part is kept. Err when its markers are malformed.
pub fn written(text: &str, generated: &str) -> Result<String, Malformed> {
    let eol = line_end(text);
    let part: String = generated.lines().map(|l| format!("{l}{eol}")).collect();
    match find(text)? {
        Some(span) => {
            // the byte offsets of the BEGIN line's start and of the END line's end, line end included
            let mut starts = vec![0usize];
            for (i, b) in text.bytes().enumerate() {
                if b == b'\n' {
                    starts.push(i + 1);
                }
            }
            let from = starts[span.begin];
            let to = starts.get(span.end + 1).copied().unwrap_or(text.len());
            let ended = text[..to].ends_with('\n');
            let mut out = String::with_capacity(text.len() + part.len());
            out.push_str(&text[..from]);
            if ended {
                out.push_str(&part);
            } else {
                // the END line was the file's last and had no line end: neither has the new one
                out.push_str(part.strip_suffix(eol).unwrap_or(&part));
            }
            out.push_str(&text[to..]);
            Ok(out)
        }
        None if text.is_empty() => Ok(part),
        None => {
            let mut out = text.to_string();
            if !out.ends_with('\n') {
                out.push_str(eol);
            }
            if !out.ends_with(&format!("{eol}{eol}")) && out != eol {
                out.push_str(eol);
            }
            out.push_str(&part);
            Ok(out)
        }
    }
}

/// A unified difference of two texts' lines with no context, at most `MAX_DIFF` lines, then `and N more lines`: the
/// first line that differs (1-based, counting from `first` for the old text's first line), and the difference.
pub fn diff(old: &str, new: &str, first: usize) -> (usize, String) {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = edits(&a, &b);
    let mut hunks: Vec<String> = vec!["--- AGENTS.md".into(), "+++ fortis agents".into()];
    let mut first_line = None;
    let (mut i, mut j, mut k) = (0usize, 0usize, 0usize);
    while k < ops.len() {
        if ops[k] == Op::Same {
            i += 1;
            j += 1;
            k += 1;
            continue;
        }
        let (si, sj) = (i, j);
        let (mut dels, mut adds) = (Vec::new(), Vec::new());
        while k < ops.len() && ops[k] != Op::Same {
            match ops[k] {
                Op::Delete => {
                    dels.push(a[i]);
                    i += 1;
                }
                Op::Insert => {
                    adds.push(b[j]);
                    j += 1;
                }
                Op::Same => unreachable!(),
            }
            k += 1;
        }
        first_line.get_or_insert(first + si);
        let range = |start: usize, n: usize| match n {
            0 => format!("{},0", start + first - 1),
            1 => format!("{}", start + first),
            n => format!("{},{n}", start + first),
        };
        hunks.push(format!("@@ -{} +{} @@", range(si, dels.len()), range(sj, adds.len())));
        hunks.extend(dels.iter().map(|l| format!("-{l}")));
        hunks.extend(adds.iter().map(|l| format!("+{l}")));
    }
    let total = hunks.len();
    let mut out: String = hunks.iter().take(MAX_DIFF).map(|l| format!("{l}\n")).collect();
    if total > MAX_DIFF {
        out.push_str(&format!("and {} more lines\n", total - MAX_DIFF));
    }
    (first_line.unwrap_or(first), out)
}

/// The most lines `--check` prints of a difference.
pub const MAX_DIFF: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Same,
    Delete,
    Insert,
}

/// The shortest edit of `a` into `b` by its longest common subsequence; a pair too large for that is one replacement.
fn edits(a: &[&str], b: &[&str]) -> Vec<Op> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > 4_000_000 {
        let mut out = vec![Op::Delete; n];
        out.extend(vec![Op::Insert; m]);
        return out;
    }
    let mut table = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[at(i, j)] = if a[i] == b[j] { table[at(i + 1, j + 1)] + 1 } else { table[at(i + 1, j)].max(table[at(i, j + 1)]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(n + m);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push(Op::Same);
            i += 1;
            j += 1;
        } else if j < m && (i == n || table[at(i, j + 1)] >= table[at(i + 1, j)]) {
            out.push(Op::Insert);
            j += 1;
        } else {
            out.push(Op::Delete);
            i += 1;
        }
    }
    // a run of changes is written deletions first, as a unified difference is
    let mut k = 0;
    while k < out.len() {
        if out[k] == Op::Same {
            k += 1;
            continue;
        }
        let start = k;
        while k < out.len() && out[k] != Op::Same {
            k += 1;
        }
        out[start..k].sort_by_key(|op| *op != Op::Delete);
    }
    out
}

/// What is at a file's path, read as `--write` reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// no file
    Nothing,
    /// a file `--write` refuses, never read through: a link, not a regular file, or not UTF-8 (the line to blame, when
    /// one is), and why
    Refused { line: Option<usize>, why: String },
    /// its text
    Text(String),
}

/// What is at `path`, without following a link: Err only when the file cannot be read (its permissions, the disk).
pub fn inspect(path: &Path) -> Result<Found, String> {
    let shown = fortis_diag::paths::shown(path);
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Found::Nothing),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    if metadata.file_type().is_symlink() {
        return Ok(Found::Refused { line: None, why: "a symbolic link; fortis agents reads and writes only a regular file, reached through no link".into() });
    }
    if !metadata.is_file() {
        return Ok(Found::Refused { line: None, why: "not a regular file; fortis agents reads and writes only a regular file".into() });
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{shown}: {e}"))?;
    Ok(match String::from_utf8(bytes) {
        Ok(text) => Found::Text(text),
        Err(_) => Found::Refused { line: Some(1), why: "not UTF-8 text; fortis agents reads and writes only UTF-8".into() },
    })
}

/// Why `--write` refuses a file, before generating anything: a link, not a regular file, not UTF-8, or malformed
/// markers. Ok(None) when there is no file; Ok(Some(text)) its text.
pub fn readable(path: &Path) -> Result<Option<String>, String> {
    let shown = fortis_diag::paths::shown(path);
    match inspect(path)? {
        Found::Nothing => Ok(None),
        Found::Refused { why, .. } => Err(format!("{shown}: {why}")),
        Found::Text(t) => Ok(Some(t)),
    }
}

/// Write `text` over the file at `path`: into a new file beside it first, then renamed into place, so a write that
/// fails leaves the file as it was. The file's permissions are kept.
pub fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "AGENTS.md".into());
    let temporary = path.with_file_name(format!(".{name}.fortis-agents-{}", std::process::id()));
    let _ = std::fs::remove_file(&temporary);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if let Ok(m) = std::fs::metadata(path) {
            std::fs::set_permissions(&temporary, m.permissions())?;
        }
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(body: &str) -> String {
        format!("{BEGIN}\n{body}\n{END}\n")
    }

    #[test]
    fn a_part_is_found_between_its_markers() {
        let text = format!("# Human\n\ntext\n\n{}", part("## This package\nrow"));
        assert_eq!(find(&text), Ok(Some(Span { begin: 4, end: 7 })));
        assert_eq!(find("# Human only\n"), Ok(None));
        assert_eq!(find(""), Ok(None));
    }

    #[test]
    fn markers_in_a_fence_are_not_markers() {
        let text = format!("# Guide\n\n```markdown\n{BEGIN}\n{END}\n```\n\n~~~~\n{END}\n~~~~\n");
        assert_eq!(find(&text), Ok(None));
        // the part's own fence (Commands) does not hide its END line
        let text = part("```sh\nfortis check .\n```");
        assert_eq!(find(&text), Ok(Some(Span { begin: 0, end: 4 })));
    }

    #[test]
    fn every_malformed_form_names_its_line() {
        let cases = [
            (format!("{BEGIN}\nx\n"), 1, "no END"),
            (format!("x\n{END}\n"), 2, "no BEGIN"),
            (format!("{BEGIN}\n{BEGIN}\n{END}\n"), 2, "second BEGIN"),
            (format!("{BEGIN}\n{END}\n{END}\n"), 3, "second END"),
            ("<!-- BEGIN fortis agents v2: newer -->\n<!-- END fortis agents -->\n".to_string(), 1, "format v2"),
            ("<!-- BEGIN fortis agents -->\n".to_string(), 1, "not `<!-- BEGIN"),
            ("<!-- BEGIN fortis agents v1\n".to_string(), 1, "not `<!-- BEGIN"),
            (format!("{BEGIN}\n<!-- END fortis agents here -->\n"), 2, "not exactly"),
        ];
        for (text, line, words) in cases {
            let m = find(&text).expect_err(&text);
            assert_eq!(m.line, line, "{text}");
            assert!(m.message.contains(words), "{}: {}", text, m.message);
        }
    }

    #[test]
    fn spaces_around_a_marker_are_ignored() {
        let text = format!("  {BEGIN}  \nx\n\t{END}\n");
        assert_eq!(find(&text), Ok(Some(Span { begin: 0, end: 2 })));
        // and the words of a BEGIN line after its format
        let mine = format!("<!-- BEGIN fortis agents v1: my words -->\nx\n{END}\n");
        assert_eq!(state(Some(&mine), &format!("{BEGIN}\nx\n{END}\n")), State::Current);
    }

    #[test]
    fn the_four_states() {
        let generated = part("## This package\nrow 1");
        assert_eq!(state(None, &generated), State::Absent);
        assert_eq!(state(Some("# Human\n"), &generated), State::Absent);
        assert_eq!(state(Some(&format!("# Human\n\n{generated}")), &generated), State::Current);
        // carriage returns are line feeds to the comparison
        let crlf = format!("# Human\r\n\r\n{}", generated.replace('\n', "\r\n"));
        assert_eq!(state(Some(&crlf), &generated), State::Current);
        let stale = format!("# Human\n\n{}", part("## This package\nrow 0"));
        match state(Some(&stale), &generated) {
            State::Stale { line, diff } => {
                assert_eq!(line, 5);
                assert_eq!(diff, "--- AGENTS.md\n+++ fortis agents\n@@ -5 +5 @@\n-row 0\n+row 1\n");
            }
            s => panic!("{s:?}"),
        }
        assert!(matches!(state(Some(&format!("{BEGIN}\n")), &generated), State::Malformed(_)));
    }

    #[test]
    fn a_difference_names_insertions_and_deletions_as_unified_diff_does() {
        let (line, d) = diff("a\nb\nc\n", "a\nb\nx\nc\n", 10);
        assert_eq!(line, 12);
        assert_eq!(d, "--- AGENTS.md\n+++ fortis agents\n@@ -11,0 +12 @@\n+x\n");
        let (_, d) = diff("a\nb\nc\n", "a\nc\n", 1);
        assert_eq!(d, "--- AGENTS.md\n+++ fortis agents\n@@ -2 +1,0 @@\n-b\n");
        let (_, d) = diff("a\nb\nc\n", "a\nx\ny\n", 1);
        assert_eq!(d, "--- AGENTS.md\n+++ fortis agents\n@@ -2,2 +2,2 @@\n-b\n-c\n+x\n+y\n");
        let many: String = (0..100).map(|i| format!("{i}\n")).collect();
        let (_, d) = diff("", &many, 1);
        assert_eq!(d.lines().count(), MAX_DIFF + 1);
        assert!(d.ends_with("and 43 more lines\n"), "{d}");
    }

    #[test]
    fn writing_keeps_every_byte_outside_the_part() {
        let generated = part("new");
        // replaced in place
        let text = format!("# Human\n\n{}\ntrailer\n", part("old"));
        assert_eq!(written(&text, &generated).unwrap(), format!("# Human\n\n{generated}\ntrailer\n"));
        // appended after one blank line
        assert_eq!(written("# Human\n", &generated).unwrap(), format!("# Human\n\n{generated}"));
        assert_eq!(written("# Human", &generated).unwrap(), format!("# Human\n\n{generated}"));
        assert_eq!(written("# Human\n\n", &generated).unwrap(), format!("# Human\n\n{generated}"));
        // a new file is the part alone
        assert_eq!(written("", &generated).unwrap(), generated);
        // the file's own line ends
        let crlf = "# Human\r\n";
        assert_eq!(written(crlf, &generated).unwrap(), format!("# Human\r\n\r\n{}", generated.replace('\n', "\r\n")));
        // a last END line with no line end keeps none
        let text = format!("# Human\n\n{}", part("old").trim_end());
        assert_eq!(written(&text, &generated).unwrap(), format!("# Human\n\n{}", generated.trim_end()));
        assert!(written(&format!("{BEGIN}\n"), &generated).is_err());
    }
}
