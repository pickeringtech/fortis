//! `fortis view` (Programme 9.2, DEL-41): the reader agents and people use instead of `cat` and `grep` on `.ft`
//! files. Every function here reads; nothing writes.
//!
//! - **Lines**: each source line with spans classed from the language's own lexer (keyword, type, name, string,
//!   number, comment, punctuation). The JSON lines are the primary form; the terminal highlighting is derived
//!   from the same spans.
//! - **Declarations**: kind, name, position, modifiers, named contracts, aspects, whether exported, the
//!   documentation comment above, and the head as written.
//! - **Symbols**: the full text of the declarations with a given name (`Name` or `Type.member`).
//! - **Queries**: structural questions text search cannot answer, each defined on the parse tree (`QUERIES`).

pub mod doc;
pub mod model;
pub mod review;

use fortis_diag::paths::{canonical, shown};
use fortis_syntax::lexer::{lex, Kind, Token};
use fortis_syntax::tree::Parsed;
use fortis_syntax::view::{C, N};

/// A module parsed as a module, or a fragment of statements parsed as a block (as the conformance harness parses
/// one); `shift` is the column offset the block wrapper added to line 1.
pub struct Source {
    pub parsed: Parsed,
    pub shift: usize,
}

pub fn parse(src: &str) -> Option<Source> {
    // the text as written: a list literal is shown as its brackets, not as the call it means (X-1379)
    if let Ok(p) = fortis_syntax::parse_written(src) {
        return Some(Source { parsed: p, shift: 0 });
    }
    fortis_syntax::parse_written_from(&format!("{{ {src}\n}}\n"), "block").ok().map(|p| Source { parsed: p, shift: 2 })
}

fn pos(t: &Token, shift: usize) -> (usize, usize) {
    (t.line, if t.line == 1 { t.col.saturating_sub(shift) } else { t.col })
}

/// One answer to a query: where it is and what it names.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub line: usize,
    pub col: usize,
    pub text: String,
}

/// The queries, each with what it finds.
pub const QUERIES: &[(&str, &str)] = &[
    ("async", "every async function or method"),
    ("try", "every try function or method"),
    ("async-try", "every function or method that is both async and try"),
    ("pure", "every pure function or method"),
    ("noalloc", "every noalloc function or method"),
    ("trusted", "every trusted function or method"),
    ("recovers", "every function or method declared recovers"),
    ("editable-params", "every editable parameter, self included"),
    ("owned-params", "every owned parameter, self included"),
    ("or-fail", "every `or fail` site"),
    ("or-recover", "every `or recover` site"),
    ("catch", "every `catch` site"),
    ("fail", "every `fail` expression"),
    ("return", "every `return` statement"),
    ("defer", "every `defer` block"),
    ("scope", "every `scope` block"),
    ("capture", "every `capture` statement"),
    ("expect", "every `expect` statement"),
    ("move", "every `move` marker"),
    ("lambda", "every lambda"),
    ("tests", "every test declaration"),
    ("errors", "every error type"),
    ("classes", "every class"),
    ("aspect:NAME", "every use of the aspect NAME (`aspect:get` finds every @get route)"),
];

/// The name token of a function or method head: the first token after `func`.
fn head_name<'a>(head: N<'a>) -> Option<&'a Token> {
    let kids = head.kids();
    let at = kids.iter().position(|c| c.text_is("func"))?;
    kids.get(at + 1).and_then(|c| c.tokens().first().copied())
}

fn head_modifiers(head: N) -> Vec<String> {
    head.child_node("modifiers").map_or(vec![], |m| m.tokens().iter().map(|t| t.text.clone()).collect())
}

