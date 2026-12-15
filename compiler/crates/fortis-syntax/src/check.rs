//! The syntax layer's judgement, a port of `try_parse` and `judge` in conformance/tools/run.py: lex (E-SYN-001 and
//! lexical E-SYN-000), parse (E-SYN-002 for each keyword standing where an identifier is required, then E-SYN-000 at
//! the furthest position any derivation reaches when no keyword explains it), E-SYN-004 for mixed operator families,
//! then each interpolation parsed as an expression that may neither await nor handle an outcome (LANG-03-06).

use std::collections::BTreeSet;

use fortis_diag::{Json, Record};

use crate::grammar::Recogniser;
use crate::lexer::{lex, Kind, Token};
use crate::runtime::{py_repr, Parser};
use crate::tree::{Child, Node, Parsed};

pub struct Outcome {
    pub ok: bool,
    pub code: Option<String>,
    pub line: usize,
    pub col: usize,
    pub records: Vec<Record>,
    pub parsed: Option<Parsed>,
    pub form: &'static str,
}

fn rec(file: &str, code: &str, message: String, rule: &str, line: usize, col: usize, expected: Vec<String>, found: &str) -> Record {
    Record::new(code, message, rule, file, line, col, Json::obj([("expected_tokens", Json::strs(expected)), ("found_token", Json::str(found))]))
}

/// E-SYN-001's correction (LR 3.2; D-1747, D-1769; conformance/tools/run.py's `semicolon_correction`): a `;` with
/// nothing after it on its line but blanks or a comment, or nothing before it, is deleted; a `;` between two statements
/// is replaced, with the blanks after it, by a line break and the line's indentation, so that each statement stands on
/// a line of its own. The edit is given only when it holds: the corrected text, read by the same rule (`start`), gets
/// past the first token after the edit. A `;` inside an expression (an argument list, an interpolation hole) separates
/// no statements, no single edit there keeps the program's meaning, and the record carries none. `line` and `col` are
/// the `;`'s place in `src` (1-based, columns in characters); `line_offset` is added to the edit's lines.
pub fn semicolon_correction(file: &str, src: &str, line: usize, col: usize, line_offset: usize, start: &'static str) -> Option<Json> {
    let text: Vec<char> = src.split('\n').nth(line.saturating_sub(1)).unwrap_or("").chars().collect();
    let before: String = text.iter().take(col.saturating_sub(1)).collect();
    let after: String = text.iter().skip(col).collect();
    let rest = after.trim_start_matches([' ', '\t']);
    let at = line + line_offset;
    let (kind, end, replacement) = if before.trim().is_empty() || rest.trim_end_matches('\r').is_empty() || rest.starts_with("//") {
        ("delete the semicolon", col + 1, String::new())
    } else {
        let blanks = after.chars().count() - rest.chars().count();
        let indent: String = text.iter().take_while(|c| **c == ' ' || **c == '\t').collect();
        ("break the line at the semicolon", col + 1 + blanks, format!("\n{indent}"))
    };
    if !correction_holds(src, start, line, col, end, &replacement) {
        return None;
    }
    Some(Json::obj([("kind", Json::str(kind)), ("edits", Json::Arr(vec![edit(file, at, col, at, end, &replacement)]))]))
}

