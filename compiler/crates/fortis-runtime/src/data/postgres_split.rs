//! The PostgreSQL migration lexer (Platform 5.3; P-D11; X-1407): a migration file split into its statements, as psql
//! splits a script, and refused before anything of it runs when a statement controls the transaction, changes the
//! session beyond the file, runs an anonymous block (`DO`) or copies, or when the file names a kit table outside a
//! comment or holds a Unicode escape (`U&`). `interpreter/postgres.py` holds the same rules;
//! tests/cases/data/postgres_split.json checks both.
//!
//! The lexer knows `--` and nested `/* */` comments, `'...'` (with `''`), `E'...'` (with backslash escapes),
//! `U&'...'`, `B'...'`, `X'...'`, `N'...'`, `$tag$...$tag$` and `"..."`. A `;` ends a statement outside parentheses
//! and outside a `BEGIN ... END` or `CASE ... END` that is not the statement's first word (psql's rule, so that a
//! function body of `BEGIN ATOMIC ... END` stays whole). Each statement then runs alone through the extended query
//! protocol, which refuses more than one command in a text, so a statement the lexer kept whole cannot run a second
//! command the checks did not see.

/// The statements of a file (each without the whitespace around it; a statement of only comments is none), or the
/// fixed message of its refusal, naming the file's number.
pub fn split(number: i64, sql: &str) -> Result<Vec<String>, String> {
    let refused = |why: &str| format!("migration {number:04}: {why}");
    let chars: Vec<char> = sql.chars().collect();
    let mut statements = Vec::new();
    let mut visible = String::new();
    let (mut start, mut i) = (0usize, 0usize);
    let (mut parens, mut begins, mut words) = (0i64, 0i64, 0usize);
    let mut first: Vec<String> = Vec::new();
    let mut content = false;
    let ident_start = |c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
    let ident_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    let finish = |statements: &mut Vec<String>, from: usize, to: usize, content: bool, first: &[String]| -> Result<(), String> {
        if !content { return Ok(()) }
        if let Some(keyword) = refused_keyword(first) { return Err(refused(&format!("{keyword} is not allowed"))) }
        let text: String = chars[from..to].iter().collect();
        statements.push(text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b')).to_string());
        Ok(())
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '-' && next == Some('-') {
            while i < chars.len() && chars[i] != '\n' { i += 1; }
            visible.push(' ');
            continue;
        }
        if c == '/' && next == Some('*') {
            let mut depth = 0;
            loop {
                match (chars.get(i), chars.get(i + 1)) {
                    (Some('/'), Some('*')) => { depth += 1; i += 2; }
                    (Some('*'), Some('/')) => { depth -= 1; i += 2; if depth == 0 { break } }
                    (Some(_), _) => i += 1,
                    (None, _) => return Err(refused("unterminated quote or comment")),
                }
            }
            visible.push(' ');
            continue;
        }
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b') {
            visible.push(c);
            i += 1;
            continue;
        }
        if c == ';' && parens == 0 && begins == 0 {
            finish(&mut statements, start, i, content, &first)?;
            visible.push(';');
            i += 1;
            start = i;
            (words, content) = (0, false);
            first.clear();
            continue;
        }
        content = true;
        // a string, with its prefix: E'' takes backslash escapes; U&'', B'', X'', N'' and '' do not
        let prefixed = |i: usize, p: &str| p.chars().enumerate().all(|(k, pc)| chars.get(i + k).is_some_and(|c| c.eq_ignore_ascii_case(&pc)))
            && !(i > 0 && ident_part(chars[i - 1]));
        let quote_at = if c == '\'' { Some((i, false)) }
            else if prefixed(i, "E'") { Some((i + 1, true)) }
            else if prefixed(i, "U&'") { Some((i + 2, false)) }
            else if prefixed(i, "B'") || prefixed(i, "X'") || prefixed(i, "N'") { Some((i + 1, false)) }
            else { None };
        if let Some((open, escapes)) = quote_at {
            let mut j = open + 1;
            loop {
                match chars.get(j) {
                    None => return Err(refused("unterminated quote or comment")),
                    Some('\\') if escapes => j += 2,
                    Some('\'') if chars.get(j + 1) == Some(&'\'') => j += 2,
                    Some('\'') => { j += 1; break }
                    Some(_) => j += 1,
                }
            }
            if escapes {
                // an E'' string as PostgreSQL reads it, so an escape cannot hide a name from the check
                visible.extend(&chars[i..=open]);
                visible.push_str(&escaped(&chars[open + 1..j - 1]));
                visible.push('\'');
            } else {
                visible.extend(&chars[i..j]);
            }
            i = j;
            continue;
        }
        if c == '"' || prefixed(i, "U&\"") {
            let open = if c == '"' { i } else { i + 2 };
            let mut j = open + 1;
            loop {
                match chars.get(j) {
                    None => return Err(refused("unterminated quote or comment")),
                    Some('"') if chars.get(j + 1) == Some(&'"') => j += 2,
                    Some('"') => { j += 1; break }
                    Some(_) => j += 1,
                }
            }
            visible.extend(&chars[i..j]);
            i = j;
            continue;
        }
        if c == '$' && !(i > 0 && ident_part(chars[i - 1])) {
            let mut j = i + 1;
            if chars.get(j).is_some_and(|&c| ident_start(c)) {
                while chars.get(j).is_some_and(|&c| ident_part(c) && c != '$') { j += 1; }
            }
            if chars.get(j) == Some(&'$') {
                let tag: Vec<char> = chars[i..=j].to_vec();
                let mut k = j + 1;
                loop {
                    if k + tag.len() > chars.len() { return Err(refused("unterminated quote or comment")) }
                    if chars[k..k + tag.len()] == tag[..] { k += tag.len(); break }
                    k += 1;
                }
                visible.extend(&chars[i..k]);
                i = k;
                continue;
            }
        }
        if ident_start(c) {
            let mut j = i + 1;
            while chars.get(j).is_some_and(|&c| ident_part(c)) { j += 1; }
            let word: String = chars[i..j].iter().collect::<String>().to_ascii_uppercase();
            words += 1;
            if word == "BEGIN" || word == "CASE" {
                if words > 1 { begins += 1; }
            } else if word == "END" && begins > 0 {
                begins -= 1;
            }
            if first.len() < 2 { first.push(word); }
            visible.extend(&chars[i..j]);
            i = j;
            continue;
        }
        if c == '(' { parens += 1; }
        if c == ')' && parens > 0 { parens -= 1; }
        if first.is_empty() && !c.is_ascii_alphanumeric() && c != '(' { first.push(String::new()); }
        visible.push(c);
        i += 1;
    }
    finish(&mut statements, start, chars.len(), content, &first)?;
    // A kit table named outside a comment, in any quoting or body, is refused; so is a Unicode escape (`U&'...'`,
    // `U&"..."`) anywhere, even in a body run later, since it can spell a name the check cannot read (deep review P1-5).
    let lower = visible.to_lowercase();
    if super::kit_tables().iter().any(|table| lower.contains(table)) {
        return Err(refused("names a kit table"));
    }
    if lower.contains("u&'") || lower.contains("u&\"") {
        return Err(refused("U& is not allowed"));
    }
    Ok(statements)
}