/// The answers to one query over a parsed source.
pub fn query(q: &str, src: &Source) -> Result<Vec<Match>, String> {
    let root = N::new(&src.parsed.root, &src.parsed.toks);
    let shift = src.shift;
    let m = |t: &Token, text: &str| {
        let (line, col) = pos(t, shift);
        Match { line, col, text: text.to_string() }
    };
    let mut out = Vec::new();
    let heads = || root.walk().into_iter().filter(|n| matches!(n.name(), "funcHead" | "methodHead")).collect::<Vec<_>>();
    let modifier_query = |want: &[&str]| -> Vec<Match> {
        heads()
            .into_iter()
            .filter(|h| {
                let mods = head_modifiers(*h);
                want.iter().all(|w| mods.iter().any(|x| x == w))
            })
            .filter_map(|h| head_name(h).map(|t| m(t, &t.text)))
            .collect()
    };
    match q {
        "async" => out = modifier_query(&["async"]),
        "try" => out = modifier_query(&["try"]),
        "async-try" => out = modifier_query(&["async", "try"]),
        "pure" => out = modifier_query(&["pure"]),
        "noalloc" => out = modifier_query(&["noalloc"]),
        "trusted" => out = modifier_query(&["trusted"]),
        "recovers" => out = modifier_query(&["recovers"]),
        "editable-params" | "owned-params" => {
            let mode = if q == "editable-params" { "editable" } else { "owned" };
            for p in root.find_all("param") {
                if let Some(sp) = p.child_node("selfParam") {
                    if let Some(t) = sp.direct_tokens().into_iter().find(|t| t.text == mode) {
                        out.push(m(t, "self"));
                    }
                } else if let Some(pt) = p.child_node("paramType") {
                    if pt.direct_tokens().first().map_or(false, |t| t.text == mode) {
                        if let Some(name) = p.direct_tokens().first() {
                            out.push(m(name, &name.text));
                        }
                    }
                }
            }
        }
        "or-fail" | "or-recover" | "catch" => {
            for o in root.find_all("outcomeExpr") {
                let toks = o.direct_tokens();
                for (i, t) in toks.iter().enumerate() {
                    let hit = match q {
                        "catch" => t.text == "catch",
                        "or-fail" => t.text == "or" && toks.get(i + 1).map_or(false, |n| n.text == "fail"),
                        _ => t.text == "or" && toks.get(i + 1).map_or(false, |n| n.text == "recover"),
                    };
                    if hit {
                        out.push(m(t, &t.text));
                    }
                }
            }
        }
        "fail" => {
            for p in root.find_all("primaryExpr") {
                if let Some(t) = p.kids().first().and_then(|c| c.tok()).filter(|t| t.text == "fail" && t.kind == Kind::Kw) {
                    out.push(m(t, "fail"));
                }
            }
        }
        "return" => {
            for s in root.find_all("statement") {
                if let Some(t) = s.kids().first().and_then(|c| c.tok()).filter(|t| t.text == "return") {
                    out.push(m(t, "return"));
                }
            }
        }
        "defer" | "scope" | "capture" | "expect" => {
            let rule = format!("{q}Stmt");
            for s in root.find_all(&rule) {
                if let Some(t) = s.first_token() {
                    out.push(m(t, &t.text));
                }
            }
        }
        "move" => {
            for k in root.find_all("marker") {
                if let Some(t) = k.first_token().filter(|t| t.text == "move") {
                    out.push(m(t, "move"));
                }
            }
        }
        "lambda" => {
            for l in root.find_all("lambda") {
                if let Some(t) = l.first_token() {
                    out.push(m(t, &t.text));
                }
            }
        }
        "tests" => {
            for d in root.find_all("testDecl") {
                if let Some(t) = d.direct_tokens().into_iter().find(|t| t.kind == Kind::Str) {
                    out.push(m(t, &t.text));
                }
            }
        }
        "errors" | "classes" => {
            let (rule, kw) = if q == "errors" { ("errorDecl", "error") } else { ("classDecl", "class") };
            for d in root.find_all(rule) {
                let toks = d.direct_tokens();
                if let Some(i) = toks.iter().position(|t| t.text == kw) {
                    if let Some(t) = toks.get(i + 1) {
                        out.push(m(t, &t.text));
                    }
                }
            }
        }
        _ if q.starts_with("aspect:") => {
            let want = &q["aspect:".len()..];
            for a in root.find_all("aspectUse") {
                let toks = a.direct_tokens();
                let name = toks.iter().find(|t| t.kind == Kind::Lower).map(|t| t.text.as_str());
                if name == Some(want) {
                    if let Some(t) = toks.first() {
                        out.push(m(t, &format!("@{want}")));
                    }
                }
            }
        }
        _ => return Err(format!("unknown query `{q}`; `fortis view --queries` lists them")),
    }
    out.sort_by_key(|x| (x.line, x.col));
    out.dedup();
    Ok(out)
}

/// A declaration as `--decls` lists it.
#[derive(Clone, Debug)]
pub struct Decl {
    pub kind: String,
    pub name: String,
    pub line: usize,
    pub col: usize,
    pub exported: bool,
    pub modifiers: Vec<String>,
    pub contracts: Vec<String>,
    pub aspects: Vec<String>,
    pub doc: String,
    pub examples: String,
    pub head: String,
    pub member_of: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
}

const DECL_RULES: &[(&str, &str)] = &[
    ("funcDecl", "func"),
    ("classDecl", "class"),
    ("enumDecl", "enum"),
    ("errorDecl", "error"),
    ("interfaceDecl", "interface"),
    ("typeDecl", "type"),
    ("constDecl", "const"),
    ("aspectDecl", "aspect"),
    ("observationDecl", "observation"),
    ("contractDecl", "contract"),
    ("mixinDecl", "mixin"),
    ("implementDecl", "implement"),
    ("testDecl", "test"),
    ("propertyDecl", "property"),
];