/// Whether the text with `line`'s columns `col..end` replaced reads, by `start`, past the first token after the edit:
/// whole, or failing only further on (at another `;`, or a later mistake of its own).
fn correction_holds(src: &str, start: &'static str, line: usize, col: usize, end: usize, replacement: &str) -> bool {
    let mut lines: Vec<String> = src.split('\n').map(str::to_string).collect();
    let Some(text) = lines.get(line.wrapping_sub(1)).map(|l| l.chars().collect::<Vec<char>>()) else { return false };
    let (head, tail): (String, String) = (text.iter().take(col - 1).collect(), text.iter().skip(end - 1).collect());
    lines[line - 1] = format!("{head}{replacement}{tail}");
    let fixed = lines.join("\n");
    // where the edit ends in the corrected text, then the first character past blanks, line breaks and comments
    let breaks = replacement.matches('\n').count();
    let (mut l, mut c) = if breaks == 0 { (line, col + replacement.chars().count()) } else { (line + breaks, replacement.rsplit('\n').next().unwrap_or("").chars().count() + 1) };
    let rows: Vec<Vec<char>> = fixed.split('\n').map(|r| r.chars().collect()).collect();
    let next = loop {
        let Some(row) = rows.get(l - 1) else { break None };
        let rest = row.get(c - 1..).unwrap_or(&[]);
        let blanks = rest.iter().take_while(|ch| matches!(ch, ' ' | '\t' | '\r')).count();
        let word = &rest[blanks..];
        if word.is_empty() || word.starts_with(&['/', '/']) {
            (l, c) = (l + 1, 1);
            continue;
        }
        break Some((l, c + blanks));
    };
    let failed = match lex(&fixed) {
        Err(e) => (e.line, e.col),
        Ok(toks) => match parse_tokens(&toks, start) {
            Ok(_) => return true,
            Err((idx, _)) => (toks[idx].line, toks[idx].col),
        },
    };
    next.map_or(true, |n| failed > n)
}

pub(crate) fn edit(file: &str, line: usize, col: usize, end_line: usize, end_col: usize, replacement: &str) -> Json {
    Json::obj([
        ("file", Json::str(file)),
        ("line", Json::Int(line as i64)),
        ("column", Json::Int(col as i64)),
        ("end_line", Json::Int(end_line as i64)),
        ("end_column", Json::Int(end_col as i64)),
        ("replacement", Json::str(replacement)),
    ])
}

/// Parse with the generated parser; on failure, the reference's position comes from the recogniser.
pub(crate) fn parse_tokens(toks: &[Token], start: &'static str) -> Result<Node, (usize, BTreeSet<String>)> {
    match Parser::new(toks).parse(start) {
        Ok((node, _, _)) => Ok(node),
        Err(e) => match Recogniser::new(toks).recognise(start) {
            Err(f) => Err((f.token, f.expected)),
            Ok(()) => Err((e.token, e.expected.into_iter().collect())),
        },
    }
}

fn recognise_index(toks: &[Token], start: &'static str) -> usize {
    match Recogniser::new(toks).recognise(start) {
        Ok(()) => toks.len(),
        Err(f) => f.token,
    }
}

/// E-SYN-002 (LR 3.4): the keywords of the failing statement that stand where an identifier is required, as (their
/// indices in source order, the tokens with each of them read as an identifier), or `None` when no keyword explains the
/// failure. Keywords in the statement are read as identifiers of their case, one at a time from the failure backwards,
/// until the parse completes or passes the end of the statement; a statement may contain several offending keywords,
/// so reclassification is cumulative (bounded). conformance/tools/run.py's `_keyword_as_identifier`.
fn keyword_as_identifier(toks: &[Token], fail_idx: usize, start: &'static str) -> Option<(Vec<usize>, Vec<Token>)> {
    let stmt_end = (fail_idx..toks.len()).find(|&k| matches!(toks[k].kind, Kind::Nl | Kind::Eof)).unwrap_or(toks.len() - 1);
    let mut stmt_start = fail_idx;
    while stmt_start > 0 && toks[stmt_start - 1].kind != Kind::Nl {
        stmt_start -= 1;
    }
    let mut alt: Vec<Token> = toks.to_vec();
    let mut reclassified: Vec<usize> = Vec::new();
    let mut idx = fail_idx;
    loop {
        let mut progressed = false;
        let mut cand = idx as isize;
        while cand >= stmt_start as isize {
            let c = cand as usize;
            cand -= 1;
            if alt[c].kind != Kind::Kw {
                continue;
            }
            let saved = alt[c].kind;
            alt[c].kind = if alt[c].text.chars().next().map_or(false, |ch| ch.is_uppercase()) { Kind::Upper } else { Kind::Lower };
            let new_idx = recognise_index(&alt, start);
            if new_idx > idx {
                reclassified.push(c);
                idx = new_idx;
                progressed = true;
                break;
            }
            alt[c].kind = saved;
        }
        if !progressed {
            return None;
        }
        if idx > stmt_end {
            reclassified.sort_unstable();
            return Some((reclassified, alt));
        }
    }
}

