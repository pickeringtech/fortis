//! Grouping for formatter rewrites, decided by the precedence grammar (LR 5.6, X-345, X-785).
use fortis_syntax::lexer::Token;
use fortis_syntax::view::N;
use fortis_types::migrate::Edit;

pub(crate) fn end(t: &Token) -> (usize, usize) {
    match t.text.rfind('\n') {
        Some(i) => (t.line + t.text.matches('\n').count(), t.text[i + 1..].chars().count() + 1),
        None => (t.line, t.col + t.text.chars().count()),
    }
}

pub(crate) fn source(src: &str, from: (usize, usize), to: (usize, usize)) -> String {
    let mut out = String::new();
    for (i, line) in src.split_inclusive('\n').enumerate() {
        let row = i + 1;
        if row < from.0 || row > to.0 { continue; }
        for (j, c) in line.chars().enumerate() {
            let pos = (row, j + 1);
            if pos >= from && pos < to { out.push(c); }
        }
    }
    out
}

/// Compare expression trees modulo grouping and the grammar's transparent single-child productions. Folding
/// `asExpr` makes the grammar's left-associative chain explicit: `(a as B) as C` and `a as B as C` agree.
/// No operator is reassociated. In particular arithmetic, unary operations and outcome handling keep their trees.
pub(crate) fn shape(n: N) -> String {
    let kids = n.kids();
    if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") && kids[2].text_is(")") {
        return shape(kids[1].node().unwrap());
    }
    if kids.len() == 1 {
        if let Some(child) = kids[0].node() { return shape(child); }
    }
    if n.name() == "asExpr" && kids.len() > 1 {
        let mut left = shape(kids[0].node().unwrap());
        for pair in kids[1..].chunks_exact(2) {
            left = format!("(as {left} {})", shape(pair[1].node().unwrap()));
        }
        return left;
    }
    let parts: Vec<_> = kids.into_iter().filter_map(|k| match k {
        fortis_syntax::view::C::N(n) => Some(shape(n)),
        fortis_syntax::view::C::T(t) if t.kind == fortis_syntax::lexer::Kind::Nl => None,
        fortis_syntax::view::C::T(t) => Some(format!("{:?}:{:?}", t.kind, t.text)),
    }).collect();
    format!("({} {})", n.name(), parts.join(" "))
}

pub(crate) fn expression_shape(src: &str) -> Option<String> {
    let p = fortis_syntax::parse_from(src, "expr").ok()?;
    Some(shape(N::new(&p.root, &p.toks)))
}

fn expression_context(src: &str, root: N, first: &Token, last: &Token) -> (String, String) {
    let from = (first.line, first.col);
    let to = end(last);
    let context = root.walk().into_iter().filter(|n| n.name() == "expr").filter(|n| {
        let ts = n.tokens();
        !ts.is_empty() && (ts[0].line, ts[0].col) <= from && end(ts.last().unwrap()) >= to
    }).min_by_key(|n| n.ntokens());
    context.map_or_else(|| (String::new(), String::new()), |n| {
        let ts = n.tokens();
        (source(src, (ts[0].line, ts[0].col), from), source(src, to, end(ts.last().unwrap())))
    })
}

/// Use the parser's precedence grammar itself (fortis.ebnf, outcomeExpr through primaryExpr), rather than a
/// second table in the printer. Start with both pairs, then keep the fewest pairs giving the same tree in the
/// enclosing expression. This also catches the lexical `<` after a type (X-550), postfixes, unary operators and
/// greedy expression-bodied lambdas. Existing grouping inside the operand is left alone.
pub(crate) fn minimal_cast(src: &str, root: N, first: &Token, last: &Token, operand: &str, target: &str) -> String {
    let (prefix, suffix) = expression_context(src, root, first, last);
    let grouped = format!("(({operand}) as {target})");
    let reference = expression_shape(&format!("{prefix}{grouped}{suffix}"));
    if reference.is_some() {
        for cast in [format!("{operand} as {target}"), format!("({operand}) as {target}"), format!("({operand} as {target})")] {
            if expression_shape(&format!("{prefix}{cast}{suffix}")) == reference { return cast; }
        }
    }
    grouped
}

