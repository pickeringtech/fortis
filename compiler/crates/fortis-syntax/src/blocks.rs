//! Fenced embedded-language tokens (LR 3). Indices and positions count Unicode scalars.
use crate::lexer::{LexError, KEYWORD_LIST, Token};

/// An installed binding of fenced blocks (LR 3.8, 16): importing `module`, in any form, installs `tag`. The code a
/// binding generates carries its tag as the tokens' provenance mark (`Token::generated`), the only permission to
/// reach `privileges`: (module, declaration, member) that the module keeps for generated code, the member "" being
/// the constructor. `anchor` is the name of `module` a block counts as using, so its import is not reported unused.
/// Mirrored by conformance/tools/bindings.py.
pub struct Binding {
    pub tag: &'static str,
    pub module: &'static str,
    pub anchor: &'static str,
    pub privileges: &'static [(&'static str, &'static str, &'static str)],
}

pub const BINDINGS: &[Binding] = &[
    Binding {
        tag: "html",
        module: "fortis.web.ssr",
        anchor: "Html",
        privileges: &[("fortis.web.ssr", "Html", ""), ("fortis.web.ssr", "Html", "content"), ("fortis.web.ssr", "SafeUrl", "value")],
    },
    Binding {
        tag: "regex",
        module: "fortis.regex",
        anchor: "Regex",
        privileges: &[
            ("fortis.regex", "Regex", "fortisRegexBlock"),
            ("fortis.regex", "Regex", "fortisText"),
            ("fortis.regex", "Regex", "fortisGroup"),
            ("fortis.regex", "Regex", "fortisOptionalGroup"),
            ("fortis.regex", "Regex", "fortisDigits"),
            ("fortis.regex", "Regex", "fortisOptionalDigits"),
        ],
    },
    Binding {
        tag: "sqlite",
        module: "fortis.data.sqlite",
        anchor: "Sqlite",
        privileges: &[
            ("fortis.data", "Query", ""),
            ("fortis.data", "Change", ""),
            ("fortis.data", "ChangeReturning", ""),
            ("fortis.data", "RawQuery", ""),
            ("fortis.data", "RawChange", ""),
        ],
    },
];

/// The installed binding of a tag, if a standard module installs one.
pub fn binding(tag: &str) -> Option<&'static Binding> {
    BINDINGS.iter().find(|b| b.tag == tag)
}

/// Whether generated code at this token may reach a private member of a declaration (`member` "": its constructor).
pub fn privileged(tok: &Token, module: &str, declaration: &str, member: &str) -> bool {
    tok.generated.and_then(binding).is_some_and(|b| b.privileges.iter().any(|p| *p == (module, declaration, member)))
}

/// E-EMB-001's message: the tag, and which import installs each binding.
pub fn unbound_message(tag: &str) -> String {
    let choices: Vec<String> = BINDINGS.iter().map(|b| format!("{} for {}", b.module, b.tag)).collect();
    let listed = match choices.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => choices.join(""),
    };
    format!("block tag `{tag}` names no installed binding; import {listed}")
}

#[derive(Clone, Debug)]
pub struct Block {
    pub tag: String,
    pub text: String,
    pub segments: Vec<String>,
    pub holes: Vec<(String, usize, usize)>,
    /// One source coordinate per scalar in text, followed by the source coordinate just past the text.
    pub positions: Vec<(usize, usize)>,
    pub end: usize,
    pub margin: String,
    pub multiline: bool,
}

fn scan_hole(src: &[char], at: usize, pos: &impl Fn(usize) -> (usize, usize)) -> Result<usize, LexError> {
    let n = src.len();
    let text = |a: usize, b: usize| src[a..b].iter().collect::<String>();
    let starts = |at: usize, s: &str| src.get(at..).is_some_and(|tail| tail.len() >= s.chars().count() && tail.iter().copied().zip(s.chars()).all(|(a,b)| a==b));
    let error = |code: &'static str, message: &str, at: usize| {
        let (line, col) = pos(at);
        LexError { message: message.into(), line, col, code, found: String::new() }
    };
    let (mut j, mut depth) = (at, 1usize);
    while j < n {
        if src[j] == '\n' || starts(j, "\r\n") { return Err(error("E-SYN-013", "a block hole must stay on one line", j)); }
        if starts(j, "```") { return Err(error("E-SYN-013", "a block hole cannot contain a fence", j)); }
        if starts(j, "//") { return Err(error("E-SYN-013", "a block hole cannot contain a comment", j)); }
        if src[j] == '"' || starts(j, "b\"") {
            let begin = j;
            let end = if starts(j, "\"\"\"") {
                (j+3..n).find(|&k| starts(k,"\"\"\"")).map(|e|e+3).ok_or_else(||error("E-SYN-013","unclosed raw string in a block hole",j))
            } else {
                let bytes = starts(j,"b\"");
                let at = j+usize::from(bytes);
                let (line,col) = pos(at);
                { let mut scratch = Vec::new(); crate::lexer::scan_string(src,at,line,col,if bytes {None} else {Some(&mut scratch)}) }
            };
            let limit = match &end {Ok(e)=>*e,Err(_)=>n};
            if let Some(bad) = (begin..limit).find(|&k| src[k]=='\n' || starts(k,"\r\n") || starts(k,"```")) {
                return Err(error("E-SYN-013","a block hole cannot contain a line end or fence",bad));
            }
            j = end.map_err(|e| if e.code == "E-LIM-002" {e} else {error("E-SYN-013","unclosed string in a block hole",begin)})?;
            continue;
        }
        if src[j] == '{' { depth += 1; }
        else if src[j] == '}' {
            depth -= 1;
            if depth == 0 {
                if text(at,j).trim().is_empty() { return Err(error("E-SYN-013","a block hole needs an expression",at)); }
                return Ok(j+1);
            }
        }
        j += 1;
    }
    Err(error("E-SYN-013", "unclosed block hole", at))
}

