//! The formatter's rewrites into the v0.0.2 reading forms (register X-345), each applied only where it means the same:
//!
//! - **R9**, a pun: `wanted: wanted` is written `wanted` in a class constructor, after a named argument, or where the
//!   parameter in that position is `wanted` and every argument before it is positional (LR 5.8);
//! - **R12**, an or-pattern: adjacent single-line arms with no guard, no bindings and the same body are merged into one
//!   arm `A | B => body` (LR 9.8);
//! - **R14**, a checked operator: `Int.add(a, b) or fail` (and `sub`, `mul`, `div`, `rem`, `shiftLeft` and `shiftRight`, under any outcome operator)
//!   is written `a + b or fail` where the operator would be unproved, so it is the same checked operation (LR 6.4);
//! - **R15**, a bare variant: `Severity.Error` is written `Error` where the expected type is `Severity` and no
//!   declaration is named `Error` (LR 9.7).
//!
//! X-780..784 add contextual text, optional failure and refined parsing rewrites in `typer::reading`.
//! The checker finds R9, R14 and R15 while typing (`Typer::migrations`); R12 is found here, from the tree and the
//! source. Only a module the checker accepts is rewritten, and the rewritten module must be accepted again
//! (`fortis_fmt` checks it); an edit overlapping one already taken waits for the next round.

use fortis_diag::Record;
use fortis_syntax::view::N;
use fortis_syntax::Parsed;

/// A retired conversion identified by the checker, never by the member's spelling.
#[derive(Clone, Debug)]
pub struct LegacyConversion {
    /// The resolved target, absent for a `to()` with no written expected target.
    pub target: Option<crate::types::Type>,
    /// `from`, `to`, `validate`, or `string`.
    pub kind: &'static str,
}

/// The source from `from` up to (not including) `to`, both (line, column) with columns counting characters as the
/// lexer's do, replaced by `text`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edit {
    pub from: (usize, usize),
    pub to: (usize, usize),
    pub text: String,
    pub rule: &'static str,
}

/// Whether a `//` comment lies in the source from `from` up to `to` (line, column; columns count characters).
fn comment_within(lines: &[&str], from: (usize, usize), to: (usize, usize)) -> bool {
    (from.0..=to.0).any(|n| {
        let line = lines.get(n - 1).copied().unwrap_or("");
        let start = if n == from.0 { from.1 - 1 } else { 0 };
        let end = if n == to.0 { to.1 - 1 } else { usize::MAX };
        let span: String = line.chars().skip(start).take(end.saturating_sub(start)).collect();
        span.contains("//")
    })
}

/// The rewrites of an accepted module, with its records; none when the module has records.
pub fn rewrites(parsed: &Parsed, file: &str, src: &str) -> (Vec<Record>, Vec<Edit>) {
    rewrites_in(parsed, src, crate::check::Unit::Alone(file))
}

/// `rewrites` for the module checked as `unit` says: on its own, or in its package (a package module whose imports
/// do not resolve alone).
pub fn rewrites_in(parsed: &Parsed, src: &str, unit: crate::check::Unit) -> (Vec<Record>, Vec<Edit>) {
    let (records, edits) = crate::check::check_unit_with(parsed, src, unit, |ty| found(parsed, src, ty));
    let records = crate::redundant::waiting(records);
    let edits = if records.is_empty() { edits.unwrap_or_default() } else { vec![] };
    (records, edits)
}

/// The rewrites of the module `parsed`, whose text is `src`, from the typer that checked it. They hold only when the
/// check gave no record.
pub fn found(parsed: &Parsed, src: &str, ty: &crate::typer::Typer) -> Vec<Edit> {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut edits = ty.migrations.clone();
    let root = N::new(&parsed.root, &parsed.toks);
    for n in root.walk() {
        if n.name() == "matchExpr" {
            merge_arms(n, &lines, &mut edits);
        }
    }
    reading_steps(root, ty, &lines, &mut edits);
    // These structural rewrites leave commented forms alone: no comment may be discarded.
    edits.retain(|e| !matches!(e.rule, "R15-text" | "R18" | "R19") || !lines[e.from.0 - 1..e.to.0].iter().any(|line| line.contains("//")));
    // R15 deletes the qualifier up to the variant: a comment inside that span would go with it (D-896).
    edits.retain(|e| e.rule != "R15" || !comment_within(&lines, e.from, e.to));
    edits.sort();
    edits.dedup();
    edits
}

