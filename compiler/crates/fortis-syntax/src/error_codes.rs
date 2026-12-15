//! An `error` declaration's `code` (LR 10.3; X-1364, for review): the stable name that logs, HTTP answers and callers
//! match on, so every error writes one and no two errors of a package share it. A port of
//! conformance/tools/error_codes.py, which says the rules: a declaration without a code is refused with a suggested one
//! (`missing`, `suggested`), two errors of one package with the same code are the warning `E-NAM-012` at the second, and
//! an empty code is the warning `E-NAM-013` (`warnings`). tests/cases/names/error_codes.json holds both to them.

use std::collections::{BTreeMap, BTreeSet};

use fortis_diag::{Json, Record};

use crate::lexer::{lex, Kind, Token};
use crate::view::{DeclInfo, N};

pub const WHY: &str = "the stable name that logs, HTTP answers and callers match on";

/// A name in snake case, as a configuration key or a metric spells it (Platform 6.6; fortis-types' `snake_case`): an
/// underscore before each capital that follows a lower-case letter or a digit, then lower case.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    let mut before = None;
    for c in name.chars() {
        if c.is_ascii_uppercase() && before.is_some_and(|b: char| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
        before = Some(c);
    }
    out
}

/// One part of a module's name as a code writes it: snake case, every run of other characters one underscore, and
/// nothing before its first letter (`02_outcomes` gives `outcomes`).
pub fn segment(name: &str) -> String {
    let mut out = String::new();
    for c in snake(name).chars() {
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            _ if out.ends_with('_') => {}
            _ => out.push('_'),
        }
    }
    out.trim_start_matches(|c: char| c == '_' || c.is_ascii_digit()).trim_end_matches('_').to_string()
}

/// The module a file checked on its own is: its file name without `.ft`, one part whatever it holds.
pub fn file_module(file: &str) -> Vec<String> {
    let name = file.rsplit(['/', '\\']).next().unwrap_or("");
    vec![name.strip_suffix(".ft").unwrap_or(name).to_string()]
}

/// The parts of a package module's name that a suggested code starts with. A package keeps its exported errors in a
/// module named `errors` (src/errors.ft, one per folder in a large package; a convention, the owner's decision of 9
/// December 2026, X-1401), so that part is left out, and where nothing is left the package's name stands in its place:
/// `notes.no_such_note` for `NoSuchNote` in the package `notes`'s `errors`, `billing.too_many` in `billing.errors`. A
/// file checked on its own has no package, and keeps its file's name (conformance/tools/error_codes.py `code_module`).
pub fn code_module(module: &[String], package: &str) -> Vec<String> {
    match module.split_last() {
        Some((last, rest)) if last == "errors" && !package.is_empty() => {
            if rest.is_empty() { package.split('.').map(str::to_string).collect() } else { rest.to_vec() }
        }
        _ => module.to_vec(),
    }
}

/// The code suggested for the error `name` of `module` (its name's parts), none of `taken`.
pub fn suggested(module: &[String], name: &str, taken: &BTreeSet<String>) -> String {
    let mut parts: Vec<String> = module.iter().map(|p| segment(p)).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        parts.push("app".into());
    }
    parts.push(snake(name));
    let base = parts.join(".");
    let free = |code: &String| !taken.contains(code);
    if free(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}_{n}")).find(free).unwrap_or(base)
}

fn skip(toks: &[Token], mut i: usize) -> usize {
    while toks[i].kind == Kind::Nl {
        i += 1;
    }
    i
}

/// Whether `toks[i]` is the `{` of an `error` declaration.
fn opens(toks: &[Token], i: usize) -> bool {
    i >= 2 && toks[i].text == "{" && named(toks, i - 1)
}

/// Whether `toks[i]` is the name of an `error` declaration.
fn named(toks: &[Token], i: usize) -> bool {
    i >= 1 && toks[i].kind == Kind::Upper && toks[i - 1].is(Kind::Kw, "error")
}