pub(crate) fn minimal_value(src: &str, root: N, first: &Token, last: &Token, value: &str) -> String {
    let (prefix, suffix) = expression_context(src, root, first, last);
    let grouped = expression_shape(&format!("{prefix}({value}){suffix}"));
    if grouped.is_some() && expression_shape(&format!("{prefix}{value}{suffix}")) == grouped {
        value.to_string()
    } else { format!("({value})") }
}

/// Remove only grouping inside a rewrite's replacement. Compare the enclosing expression (or block for a
/// two-statement rewrite) with its conservatively grouped tree. Call punctuation is never a candidate. The
/// syntax judgement also preserves the required boundaries between operator families (LR 5.6).
/// Each successful pass removes a pair, so the replacement's finite token count bounds the work.
pub(crate) fn minimal_reading_edit(src: &str, root: N, edit: &mut Edit) {
    if !matches!(edit.rule, "R14" | "R15" | "R15-text" | "R18" | "R19") || !edit.text.contains('(') { return; }
    let Some(context) = root.walk().into_iter().filter(|n| matches!(n.name(), "expr" | "block")).filter(|n| {
        let ts = n.tokens();
        !ts.is_empty() && (ts[0].line, ts[0].col) <= edit.from && end(ts.last().unwrap()) >= edit.to
    }).min_by_key(|n| n.ntokens()) else { return };
    let ts = context.tokens();
    let prefix = source(src, (ts[0].line, ts[0].col), edit.from);
    let suffix = source(src, edit.to, end(ts.last().unwrap()));
    let start = if context.name() == "expr" { "expr" } else { "block" };
    let parse = |text: &str| fortis_syntax::check::try_parse("formatter", text, start, 0).parsed;
    let Some(parsed) = parse(&format!("{prefix}{}{suffix}", edit.text)) else { return };
    let want = shape(N::new(&parsed.root, &parsed.toks));
    loop {
        let text = format!("{prefix}{}{suffix}", edit.text);
        let Some(parsed) = parse(&text) else { return };
        let mut shorter = None;
        for n in N::new(&parsed.root, &parsed.toks).walk() {
            let kids = n.kids();
            if n.name() != "primaryExpr" || kids.len() != 3 || !kids[0].text_is("(") || !kids[2].text_is(")") { continue; }
            let (first, last) = (kids[0].tok().unwrap(), kids[2].tok().unwrap());
            let left = source(&text, (1, 1), (first.line, first.col)).len();
            let right = source(&text, (1, 1), (last.line, last.col)).len();
            if left < prefix.len() || right >= prefix.len() + edit.text.len() { continue; }
            let (left, right) = (left - prefix.len(), right - prefix.len());
            let candidate = format!("{}{}{}", &edit.text[..left], &edit.text[left + 1..right], &edit.text[right + 1..]);
            if parse(&format!("{prefix}{candidate}{suffix}")).map_or(false, |p| shape(N::new(&p.root, &p.toks)) == want) {
                shorter = Some(candidate);
                break;
            }
        }
        match shorter { Some(text) => edit.text = text, None => break }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_grouping_uses_the_enclosing_grammar() {
        fortis_testkit::forall(|r| (r.between(0, 4), r.between(1, 5)), 100, Some(0), |(case, depth)| {
            let (src, value, expected) = match case {
                0 => ("old()", "move value or fail errorValue(console)", "move value or fail errorValue(console)"),
                1 => ("old() * c or fail", "a + b", "(a + b)"),
                2 => (r#""café".scalarCount() + old() or fail"#, "value or fail Missing()", "(value or fail Missing())"),
                3 => ("old()", "(v ?? w) or fail Missing()", "(v ?? w) or fail Missing()"),
                _ => ("old()", "value or fail (errorValue() or fail)", "value or fail (errorValue() or fail)"),
            };
            let parsed = fortis_syntax::parse_from(src, "expr").unwrap();
            let at = parsed.toks.iter().position(|t| t.text == "old").unwrap();
            let first = &parsed.toks[at];
            let mut edit = Edit {
                from: (first.line, first.col), to: end(&parsed.toks[at + 2]),
                text: format!("{}{}{}", "(".repeat(*depth as usize), value, ")".repeat(*depth as usize)), rule: "R18",
            };
            let root = N::new(&parsed.root, &parsed.toks);
            minimal_reading_edit(src, root, &mut edit);
            assert_eq!(edit.text, expected);
            minimal_reading_edit(src, root, &mut edit);
            assert_eq!(edit.text, expected);
        });
    }
}