/// The most `E-SYN-002` records one source gets (D-2975): each costs the source's parse again, so a file that uses a
/// keyword as a name everywhere is judged in bounded time; conformance/tools/run.py's `MAX_KEYWORD_RECORDS`.
pub const MAX_KEYWORD_RECORDS: usize = 100;

/// E-SYN-002 (LR 3.4; D-2975): every keyword that stands where an identifier is required, not only the first. The
/// failing statement's keywords are read as identifiers (`keyword_as_identifier`), and the parse starts again with them
/// read so, statement by statement, until it completes, stops on a statement that no keyword explains, or has found
/// `MAX_KEYWORD_RECORDS`. Returns the keywords' indices in source order, the failure that stopped it (the index and the
/// expected tokens, as `parse_tokens` gives them) if any, and the tokens as finally read. conformance/tools/run.py's
/// `keyword_collisions` is the same judgement.
pub(crate) fn keyword_collisions(toks: &[Token], failure: (usize, BTreeSet<String>), start: &'static str) -> (Vec<usize>, Option<(usize, BTreeSet<String>)>, Vec<Token>) {
    let mut found: Vec<usize> = Vec::new();
    let mut alt: Vec<Token> = toks.to_vec();
    let mut failure = Some(failure);
    while found.len() < MAX_KEYWORD_RECORDS {
        let Some((idx, _)) = &failure else { break };
        let Some((indices, read)) = keyword_as_identifier(&alt, *idx, start) else { break };
        found.extend(indices);
        alt = read;
        failure = parse_tokens(&alt, start).err();
    }
    found.sort_unstable();
    if found.len() >= MAX_KEYWORD_RECORDS {
        // the bound ends the list: what follows is not judged
        found.truncate(MAX_KEYWORD_RECORDS);
        failure = None;
    }
    (found, failure, alt)
}

/// The `E-SYN-000` record of a parse that stops at `toks[idx]` (LR 3.2): a call-site `try` (D-57.10) and an `error`
/// without its `code` (10.3; X-1364) have messages of their own; conformance/tools/run.py's `unexpected_record`.
fn unexpected_record(file: &str, src: &str, toks: &[Token], idx: usize, expected: BTreeSet<String>, start: &'static str, line_offset: usize) -> Record {
    let t = &toks[idx];
    let exp: Vec<String> = expected.into_iter().take(12).collect();
    // the token's text quoted as every message quotes source text (`characters::quote`; X-1298)
    let message = if call_site_try(toks, idx) { CALL_SITE_TRY.to_string() } else { format!("unexpected {} {}", t.kind.as_str(), crate::characters::quote(&t.text)) };
    // an `error` without its `code` (10.3; X-1364): the message says what is missing, and the correction writes it
    let unnamed = crate::error_codes::missing(file, src, toks, idx, line_offset, start, &crate::error_codes::file_module(file), &crate::error_codes::declared(toks));
    let (message, correction) = unnamed.unwrap_or((message, None));
    let mut r = rec(file, "E-SYN-000", message, "LANG-03-02", t.line + line_offset, t.col, exp, &t.text);
    r.correction = correction;
    r
}

const STOP: &[&str] = &["primaryExpr", "block", "argList", "headBody"];