fn line_span(n: N) -> (usize, usize) {
    let toks = n.tokens();
    let first = toks.iter().find(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).map_or(1, |t| t.line);
    let last = toks.iter().rev().find(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).map_or(first, |t| t.line + t.text.matches('\n').count());
    (first, last)
}

/// The comment lines directly above a line.
fn doc_above(lines: &[&str], line: usize) -> String {
    let mut out = Vec::new();
    let mut l = line;
    while l > 1 {
        let text = lines.get(l - 2).map_or("", |s| s.trim());
        if let Some(c) = text.strip_prefix("//") {
            out.push(c.trim().to_string());
            l -= 1;
        } else {
            break;
        }
    }
    out.reverse();
    out.join("\n")
}

fn join_tokens(toks: &[&Token]) -> String {
    fortis_fmt::render(toks)
}

/// The type an `implement` block is for, named by its type's first upper-case token (`Box` in `implement Port for
/// Box`, `implement Port for things.Box[T]`): the block's own name, and the owner of its members, which are the
/// type's (X-1200; D-1951). `conformance/tools/trace_check.py`'s oracle names it the same way.
fn implement_target<'a>(body: N<'a>) -> Option<&'a Token> {
    let kids = body.kids();
    let at = kids.iter().position(|k| k.text_is("for"))?;
    kids.get(at + 1)?.tokens().into_iter().find(|t| t.kind == Kind::Upper)
}

/// The name token of a declaration with no function head: the token after its keyword (`class Box`), or, for an
/// `implement` block, the type it is for.
fn name_token<'a>(body: N<'a>, kind: &str) -> Option<&'a Token> {
    if kind == "implement" {
        return implement_target(body);
    }
    let toks = body.direct_tokens();
    let at = toks.iter().position(|t| t.text == kind || (kind == "func" && t.text == "func"));
    at.and_then(|i| toks.get(i + 1).copied()).or_else(|| toks.iter().find(|t| matches!(t.kind, Kind::Upper | Kind::Lower | Kind::Str)).copied())
}

