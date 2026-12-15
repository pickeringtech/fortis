//! A string literal's escapes (Language Reference 3.6; D-1911). `\\`, `\"`, `\$`, `\n`, `\t`, `\r` and `\0` are the
//! escapes 3.6 gives; a backslash before any other character makes that character stand for itself, silently, so
//! `"\u{1b}"` is the text `u{1b}`, where a reader expects another language's Unicode escape. Edition 1 keeps that meaning
//! (LR 4.8), and `check` and `test` give the warning `E-NAM-014` at each such escape, in a string or a byte string, with a
//! correction that writes the character alone, which is what it means; Edition 2 refuses it. A raw string has no
//! escapes. A port of conformance/tools/escapes.py, which gives the same records.

use fortis_diag::{Json, Record};

use crate::lexer::{Kind, Token};

/// The characters 3.6 gives an escape for.
pub const ESCAPES: [char; 7] = ['\\', '"', '$', 'n', 't', 'r', '0'];

/// Whether a token's text takes escapes: a string or a byte string.
pub fn takes_escapes(tok: &Token) -> bool {
    matches!(tok.kind, Kind::Str | Kind::Bytes)
}

/// Whether a token's text holds holes (`interps`), each an expression whose own strings take escapes: a string, a
/// fenced block and a template.
pub fn holds_holes(tok: &Token) -> bool {
    matches!(tok.kind, Kind::Str | Kind::Block | Kind::Template)
}

/// One `E-NAM-014` warning at each escape of `toks`' strings that 3.6 does not give, in source order: in a string's own
/// text, never inside its holes, and in the strings of every hole of a string, a fenced block or a template, which are
/// read as the expressions they are, so a raw string there has none (D-3089, D-3012). A string is on one line (3.6), so
/// a character's column is its token's plus its place in the token's text, counted in characters.
pub fn warnings<'t>(file: &str, toks: impl IntoIterator<Item = &'t Token>) -> Vec<Record> {
    let mut out = Vec::new();
    for tok in toks {
        if takes_escapes(tok) {
            out.extend(literal(file, tok));
        }
        if holds_holes(tok) {
            for (source, line, col) in &tok.interps {
                out.extend(warnings(file, &hole(source, *line, *col)));
            }
        }
    }
    out
}

/// A hole's tokens, at their places in the module, or none when it does not lex (the syntax check reports it).
fn hole(source: &str, line: usize, col: usize) -> Vec<Token> {
    let Ok(mut inner) = crate::lexer::lex(source) else { return Vec::new() };
    for t in &mut inner {
        t.line += line - 1;
        t.col += col - 1;
    }
    inner
}

/// The warnings of a string's own text, its holes left out: each hole is `${`, its source and `}`.
fn literal(file: &str, tok: &Token) -> Vec<Record> {
    let holes: Vec<(usize, usize)> = tok.interps.iter().filter(|(_, l, c)| *l == tok.line && *c >= tok.col + 2)
        .map(|(src, _, c)| (c - tok.col - 2, c - tok.col + src.chars().count() + 1)).collect();
    let mut out = Vec::new();
    let text: Vec<char> = tok.text.chars().collect();
    let mut i = 0;
    while i + 1 < text.len() {
        if let Some(&(_, end)) = holes.iter().find(|(start, end)| *start <= i && i < *end) {
            i = end;
            continue;
        }
        if text[i] != '\\' {
            i += 1;
            continue;
        }
        let c = text[i + 1];
        if !ESCAPES.contains(&c) {
            let column = tok.col + i;
            let shown = format!("\\{c}");
            let fields = Json::obj([("name", Json::str(&shown)), ("candidates", Json::strs([c.to_string(), format!("\\{shown}")]))]);
            let mut r = Record::new(
                "E-NAM-014",
                format!("`{shown}` is not an escape: it stands for `{c}` alone, and Edition 2 refuses it; write `{c}`, or `\\\\{c}` for a backslash before `{c}` (3.6)"),
                "LANG-03-09",
                file,
                tok.line,
                column,
                fields,
            );
            r.severity = "warning";
            r.correction = Some(Json::obj([("kind", Json::str("write the character alone")), ("edits", Json::Arr(vec![crate::check::edit(file, tok.line, column, tok.line, column + 1, "")]))]));
            out.push(r);
        }
        i += 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_escape_3_6_does_not_give_is_a_warning_with_its_correction() {
        let toks = crate::lexer::lex("func f() {\n  let a = \"x\\qy${g(\"\\u{1b}\")}\\n\\\\z\"\n  let b = b\"\\x41\"\n  let c = \"\"\"r\\q\"\"\"\n}\n").unwrap();
        let got: Vec<(usize, usize, String)> = warnings("a.ft", &toks).iter().map(|r| (r.line, r.column, r.fields.get("name").and_then(Json::as_str).unwrap().to_string())).collect();
        assert_eq!(got, [(2, 13, "\\q".to_string()), (2, 21, "\\u".to_string()), (3, 13, "\\x".to_string())]);
        let r = &warnings("a.ft", &toks)[0];
        assert_eq!((r.severity, r.code.as_str()), ("warning", "E-NAM-014"));
        let edit = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(Json::as_arr).and_then(|e| e.first()).cloned().unwrap();
        assert_eq!((edit.get("column").and_then(Json::as_i64), edit.get("end_column").and_then(Json::as_i64), edit.get("replacement").and_then(Json::as_str)), (Some(13), Some(14), Some("")));
    }
}