fn families(node: &Node, toks: &[Token], found: &mut Vec<(&'static str, usize)>, root: bool) {
    let name = node.name();
    if STOP.contains(&name) || (name == "expr" && !root) {
        return;
    }
    let fam = match name {
        "outcomeExpr" => Some("outcome"),
        "coalesceExpr" => Some("coalesce"),
        "orExpr" | "andExpr" => Some("logical"),
        _ => None,
    };
    if let Some(fam) = fam {
        let op = node.children.iter().find_map(|c| match c {
            Child::Tok(i) => {
                let t = &toks[*i].text;
                let hit = (fam == "outcome" && (t == "or" || t == "catch")) || (fam == "coalesce" && t == "??") || (fam == "logical" && (t == "||" || t == "&&"));
                if hit {
                    Some(*i)
                } else {
                    None
                }
            }
            _ => None,
        });
        if let Some(i) = op {
            if !found.iter().any(|(f, _)| *f == fam) {
                found.push((fam, i));
            }
        }
    }
    for c in &node.children {
        if let Child::Node(n) = c {
            families(n, toks, found, false);
        }
    }
}

fn first_token(node: &Node) -> Option<usize> {
    for c in &node.children {
        match c {
            Child::Tok(i) => return Some(*i),
            Child::Node(n) => {
                if let Some(i) = first_token(n) {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// LR 5.6: the second operator family's token and the expression's first token, if families are mixed.
fn operator_mixing(node: &Node, toks: &[Token]) -> Option<(usize, usize)> {
    if node.name() == "expr" {
        let mut found = Vec::new();
        families(node, toks, &mut found, true);
        if found.len() > 1 {
            let mut ts: Vec<usize> = found.iter().map(|(_, i)| *i).collect();
            ts.sort_by_key(|i| (toks[*i].line, toks[*i].col));
            return Some((ts[1], first_token(node).unwrap_or(ts[1])));
        }
    }
    for c in &node.children {
        if let Child::Node(n) = c {
            if let Some(r) = operator_mixing(n, toks) {
                return Some(r);
            }
        }
    }
    None
}

/// LR 8.1: the single-word modifiers in their canonical order (the grammar's `modifiers` reads them in any order).
/// `coercion` is last, directly before `func` (LR 8.5, X-1413)
pub const MODIFIER_ORDER: [&str; 7] = ["trusted", "pure", "noalloc", "async", "try", "recovers", "coercion"];

/// LR 8.1 (D-59.4): the first `modifiers` whose single-word modifiers are out of the canonical order or written twice:
/// (the first word out of place, the first word, the last word, the words in canonical order, whether that word is
/// written twice). conformance/tools/parser.py's `check_modifier_order` is the same rule; `fortis fmt` applies the
/// reordering (fortis-fmt).
pub fn modifier_order(node: &Node, toks: &[Token]) -> Option<(usize, usize, usize, String, bool)> {
    let rank = |i: usize| MODIFIER_ORDER.iter().position(|m| *m == toks[i].text);
    if node.name() == "modifiers" {
        let words: Vec<usize> = node.children.iter().filter_map(|c| match c {
            Child::Tok(i) if rank(*i).is_some() => Some(*i),
            _ => None,
        }).collect();
        for pair in words.windows(2) {
            if rank(pair[1]) <= rank(pair[0]) {
                let canonical = MODIFIER_ORDER.iter().filter(|m| words.iter().any(|w| toks[*w].text == **m)).copied().collect::<Vec<_>>().join(" ");
                let twice = words.iter().take_while(|w| **w != pair[1]).any(|w| toks[*w].text == toks[pair[1]].text);
                return Some((pair[1], words[0], *words.last().unwrap(), canonical, twice));
            }
        }
        return None;
    }
    for c in &node.children {
        if let Child::Node(n) = c {
            if let Some(r) = modifier_order(n, toks) {
                return Some(r);
            }
        }
    }
    None
}

/// An `await` or an outcome operator in an interpolated expression (closures excluded).
fn suspend_or_outcome(node: &Node, toks: &[Token]) -> Option<usize> {
    let name = node.name();
    if name == "lambda" {
        return None;
    }
    if name == "unaryExpr" {
        if let Some(Child::Tok(i)) = node.children.first() {
            if toks[*i].kind == Kind::Kw && toks[*i].text == "await" {
                return Some(*i);
            }
        }
    }
    if name == "outcomeExpr" && node.children.len() > 1 {
        if let Some(i) = node.children.iter().find_map(|c| if let Child::Tok(i) = c { Some(*i) } else { None }) {
            return Some(i);
        }
    }
    for c in &node.children {
        if let Child::Node(n) = c {
            if let Some(r) = suspend_or_outcome(n, toks) {
                return Some(r);
            }
        }
    }
    None
}

/// LR 10.2 has no `try` at a call site: `try name` gets this message, not the generic one (D-57.10, FRICTION 25).
pub const CALL_SITE_TRY: &str = "a call is not marked `try`; handle its outcome with `or fail`, `or recover`, `catch` or `match`";

/// The parse failed on a name or `await` right after the keyword `try`: a call marked as fallible at its call site.
fn call_site_try(toks: &[Token], idx: usize) -> bool {
    let after = &toks[idx];
    idx > 0 && toks[idx - 1].kind == Kind::Kw && toks[idx - 1].text == "try"
        && (matches!(after.kind, Kind::Lower | Kind::Upper) || (after.kind == Kind::Kw && after.text == "await"))
}

pub fn try_parse(file: &str, src: &str, start: &'static str, line_offset: usize) -> Outcome {
    try_parse_at(file, src, start, line_offset, false)
}

fn try_parse_at(file: &str, src: &str, start: &'static str, line_offset: usize, block_hole: bool) -> Outcome {
    let fail = |code: &str, line: usize, col: usize, records: Vec<Record>| Outcome { ok: false, code: Some(code.into()), line, col, records, parsed: None, form: "module" };
    // the source quotas come first: past them nothing is lexed or parsed (PROG-SEC-01)
    let limit = |e: crate::limits::Exceeded| {
        let r = Record::new("E-LIM-002", format!("{e}: the input is not parsed"), "PROG-SEC-01", file, e.line + line_offset, e.col, Json::obj([("budget", Json::str(&e.budget)), ("operation", Json::str(&e.operation))]));
        Outcome { ok: false, code: Some("E-LIM-002".into()), line: e.line + line_offset, col: e.col, records: vec![r], parsed: None, form: "module" }
    };
    if let Err(e) = crate::limits::source(src) {
        return limit(e);
    }
    let toks = match lex(src) {
        Ok(t) => t,
        Err(e) if e.code == "E-LIM-002" => {
            return limit(crate::limits::Exceeded { budget: format!("nesting depth {}", crate::limits::MAX_NESTING), operation: e.message.split(" exceeds").next().unwrap_or(&e.message).to_string(), line: e.line, col: e.col });
        }
        Err(e) => {
            let rule = match e.code {
                "E-SYN-001" => "LANG-03-01",
                "E-SYN-002" => "LANG-03-04",
                "E-SYN-013" => "LANG-03-06",
                _ => "LANG-03-02",
            };
            let mut r = rec(file, e.code, e.message.clone(), rule, e.line + line_offset, e.col, vec![], &e.found);
            if e.code == "E-SYN-001" {
                r.correction = semicolon_correction(file, src, e.line, e.col, line_offset, start);
            }
            return fail(e.code, e.line + line_offset, e.col, vec![r]);
        }
    };
    if let Err(e) = crate::limits::tokens(&toks) {
        return limit(e);
    }
    let root = match parse_tokens(&toks, start) {
        Ok(n) => n,
        Err(failure) => {
            // every keyword used as a name (D-2975), then the failure no keyword explains, if the tokens still stop there
            let first = failure.0;
            let (keywords, failure, read) = keyword_collisions(&toks, failure, start);
            let mut records: Vec<Record> = keywords.iter().map(|&k| {
                let t = &toks[k];
                rec(file, "E-SYN-002", format!("keyword {} used as an identifier", py_repr(&t.text)), "LANG-03-04", t.line + line_offset, t.col, vec!["lowerIdent".into()], &t.text)
            }).collect();
            if let Some((idx, expected)) = failure {
                records.push(unexpected_record(file, src, &read, idx, expected, start, line_offset));
            }
            let (code, at) = match keywords.first() {
                Some(&k) => ("E-SYN-002", &toks[k]),
                None => ("E-SYN-000", &toks[first]),
            };
            return fail(code, at.line + line_offset, at.col, records);
        }
    };
    if let Some(o) = judge_tree(file, &toks, &root, line_offset, block_hole) {
        return o;
    }
    // the tree the checks and backends read: each list literal as the call it means (LR 6.2, X-1379)
    Outcome { ok: true, code: None, line: 0, col: 0, records: vec![], parsed: Some(crate::lists::read(Parsed { toks, root }, start)), form: "module" }
}

/// A parsed package module judged as a lone file is, after its grammar (D-1764, D-1767): operator families
/// (`E-SYN-004`), the modifiers' order (`E-SYN-014`; LR 8.1, D-1757, X-1226), then each interpolation hole
/// (`E-SYN-000`, `E-SYN-013`, and the hole's own syntax records, `E-SYN-014` and `E-SYN-001` included), each with its
/// correction, by `judge_tree`, the one judgement a file gets. `file` names the module as its records do. A package
/// read without its test syntax (`run`, `build`) has had it removed from `parsed.root`: `whole` false parses the
/// module's tokens again, so its tests are judged as a lone file's are. conformance/tools/resolve.py's
/// `module_syntax_records` is the same judgement.
pub fn module_records(file: &str, parsed: &Parsed, whole: bool) -> Vec<Record> {
    let again = if whole { None } else { parse_tokens(&parsed.toks, "module").ok() };
    let root = again.as_ref().unwrap_or(&parsed.root);
    judge_tree(file, &parsed.toks, root, 0, false).map(|o| o.records).unwrap_or_default()
}

/// Name the module a package module's records (and their corrections' edits) belong to: a module that does not parse
/// is judged before the package names it (`ModuleError`).
pub fn name_records(records: &mut [Record], file: &str) {
    for r in records {
        r.file = file.to_string();
        if let Some(Json::Obj(c)) = &mut r.correction {
            if let Some(Json::Arr(edits)) = c.get_mut("edits") {
                for e in edits.iter_mut() {
                    if let Json::Obj(e) = e {
                        e.insert("file".to_string(), Json::str(file));
                    }
                }
            }
        }
    }
}

/// The `E-SYN-014` record of the first modifier list out of canonical order, with the correction that rewrites it.
fn modifier_order_record(file: &str, toks: &[Token], root: &Node, line_offset: usize) -> Option<Record> {
    let (bad, first, last, canonical, twice) = modifier_order(root, toks)?;
    // LR 8.1 (D-59.4): a canonicalisation error, which the correction and `fortis fmt` fix by reordering
    let (b, f, l) = (&toks[bad], &toks[first], &toks[last]);
    let message = if twice {
        format!("modifier {} is written twice; write {}", py_repr(&b.text), py_repr(&canonical))
    } else {
        format!("modifier {} is out of the canonical order {}", py_repr(&b.text), py_repr(&canonical))
    };
    let mut r = rec(file, "E-SYN-014", message, "LANG-08-01", b.line + line_offset, b.col, vec![canonical.clone()], &b.text);
    r.correction = Some(Json::obj([
        ("kind", Json::str("write the modifiers in canonical order")),
        ("edits", Json::Arr(vec![edit(file, f.line + line_offset, f.col, l.line + line_offset, l.col + l.text.chars().count(), &canonical)])),
    ]));
    Some(r)
}

/// A file's judgements after a successful parse: operator families, modifier order, then each interpolation hole
/// parsed as an expression. Each gives its first finding, and the one first in source order is the file's (X-1298, for
/// review): a misordered lambda inside a string's hole on line 5 is reported before a misordered one on line 7.
/// `None` when the tree breaks none of them.
fn judge_tree(file: &str, toks: &[Token], root: &Node, line_offset: usize, block_hole: bool) -> Option<Outcome> {
    let fail = |code: &str, line: usize, col: usize, records: Vec<Record>| Outcome { ok: false, code: Some(code.into()), line, col, records, parsed: None, form: "module" };
    let mut found: Vec<Outcome> = Vec::new();
    if let Some((bad, first)) = operator_mixing(root, toks) {
        let (b, f) = (&toks[bad], &toks[first]);
        let mut r = rec(file, "E-SYN-004", format!("operator {} mixes operator families in one unparenthesised expression", py_repr(&b.text)), "LANG-05-06", b.line + line_offset, b.col, vec!["parentheses around one operand".into()], &b.text);
        r.correction = Some(Json::obj([
            ("kind", Json::str("parenthesise the left operand")),
            ("edits", Json::Arr(vec![edit(file, f.line + line_offset, f.col, f.line + line_offset, f.col, "("), edit(file, b.line + line_offset, b.col, b.line + line_offset, b.col, ") ")])),
        ]));
        found.push(fail("E-SYN-004", b.line + line_offset, b.col, vec![r]));
    }
    if let Some(r) = modifier_order_record(file, toks, root, line_offset) {
        let (line, col) = (r.line, r.column);
        found.push(fail("E-SYN-014", line, col, vec![r]));
    }
    found.extend(judge_holes(file, toks, line_offset, block_hole));
    // the first in source order; of two at one place, the earlier judgement
    found.into_iter().reduce(|a, b| if (b.line, b.col) < (a.line, a.col) { b } else { a })
}

/// The first interpolation hole, in source order, that breaks a judgement: its outcome.
fn judge_holes(file: &str, toks: &[Token], line_offset: usize, block_hole: bool) -> Option<Outcome> {
    let fail = |code: &str, line: usize, col: usize, records: Vec<Record>| Some(Outcome { ok: false, code: Some(code.into()), line, col, records, parsed: None, form: "module" });
    for t in toks {
        if !matches!(t.kind, Kind::Str | Kind::Block | Kind::Template) {
            continue;
        }
        for (isrc, iline, icol) in &t.interps {
            let mut o = try_parse_at(file, isrc, "expr", line_offset + iline - 1, block_hole || matches!(t.kind, Kind::Block | Kind::Template));
            if !o.ok {
                if matches!(t.kind, Kind::Block | Kind::Template) || block_hole {
                    o.col += icol - 1;
                    let code = if o.code.as_deref() == Some("E-LIM-002") { "E-LIM-002" } else { "E-SYN-013" };
                    o.code = Some(code.into());
                    for r in &mut o.records {
                        r.column += icol - 1;
                        r.code = code.into();
                        r.rule = if code == "E-LIM-002" { "PROG-SEC-01" } else { "LANG-03-06" }.into();
                        r.correction = None;
                    }
                } else {
                    // a string's hole is on one line: its records, and their corrections, move from the hole's
                    // columns to the source's, so an edit lands where the hole's text is (D-1758)
                    shift_columns(&mut o, icol - 1);
                    // and a correction holds only as the whole file reads it, where a line break inside a string's
                    // hole is refused (LR 3.6): a correction that breaks the line there is none (X-1298; D-1769)
                    for r in &mut o.records {
                        if correction_breaks_a_line(r) {
                            r.correction = None;
                        }
                    }
                }
                return Some(o);
            }
            if let Some(p) = &o.parsed {
                if let Some(bad) = suspend_or_outcome(&p.root, &p.toks) {
                    let code = if matches!(t.kind, Kind::Block | Kind::Template) || block_hole { "E-SYN-013" } else { "E-SYN-000" };
                    let column = if matches!(t.kind, Kind::Block | Kind::Template) || block_hole { icol + p.toks[bad].col - 1 } else { *icol };
                    let r = rec(file, code, "an interpolated expression may not await or handle an outcome".into(), "LANG-03-06", iline + line_offset, column, vec![], &p.toks[bad].text);
                    return fail(code, iline + line_offset, column, vec![r]);
                }
            }
        }
    }
    None
}

/// Whether a record's correction writes a line break.
fn correction_breaks_a_line(r: &Record) -> bool {
    let edits = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(|e| e.as_arr());
    edits.is_some_and(|edits| edits.iter().any(|e| e.get("replacement").and_then(|x| x.as_str()).is_some_and(|x| x.contains('\n'))))
}

/// Move an outcome, its records and their corrections' edits `by` columns right.
fn shift_columns(o: &mut Outcome, by: usize) {
    o.col += by;
    for r in &mut o.records {
        r.column += by;
        if let Some(Json::Obj(c)) = &mut r.correction {
            if let Some(Json::Arr(edits)) = c.get_mut("edits") {
                for e in edits.iter_mut() {
                    if let Json::Obj(e) = e {
                        for key in ["column", "end_column"] {
                            if let Some(Json::Int(n)) = e.get_mut(key) {
                                *n += by as i64;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The `{ ` that wraps a source as a function body moves its first line `width` columns right: put the outcome and its
/// records back in the source's own columns, so the interpretation that got further is judged, and reported, where
/// the source has its tokens (D-1096).
fn unwrap_first_line(o: &mut Outcome, width: usize) {
    let back = |line: usize, col: usize| if line == 1 && col > width { col - width } else { col };
    o.col = back(o.line, o.col);
    for r in &mut o.records {
        r.column = back(r.line, r.column);
        if let Some(Json::Obj(c)) = &mut r.correction {
            if let Some(Json::Arr(edits)) = c.get_mut("edits") {
                for e in edits.iter_mut() {
                    if let Json::Obj(e) = e {
                        let line = match e.get("line") { Some(Json::Int(n)) => *n as usize, _ => 0 };
                        let end_line = match e.get("end_line") { Some(Json::Int(n)) => *n as usize, _ => 0 };
                        if let Some(Json::Int(c)) = e.get_mut("column") {
                            *c = back(line, *c as usize) as i64;
                        }
                        if let Some(Json::Int(c)) = e.get_mut("end_column") {
                            *c = back(end_line, *c as usize) as i64;
                        }
                    }
                }
            }
        }
    }
}

/// A file as `check` reads it (LR 4.2; D-1731, D-1756): a module, and nothing else, as the reference checker reads
/// one. A file of statements alone is the module reading's `E-SYN-000` at its first statement, whatever the
/// statements hold (a lambda's modifiers out of order included), on `fortisc check`, the query database and the
/// workspace alike. The function-body reading is `judge`'s, for the corpus's statement examples (LR 0).
pub fn judge_module(file: &str, src: &str) -> Outcome {
    try_parse(file, src, "module", 0)
}

/// Module first, then as a function body (the reference runner's judgement); the interpretation that got further
/// supplies the records. This is the syntax runner's reading of the corpus, whose Language Reference examples may be
/// statement sequences (LR 0); a user's file is read by `judge_module`.
pub fn judge(file: &str, src: &str) -> Outcome {
    let m = try_parse(file, src, "module", 0);
    if m.ok {
        return m;
    }
    if m.code.as_deref() == Some("E-SYN-014") {
        return m; // the module parsed; only its modifiers' order is wrong (D-59.4)
    }
    let wrapped = format!("{{ {}\n}}\n", src);
    let mut b = try_parse(file, &wrapped, "block", 0);
    unwrap_first_line(&mut b, 2);
    if b.ok {
        b.form = "statements";
        b.records.clear();
        return b;
    }
    if (b.line, b.col) > (m.line, m.col) && !module_declaration(src, &b) {
        b.form = "statements";
        return b;
    }
    m
}

/// D-57.8: the function-body reading stopped on a token that the module reading expects where it failed (`func`,
/// `class`, `import` and the other declaration heads). The source is then a module with a statement outside any
/// function, so its module reading is reported, as the reference checker reports a file.
fn module_declaration(src: &str, b: &Outcome) -> bool {
    let [r] = b.records.as_slice() else { return false };
    if r.code != "E-SYN-000" || !r.message.starts_with("unexpected ") {
        return false;
    }
    let Some(found) = r.fields.get("found_token").and_then(|f| f.as_str()) else { return false };
    let Ok(toks) = lex(src) else { return false };
    match parse_tokens(&toks, "module") {
        Err((_, expected)) => expected.contains(&py_repr(found)),
        Ok(_) => false,
    }
}