/// Scan the fixed interior of a raw template region; no backtick run outside a hole is a fence.
pub fn scan_region_holes(text: &str, line: usize, col: usize) -> Result<Vec<(String, usize, usize)>, LexError> {
    let src: Vec<char> = text.chars().collect();
    let newlines: Vec<usize> = src.iter().enumerate().filter_map(|(i,c)| (*c == '\n').then_some(i)).collect();
    let pos = |at: usize| {
        let count = newlines.partition_point(|&i| i < at);
        (line + count, if count == 0 { col + at } else { at - newlines[count-1] })
    };
    let mut holes = Vec::new();
    let mut i = 0;
    while i + 1 < src.len() {
        if src[i] == '$' && src[i+1] == '{' {
            let at = i + 2;
            let stop = scan_hole(&src, at, &pos)?;
            let (line, col) = pos(at);
            holes.push((src[at..stop-1].iter().collect(), line, col));
            i = stop;
        } else { i += 1; }
    }
    Ok(holes)
}

pub fn scan_block(src: &str, start: usize, line: usize, col: usize) -> Result<Block, LexError> {
    scan_chars(&src.chars().collect::<Vec<_>>(), start, line, col)
}

pub(crate) fn scan_chars(src: &[char], start: usize, line: usize, col: usize) -> Result<Block, LexError> {
    let n = src.len();
    let text = |a: usize, b: usize| src[a..b].iter().collect::<String>();
    let starts = |at: usize, s: &str| src.get(at..).is_some_and(|tail| tail.iter().copied().zip(s.chars()).all(|(a,b)| a==b) && tail.len() >= s.chars().count());
    // Extend only through requested coordinates, never through the rest of the module per block.
    let newlines = std::cell::RefCell::new(Vec::new());
    let position_scan = std::cell::Cell::new(start);
    let pos = |at: usize| {
        let mut newlines = newlines.borrow_mut();
        for offset in position_scan.get()..at {
            if src[offset] == '\n' { newlines.push(offset); }
        }
        position_scan.set(position_scan.get().max(at));
        let count = newlines.partition_point(|&i| i < at);
        (line + count, if count == 0 { col + at-start } else { at-newlines[count-1] })
    };
    let error = |code: &'static str, message: &str, at: usize| {
        let (line,col) = pos(at);
        LexError { message: message.into(), line, col, code, found: String::new() }
    };
    let mut i = start;
    while i < n && src[i] == '`' { i += 1; }
    let fence = i-start;
    let tag_at = i;
    if i == n || !(src[i].is_ascii_lowercase() || src[i] == '_') {
        let missing = i == n || matches!(src[i], ' '| '\t'|'\r'|'\n'|'`');
        return Err(error(if missing { "E-SYN-010" } else { "E-SYN-012" }, "expected a block tag", if missing {start} else {i}));
    }
    i += 1;
    while i < n && (src[i].is_ascii_alphanumeric() || src[i] == '_') { i += 1; }
    let tag = text(tag_at, i);
    if KEYWORD_LIST.contains(&tag.as_str()) { return Err(error("E-SYN-012", "a keyword cannot name a block binding", tag_at)); }
    let mark_at = i;
    while i < n && src[i] == '$' { i += 1; }
    let mark = i-mark_at;
    if mark == 1 { return Err(error("E-SYN-012", "a hole mark needs at least two dollar signs", mark_at)); }
    let mark = mark.max(1);
    let mut line_end = i;
    while line_end < n && matches!(src[line_end], ' '|'\t') { line_end += 1; }
    let multiline = line_end == n || src[line_end] == '\n' || starts(line_end, "\r\n");
    if multiline {
        if line_end == n { return Err(error("E-SYN-010", "unclosed block", start)); }
        i = line_end + if src[line_end] == '\r' { 2 } else { 1 };
    } else {
        if i == n || src[i] != ' ' { return Err(error("E-SYN-012", "an inline block needs a space after its tag", i)); }
        i += 1;
    }
    let body = i;
    let mut raw_holes = Vec::new();
    let mut margin = String::new();
    let (close,end) = loop {
        if i >= n { return Err(error("E-SYN-010", "unclosed block", start)); }
        if multiline && (i == body || src[i-1] == '\n') {
            let mut j = i;
            while j < n && matches!(src[j], ' '|'\t') { j += 1; }
            let mut k = j;
            while k < n && src[k] == '`' { k += 1; }
            if k-j == fence { margin = text(i,j); break (i,k); }
        }
        if !multiline && (src[i] == '\n' || starts(i,"\r\n")) { return Err(error("E-SYN-010", "inline block is not closed on its line", start)); }
        if src[i] == '$' {
            let mut j = i;
            while j < n && src[j] == '$' { j += 1; }
            if j-i >= mark && j < n && src[j] == '{' {
                let stop = scan_hole(src,j+1,&pos)?;
                raw_holes.push((j-mark,j+1,stop));
                i = stop;
                continue;
            }
            i = j; continue;
        }
        if src[i] == '`' {
            let mut j = i;
            while j < n && src[j] == '`' { j += 1; }
            if !multiline && j-i == fence { break (i,j); }
            i = j; continue;
        }
        i += 1;
    };
    let mut offsets = Vec::new();
    if multiline {
        let mut stop = close;
        if stop > body && src[stop-1] == '\n' {
            stop -= 1;
            if stop > body && src[stop-1] == '\r' { stop -= 1; }
        }
        let mut j = body;
        while j < stop {
            let k = (j..stop).find(|&a| src[a] == '\n').unwrap_or(stop);
            let content_end = if k > j && src[k-1] == '\r' && k < stop {k-1} else {k};
            let content = text(j, content_end);
            let begin = if content.starts_with(&margin) { j+margin.chars().count() }
                else if content.chars().all(|c| matches!(c, ' '|'\t')) {content_end}
                else {return Err(error("E-SYN-011", "text does not start with the closing fence margin", j));};
            offsets.extend(begin..content_end);
            if k < stop {offsets.push(k);}
            j = k+1;
        }
    } else { offsets.extend(body..close); }
    let chars: Vec<char> = offsets.iter().map(|&a| src[a]).collect();
    let text: String = chars.iter().collect();
    let mut positions: Vec<_> = offsets.iter().map(|&a| pos(a)).collect();
    let (mut segments, mut holes, mut last) = (Vec::new(), Vec::new(),0);
    for (opener,at,stop) in raw_holes {
        let lo = offsets.binary_search(&opener).unwrap();
        let hi = offsets.binary_search(&(stop-1)).unwrap()+1;
        segments.push(chars[last..lo].iter().collect());
        let (line,col) = pos(at);
        holes.push((src[at..stop-1].iter().collect(),line,col));
        last = hi;
    }
    segments.push(chars[last..].iter().collect());
    positions.push(pos(offsets.last().map_or(body, |at| at + 1)));
    Ok(Block {tag,text,segments,holes,positions,end,margin,multiline})
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_testkit::Json;
    fn shared_case(input: &Json, expected: &Json) {
        let source = input.as_str().unwrap();
        if expected.get("region") == Some(&Json::Bool(true)) {
            if expected.get("phase").is_some() {
                let out = crate::check::try_parse("region.ft", source, "module", 0);
                assert_eq!(out.code.as_deref(), expected.get("code").and_then(|s| s.as_str()));
                assert_eq!(out.line as i64, expected.get("line").unwrap().as_i64().unwrap());
                assert_eq!(out.col as i64, expected.get("col").unwrap().as_i64().unwrap());
            } else if let Some(code) = expected.get("code") {
                let error = crate::lex(source).unwrap_err();
                assert_eq!(error.code, code.as_str().unwrap());
                assert_eq!(error.line as i64, expected.get("line").unwrap().as_i64().unwrap());
                assert_eq!(error.col as i64, expected.get("col").unwrap().as_i64().unwrap());
            } else {
                let tokens = crate::lex(source).unwrap();
                let region = tokens.iter().find(|t| t.kind == crate::Kind::Template).unwrap();
                assert_eq!(region.text, expected.get("text").unwrap().as_str().unwrap());
                let holes: Vec<_> = expected.get("holes").unwrap().as_arr().unwrap().iter().map(|h| {
                    let a = h.as_arr().unwrap();
                    (a[0].as_str().unwrap().to_string(), a[1].as_i64().unwrap() as usize, a[2].as_i64().unwrap() as usize)
                }).collect();
                assert_eq!(region.interps, holes);
                assert!(!tokens.iter().any(|t| t.kind == crate::Kind::Block));
            }
            return;
        }
        let result = scan_block(source,0,1,1);
        if expected.get("phase").is_some() {
            let out = crate::check::try_parse("blocks.ft",source,"expr",0);
            assert_eq!(out.code.as_deref(),expected.get("code").and_then(|s|s.as_str()));
            assert_eq!(out.line as i64,expected.get("line").unwrap().as_i64().unwrap());
            assert_eq!(out.col as i64,expected.get("col").unwrap().as_i64().unwrap());
        } else if let Some(code) = expected.get("code") {
            let error = result.unwrap_err();
            assert_eq!(error.code, code.as_str().unwrap());
            assert_eq!(error.line as i64, expected.get("line").unwrap().as_i64().unwrap());
            assert_eq!(error.col as i64, expected.get("col").unwrap().as_i64().unwrap());
        } else {
            let block = result.unwrap();
            assert_eq!(block.text, expected.get("text").unwrap().as_str().unwrap());
            let segments: Vec<_> = expected.get("segments").unwrap().as_arr().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
            assert_eq!(block.segments, segments);
            let holes: Vec<_> = expected.get("holes").unwrap().as_arr().unwrap().iter().map(|h| {
                let a = h.as_arr().unwrap();
                (a[0].as_str().unwrap().to_string(),a[1].as_i64().unwrap() as usize,a[2].as_i64().unwrap() as usize)
            }).collect();
            assert_eq!(block.holes,holes);
            assert_eq!(crate::lex(source).unwrap()[0].kind,crate::Kind::Block);
        }
    }

    #[test]
    fn invalid_holes_do_not_offer_inapplicable_edits() {
        for source in ["```html ${}```", "```html ${x +}```"] {
            let out = crate::check::try_parse("bad.ft", source, "expr", 0);
            assert_eq!(out.code.as_deref(), Some("E-SYN-013"));
            assert!(!out.records.is_empty());
            assert!(out.records.iter().all(|record| record.correction.is_none()));
        }
    }

    #[test]
    fn embed_is_reserved_without_a_file_form() {
        assert_eq!(crate::lex("embed").unwrap()[0].kind, crate::Kind::Kw);
    }

    #[test]
    fn many_inline_blocks_preserve_their_positions() {
        let tokens = crate::lex(&"```html x``` ".repeat(1000)).unwrap();
        let blocks: Vec<_> = tokens.iter().filter(|t| t.kind == crate::Kind::Block).collect();
        assert_eq!(blocks.len(), 1000);
        assert_eq!(blocks[999].col, 13 * 999 + 1);
    }

    #[test]
    fn quotas_inherit_outer_depth() {
        let source = format!("func f() {{ let x = {} ```html ${{{}x{}}}``` {} }}", "(".repeat(250), "(".repeat(8), ")".repeat(8), ")".repeat(250));
        assert!(crate::limits::tokens(&crate::lex(&source).unwrap()).is_err());
    }

    #[test]
    fn raw_region_holes_share_nesting_quota() {
        let source = format!("view Demo {{${{{}value{}}}}}", "(".repeat(256), ")".repeat(256));
        assert!(crate::limits::tokens(&crate::lex(&source).unwrap()).is_err());
    }

    #[test]
    fn positions_include_margin_and_unicode() {
        let block = scan_block("```html\r\n\t😀 ${name}\r\n\t```",0,3,7).unwrap();
        assert_eq!(block.positions,(2..12).map(|col|(4,col)).collect::<Vec<_>>());
    }

    fortis_testkit::case_tests!("syntax/blocks.json", shared_case;
        inline,
        long_fence,
        margin,
        tabs_crlf,
        hole_mark,
        nested_hole,
        empty_multiline,
        blank_margin,
        no_tag,
        no_close,
        bad_margin,
        single_mark,
        bad_tag,
        tab_inline,
        empty_hole,
        comment_hole,
        newline_hole,
        fence_in_hole_string,
        nested_string_interpolation,
        raw_string_hole,
        extra_dollar,
        astral_position,
        literal_cr,
        blank_trailing_spaces,
        close_continuation,
        missing_multiline_close,
        keyword_tag,
        no_separator,
        long_close_not_close,
        bad_hole_expression,
        await_hole,
        outcome_hole,
        invalid_nested_string_hole,
        region_holes,
        region_raw_fences,
        region_balanced_string_braces,
        region_short_backticks,
        region_crlf_unicode,
        region_extra_dollar,
        region_empty_hole,
        region_comment_hole,
        region_newline_hole,
        region_fence_in_hole_string,
        region_extent_cuts_hole,
        region_extent_cuts_string,
        region_bad_expression,
        region_bad_expression_crlf,
        region_await_hole,
        region_outcome_hole
    );
}