/// A string literal's text between its quotes: a code, as every backend reads it.
fn inner(t: &Token) -> String {
    t.text[1..t.text.len() - 1].to_string()
}

/// The codes a module's errors declare, from its tokens: the module need not parse.
pub fn declared(toks: &[Token]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for i in (2..toks.len()).filter(|i| opens(toks, *i)) {
        let j = skip(toks, i + 1);
        if toks[j].text == "code" && toks[j + 1].text == ":" && toks[j + 2].kind == Kind::Str {
            out.insert(inner(&toks[j + 2]));
        }
    }
    out
}

/// The string literal an `error` declaration writes as its `code`.
fn code_token<'a>(decl: N<'a>) -> Option<&'a Token> {
    decl.direct_tokens().into_iter().find(|t| t.kind == Kind::Str)
}

/// The codes a parsed module's errors declare.
pub fn codes_of(decls: &[DeclInfo]) -> BTreeSet<String> {
    decls.iter().filter(|d| d.kind == "error").filter_map(|d| code_token(d.node)).map(inner).collect()
}

struct Item {
    word: &'static str,
    first: usize,
    last: usize,
}

/// The items of an error's body after its `{` at `i`, in any order, and its `}`; None for the `}` when something else is
/// written there.
fn items(toks: &[Token], i: usize) -> (Vec<Item>, Option<usize>) {
    let mut out = Vec::new();
    let mut i = skip(toks, i + 1);
    while toks[i].text != "}" {
        let word = ["code", "payload", "message"].into_iter().find(|w| *w == toks[i].text);
        let last = match word {
            Some("payload") if toks[i + 1].text == "{" => {
                let (mut depth, mut last) = (1, i + 1);
                while depth > 0 && toks[last].kind != Kind::Eof {
                    last += 1;
                    if toks[last].kind == Kind::Punct {
                        depth += match toks[last].text.as_str() { "{" => 1, "}" => -1, _ => 0 };
                    }
                }
                last
            }
            Some("code" | "message") if toks[i + 1].text == ":" && toks[i + 2].kind == Kind::Str => i + 2,
            _ => return (out, None),
        };
        if toks[last].kind == Kind::Eof {
            return (out, None);
        }
        out.push(Item { word: word.unwrap_or(""), first: i, last });
        i = skip(toks, last + 1);
    }
    (out, Some(i))
}

/// One edit of a correction, its place in characters from 1.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edit {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub replacement: String,
}

/// A text with a correction's edits made, none overlapping.
pub fn apply(src: &str, edits: &[Edit]) -> String {
    let mut text: Vec<char> = src.chars().collect();
    let mut starts = vec![0];
    starts.extend(text.iter().enumerate().filter(|(_, c)| **c == '\n').map(|(i, _)| i + 1));
    let mut sorted = edits.to_vec();
    sorted.sort();
    for e in sorted.iter().rev() {
        text.splice(starts[e.line - 1] + e.column - 1..starts[e.end_line - 1] + e.end_column - 1, e.replacement.chars());
    }
    text.into_iter().collect()
}

/// Whether the corrected text reads, by `start`, past the error declared at `at`: whole, or failing only further on
/// (another error without a code, or a later mistake of its own).
fn holds(src: &str, edits: &[Edit], start: &'static str, at: (usize, usize)) -> bool {
    let Ok(toks) = lex(&apply(src, edits)) else { return false };
    let Err((failed, _)) = crate::check::parse_tokens(&toks, start) else { return true };
    let opening = (2..toks.len()).find(|i| opens(&toks, *i) && (toks[i - 2].line, toks[i - 2].col) == at);
    let close = opening.and_then(|i| items(&toks, i).1);
    close.is_some_and(|c| (toks[failed].line, toks[failed].col) > (toks[c].line, toks[c].col))
}