/// Every declaration of a module and every member of its classes, in source order.
pub fn declarations(text: &str, src: &Source) -> Vec<Decl> {
    let root = N::new(&src.parsed.root, &src.parsed.toks);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for d in root.child_nodes("declaration") {
        let exported = d.direct_tokens().iter().any(|t| t.text == "export");
        let aspects: Vec<String> = d.child_nodes("aspectUse").iter().map(|a| join_tokens(&a.tokens())).collect();
        if let Some(ext) = d.child_node("extendDecl") {
            // an `extend` block (LR 9.9; X-1403), named by its target's base type as an `implement` block is named by its
            // type (`Int` for `extend Int<1..9999>`), and its members, each an extension method of the target read as
            // `Target.name` (`Int.isLeapYear`), so the language server's outline puts them under the block (D-2621)
            let target_node = ext.child_node("type");
            let base = target_node.and_then(|t| t.tokens().into_iter().find(|x| x.kind == Kind::Upper));
            let target = base.map(|t| t.text.clone()).unwrap_or_default();
            if let Some(b) = base {
                let (line, col) = pos(b, src.shift);
                let (first, last) = line_span(d);
                let head: Vec<&Token> = ext.tokens().into_iter().take_while(|t| t.text != "{" && !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
                out.push(Decl { kind: "extend".into(), name: target.clone(), line, col, exported: false, modifiers: vec![], contracts: vec![], aspects: vec![], doc: doc_above(&lines, first), examples: String::new(), head: join_tokens(&head), member_of: None, start_line: first, end_line: last });
            }
            for member in ext.child_nodes("extendMember") {
                let Some(h) = member.child_node("funcHead") else { continue };
                let Some(t) = head_name(h) else { continue };
                let mods = head_modifiers(h);
                let contracts: Vec<String> = mods.iter().filter(|m| m.chars().next().map_or(false, |c| c.is_uppercase())).cloned().collect();
                let modifiers: Vec<String> = mods.into_iter().filter(|m| !m.chars().next().map_or(false, |c| c.is_uppercase())).collect();
                let (ml, mc) = pos(t, src.shift);
                let (first, last) = line_span(member);
                let head_toks: Vec<&Token> = h.tokens().into_iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
                out.push(Decl {
                    kind: "extension".into(),
                    name: t.text.clone(),
                    line: ml,
                    col: mc,
                    exported: member.direct_tokens().iter().any(|t| t.text == "export"),
                    modifiers,
                    contracts,
                    aspects: vec![],
                    doc: doc_above(&lines, first),
                    examples: member.child_node("examplesBlock").map_or(String::new(), |e| join_tokens(&e.tokens())),
                    head: join_tokens(&head_toks),
                    member_of: Some(target.clone()),
                    start_line: first,
                    end_line: last,
                });
            }
            continue;
        }
        let body = d.kids().into_iter().filter_map(|c| c.node()).find(|n| DECL_RULES.iter().any(|(r, _)| *r == n.name()));
        let Some(body) = body else { continue };
        let kind = DECL_RULES.iter().find(|(r, _)| *r == body.name()).map(|(_, k)| *k).unwrap_or("declaration");
        let (head_node, name_tok) = match body.child_node("funcHead") {
            Some(h) => (Some(h), head_name(h)),
            None => (None, name_token(body, kind)),
        };
        let Some(name_tok) = name_tok else { continue };
        let modifiers = head_node.map_or(vec![], head_modifiers);
        let contracts: Vec<String> = modifiers.iter().filter(|m| m.chars().next().map_or(false, |c| c.is_uppercase())).cloned().collect();
        let modifiers: Vec<String> = modifiers.into_iter().filter(|m| !m.chars().next().map_or(false, |c| c.is_uppercase())).collect();
        let (first, last) = line_span(d);
        let head_toks: Vec<&Token> = match head_node {
            Some(h) => h.tokens().into_iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect(),
            None => body.tokens().into_iter().take_while(|t| t.text != "{" && !matches!(t.kind, Kind::Nl | Kind::Newline)).collect(),
        };
        let (line, col) = pos(name_tok, src.shift);
        let name = name_tok.text.clone();
        out.push(Decl { kind: kind.into(), name: name.clone(), line, col, exported, modifiers, contracts, aspects, doc: doc_above(&lines, first), examples: d.child_node("examplesBlock").map_or(String::new(), |e| join_tokens(&e.tokens())), head: join_tokens(&head_toks), member_of: None, start_line: first, end_line: last });
        // the members of a class, an interface or a mixin
        for member in body.walk().into_iter().filter(|n| n.name() == "methodHead") {
            let Some(t) = head_name(member) else { continue };
            let mods = head_modifiers(member);
            let contracts: Vec<String> = mods.iter().filter(|m| m.chars().next().map_or(false, |c| c.is_uppercase())).cloned().collect();
            let modifiers: Vec<String> = mods.into_iter().filter(|m| !m.chars().next().map_or(false, |c| c.is_uppercase())).collect();
            let owner_kids: Vec<C> = body.kids();
            let _ = owner_kids;
            let (ml, mc) = pos(t, src.shift);
            let member_first = member.first_token().map_or(ml, |x| x.line);
            let decl_node = body.walk().into_iter().find(|n| n.name() == "classMember" && n.child_node("methodHead").is_some_and(|h| h.same(member))).unwrap_or(member);
            let (_, mlast) = line_span(decl_node);
            let exported_m = lines.get(member_first - 1).map_or(false, |l| l.trim_start().starts_with("export"));
            let head_toks: Vec<&Token> = member.tokens().into_iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
            out.push(Decl {
                kind: "method".into(),
                name: t.text.clone(),
                line: ml,
                col: mc,
                exported: exported_m,
                modifiers,
                contracts,
                aspects: vec![],
                doc: doc_above(&lines, member_first),
                examples: decl_node.child_node("examplesBlock").map_or(String::new(), |e| join_tokens(&e.tokens())),
                head: join_tokens(&head_toks),
                member_of: Some(name.clone()),
                start_line: member_first,
                end_line: mlast,
            });
        }
        // Constants and conversions have no method head, but their checked examples
        // still belong beside the member in the reader and generated reference.
        for member in body.find_all("classMember") {
            let Some(examples) = member.child_node("examplesBlock") else { continue };
            let Some(decl) = member.child_node("constDecl").or_else(|| member.child_node("convertDecl")) else { continue };
            let toks = decl.tokens();
            let kind = if decl.name() == "constDecl" { "const" } else { "convert" };
            let Some(at) = toks.iter().position(|t| t.text == kind) else { continue };
            let t = toks[at];
            let member_name = if kind == "const" { toks[at + 1].text.clone() } else {
                join_tokens(&toks[at..].iter().copied().take_while(|t| t.text != "(" && t.text != "{").collect::<Vec<_>>())
            };
            let (first, last) = line_span(member);
            let (line, col) = pos(t, src.shift);
            let head = join_tokens(&toks.iter().copied().take_while(|t| t.text != "{").collect::<Vec<_>>());
            out.push(Decl {
                kind: kind.into(), name: member_name, line, col,
                exported: member.direct_tokens().iter().any(|t| t.text == "export"),
                modifiers: vec![], contracts: vec![], aspects: vec![],
                doc: doc_above(&lines, first), examples: join_tokens(&examples.tokens()), head,
                member_of: Some(name.clone()), start_line: first, end_line: last,
            });
        }
    }
    out.sort_by_key(|d| (d.line, d.col));
    out
}

/// The data members of every declaration, each with its owner: its fields (an `inject` slot is one, kind `field`)
/// and its constants (`const`), in source order. A member's `start_line` is its own first line after its aspects, and
/// `aspects` its aspects' text. `declarations` lists methods, and a constant only when it has examples; `fortis
/// trace` and `view --why` read these too (X-1209, D-1926).
pub fn data_members(text: &str, src: &Source) -> Vec<Decl> {
    let root = N::new(&src.parsed.root, &src.parsed.toks);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for d in root.child_nodes("declaration") {
        let Some(body) = d.kids().into_iter().filter_map(|c| c.node()).find(|n| DECL_RULES.iter().any(|(r, _)| *r == n.name())) else { continue };
        let kind = DECL_RULES.iter().find(|(r, _)| *r == body.name()).map(|(_, k)| *k).unwrap_or("declaration");
        let Some(owner) = name_token(body, kind) else { continue };
        for member in body.walk().into_iter().filter(|n| n.name() == "classMember") {
            let Some(decl) = ["fieldDecl", "injectDecl", "constDecl"].iter().find_map(|r| member.child_node(r)) else { continue };
            let dt = decl.direct_tokens();
            let (kind, name_tok) = match decl.name() {
                "fieldDecl" => ("field", dt.first().copied()),
                "injectDecl" => ("field", dt.iter().copied().find(|t| t.kind == Kind::Lower)),
                _ => ("const", dt.iter().position(|t| t.text == "const").and_then(|i| dt.get(i + 1).copied())),
            };
            let Some(name_tok) = name_tok else { continue };
            let all = decl.tokens();
            let name = name_tok.text.clone();
            // its own first line: the first token after its aspects
            let own = member.kids().into_iter().filter(|c| c.name() != Some("aspectUse")).flat_map(|c| c.tokens()).find(|t| !matches!(t.kind, Kind::Nl | Kind::Newline));
            let first = own.map_or(name_tok.line, |t| t.line);
            let (_, last) = line_span(member);
            let (line, col) = pos(name_tok, src.shift);
            let head: Vec<&Token> = all.into_iter().take_while(|t| t.text != "{").filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
            out.push(Decl {
                kind: kind.into(), name, line, col,
                exported: member.direct_tokens().iter().any(|t| t.text == "export"),
                modifiers: vec![], contracts: vec![],
                aspects: member.child_nodes("aspectUse").iter().map(|a| join_tokens(&a.tokens())).collect(),
                doc: doc_above(&lines, first), examples: member.child_node("examplesBlock").map_or(String::new(), |e| join_tokens(&e.tokens())),
                head: join_tokens(&head), member_of: Some(owner.text.clone()), start_line: first, end_line: last,
            });
        }
    }
    out.sort_by_key(|d| (d.line, d.col));
    out
}

/// The span classes of the highlighting.
pub fn class_of(t: &Token) -> &'static str {
    match t.kind {
        Kind::Kw => "keyword",
        Kind::Upper => "type",
        Kind::Lower => "name",
        Kind::Block | Kind::Str | Kind::Raw | Kind::Bytes | Kind::Template => "string",
        Kind::Int | Kind::Float | Kind::Dec | Kind::Dur => "number",
        _ => "punctuation",
    }
}

