//! The review view (v0.9 R5, R6; PROG-PRD-04; X-347). It reads the guarantee diff's records
//! (reference/schemas/review.schema.json) and the two versions' text, never the typer:
//!
//! - **Guarantees** ([`guarantees`]): one block per changed declaration, the declarations that change authority
//!   first, each block's rows in the diff's group order (authority, effects, failures, architecture, claims,
//!   refinements, visibility, API), with the checker's reason for each change when `--explain` asks for it.
//! - **Lines** ([`line_diff`], [`hunk_lines`]): the changed lines of each file as a unified diff, in which routine
//!   markers are dimmed and exceptional ones highlighted ([`markers`]), with a weakened claim highlighted where the
//!   old head wrote it. The text of every line is the source's, byte for byte; only the terminal's colours are added.
//! - **One file** ([`marker_view`]): `fortis view --review FILE`, the same markers over a whole file, with no base.
//! - **Coerced arguments** (LR 8.5; D-3002): an argument that a coercion converts is a marker of its own class, which
//!   names the coercion on a line of its own below the argument's ([`annotations`]), since nothing at the call shows
//!   it; the checker says which arguments those are (`fortis_view::coercion_markers`).

use std::collections::HashSet;

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;

/// The guarantee groups in the order the diff writes them and the view shows them (R3): authority first.
pub const GROUPS: [&str; 9] = ["authority", "effects", "failures", "architecture", "claims", "coercions", "refinements", "visibility", "api"];

/// A group's place in [`GROUPS`]; an unknown name sorts last.
pub fn rank(group: &str) -> usize {
    GROUPS.iter().position(|g| *g == group).unwrap_or(GROUPS.len())
}

/// A position in one of the two versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: String,
    pub line: usize,
    pub column: usize,
}

/// The checker's reason for a change, at the site that brings it (`--explain`, R6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub place: Place,
    pub reason: String,
}

/// One `guarantee` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub group: String,
    pub change: String,
    pub declaration: String,
    pub place: Place,
    pub old: Option<Place>,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub exported: bool,
    pub compatibility: String,
    pub explain: Vec<Reason>,
}

/// The `diff-summary` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub changed: i64,
    pub breaking: i64,
    pub groups: Vec<(String, i64)>,
}

/// The records of one guarantee diff, as `fortis diff --format json` writes them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    pub changes: Vec<Change>,
    pub summary: Option<Summary>,
}

fn place(j: &Json) -> Option<Place> {
    Some(Place {
        file: j.get("file")?.as_str()?.to_string(),
        line: usize::try_from(j.get("line")?.as_i64()?).ok()?,
        column: usize::try_from(j.get("column")?.as_i64()?).ok()?,
    })
}

fn strings(j: Option<&Json>) -> Vec<String> {
    j.and_then(Json::as_arr).map_or(vec![], |v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

/// The records of a guarantee diff, one JSON object per line. Each must be a `guarantee` or `diff-summary` record
/// that the published schema accepts; anything else is refused with its line number, so the view never renders a
/// record it does not understand.
pub fn parse_records(text: &str) -> Result<Records, String> {
    let mut out = Records::default();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let at = i + 1;
        let j = Json::parse(line).map_err(|e| format!("line {at}: not JSON: {e}"))?;
        let kind = j.get("kind").and_then(Json::as_str).unwrap_or("");
        if kind != "guarantee" && kind != "diff-summary" {
            return Err(format!("line {at}: not a guarantee diff record (kind `{kind}`)"));
        }
        let errors = fortis_diag::validate_review(&j);
        if let Some(e) = errors.first() {
            return Err(format!("line {at}: {e}"));
        }
        if kind == "diff-summary" {
            let groups = match j.get("groups") {
                Some(Json::Obj(m)) => {
                    let mut g: Vec<(String, i64)> = m.iter().filter_map(|(k, v)| v.as_i64().map(|n| (k.clone(), n))).collect();
                    g.sort_by_key(|(k, _)| rank(k));
                    g
                }
                _ => vec![],
            };
            let n = |k: &str| j.get(k).and_then(Json::as_i64).unwrap_or(0);
            out.summary = Some(Summary { changed: n("changed"), breaking: n("breaking"), groups });
            continue;
        }
        let s = |k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let explain = j.get("explain").and_then(Json::as_arr).map_or(vec![], |v| {
            v.iter().filter_map(|r| Some(Reason { place: place(r)?, reason: r.get("reason")?.as_str()?.to_string() })).collect()
        });
        out.changes.push(Change {
            group: s("group"),
            change: s("change"),
            declaration: s("declaration"),
            place: place(&j).ok_or_else(|| format!("line {at}: no position"))?,
            old: j.get("old").and_then(place),
            before: strings(j.get("before")),
            after: strings(j.get("after")),
            exported: j.get("exported").and_then(Json::as_bool).unwrap_or(false),
            compatibility: s("compatibility"),
            explain,
        });
    }
    Ok(out)
}

/// The changes grouped by declaration, in the order the view shows them: a declaration comes before another when
/// its first group comes first (so every declaration whose authority changed leads), then in the records' order;
/// within a declaration, its changes in group order, then in the records' order.
pub fn ordered(records: &Records) -> Vec<(String, Vec<&Change>)> {
    let mut blocks: Vec<(String, Vec<(usize, &Change)>)> = Vec::new();
    for (i, c) in records.changes.iter().enumerate() {
        match blocks.iter_mut().find(|(d, _)| *d == c.declaration) {
            Some((_, rows)) => rows.push((i, c)),
            None => blocks.push((c.declaration.clone(), vec![(i, c)])),
        }
    }
    for (_, rows) in blocks.iter_mut() {
        rows.sort_by_key(|(i, c)| (rank(&c.group), *i));
    }
    blocks.sort_by_key(|(_, rows)| (rank(&rows[0].1.group), rows.iter().map(|(i, _)| *i).min().unwrap_or(0)));
    blocks.into_iter().map(|(d, rows)| (d, rows.into_iter().map(|(_, c)| c).collect())).collect()
}

/// How the view is drawn: colours for a terminal, and whether the reasons are shown (`--explain`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Style {
    pub color: bool,
    pub explain: bool,
}