/// Two adjacent scalar bindings may collapse when the parsed Int is used exactly once, as the whole
/// next statement's handled validation. No call, branch, move or cleanup can cross the parse (X-784).
fn reading_steps(root: N, ty: &crate::typer::Typer, lines: &[&str], out: &mut Vec<Edit>) {
    fn bare(mut n: N<'_>) -> N<'_> {
        loop {
            let ks = n.kids();
            if ks.len() == 1 { if let Some(k) = ks[0].node() { n = k; continue; } }
            return n;
        }
    }
    fn handled(n: N<'_>) -> Option<N<'_>> {
        let n = bare(n);
        let ks = n.kids();
        if n.name() != "outcomeExpr" || ks.len() != 3 || !ks[1].text_is("or") || !ks[2].text_is("fail") { return None; }
        Some(bare(ks[0].node()?))
    }
    for block in root.find_all("block") {
        let statements = block.child_nodes("statement");
        for pair in statements.windows(2) {
            let first = bare(pair[0]);
            let next = bare(pair[1]);
            if first.name() != "letStmt" || first.words().contains(&"mut") { continue; }
            let Some(binding) = first.direct_tokens().into_iter().find(|t| t.kind == fortis_syntax::lexer::Kind::Lower) else { continue };
            let Some(parse) = first.child_node("expr").and_then(handled) else { continue };
            if !ty.text_integer_parses.contains(&parse.id()) { continue; }
            // A statement `return expr` has its expression as a direct child; a let has its own expr too.
            let Some(validation) = next.child_node("expr").and_then(handled) else { continue };
            if !ty.refined_integer_validations.contains(&validation.id()) { continue; }
            let Some(operand) = validation.kids()[0].node() else { continue };
            let ots = operand.tokens();
            if ots.len() != 1 || ots[0].text != binding.text { continue; }
            let ft = first.tokens();
            let nt = next.tokens();
            if ft[0].line != ft.last().unwrap().line || nt[0].line != nt.last().unwrap().line { continue; }
            // Include nested scopes and interpolation tokens conservatively: an interpolation mentioning the
            // binding is still a use, even though the lexer represents the whole string as one token.
            if block.tokens().iter().filter(|t| t.line >= nt[0].line).any(|t| {
                (t.line, t.col) != (ots[0].line, ots[0].col)
                    && (t.text == binding.text || (matches!(t.kind, fortis_syntax::lexer::Kind::Str | fortis_syntax::lexer::Kind::Raw) && t.text.contains(&binding.text)))
            }) { continue; }
            let Some(text) = parse.kids()[0].node() else { continue };
            let before = source_of(next, lines);
            let offset = ots[0].col - nt[0].col;
            let chars: Vec<_> = before.chars().collect();
            let prefix: String = chars[..offset].iter().collect();
            let suffix: String = chars[offset + binding.text.chars().count()..].iter().collect();
            let replacement = format!("{prefix}({}){suffix}", source_of(text, lines));
            out.push(Edit { from: (ft[0].line, ft[0].col), to: (nt.last().unwrap().line, crate::decls::tok_end(nt.last().unwrap())), text: replacement, rule: "R19" });
        }
    }
}

/// Runs of adjacent arms that may be one or-pattern arm (R12): each alone on its line, consecutive lines, no guard,
/// no binding, no catch-all, and the same body tokens.
fn merge_arms<'a>(m: N<'a>, lines: &[&str], out: &mut Vec<Edit>) {
    struct ArmInfo<'a> {
        line: usize,
        pats: Vec<N<'a>>,
        body: Vec<String>,
        ok: bool,
    }
    let mut infos: Vec<ArmInfo> = Vec::new();
    for arm in m.child_nodes("matchArm") {
        let toks = arm.tokens();
        let (first, last) = (toks[0], *toks.last().unwrap());
        let pats = arm.child_nodes("pattern");
        let guarded = arm.direct_tokens().iter().any(|t| t.text == "when");
        let body = arm.kids().into_iter().filter_map(|k| k.node()).filter(|k| k.name() == "expr" || k.name() == "block").last();
        let single = first.line == last.line;
        // alone on its line: nothing before the first token, nothing but spaces after the last
        let alone = single
            && lines.get(first.line - 1).map_or(false, |l| {
                let cs: Vec<char> = l.chars().collect();
                let before: String = cs[..(first.col - 1).min(cs.len())].iter().collect();
                let after: String = cs[(crate::decls::tok_end(last) - 1).min(cs.len())..].iter().collect();
                before.trim().is_empty() && after.trim().is_empty()
            });
        let binds = pats.iter().any(|p| binds(*p));
        let catch_all = pats.iter().any(|p| {
            let ts = p.direct_tokens();
            ts.first().map_or(false, |t| t.text == "_" || t.text == "otherwise") || (ts.len() == 1 && ts[0].kind == fortis_syntax::lexer::Kind::Lower)
        });
        let ok = alone && !guarded && !binds && !catch_all && body.map_or(false, |b| b.name() == "expr");
        let body_toks = body.map(|b| b.tokens().iter().map(|t| t.text.clone()).collect()).unwrap_or_default();
        infos.push(ArmInfo { line: first.line, pats, body: body_toks, ok });
    }
    let mut i = 0;
    while i < infos.len() {
        let mut j = i + 1;
        while j < infos.len() && infos[i].ok && infos[j].ok && infos[j].line == infos[j - 1].line + 1 && infos[j].body == infos[i].body {
            j += 1;
        }
        if j > i + 1 {
            let last_pat = infos[i].pats.last().unwrap().tokens();
            let end = *last_pat.last().unwrap();
            let mut text = String::new();
            for k in i + 1..j {
                for p in &infos[k].pats {
                    text.push_str(" | ");
                    text.push_str(&source_of(*p, lines));
                }
            }
            out.push(Edit { from: (end.line, crate::decls::tok_end(end)), to: (end.line, crate::decls::tok_end(end)), text, rule: "R12" });
            for k in i + 1..j {
                out.push(Edit { from: (infos[k].line, 1), to: (infos[k].line + 1, 1), text: String::new(), rule: "R12" });
            }
        }
        i = j;
    }
}