/// One source line with its classed spans: (column, length in scalars, class), comments included.
pub struct Line {
    pub number: usize,
    pub text: String,
    pub spans: Vec<(usize, usize, &'static str)>,
}

pub fn lines(text: &str) -> Vec<Line> {
    let src_lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<Line> = src_lines.iter().enumerate().map(|(i, l)| Line { number: i + 1, text: l.to_string(), spans: vec![] }).collect();
    if text.ends_with('\n') {
        out.pop();
    }
    let toks = lex(text).unwrap_or_default();
    let mut last_end: Vec<usize> = vec![1; out.len() + 2];
    for t in toks.iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline | Kind::Eof)) {
        let class = class_of(t);
        let mut line = t.line;
        let mut col = t.col;
        for (k, seg) in t.text.split('\n').enumerate() {
            if k > 0 {
                line += 1;
                col = 1;
            }
            let len = seg.chars().count();
            if let Some(l) = out.get_mut(line - 1) {
                if len > 0 {
                    l.spans.push((col, len, class));
                }
            }
            if let Some(e) = last_end.get_mut(line) {
                *e = (*e).max(col + len);
            }
        }
    }
    for l in out.iter_mut() {
        let from = last_end.get(l.number).copied().unwrap_or(1);
        let rest: String = l.text.chars().skip(from - 1).collect();
        if let Some(i) = rest.find("//") {
            let col = from + rest[..i].chars().count();
            l.spans.push((col, rest[i..].chars().count(), "comment"));
        }
        l.spans.sort();
    }
    out
}