/// An `E'...'` string's text as PostgreSQL reads its backslash escapes, for the kit-table check (deep review P1-5):
/// `\b`, `\f`, `\n`, `\r` and `\t`; an octal byte of one to three digits (its low eight bits); a hex byte of one or two
/// digits after `\x`; a code point of four hex digits after `\u` or eight after `\U`; any other character after a
/// backslash as itself; and `''` as one quote. A byte of 128 or more, or a code point that is no character, reads as
/// U+FFFD: it spells no ASCII name. interpreter/postgres.py's `_escaped` is the same.
fn escaped(body: &[char]) -> String {
    let n = body.len();
    // where a run of at most `most` digits of `radix` from `k` ends
    let run = |k: usize, radix: u32, most: usize| {
        let mut end = k;
        while end < n && end - k < most && body[end].is_digit(radix) { end += 1; }
        end
    };
    let value = |from: usize, to: usize, radix: u32| body[from..to].iter().fold(0u32, |v, c| v * radix + c.to_digit(radix).unwrap_or(0));
    let byte = |v: u32| if v < 0x80 { char::from(v as u8) } else { '\u{fffd}' };
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let c = body[i];
        if c == '\'' {
            out.push('\'');
            i += 2;
        } else if c != '\\' || i + 1 == n {
            out.push(c);
            i += 1;
        } else {
            let e = body[i + 1];
            let width = match e { 'u' => 4, 'U' => 8, _ => 0 };
            match e {
                'b' | 'f' | 'n' | 'r' | 't' => {
                    out.push(match e { 'b' => '\u{8}', 'f' => '\u{c}', 'n' => '\n', 'r' => '\r', _ => '\t' });
                    i += 2;
                }
                '0'..='7' => {
                    let end = run(i + 1, 8, 3);
                    out.push(byte(value(i + 1, end, 8) & 0xFF));
                    i = end;
                }
                'x' if run(i + 2, 16, 2) > i + 2 => {
                    let end = run(i + 2, 16, 2);
                    out.push(byte(value(i + 2, end, 16)));
                    i = end;
                }
                _ if width > 0 && run(i + 2, 16, width) == i + 2 + width => {
                    out.push(char::from_u32(value(i + 2, i + 2 + width, 16)).unwrap_or('\u{fffd}'));
                    i += 2 + width;
                }
                _ => {
                    out.push(e);
                    i += 2;
                }
            }
        }
    }
    out
}

/// The keyword a statement's first words make refused, as the message names it.
fn refused_keyword(first: &[String]) -> Option<String> {
    let word = first.first().map(String::as_str).unwrap_or("");
    let second = first.get(1).map(String::as_str).unwrap_or("");
    Some(match (word, second) {
        ("PREPARE", "TRANSACTION") => "PREPARE TRANSACTION".into(),
        ("COMMIT", "PREPARED") => "COMMIT PREPARED".into(),
        ("ROLLBACK", "PREPARED") => "ROLLBACK PREPARED".into(),
        ("SET", "LOCAL" | "CONSTRAINTS") => return None,
        ("BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "SAVEPOINT" | "RELEASE" | "PREPARE" | "SET" | "RESET"
         | "DISCARD" | "COPY" | "LISTEN" | "UNLISTEN" | "DEALLOCATE" | "DO", _) => word.into(),
        _ => return None,
    })
}