/// Whether a pattern binds a name: a bare name anywhere in it, an `as` name, or `otherwise(name)` (9.8).
fn binds(p: N) -> bool {
    p.walk().into_iter().filter(|n| n.name() == "pattern").any(|q| {
        let ts = q.direct_tokens();
        (ts.len() == 1 && ts[0].kind == fortis_syntax::lexer::Kind::Lower && ts[0].text != "_") || ts.iter().any(|t| t.text == "as") || (ts.first().map_or(false, |t| t.text == "otherwise") && ts.len() > 1)
    })
}

/// The written text of a single-line node.
fn source_of(n: N, lines: &[&str]) -> String {
    let toks = n.tokens();
    let (first, last) = (toks[0], *toks.last().unwrap());
    let cs: Vec<char> = lines.get(first.line - 1).map(|l| l.chars().collect()).unwrap_or_default();
    cs[(first.col - 1).min(cs.len())..(crate::decls::tok_end(last) - 1).min(cs.len())].iter().collect()
}

/// The source with the edits applied; an edit that overlaps one before it is left for the next round.
pub fn apply(src: &str, edits: &[Edit]) -> (String, usize) {
    // character offset of each line start
    let mut starts = vec![0usize];
    let chars: Vec<char> = src.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if *c == '\n' {
            starts.push(i + 1);
        }
    }
    let off = |(l, c): (usize, usize)| -> usize {
        match starts.get(l.wrapping_sub(1)) {
            Some(s) => (s + c.saturating_sub(1)).min(chars.len()),
            None => chars.len(),
        }
    };
    let mut taken: Vec<(usize, usize, &Edit)> = Vec::new();
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| (off(e.from), std::cmp::Reverse(off(e.to))));
    for e in sorted {
        let (a, b) = (off(e.from), off(e.to));
        let clash = |x: usize, y: usize| if a == b { x < a && a < y } else if x == y { a < x && x < b } else { a < y && x < b };
        if taken.iter().any(|(x, y, _)| clash(*x, *y)) {
            continue;
        }
        taken.push((a, b, e));
    }
    taken.sort_by_key(|(a, b, _)| (std::cmp::Reverse(*a), std::cmp::Reverse(*b)));
    let mut out = chars;
    let n = taken.len();
    for (a, b, e) in taken {
        out.splice(a..b, e.text.chars());
    }
    (out.into_iter().collect(), n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(src: &str) -> String {
        let p = fortis_syntax::parse_module(src).unwrap();
        let (records, edits) = rewrites(&p, "t.ft", src);
        assert!(records.is_empty(), "{records:?}");
        apply(src, &edits).0
    }

    #[test]
    fn a_constructor_puns() {
        let src = "class Item {\n  sku: Int\n  held: Int\n}\n\nfunc f(sku: Int, held: Int) Item => Item(sku: sku, held: held)\n";
        assert!(rewrite(src).contains("Item(sku, held)"), "{}", rewrite(src));
    }

    #[test]
    fn a_call_puns_only_where_the_meaning_stays() {
        let src = "func g(a: Int, b: Int) Int => a\n\nfunc f(a: Int, b: Int) Int => g(b: b, a: a)\n";
        assert!(rewrite(src).contains("g(b: b, a)"), "{}", rewrite(src));
    }

    #[test]
    fn a_qualified_variant_drops_its_prefix() {
        let src = "enum Level {\n  Low\n  High\n}\n\nfunc f() Level => Level.High\n";
        assert!(rewrite(src).contains("func f() Level => High"), "{}", rewrite(src));
    }

    #[test]
    fn a_checked_call_becomes_the_operator() {
        let src = "try func f(a: Int, b: Int) Int {\n  return Int.add(Int.wrappingMul(a, 2), b) or fail\n}\n";
        assert!(rewrite(src).contains("return Int.wrappingMul(a, 2) + b or fail"), "{}", rewrite(src));
    }

    #[test]
    fn a_proved_call_stays() {
        let src = "try func f(a: Int<0..10>, b: Int<0..10>) Int {\n  return Int.add(a, b) or fail\n}\n";
        assert!(rewrite(src).contains("Int.add(a, b) or fail"), "{}", rewrite(src));
    }

    #[test]
    fn equal_arms_merge() {
        let src = "enum L {\n  A\n  B\n  C\n}\n\nfunc f(l: L) Int {\n  return match l {\n    A => 1\n    B => 1\n    C => 2\n  }\n}\n";
        let out = rewrite(src);
        assert!(out.contains("    A | B => 1\n    C => 2\n"), "{out}");
    }
}