/// SGR codes, applied only on a terminal.
const BOLD: &str = "1";
const DIM: &str = "2";
const RED: &str = "31";
const GREEN: &str = "32";
const YELLOW: &str = "33";
const CYAN: &str = "36";
/// An exceptional marker: bold and underlined, so it stands out without colour too.
const EXCEPTIONAL: &str = "1;4;33";
/// A coerced argument: underlined, as code that runs where the call shows none, and named on the line below.
const COERCED: &str = "4;36";

fn paint(style: Style, code: &str, text: &str) -> String {
    if style.color && !code.is_empty() && !text.is_empty() {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_string()
    }
}

/// The widest fact that shares its line with its reason (`--explain`).
const FACTS_MAX: usize = 32;

fn width(s: &str) -> usize {
    s.chars().count()
}

fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(width(s))))
}

/// The sign and the facts of one change: what it added, what it removed, or what it became.
pub fn delta(c: &Change) -> (char, String) {
    let minus = |a: &[String], b: &[String]| -> Vec<String> { a.iter().filter(|x| !b.contains(x)).cloned().collect() };
    let list = |v: &[String]| if v.is_empty() { "none".to_string() } else { v.join(", ") };
    match c.change.as_str() {
        "added" => {
            let new = minus(&c.after, &c.before);
            ('+', list(if new.is_empty() { &c.after } else { &new }))
        }
        "removed" => {
            let gone = minus(&c.before, &c.after);
            ('-', list(if gone.is_empty() { &c.before } else { &gone }))
        }
        word => {
            let lead = if word == "widened" || word == "narrowed" { format!("{word} ") } else { String::new() };
            ('~', format!("{lead}{} → {}", list(&c.before), list(&c.after)))
        }
    }
}

/// The guarantee section: one block per declaration ([`ordered`]), then the summary line. `shown` turns a record's
/// path into the path the reader sees. Every column is aligned across the whole section.
pub fn guarantees(records: &Records, style: Style, shown: &dyn Fn(&str) -> String) -> Vec<String> {
    let blocks = ordered(records);
    if blocks.is_empty() {
        return vec!["no guarantee changes".to_string()];
    }
    // the rows, as plain text first, so the columns can be measured
    struct Row {
        group: String,
        sign: char,
        facts: String,
        reasons: Vec<(String, String)>,
    }
    let mut drawn: Vec<(String, String, String, Vec<Row>)> = Vec::new();
    for (decl, changes) in &blocks {
        let first = changes[0];
        let file = shown(&first.place.file);
        let mut tags: Vec<&str> = Vec::new();
        if changes.iter().any(|c| c.exported) {
            tags.push("exported");
        }
        if changes.iter().any(|c| c.compatibility == "breaking") {
            tags.push("breaking");
        } else if changes.iter().any(|c| c.compatibility == "compatible") {
            tags.push("compatible");
        }
        let rows = changes
            .iter()
            .map(|c| {
                let (sign, facts) = delta(c);
                let reasons = c
                    .explain
                    .iter()
                    .map(|r| {
                        let at = shown(&r.place.file);
                        let pos = if at == file { format!("{}:{}", r.place.line, r.place.column) } else { format!("{at}:{}:{}", r.place.line, r.place.column) };
                        (r.reason.clone(), pos)
                    })
                    .collect();
                Row { group: c.group.clone(), sign, facts, reasons }
            })
            .collect();
        drawn.push((decl.clone(), format!("{file}:{}", first.place.line), tags.join(", "), rows));
    }
    let decl_w = drawn.iter().map(|(d, ..)| width(d)).max().unwrap_or(0);
    let at_w = drawn.iter().map(|(_, a, ..)| width(a)).max().unwrap_or(0);
    let rows = || drawn.iter().flat_map(|(.., rows)| rows.iter());
    let group_w = rows().map(|r| width(&r.group)).max().unwrap_or(0);
    // a fact longer than FACTS_MAX keeps its own line, and its reasons start on the next, so one long head does not
    // push every reason across the screen
    let facts_w = rows().map(|r| width(&r.facts)).filter(|w| *w <= FACTS_MAX).max().unwrap_or(0);
    let reason_w = rows().flat_map(|r| r.reasons.iter()).map(|(r, _)| width(r)).max().unwrap_or(0);
    let mut out = Vec::new();
    for (decl, at, tags, rows) in &drawn {
        let tags = tags
            .split(", ")
            .filter(|t| !t.is_empty())
            .map(|t| paint(style, if t == "breaking" { "1;31" } else { "" }, t))
            .collect::<Vec<_>>()
            .join(", ");
        let gap = |w: usize, text: &str| " ".repeat(w.saturating_sub(width(text)) + 3);
        let line = if tags.is_empty() {
            format!("{}{}{}", paint(style, BOLD, decl), gap(decl_w, decl), paint(style, DIM, at))
        } else {
            format!("{}{}{}{}{tags}", paint(style, BOLD, decl), gap(decl_w, decl), paint(style, DIM, at), gap(at_w, at))
        };
        out.push(line);
        for r in rows {
            let sign_code = match r.sign {
                '+' => GREEN,
                '-' => RED,
                _ => YELLOW,
            };
            let head = format!("  {}  {} ", pad(&r.group, group_w), paint(style, sign_code, &r.sign.to_string()));
            if !style.explain || r.reasons.is_empty() {
                out.push(format!("{head}{}", r.facts).trim_end().to_string());
                continue;
            }
            let indent = " ".repeat(2 + group_w + 2 + 2 + facts_w);
            let long = width(&r.facts) > facts_w;
            if long {
                out.push(format!("{head}{}", r.facts));
            }
            for (k, (reason, pos)) in r.reasons.iter().enumerate() {
                let lead = if k == 0 && !long { format!("{head}{}", pad(&r.facts, facts_w)) } else { indent.clone() };
                out.push(format!("{lead}   {}   {}", pad(reason, reason_w), paint(style, DIM, pos)));
            }
        }
    }
    if let Some(s) = &records.summary {
        let groups = s.groups.iter().filter(|(_, n)| *n > 0).map(|(g, n)| format!("{g} {n}")).collect::<Vec<_>>().join(", ");
        out.push(String::new());
        out.push(format!("{} changed, {} breaking{}", s.changed, s.breaking, if groups.is_empty() { String::new() } else { format!(": {groups}") }));
    }
    out
}