/// Where the parse failed at `toks[idx]` because an `error` declaration does not write its `code` first: its name's index,
/// and its `{`'s, or None for a declaration with no body at all.
fn unnamed(toks: &[Token], idx: usize) -> Option<(usize, Option<usize>)> {
    let mut i = idx;
    while i > 0 && toks[i - 1].kind == Kind::Nl {
        i -= 1;
    }
    if i >= 1 && opens(toks, i - 1) && toks[idx].text != "code" {
        return Some((i - 2, Some(i - 1)));
    }
    (i >= 1 && matches!(toks[idx].kind, Kind::Nl | Kind::Eof) && named(toks, i - 1)).then(|| (i - 1, None))
}

/// The error a parse failure at `toks[idx]` leaves without a code: its name. None when it writes one, out of its place.
pub fn without_code(toks: &[Token], idx: usize) -> Option<String> {
    let (name, opening) = unnamed(toks, idx)?;
    let written = opening.is_some_and(|i| items(toks, i).0.iter().any(|x| x.word == "code"));
    (!written).then(|| toks[name].text.clone())
}

/// The record of an `error` declaration the parse refused at `toks[idx]` because it does not write its `code` first: its
/// message and its correction, if an edit leaves a declaration that reads; None when the parse failed for another reason.
pub fn missing(file: &str, src: &str, toks: &[Token], idx: usize, line_offset: usize, start: &'static str, module: &[String], taken: &BTreeSet<String>) -> Option<(String, Option<Json>)> {
    let (name_at, opening) = unnamed(toks, idx)?;
    let (name, head) = (&toks[name_at], &toks[name_at - 1]);
    let lines: Vec<&str> = src.split('\n').collect();
    let lead = |line: usize| -> &str {
        let text = lines[line - 1];
        &text[..text.len() - text.trim_start_matches([' ', '\t']).len()]
    };
    let end = |i: usize| (toks[i].line, toks[i].col + toks[i].text.chars().count());
    let edit = |from: (usize, usize), to: (usize, usize), replacement: String| Edit { line: from.0, column: from.1, end_line: to.0, end_column: to.1, replacement };
    let indent = lead(head.line);
    let (found, close) = opening.map_or((vec![], None), |i| items(toks, i));
    let mut edits = Vec::new();
    let (message, kind);
    if let Some(written) = found.iter().find(|x| x.word == "code") {
        // the code is there, after the payload or the message: the declaration writes it first
        message = format!("the `code` of error `{}` comes first in its braces, before its `payload` and its `message` (10.3)", name.text);
        kind = "write the code first";
        let (first, code) = (&toks[found[0].first], &toks[written.first]);
        let text = format!("code: {}", toks[written.last].text);
        if opening.is_some_and(|i| first.line > toks[i].line) && lines[code.line - 1].trim() == text && code.line < lines.len() {
            edits.push(edit((first.line, first.col), (first.line, first.col), format!("{text}\n{}", lead(first.line))));
            edits.push(edit((code.line, 1), (code.line + 1, 1), String::new()));
        }
    } else {
        let text = format!("code: \"{}\"", suggested(module, &name.text, taken));
        message = format!("error `{}` needs a `code`, {WHY}: write `{text}` first in its braces (10.3)", name.text);
        kind = "give the error a code";
        if let (Some(opening), Some(close)) = (opening, close) {
            let mut places = vec![(opening, opening)];
            places.extend(found.iter().map(|x| (x.first, x.last)));
            places.push((close, close));
            for (k, pair) in places.windows(2).enumerate() {
                let (before, after) = (pair[0].1, pair[1].0);
                let (t, within) = (&toks[after], if after == close { "" } else { "  " });
                if k == 0 && t.line > toks[before].line {
                    edits.push(edit((t.line, t.col), (t.line, t.col), format!("{}{text}\n{}", if after == close { "  " } else { "" }, lead(t.line))));
                } else if t.line == end(before).0 {
                    // each item ends its line, so one written on one line is laid out
                    let code = if k == 0 { format!("\n{indent}  {text}") } else { String::new() };
                    edits.push(edit(end(before), (t.line, t.col), format!("{code}\n{indent}{within}")));
                }
            }
        } else if opening.is_none() {
            edits.push(edit(end(name_at), end(name_at), format!(" {{\n{indent}  {text}\n{indent}}}")));
        }
    }
    if edits.is_empty() || !holds(src, &edits, start, (head.line, head.col)) {
        return Some((message, None));
    }
    let edits = edits.iter().map(|e| crate::check::edit(file, e.line + line_offset, e.column, e.end_line + line_offset, e.end_column, &e.replacement)).collect();
    Some((message, Some(Json::obj([("kind", Json::str(kind)), ("edits", Json::Arr(edits))]))))
}