/// The terminal rendering of a line: ANSI colours from its spans.
pub fn highlight(l: &Line) -> String {
    let chars: Vec<char> = l.text.chars().collect();
    let mut s = String::new();
    let mut at = 1usize;
    for &(col, len, class) in &l.spans {
        if col < at {
            continue;
        }
        s.extend(chars.iter().skip(at - 1).take(col - at));
        let code = match class {
            "keyword" => "1;35",
            "type" => "36",
            "string" => "32",
            "number" => "33",
            "comment" => "2;37",
            _ => "",
        };
        let piece: String = chars.iter().skip(col - 1).take(len).collect();
        if code.is_empty() {
            s.push_str(&piece);
        } else {
            s.push_str(&format!("\u{1b}[{code}m{piece}\u{1b}[0m"));
        }
        at = col + len;
    }
    s.extend(chars.iter().skip(at.saturating_sub(1)));
    s
}

/// A JSON string literal.
pub fn js(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A simple glob: `*` within a path segment, `**` across segments, `?` one character.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn seg(p: &[char], s: &[char]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some('*'), _) => seg(&p[1..], s) || (!s.is_empty() && seg(p, &s[1..])),
            (Some('?'), Some(_)) => seg(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => seg(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => parts(&p[1..], s) || (!s.is_empty() && parts(p, &s[1..])),
            (Some(a), Some(b)) => seg(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>()) && parts(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let p: Vec<&str> = pattern.split('/').filter(|x| !x.is_empty() && *x != ".").collect();
    let s: Vec<&str> = path.split('/').filter(|x| !x.is_empty() && *x != ".").collect();
    parts(&p, &s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn fenced_blocks_are_preserved_and_highlighted_as_text() {
        let source = "func page() {\n  let value = ```html\n  <p>😀 ${name}</p>\n  ```\n}\n";
        let rendered = super::lines(source);
        assert_eq!(rendered[2].text, "  <p>😀 ${name}</p>");
        assert_eq!(rendered[2].spans, vec![(1,18,"string")]);
        assert!(super::parse(source).is_some());
    }

    use super::*;

    const SRC: &str = "@get(\"/x\")\nexport async try func load(editable self, xs: owned List[Int]) Int {\n  defer { discard 1 }\n  let v = g() or fail\n  return v\n}\n";

    #[test]
    fn queries_find_their_sites() {
        let s = parse(SRC).unwrap();
        assert_eq!(query("async-try", &s).unwrap(), vec![Match { line: 2, col: 23, text: "load".into() }]);
        assert_eq!(query("or-fail", &s).unwrap().len(), 1);
        assert_eq!(query("defer", &s).unwrap().len(), 1);
        assert_eq!(query("owned-params", &s).unwrap()[0].text, "xs");
        assert_eq!(query("editable-params", &s).unwrap()[0].text, "self");
        assert_eq!(query("aspect:get", &s).unwrap()[0].text, "@get");
        assert!(query("nonsense", &s).is_err());
    }

    /// D-1926: the data members, fields (an `inject` slot among them) and constants, each with its owner, its own
    /// first line after its aspects, and its span; `declarations` leaves them out (`view --decls` is unchanged).
    #[test]
    fn data_members_are_fields_and_constants() {
        let src = "export class Box {\n  // its size\n  @mark\n  export size: Int\n\n  const limit = 10\n\n  func n(self) Int => 1\n}\n\nexport enum E {\n  A\n  export const top = 3\n}\n";
        let s = parse(src).unwrap();
        let got: Vec<(String, String, usize, usize, bool, Option<String>, usize, usize)> = data_members(src, &s).into_iter().map(|d| (d.kind, d.name, d.line, d.col, d.exported, d.member_of, d.start_line, d.end_line)).collect();
        assert_eq!(got, vec![
            ("field".into(), "size".into(), 4, 10, true, Some("Box".into()), 4, 4),
            ("const".into(), "limit".into(), 6, 9, false, Some("Box".into()), 6, 6),
            ("const".into(), "top".into(), 13, 16, true, Some("E".into()), 13, 13),
        ]);
        assert_eq!(data_members(src, &s)[0].aspects, vec!["@mark"]);
        assert!(declarations(src, &s).iter().all(|d| d.kind != "field" && d.name != "limit"));
    }

    /// D-1951 (X-1200): an `implement` block is named by the type it is for, whose members its methods are.
    #[test]
    fn an_implement_block_is_named_by_its_type() {
        let src = "interface Port { func get(self) Int }\nclass Box {}\nimplement Port for Box {\n  func get(self) Int => 1\n}\nimplement Port for things.Crate[Int] {\n  func get(self) Int => 2\n}\n";
        let s = parse(src).unwrap();
        let got: Vec<(String, String, Option<String>)> = declarations(src, &s).into_iter().filter(|d| d.line > 2).map(|d| (d.kind, d.name, d.member_of)).collect();
        assert_eq!(got, vec![
            ("implement".into(), "Box".into(), None),
            ("method".into(), "get".into(), Some("Box".into())),
            ("implement".into(), "Crate".into(), None),
            ("method".into(), "get".into(), Some("Crate".into())),
        ]);
    }

    /// X-1403 (LR 9.9): an `extend` block is named by its target's base type, and its members are extension methods,
    /// each read as `Target.name` (D-2621).
    #[test]
    fn extension_methods_are_named_by_their_target() {
        let src = "extend Int<1..9999> {\n  // Whether the year is a leap year.\n  export pure func isLeapYear(self) Bool => self % 4 == 0\n}\nextend ListView[String] {\n  func first(self) Int => 0\n}\n";
        let s = parse(src).unwrap();
        let got: Vec<(String, String, Option<String>, bool)> = declarations(src, &s).into_iter().map(|d| (d.kind, d.name, d.member_of, d.exported)).collect();
        assert_eq!(got, vec![
            ("extend".into(), "Int".into(), None, false),
            ("extension".into(), "isLeapYear".into(), Some("Int".into()), true),
            ("extend".into(), "ListView".into(), None, false),
            ("extension".into(), "first".into(), Some("ListView".into()), false),
        ]);
        assert_eq!(declarations(src, &s)[0].head, "extend Int<1..9999>");
        assert_eq!(declarations(src, &s)[1].doc, "Whether the year is a leap year.");
    }

    #[test]
    fn declarations_carry_heads_and_aspects() {
        let s = parse(SRC).unwrap();
        let d = declarations(SRC, &s);
        assert_eq!(d[0].name, "load");
        assert!(d[0].exported);
        assert_eq!(d[0].modifiers, vec!["async", "try"]);
        assert_eq!(d[0].aspects, vec!["@get(\"/x\")"]);
    }

    #[test]
    fn lines_class_comments_and_globs_match() {
        let ls = lines("let x = 1 // one\n");
        assert!(ls[0].spans.iter().any(|s| s.2 == "comment"));
        assert!(glob_match("src/**/*.ft", "src/a/b/c.ft"));
        assert!(!glob_match("src/*.ft", "src/a/b.ft"));
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;
    #[test]
    fn attached_blocks_belong_to_their_declaration() {
        let text = "func answer() Int { return 42 }\nexamples { test \"answer\" { expect answer() == 42 } }\n";
        let src = parse(text).unwrap();
        let ds = declarations(text, &src);
        assert_eq!(ds.len(), 1);
        assert!(ds[0].examples.starts_with("examples"));
        assert_eq!(ds[0].end_line, 2);
    }

    #[test]
    fn member_constants_and_conversions_keep_their_examples() {
        let text = "class Box {\n const size = 1\n examples { test \"constant\" { expect true } }\n convert from Int(x) { return Box() }\n examples { test \"conversion\" { expect true } }\n}\n";
        let src = parse(text).unwrap();
        let ds = declarations(text, &src);
        for name in ["size", "convert from Int"] {
            let d = ds.iter().find(|d| d.name == name).unwrap();
            assert_eq!(d.member_of.as_deref(), Some("Box"));
            assert!(d.examples.starts_with("examples"));
            assert!(d.end_line > d.start_line);
        }
    }
}


/// Escaping failure identities for declaration views, inferred in the source's own module (X-805).
/// An unchecked fallible declaration never presents a closed proof; non-try signatures cannot fail.
pub fn failure_sets(text: &str, src: &Source, file: &str, package: Option<&std::path::Path>) -> std::collections::BTreeMap<String, fortis_types::types::FailureSet> {
    use fortis_types::{check::{self, Unit}, types::FailureSet, typer::Typer};
    fn collect(ty: &Typer<'_>) -> (std::collections::BTreeMap<String, FailureSet>, std::collections::BTreeSet<String>) {
        let mut out = std::collections::BTreeMap::new();
        let mut fallible = std::collections::BTreeSet::new();
        for (_, d) in ty.dc.table.decls.iter().filter(|(_, d)| d.module == ty.module) {
            if let Some(sig) = &d.sig {
                let label = ty.function_label(d);
                if sig.has_mod("try") { fallible.insert(label.clone()); }
                out.insert(label.clone(), ty.callee_summary(Some(d), sig, &label).failures);
            }
            for (name, sig) in d.methods.iter() {
                let label = ty.method_label(d, name);
                if sig.has_mod("try") { fallible.insert(label.clone()); }
                out.insert(label.clone(), ty.callee_summary(Some(d), sig, &label).failures);
            }
        }
        (out, fallible)
    }
    // the source is checked as every check reads it: each list literal as the call it means (X-1379)
    let checked = fortis_syntax::lists::read(src.parsed.clone(), if src.shift == 0 { "module" } else { "block" });
    let path = std::path::Path::new(file);
    let core = canonical(path).ok().and_then(|p| {
        // the root compared canonical, as the path is: a toolchain root named through `..` or a link read a core
        // module as a single program and qualified its failures' identities (X-1341)
        let root = fortis_names::library::repo_root();
        let root = canonical(&root).unwrap_or(root);
        p.strip_prefix(root.join("library")).ok()
            .map(|r| shown(r.with_extension("")).replace('/', "."))
            .or_else(|| {
                // Installed kit signatures belong to the standard package too (D-1205).
                // Checking them as user code rejects trusted declarations and widens every failure set.
                (p.parent() == Some(root.join("reference/library/kits").as_path()))
                    .then(|| p.file_stem()?.to_str().filter(|name| name.starts_with("fortis.")).map(str::to_owned))
                    .flatten()
            })
    });
    let (records, (mut out, fallible)) = if let Some(module) = core {
        // The core package permits structural API results. Use its package identity, as the library gate does.
        let libs = fortis_names::Libraries { libs: vec![fortis_names::Library::new()] };
        let session = fortis_types::decls::Session::new(&libs);
        let tree = fortis_syntax::view::N::new(&checked.root, &checked.toks);
        let mut dc = fortis_types::decls::DeclChecker::new(&session, 0, file, &module, "fortis");
        dc.load(tree, false);
        dc.check();
        let mut ty = Typer::new(dc);
        ty.run(tree);
        let out = collect(&ty);
        (ty.dc.records, out)
    } else {
        let unit = package.map_or(Unit::Alone(file), |dir| Unit::Package { dir, file: path });
        let (records, values) = check::check_unit_with(&checked, text, unit, collect);
        (records, values.unwrap_or_default())
    };
    if records.iter().any(|r| r.severity == "error") {
        for (label, value) in &mut out {
            if fallible.contains(label) { value.open = true; }
        }
    }
    out
}

/// The review view's markers for a module's arguments that a coercion converts (LR 8.5; D-3002), as the checker binds
/// each call: one `coerced` marker over the argument's text on its first line, whose word is the coercion's name as the
/// parameter writes it, and, for a coerced parameter the call leaves to its default, one over the callee's name. The
/// module is checked as `failure_sets` checks it, in its package when it is one's; a module that does not check still
/// gives the arguments its calls bound.
pub fn coercion_markers(text: &str, src: &Source, file: &str, package: Option<&std::path::Path>) -> Vec<review::Marker> {
    use fortis_types::check::{self, Unit};
    if !may_coerce(text, package) {
        return vec![];
    }
    let checked = fortis_syntax::lists::read(src.parsed.clone(), if src.shift == 0 { "module" } else { "block" });
    let path = std::path::Path::new(file);
    let unit = package.map_or(Unit::Alone(file), |dir| Unit::Package { dir, file: path });
    let (_, args) = check::check_unit_with(&checked, text, unit, |ty| ty.coerced_args.clone());
    let mut out: Vec<review::Marker> = args
        .unwrap_or_default()
        .into_iter()
        .map(|(line, col, len, name)| {
            let column = if line == 1 { col.saturating_sub(src.shift) } else { col };
            review::Marker { line, column, len, word: name, class: review::MarkerClass::Coerced }
        })
        .collect();
    out.sort_by_key(|m| (m.line, m.column));
    out
}

/// Whether a module can call a function with a coerced parameter: its own text, or in a package a module of the package
/// or of a package it depends on, writes `coerced`. The standard library declares no coercion, so a module that reaches
/// none has no coerced argument, and the view does not check it for one. A package's answer is kept for the process,
/// which a view of many files asks once per package.
fn may_coerce(text: &str, package: Option<&std::path::Path>) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    if text.contains("coerced") {
        return true;
    }
    let Some(dir) = package else { return false };
    static SEEN: OnceLock<Mutex<HashMap<std::path::PathBuf, bool>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(known) = seen.lock().unwrap_or_else(|e| e.into_inner()).get(dir) {
        return *known;
    }
    let search = fortis_names::project::search_dir(dir);
    let answer = match fortis_names::resolve::PackageSet::load(dir, &search) {
        Ok(ps) => ps.packages.iter().flat_map(|(_, p)| p.modules.values()).any(|m| std::fs::read_to_string(&m.file).map_or(true, |t| t.contains("coerced"))),
        Err(_) => true, // the check says why the package does not load
    };
    seen.lock().unwrap_or_else(|e| e.into_inner()).insert(dir.to_path_buf(), answer);
    answer
}