/// What a marker tells a reviewer (PROG-PRD-04).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerClass {
    /// `copy`, `alias` and `move`: the ownership plumbing a reader can pass over, dimmed.
    Routine,
    /// `editable` and `trusted`: mutation and unchecked trust, highlighted.
    Exceptional,
    /// An argument a coercion converts before the callee runs (LR 8.5; D-3002): the marker's word is the coercion's
    /// name as the parameter writes it.
    Coerced,
}

impl MarkerClass {
    pub fn name(self) -> &'static str {
        match self {
            MarkerClass::Routine => "routine",
            MarkerClass::Exceptional => "exceptional",
            MarkerClass::Coerced => "coerced",
        }
    }
}

/// One marker: its 1-based line and column (in Unicode scalars, as the lexer counts), its length, word and class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub line: usize,
    pub column: usize,
    pub len: usize,
    pub word: String,
    pub class: MarkerClass,
}

/// The class of a marker word, or `None` for any other word.
pub fn marker_class(word: &str) -> Option<MarkerClass> {
    match word {
        "copy" | "alias" | "move" => Some(MarkerClass::Routine),
        "editable" | "trusted" => Some(MarkerClass::Exceptional),
        _ => None,
    }
}

/// Every marker of a parsed source, in source order: each keyword `copy`, `alias`, `move`, `editable` or `trusted`,
/// except where the language reads the word as something else. A member name may be a keyword (`list.copy()`;
/// LR 3.4), a head body is the owning kit's text (LR 16), and `cleanup(editable self)` is the cleanup's fixed form,
/// not a choice the author made (X-1205).
pub fn markers(src: &crate::Source) -> Vec<Marker> {
    let root = N::new(&src.parsed.root, &src.parsed.toks);
    let id = |t: &Token| t as *const Token as usize;
    let mut not_markers: HashSet<usize> = HashSet::new();
    for n in root.walk() {
        match n.name() {
            "memberName" | "keywordName" | "headBody" => not_markers.extend(n.tokens().into_iter().map(id)),
            "cleanupDecl" => not_markers.extend(n.direct_tokens().into_iter().map(id)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for t in root.tokens() {
        if t.kind != Kind::Kw || not_markers.contains(&id(t)) {
            continue;
        }
        let Some(class) = marker_class(&t.text) else { continue };
        let column = if t.line == 1 { t.col.saturating_sub(src.shift) } else { t.col };
        out.push(Marker { line: t.line, column, len: width(&t.text), word: t.text.clone(), class });
    }
    out.sort_by_key(|m| (m.line, m.column));
    out.dedup();
    out
}

/// A styled range of one line: 1-based column, length in scalars, SGR code.
type Paint = (usize, usize, &'static str);

/// A line's text with its ranges painted; the text itself is unchanged.
fn painted(text: &str, ranges: &[Paint], base: &str, style: Style) -> String {
    if !style.color {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut ranges: Vec<Paint> = ranges.iter().copied().filter(|(c, n, _)| *c >= 1 && *n > 0 && c - 1 + n <= chars.len()).collect();
    ranges.sort();
    let open = |code: &str| if code.is_empty() { String::new() } else { format!("\u{1b}[{code}m") };
    let mut s = open(base);
    let mut at = 1usize;
    for (col, len, code) in ranges {
        if col < at {
            continue;
        }
        s.extend(chars[at - 1..col - 1].iter());
        s.push_str(&format!("\u{1b}[0m{}{}", open(base), open(code)));
        s.extend(chars[col - 1..col - 1 + len].iter());
        s.push_str(&format!("\u{1b}[0m{}", open(base)));
        at = col + len;
    }
    s.extend(chars[at - 1..].iter());
    if !base.is_empty() {
        s.push_str("\u{1b}[0m");
    }
    s
}

fn marker_paint(m: &Marker) -> Paint {
    (m.column, m.len, match m.class { MarkerClass::Routine => DIM, MarkerClass::Exceptional => EXCEPTIONAL, MarkerClass::Coerced => COERCED })
}

/// `ranges` with every part a coerced argument covers cut out, then the coerced ranges: an argument a coercion converts
/// stays underlined inside a string's span, and after a routine marker at its own column (D-3002; the outside review's
/// Antigravity finding of 10 December). `painted` paints ranges that do not overlap.
fn under_coerced(ranges: Vec<Paint>, coerced: &[Paint]) -> Vec<Paint> {
    let mut out = Vec::new();
    for (c, n, code) in ranges {
        let mut pieces = vec![(c, c + n)];
        for &(cc, cn, _) in coerced {
            let (a, b) = (cc, cc + cn);
            pieces = pieces
                .into_iter()
                .flat_map(|(x, y)| if b <= x || a >= y { vec![(x, y)] } else { [(x, a.min(y)), (b.max(x), y)].into_iter().filter(|(p, q)| p < q).collect() })
                .collect();
        }
        out.extend(pieces.into_iter().map(|(x, y)| (x, y - x, code)));
    }
    out.extend(coerced.iter().copied());
    out
}

/// The lines naming the coercions of one source line's coerced arguments, each `^` under its argument and then
/// `coerced by NAME`, after `lead`, the width of what precedes the source text on the line above. A coerced marker
/// covers its argument's text on the argument's first line.
pub fn annotations(marks: &[&Marker], lead: &str, style: Style) -> Vec<String> {
    marks
        .iter()
        .filter(|m| m.class == MarkerClass::Coerced)
        .map(|m| {
            let at = " ".repeat(m.column.saturating_sub(1));
            format!("{lead}{at}{}", paint(style, COERCED, &format!("{} coerced by {}", "^".repeat(m.len.max(1)), m.word)))
        })
        .collect()
}

/// `fortis view --review FILE` (PROG-PRD-04): every line as `MARK NUMBER  TEXT`, where MARK is `!` on a line that
/// holds an exceptional marker, so the view reads without colour too. On a terminal, the source is highlighted as
/// `fortis view` highlights it, routine markers dimmed and exceptional ones highlighted. The text after the number
/// is the source line, byte for byte. A line with a coerced argument is followed by a line that starts with `~` and
/// has no number, naming the coercion under the argument ([`annotations`]; D-3002).
pub fn marker_view(text: &str, marks: &[Marker], style: Style) -> Vec<String> {
    let lines = crate::lines(text);
    let digits = lines.len().max(1).to_string().len().max(4);
    lines
        .iter()
        .flat_map(|l| {
            let here: Vec<&Marker> = marks.iter().filter(|m| m.line == l.number).collect();
            let flag = if here.iter().any(|m| m.class == MarkerClass::Exceptional) { "!" } else { " " };
            let body = if style.color {
                let mut ranges: Vec<Paint> = l
                    .spans
                    .iter()
                    .filter(|(c, _, _)| !here.iter().any(|m| m.column == *c))
                    .map(|&(c, n, class)| {
                        let code = match class {
                            "keyword" => "1;35",
                            "type" => CYAN,
                            "string" => GREEN,
                            "number" => YELLOW,
                            "comment" => "2;37",
                            _ => "",
                        };
                        (c, n, code)
                    })
                    .filter(|(_, _, code)| !code.is_empty())
                    .collect();
                ranges.extend(here.iter().filter(|m| m.class != MarkerClass::Coerced).map(|m| marker_paint(m)));
                let coerced: Vec<Paint> = here.iter().filter(|m| m.class == MarkerClass::Coerced).map(|m| marker_paint(m)).collect();
                painted(&l.text, &under_coerced(ranges, &coerced), "", style)
            } else {
                l.text.clone()
            };
            let number = format!("{:>digits$}", l.number);
            let lead = format!("{} {}", paint(style, if flag == "!" { EXCEPTIONAL } else { "" }, flag), paint(style, DIM, &number));
            // an empty line ends at its number: no trailing spaces
            let mut out = vec![if l.text.is_empty() { lead } else { format!("{lead}  {body}") }];
            out.extend(annotations(&here, &format!("~ {}  ", " ".repeat(digits)), style));
            out
        })
        .collect()
}

/// The JSON line of `fortis view --review --json`: `fortis view --json`'s `line` record with the line's markers,
/// each `[column, length, class]`, compact as every `--format json` record is written; a `coerced` marker adds the
/// coercion's name, `[column, length, "coerced", NAME]` (D-3002).
pub fn marker_line_json(path: &str, line: &crate::Line, marks: &[Marker]) -> String {
    let spans: Vec<String> = line.spans.iter().map(|(c, n, k)| format!("[{c},{n},{}]", crate::js(k))).collect();
    let ms: Vec<String> = marks
        .iter()
        .filter(|m| m.line == line.number)
        .map(|m| match m.class {
            MarkerClass::Coerced => format!("[{},{},{},{}]", m.column, m.len, crate::js(m.class.name()), crate::js(&m.word)),
            _ => format!("[{},{},{}]", m.column, m.len, crate::js(m.class.name())),
        })
        .collect();
    format!(
        "{{\"kind\":\"line\",\"line\":{},\"markers\":[{}],\"path\":{},\"spans\":[{}],\"text\":{}}}",
        line.number,
        ms.join(","),
        crate::js(path),
        spans.join(","),
        crate::js(&line.text)
    )
}

/// What a line of the line diff is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Same,
    Removed,
    Added,
}

/// One line of a hunk: its tag and its 1-based number in the old and the new version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: Tag,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// A unified diff's hunk: the old and new ranges, as `@@ -old_start,old_len +new_start,new_len @@` gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<DiffLine>,
}

/// A text's lines, each with its line feed when it has one: a last line without one differs from the same text with
/// one, as in `diff -u`.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Past this many differences, the diff stops looking for a shortest edit and replaces the changed middle whole: the
/// result is still a correct diff, only longer. It bounds the search's memory to about MAX_D² entries.
const MAX_D: usize = 4000;

/// The shortest edit script between `a` and `b` (Myers, "An O(ND) Difference Algorithm and Its Variations", 1986),
/// as tags in order; `None` past [`MAX_D`] differences.
fn myers(a: &[&str], b: &[&str]) -> Option<Vec<Tag>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    // trace[d]: v after round d - 1, for k in -(d-1)..=(d-1)
    let mut trace: Vec<Vec<isize>> = vec![vec![]];
    let mut last = None;
    'rounds: for d in 0..=max.min(MAX_D) as isize {
        if d > 0 {
            trace.push(v[(off - d + 1) as usize..=(off + d - 1) as usize].to_vec());
        }
        let mut k = -d;
        while k <= d {
            let i = (off + k) as usize;
            let mut x = if k == -d || (k != d && v[i - 1] < v[i + 1]) { v[i + 1] } else { v[i - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[i] = x;
            if x >= n && y >= m {
                last = Some(d);
                break 'rounds;
            }
            k += 2;
        }
    }
    let total = last?;
    let mut ops = Vec::with_capacity((n + m) as usize);
    let (mut x, mut y) = (n, m);
    for d in (1..=total).rev() {
        let prev = &trace[d as usize];
        let get = |k: isize| prev[(k + d - 1) as usize];
        let k = x - y;
        let down = k == -d || (k != d && get(k - 1) < get(k + 1));
        let prev_k = if down { k + 1 } else { k - 1 };
        let prev_x = get(prev_k);
        let prev_y = prev_x - prev_k;
        let (mid_x, mid_y) = if down { (prev_x, prev_x - k) } else { (prev_x + 1, prev_x + 1 - k) };
        while x > mid_x && y > mid_y {
            ops.push(Tag::Same);
            x -= 1;
            y -= 1;
        }
        ops.push(if down { Tag::Added } else { Tag::Removed });
        x = prev_x;
        y = prev_y;
    }
    while x > 0 && y > 0 {
        ops.push(Tag::Same);
        x -= 1;
        y -= 1;
    }
    ops.reverse();
    Some(ops)
}

/// The edit script between two line lists: common lines first and last, then the shortest edit of the middle.
pub fn edit_script(a: &[&str], b: &[&str]) -> Vec<Tag> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let middle = myers(am, bm).unwrap_or_else(|| {
        let mut all = vec![Tag::Removed; am.len()];
        all.extend(vec![Tag::Added; bm.len()]);
        all
    });
    let mut out = vec![Tag::Same; head];
    out.extend(middle);
    out.extend(vec![Tag::Same; tail]);
    out
}

/// The hunks of a unified diff with `context` lines around each change; hunks whose context would touch are one.
pub fn line_diff(a: &[&str], b: &[&str], context: usize) -> Vec<Hunk> {
    let mut lines = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    for tag in edit_script(a, b) {
        match tag {
            Tag::Same => {
                i += 1;
                j += 1;
                lines.push(DiffLine { tag, old: Some(i), new: Some(j) });
            }
            Tag::Removed => {
                i += 1;
                lines.push(DiffLine { tag, old: Some(i), new: None });
            }
            Tag::Added => {
                j += 1;
                lines.push(DiffLine { tag, old: None, new: Some(j) });
            }
        }
    }
    let changed: Vec<usize> = (0..lines.len()).filter(|&k| lines[k].tag != Tag::Same).collect();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for &k in &changed {
        let (from, to) = (k.saturating_sub(context), (k + context).min(lines.len() - 1));
        match spans.last_mut() {
            Some((_, end)) if from <= *end + 1 => *end = (*end).max(to),
            _ => spans.push((from, to)),
        }
    }
    spans
        .into_iter()
        .map(|(from, to)| {
            let part = lines[from..=to].to_vec();
            // the lines of each version before the hunk: a range's start when it is empty, as diff -u writes it
            let old_before = lines[..from].iter().filter(|l| l.old.is_some()).count();
            let new_before = lines[..from].iter().filter(|l| l.new.is_some()).count();
            let old_len = part.iter().filter(|l| l.old.is_some()).count();
            let new_len = part.iter().filter(|l| l.new.is_some()).count();
            Hunk {
                old_start: if old_len == 0 { old_before } else { old_before + 1 },
                old_len,
                new_start: if new_len == 0 { new_before } else { new_before + 1 },
                new_len,
                lines: part,
            }
        })
        .collect()
}

/// A hunk's header, as `diff -u` writes it: a range of one line gives only its start.
pub fn hunk_header(h: &Hunk) -> String {
    let range = |start: usize, len: usize| if len == 1 { start.to_string() } else { format!("{start},{len}") };
    format!("@@ -{} +{} @@", range(h.old_start, h.old_len), range(h.new_start, h.new_len))
}

/// What each version's lines carry for the line diff: the text, its markers and the claims a change weakened there.
pub struct Side<'a> {
    pub lines: Vec<&'a str>,
    pub markers: Vec<Marker>,
    /// (line, column, word): a word of the old head that a `claims` change removed, highlighted as exceptional
    pub weakened: Vec<(usize, usize, String)>,
}

impl<'a> Side<'a> {
    /// A version's text; `src` is its parse when it has one, for the markers.
    pub fn new(text: &'a str, src: Option<&crate::Source>) -> Side<'a> {
        Side { lines: split_lines(text), markers: src.map_or(vec![], markers), weakened: vec![] }
    }

    fn ranges(&self, line: usize) -> Vec<Paint> {
        let here: Vec<&Marker> = self.markers.iter().filter(|m| m.line == line).collect();
        let mut out: Vec<Paint> = here.iter().filter(|m| m.class != MarkerClass::Coerced).map(|m| marker_paint(m)).collect();
        out.extend(self.weakened.iter().filter(|w| w.0 == line).map(|w| (w.1, width(&w.2), EXCEPTIONAL)));
        let coerced: Vec<Paint> = here.iter().filter(|m| m.class == MarkerClass::Coerced).map(|m| marker_paint(m)).collect();
        let mut out = under_coerced(out, &coerced);
        out.sort();
        out.dedup_by_key(|p| p.0);
        out
    }
}

/// The words a `claims` change removed from a head, placed on the old version's head line: each removed word that
/// the old text writes on that line before the declaration's own position. `is_this_file` says whether a record's
/// old path is the file whose tokens `lexed` are.
pub fn weakened_words(changes: &[Change], is_this_file: &dyn Fn(&str) -> bool, lexed: &[Token]) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for c in changes.iter().filter(|c| c.group == "claims") {
        let Some(old) = c.old.as_ref().filter(|o| is_this_file(&o.file)) else { continue };
        let gone: Vec<&String> = c.before.iter().filter(|w| !c.after.contains(w)).collect();
        for t in lexed.iter().filter(|t| t.line == old.line && t.col < old.column) {
            if gone.iter().any(|w| **w == t.text) && matches!(t.kind, Kind::Kw | Kind::Upper) {
                out.push((t.line, t.col, t.text.clone()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A file's hunks as text: the header line, then each `@@` line and its lines, `+` added, `-` removed and ` `
/// unchanged, with `\ No newline at end of file` after a last line that has no line feed, as `diff -u` writes it.
/// On a terminal, added lines are green and removed ones red, with the markers painted over them.
pub fn hunk_lines(header: &str, hunks: &[Hunk], old: &Side, new: &Side, style: Style) -> Vec<String> {
    let mut out = vec![paint(style, BOLD, header)];
    for h in hunks {
        out.push(paint(style, CYAN, &hunk_header(h)));
        for l in &h.lines {
            let (side, number, sign, base) = match l.tag {
                Tag::Same => (new, l.new.unwrap_or(0), ' ', ""),
                Tag::Removed => (old, l.old.unwrap_or(0), '-', RED),
                Tag::Added => (new, l.new.unwrap_or(0), '+', GREEN),
            };
            let raw = side.lines.get(number.wrapping_sub(1)).copied().unwrap_or("");
            let text = raw.strip_suffix('\n').unwrap_or(raw);
            // the sign is the line's first column, so the ranges move one to the right
            let ranges: Vec<Paint> = side.ranges(number).into_iter().map(|(c, n, code)| (c + 1, n, code)).collect();
            out.push(painted(&format!("{sign}{text}"), &ranges, base, style));
            // a coerced argument's coercion, named on a line of its own, `~` where the sign would be (D-3002)
            let here: Vec<&Marker> = side.markers.iter().filter(|m| m.line == number).collect();
            out.extend(annotations(&here, "~", style));
            if !raw.ends_with('\n') {
                out.push("\\ No newline at end of file".to_string());
            }
        }
    }
    out
}

/// The escape sequences a terminal rendering adds, removed: what is left is the plain rendering.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(group: &str, kind: &str, decl: &str, before: &[&str], after: &[&str]) -> Change {
        Change {
            group: group.into(),
            change: kind.into(),
            declaration: decl.into(),
            place: Place { file: "new/prices.ft".into(), line: 8, column: 12 },
            old: Some(Place { file: "old/prices.ft".into(), line: 2, column: 17 }),
            before: before.iter().map(|s| s.to_string()).collect(),
            after: after.iter().map(|s| s.to_string()).collect(),
            exported: true,
            compatibility: "breaking".into(),
            explain: vec![],
        }
    }

    const PROBE: &str = r#"{"after": ["Console"], "before": [], "change": "added", "column": 12, "compatibility": "breaking", "declaration": "prices.linePrice", "explain": [{"column": 27, "file": "new/prices.ft", "line": 8, "reason": "the parameter `console: Console`"}], "exported": true, "file": "new/prices.ft", "group": "authority", "kind": "guarantee", "line": 8, "old": {"column": 17, "file": "old/prices.ft", "line": 2}}
{"after": [], "before": ["pure"], "change": "removed", "column": 12, "compatibility": "breaking", "declaration": "prices.linePrice", "explain": [{"column": 12, "file": "new/prices.ft", "line": 8, "reason": "the head no longer says `pure`"}], "exported": true, "file": "new/prices.ft", "group": "claims", "kind": "guarantee", "line": 8, "old": {"column": 17, "file": "old/prices.ft", "line": 2}}
{"after": ["alloc", "fail", "io"], "before": ["alloc", "fail"], "change": "added", "column": 12, "compatibility": "breaking", "declaration": "prices.linePrice", "explain": [{"column": 3, "file": "new/prices.ft", "line": 9, "reason": "console.print(\"pricing\")"}], "exported": true, "file": "new/prices.ft", "group": "effects", "kind": "guarantee", "line": 8, "old": {"column": 17, "file": "old/prices.ft", "line": 2}}
{"breaking": 1, "changed": 1, "groups": {"authority": 1, "claims": 1, "effects": 1}, "kind": "diff-summary", "new": "new", "old": "old"}
"#;

    fn shown(p: &str) -> String {
        p.strip_prefix("new/").or_else(|| p.strip_prefix("old/").map(|_| p)).unwrap_or(p).to_string()
    }

    #[test]
    fn records_parse_and_refuse_what_they_do_not_understand() {
        let r = parse_records(PROBE).unwrap();
        assert_eq!(r.changes.len(), 3);
        assert_eq!(r.changes[0].explain[0].place.column, 27);
        assert_eq!(r.summary.as_ref().unwrap().groups, vec![("authority".into(), 1), ("effects".into(), 1), ("claims".into(), 1)]);
        assert!(parse_records("{\"kind\": \"line\"}").unwrap_err().contains("line 1: not a guarantee diff record"));
        assert!(parse_records("\n{nope").unwrap_err().starts_with("line 2: not JSON"));
        let bad = r#"{"kind": "guarantee", "group": "colour", "change": "added", "declaration": "a", "file": "f", "line": 1, "column": 1, "before": [], "after": [], "exported": false, "compatibility": "none"}"#;
        assert!(parse_records(bad).unwrap_err().starts_with("line 1: "));
        assert_eq!(parse_records("").unwrap(), Records::default());
    }

    #[test]
    fn declarations_lead_with_their_first_group_and_rows_follow_group_order() {
        let mut effects_only = change("effects", "added", "a.first", &[], &["io"]);
        effects_only.compatibility = "compatible".into();
        let r = Records {
            changes: vec![
                effects_only,
                change("claims", "removed", "b.second", &["pure"], &[]),
                change("authority", "added", "b.second", &[], &["Console"]),
                change("api", "removed", "c.third", &["c.third"], &[]),
            ],
            summary: None,
        };
        let order: Vec<(String, Vec<&str>)> = ordered(&r).into_iter().map(|(d, cs)| (d, cs.iter().map(|c| c.group.as_str()).collect())).collect();
        assert_eq!(order, vec![("b.second".into(), vec!["authority", "claims"]), ("a.first".into(), vec!["effects"]), ("c.third".into(), vec!["api"])]);
    }

    #[test]
    fn the_probe_renders_as_q1_shows_it() {
        let r = parse_records(PROBE).unwrap();
        let plain = guarantees(&r, Style { color: false, explain: true }, &shown);
        assert_eq!(
            plain,
            vec![
                "prices.linePrice   prices.ft:8   exported, breaking",
                "  authority  + Console   the parameter `console: Console`   8:27",
                "  effects    + io        console.print(\"pricing\")           9:3",
                "  claims     - pure      the head no longer says `pure`     8:12",
                "",
                "1 changed, 1 breaking: authority 1, effects 1, claims 1",
            ]
        );
        let quiet = guarantees(&r, Style { color: false, explain: false }, &shown);
        assert_eq!(quiet[1], "  authority  + Console");
        let mut internal = parse_records(PROBE).unwrap();
        internal.changes.iter_mut().for_each(|c| {
            c.exported = false;
            c.compatibility = "none".into();
        });
        let bare = guarantees(&internal, Style { color: true, explain: false }, &shown);
        assert_eq!(strip_ansi(&bare[0]), "prices.linePrice   prices.ft:8", "no tags, no trailing spaces, even inside colours");
        let coloured = guarantees(&r, Style { color: true, explain: true }, &shown);
        assert!(coloured.iter().any(|l| l.contains('\u{1b}')));
        assert_eq!(coloured.iter().map(|l| strip_ansi(l)).collect::<Vec<_>>(), plain);
        assert_eq!(guarantees(&Records::default(), Style::default(), &shown), vec!["no guarantee changes"]);
    }

    #[test]
    fn several_reasons_stack_under_the_reason_column_and_other_files_are_named() {
        let mut c = change("effects", "added", "a.f", &[], &["io"]);
        c.explain = vec![
            Reason { place: Place { file: "new/prices.ft".into(), line: 9, column: 3 }, reason: "console.print(\"a\")".into() },
            Reason { place: Place { file: "new/log.ft".into(), line: 2, column: 5 }, reason: "log.write()".into() },
        ];
        let out = guarantees(&Records { changes: vec![c], summary: None }, Style { color: false, explain: true }, &shown);
        assert_eq!(out[1], "  effects  + io   console.print(\"a\")   9:3");
        assert_eq!(out[2], "                  log.write()          log.ft:2:5");
    }

    #[test]
    fn a_long_fact_keeps_its_own_line_and_its_reason_aligns_below() {
        let mut short = change("effects", "added", "a.f", &[], &["io"]);
        short.explain = vec![Reason { place: Place { file: "new/prices.ft".into(), line: 9, column: 3 }, reason: "print()".into() }];
        let mut long = change("api", "added", "a.g", &[], &["export func g(console: Console, orders: List[Order]) Int"]);
        long.explain = vec![Reason { place: Place { file: "new/prices.ft".into(), line: 12, column: 8 }, reason: "a new exported function".into() }];
        let out = guarantees(&Records { changes: vec![short, long], summary: None }, Style { color: false, explain: true }, &shown);
        assert_eq!(out[1], "  effects  + io   print()                   9:3");
        assert_eq!(out[3], "  api      + export func g(console: Console, orders: List[Order]) Int");
        assert_eq!(out[4], "                  a new exported function   12:8");
    }

    #[test]
    fn deltas_show_what_was_added_removed_or_became() {
        assert_eq!(delta(&change("effects", "added", "d", &["alloc"], &["alloc", "io"])), ('+', "io".into()));
        assert_eq!(delta(&change("failures", "removed", "d", &["Free", "Gone"], &["Free"])), ('-', "Gone".into()));
        assert_eq!(delta(&change("refinements", "widened", "d", &["Int[0..10]"], &["Int[0..20]"])), ('~', "widened Int[0..10] → Int[0..20]".into()));
        assert_eq!(delta(&change("visibility", "changed", "d", &["exported"], &[])), ('~', "exported → none".into()));
    }

    fn marks(text: &str) -> Vec<(usize, usize, String, MarkerClass)> {
        let src = crate::parse(text).unwrap();
        markers(&src).into_iter().map(|m| (m.line, m.column, m.word, m.class)).collect()
    }

    #[test]
    fn markers_are_classed_and_names_that_are_keywords_are_not_markers() {
        let text = "trusted func f(xs: editable List[Int], ys: owned List[Int]) {\n  let a = copy ys\n  let b = alias a\n  give(move b)\n  let c = xs.copy()\n}\n";
        assert_eq!(
            marks(text),
            vec![
                (1, 1, "trusted".into(), MarkerClass::Exceptional),
                (1, 20, "editable".into(), MarkerClass::Exceptional),
                (2, 11, "copy".into(), MarkerClass::Routine),
                (3, 11, "alias".into(), MarkerClass::Routine),
                (4, 8, "move".into(), MarkerClass::Routine),
            ]
        );
        // the cleanup's fixed `editable self` is not a marker; a marker in its body is
        let cleanup = "class Res {\n  cleanup(editable self) {\n    let n = copy self.name\n  }\n}\n";
        assert_eq!(marks(cleanup), vec![(3, 13, "copy".into(), MarkerClass::Routine)]);
        // a fragment's first line keeps its own columns
        assert_eq!(marks("let a = move b\n"), vec![(1, 9, "move".into(), MarkerClass::Routine)]);
    }

    #[test]
    fn the_marker_view_keeps_every_line_byte_identical() {
        let text = "// é\ntrusted func f(xs: editable List[Int]) {\n  let a = copy xs\n}\n";
        let src = crate::parse(text).unwrap();
        let ms = markers(&src);
        let plain = marker_view(text, &ms, Style::default());
        assert_eq!(plain[1], "!    2  trusted func f(xs: editable List[Int]) {");
        assert_eq!(plain[2], "     3    let a = copy xs");
        let coloured = marker_view(text, &ms, Style { color: true, explain: false });
        assert!(coloured[1].contains("\u{1b}[1;4;33mtrusted\u{1b}[0m"));
        assert!(coloured[2].contains("\u{1b}[2mcopy\u{1b}[0m"));
        for (p, c) in plain.iter().zip(&coloured) {
            assert_eq!(&strip_ansi(c), p);
        }
        assert_eq!(marker_view("a\n\nb\n", &[], Style::default())[1], "     2");
        let body: Vec<String> = plain.iter().map(|l| l.get(8..).unwrap_or("").to_string()).collect();
        assert_eq!(body.join("\n") + "\n", text);
        let l = &crate::lines(text)[1];
        assert!(marker_line_json("f.ft", l, &ms).contains("\"markers\":[[1,7,\"exceptional\"],[20,8,\"exceptional\"]]"));
    }

    /// D-3002: an argument a coercion converts is underlined and named on a line of its own below, which starts with `~`
    /// and has no number, so every numbered line is still the source's; its JSON marker carries the coercion's name.
    #[test]
    fn a_coerced_argument_is_named_below_its_line() {
        let text = "func f() String => shown(500)\nfunc g() Int => 1\n";
        let m = Marker { line: 1, column: 26, len: 3, word: "half".into(), class: MarkerClass::Coerced };
        let plain = marker_view(text, &[m.clone()], Style::default());
        assert_eq!(plain, vec![
            "     1  func f() String => shown(500)".to_string(),
            format!("~{}^^^ coerced by half", " ".repeat(6 + 1 + 25)),
            "     2  func g() Int => 1".to_string(),
        ]);
        let coloured = marker_view(text, &[m.clone()], Style { color: true, explain: false });
        assert!(coloured[0].contains("\u{1b}[4;36m500\u{1b}[0m"), "{coloured:?}");
        assert_eq!(coloured.iter().map(|l| strip_ansi(l)).collect::<Vec<_>>(), plain);
        let l = &crate::lines(text)[0];
        assert!(marker_line_json("f.ft", l, &[m.clone()]).contains("\"markers\":[[26,3,\"coerced\",\"half\"]]"));
        // the review's hunks name it too, `~` where a line's sign is
        let side = Side { lines: split_lines(text), markers: vec![m], weakened: vec![] };
        let hunks = line_diff(&split_lines(""), &side.lines, 3);
        let empty = Side::new("", None);
        let out = hunk_lines("f.ft", &hunks, &empty, &side, Style::default());
        assert_eq!(out[2], "+func f() String => shown(500)");
        assert_eq!(out[3], format!("~{}^^^ coerced by half", " ".repeat(25)));
    }

    /// A coerced argument keeps its underline inside a string's span and after a routine marker at its own column: the
    /// other ranges are cut around it (the outside review's Antigravity finding of 10 December).
    #[test]
    fn a_coerced_underline_survives_overlapping_ranges() {
        assert_eq!(under_coerced(vec![(12, 19, GREEN)], &[(25, 3, COERCED)]), vec![(12, 13, GREEN), (28, 3, GREEN), (25, 3, COERCED)]);
        assert_eq!(under_coerced(vec![(20, 4, DIM)], &[(20, 6, COERCED)]), vec![(20, 6, COERCED)]);
        let text = "  takeOwn(move b)\n";
        let marks = vec![
            Marker { line: 1, column: 11, len: 4, word: "move".into(), class: MarkerClass::Routine },
            Marker { line: 1, column: 11, len: 6, word: "ownInt".into(), class: MarkerClass::Coerced },
        ];
        let coloured = marker_view(text, &marks, Style { color: true, explain: false });
        assert!(coloured[0].contains("\u{1b}[4;36mmove b\u{1b}[0m"), "{coloured:?}");
        assert_eq!(strip_ansi(&coloured[0]), "     1    takeOwn(move b)");
    }

    /// The reference: the length of a longest common subsequence, by dynamic programming.
    fn lcs(a: &[&str], b: &[&str]) -> usize {
        let mut row = vec![0usize; b.len() + 1];
        for x in a {
            let mut diag = 0;
            for (j, y) in b.iter().enumerate() {
                let up = row[j + 1];
                row[j + 1] = if x == y { diag + 1 } else { row[j + 1].max(row[j]) };
                diag = up;
            }
        }
        row[b.len()]
    }

    /// The new version, rebuilt from the old one and the hunks alone.
    fn apply(a: &[&str], b: &[&str], hunks: &[Hunk]) -> Vec<String> {
        let mut out = Vec::new();
        let mut next = 1usize;
        for h in hunks {
            let first_old = h.lines.iter().find_map(|l| l.old).unwrap_or(h.old_start + 1);
            while next < first_old {
                out.push(a[next - 1].to_string());
                next += 1;
            }
            for l in &h.lines {
                match l.tag {
                    Tag::Same => {
                        assert_eq!(a[l.old.unwrap() - 1], b[l.new.unwrap() - 1]);
                        out.push(a[l.old.unwrap() - 1].to_string());
                        next += 1;
                    }
                    Tag::Removed => next += 1,
                    Tag::Added => out.push(b[l.new.unwrap() - 1].to_string()),
                }
            }
        }
        while next <= a.len() {
            out.push(a[next - 1].to_string());
            next += 1;
        }
        out
    }

    /// A seeded generator (xorshift), so every failure replays.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    #[test]
    fn diffs_are_shortest_and_rebuild_the_new_version() {
        let words = ["a\n", "b\n", "c\n", "d\n", "e\n", "f"];
        let mut rng = Rng(0x5eed_1204);
        for case in 0..400 {
            let mut gen = || (0..rng.below(14)).map(|_| words[(rng.below(words.len() as u64)) as usize]).collect::<Vec<_>>();
            let (a, b) = (gen(), gen());
            let script = edit_script(&a, &b);
            let changed = script.iter().filter(|t| **t != Tag::Same).count();
            assert_eq!(changed, a.len() + b.len() - 2 * lcs(&a, &b), "case {case}: {a:?} {b:?}");
            for context in [0, 1, 3] {
                let hunks = line_diff(&a, &b, context);
                assert_eq!(apply(&a, &b, &hunks), b.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "case {case}");
                for h in &hunks {
                    assert_eq!(h.old_len, h.lines.iter().filter(|l| l.old.is_some()).count());
                    assert_eq!(h.new_len, h.lines.iter().filter(|l| l.new.is_some()).count());
                }
                if a == b {
                    assert!(hunks.is_empty());
                }
            }
        }
    }

    #[test]
    fn hunk_headers_follow_diff_u() {
        let old = split_lines("a\nb\nc\n");
        let new = split_lines("a\nb\nc\nd\n");
        let h = line_diff(&old, &new, 0);
        assert_eq!(hunk_header(&h[0]), "@@ -3,0 +4 @@");
        let h = line_diff(&split_lines(""), &split_lines("x\ny\n"), 3);
        assert_eq!(hunk_header(&h[0]), "@@ -0,0 +1,2 @@");
        let h = line_diff(&split_lines("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n"), &split_lines("1\n2\nthree\n4\n5\n6\n7\n8\nnine\n10\n"), 3);
        assert_eq!(h.len(), 1, "changes six lines apart share a hunk");
        assert_eq!(hunk_header(&h[0]), "@@ -1,10 +1,10 @@");
        let h = line_diff(&split_lines("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n"), &split_lines("one\n2\n3\n4\n5\n6\n7\n8\n9\n10\neleven\n"), 3);
        assert_eq!(h.iter().map(hunk_header).collect::<Vec<_>>(), vec!["@@ -1,4 +1,4 @@", "@@ -8,4 +8,4 @@"]);
    }

    #[test]
    fn a_last_line_without_a_line_feed_is_marked_and_changed_lines_are_painted() {
        let (a, b) = ("let x = copy y\n", "let x = copy y\nlet z = 1");
        let (old, new) = (Side::new(a, crate::parse(a).as_ref()), Side::new(b, crate::parse(b).as_ref()));
        let hunks = line_diff(&old.lines, &new.lines, 3);
        let plain = hunk_lines("f.ft", &hunks, &old, &new, Style::default());
        assert_eq!(plain, vec!["f.ft", "@@ -1 +1,2 @@", " let x = copy y", "+let z = 1", "\\ No newline at end of file"]);
        let coloured = hunk_lines("f.ft", &hunks, &old, &new, Style { color: true, explain: false });
        assert!(coloured[2].contains("\u{1b}[2mcopy"));
        assert_eq!(coloured.iter().map(|l| strip_ansi(l)).collect::<Vec<_>>(), plain);
    }

    #[test]
    fn a_weakened_claim_is_found_on_the_old_head() {
        let old_text = "// The price.\nexport pure try func linePrice(pence: Int) Int {\n  return pence\n}\n";
        let toks = fortis_syntax::lexer::lex(old_text).unwrap();
        let mut c = change("claims", "removed", "prices.linePrice", &["pure"], &[]);
        c.old = Some(Place { file: "old/prices.ft".into(), line: 2, column: 17 });
        assert_eq!(weakened_words(&[c.clone()], &|f| f == "old/prices.ft", &toks), vec![(2, 8, "pure".to_string())]);
        assert!(weakened_words(&[c], &|f| f == "other.ft", &toks).is_empty());
    }
}