/// Write the package's suggestion in the records of a module judged before its package was known: each place that writes
/// the code `from` writes `to`.
pub fn suggest_again(records: &mut [Record], from: &str, to: &str) {
    let (from, to) = (format!("code: \"{from}\""), format!("code: \"{to}\""));
    for r in records {
        r.message = r.message.replace(&from, &to);
        let Some(Json::Obj(c)) = &mut r.correction else { continue };
        let Some(Json::Arr(edits)) = c.get_mut("edits") else { continue };
        for e in edits {
            if let Json::Obj(e) = e {
                if let Some(Json::Str(text)) = e.get_mut("replacement") {
                    *text = text.replace(&from, &to);
                }
            }
        }
    }
}

/// The warnings on the codes of one package's errors: `modules` gives, in the check's order, each module's path (\"\" for a
/// file checked on its own), its file as its records name it, and its declarations; `package` is the package's name,
/// which a suggested code of its `errors` module starts with (`code_module`).
pub fn warnings(modules: &[(String, String, Vec<DeclInfo>)], package: &str) -> Vec<Record> {
    let errors: Vec<(&str, &str, &DeclInfo, &Token)> = modules.iter()
        .flat_map(|(path, file, decls)| decls.iter().filter(|d| d.kind == "error").filter_map(move |d| Some((path.as_str(), file.as_str(), d, code_token(d.node)?))))
        .collect();
    let mut taken: BTreeSet<String> = errors.iter().map(|(_, _, _, tok)| inner(tok)).collect();
    let mut first: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    let mut out = Vec::new();
    for (path, file, d, tok) in errors {
        let (code, name) = (inner(tok), d.name.as_deref().unwrap_or(""));
        let warn = |code: &str, message: String, named: &str, candidate: String| {
            let mut r = Record::new(code, message, "LANG-10-07", file, tok.line, tok.col, Json::obj([("name", Json::str(named)), ("candidates", Json::strs([candidate]))]));
            r.severity = "warning".into();
            r
        };
        if code.is_empty() {
            let module = if path.is_empty() { file_module(file) } else { code_module(&path.split('.').map(str::to_string).collect::<Vec<_>>(), package) };
            let new = suggested(&module, name, &taken);
            taken.insert(new.clone());
            let mut r = warn("E-NAM-013", format!("the `code` of error `{name}` is empty; it is {WHY}: write one, such as `\"{new}\"` (10.3)"), name, new.clone());
            let edit = crate::check::edit(file, tok.line, tok.col, tok.line, tok.col + tok.text.chars().count(), &format!("\"{new}\""));
            r.correction = Some(Json::obj([("kind", Json::str("give the error a code")), ("edits", Json::Arr(vec![edit]))]));
            out.push(r);
        } else if let Some((at, other)) = first.get(&code) {
            let (of, candidate) = if *at == path { (String::new(), other.to_string()) } else { (format!(" of module `{at}`"), format!("{at}.{other}")) };
            out.push(warn("E-NAM-012", format!("error `{name}` has the code `{}`, which error `{other}`{of} already has: a code is unique in its package, so that logs, HTTP answers and callers can tell the two apart; give one of them another (10.3)", crate::characters::visible(&code)), &code, candidate));
        } else {
            first.insert(code, (path, name));
        }
    }
    out
}
