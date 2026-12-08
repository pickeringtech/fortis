//! X-780..784: narrow reading rewrites, after the checker resolves their operands.
use super::*;
use crate::types::*;

pub(super) fn ungroup(mut n: N<'_>) -> N<'_> {
    loop {
        let kids = n.kids();
        if kids.len() == 1 {
            if let Some(k) = kids[0].node() { n = k; continue; }
        }
        if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
            n = kids[1].node().unwrap(); continue;
        }
        return n;
    }
}

impl<'a> Typer<'a> {
    fn reading_edit(&mut self, node: N<'a>, text: String, rule: &'static str) {
        let ts = node.tokens();
        self.migrations.push(crate::migrate::Edit {
            from: (ts[0].line, ts[0].col),
            to: (ts.last().unwrap().line, crate::decls::tok_end(ts.last().unwrap())),
            text, rule,
        });
    }

    pub(super) fn literal_reading(&mut self, node: N<'a>, expected: Option<&Type>, result: &Type) {
        // An inferred generic argument can itself be the reason String was expected. Removing its cast
        // would infer StringView instead, changing ownership and allocation (D-820, X-795).
        if self.inferred_conversion_target { return; }
        if node.name() != "asExpr" || node.kids().len() != 3 { return; }
        let Some(mut want) = expected.map(strip) else { return };
        if let Type::Optional(inner) = want { want = strip(inner); }
        if want != &string() || strip(result) != &string() || (!self.dc.is_core_type(want) || !self.dc.is_core_type(result)) { return; }
        let kids = node.kids();
        let operand = kids[0].node().unwrap();
        let ts = operand.tokens();
        if ts.len() == 1 && ts[0].kind == Kind::Str && ts[0].interps.is_empty() {
            self.reading_edit(node, ts[0].text.clone(), "R15-text");
        }
    }

    pub(super) fn parse_reading(&mut self, node: N<'a>, source: &Type, target: &Type) {
        let kids = node.kids();
        if kids.len() != 3 { return; }
        let src = strip(source);
        let text = crate::literals::is_strlit(src) || (self.dc.is_core_type(src) && (src.is_named("String") || src.is_named("StringView")));
        if text && self.dc.is_core_type(target) && target == &int() {
            self.text_integer_parses.insert(node.id());
        }
        let Type::Refined { base, kind, .. } = target else { return };
        if base.as_type() != int() || kind != "range" || !self.dc.is_core_type(target) { return; }
        if crate::types::base_type(src) == int() && self.dc.is_core_type(src) {
            self.refined_integer_validations.insert(node.id());
        }
        let handled = ungroup(kids[0].node().unwrap());
        if handled.name() != "outcomeExpr" { return; }
        let hk = handled.kids();
        if hk.len() != 3 || !hk[1].text_is("or") || !hk[2].text_is("fail") { return; }
        let parsed = ungroup(hk[0].node().unwrap());
        if !self.text_integer_parses.contains(&parsed.id()) { return; }
        let original = parsed.kids()[0].node().unwrap();
        // spliced from the source, so a string literal keeps its text (D-2013)
        let (Some(value), Some(target)) = (super::expr::spliced(C::N(original)), super::expr::spliced(kids[2])) else { return };
        self.reading_edit(node, format!("({value} as {target})"), "R19");
    }

    pub(super) fn optional_reading(&mut self, node: N<'a>, source: &Type, moving: bool) {
        let Type::Optional(_) = strip(source) else { return };
        let arms = node.child_nodes("matchArm");
        if arms.len() != 2 { return; }
        let mut present = false;
        let mut failure = None;
        for arm in arms {
            let patterns = arm.child_nodes("pattern");
            let bodies = arm.child_nodes("expr");
            if patterns.len() != 1 || bodies.len() != 1 || arm.child_node("block").is_some() { return; }
            let pat = patterns[0].tokens();
            let body = bodies[0];
            if pat.len() == 4 && pat[0].text == "present" && pat[1].text == "(" && pat[3].text == ")" && pat[2].kind == Kind::Lower {
                let ts = body.tokens();
                let name = &pat[2].text;
                if !(ts.len() == 1 && ts[0].text == *name || ts.len() == 2 && ts[0].text == "move" && ts[1].text == *name) { return; }
                present = true;
            } else if pat.len() == 1 && pat[0].text == "null" {
                let fail = ungroup(body);
                let ks = fail.kids();
                if fail.name() != "primaryExpr" || ks.len() != 2 || !ks[0].text_is("fail") { return; }
                failure = ks[1].node();
            } else { return; }
        }
        if !present { return; }
        let Some(error) = failure else { return };
        let Some(value) = node.kids().into_iter().filter_map(|k| k.node()).find(|k| k.name() == "expr" || k.name() == "place") else { return };
        // `move call() or fail` does not check (a move reads a place), so only a place scrutinee is rewritten (D-895)
        if !is_place(&value.tokens()) { return; }
        let marker = if moving { "move " } else { "" };
        // spliced from the source, so a string literal keeps its text (D-2013)
        let (Some(value), Some(error)) = (super::expr::spliced(C::N(value)), super::expr::spliced(C::N(error))) else { return };
        self.reading_edit(node, format!("(({marker}{value}) or fail ({error}))"), "R18");
    }
}

/// Whether tokens spell a place (LR 5.1): a name or `self`, then `.member` and `[index]` steps.
fn is_place(ts: &[&fortis_syntax::Token]) -> bool {
    let Some(first) = ts.first() else { return false };
    if !(first.kind == Kind::Lower || first.text == "self") { return false; }
    let mut i = 1;
    while i < ts.len() {
        if ts[i].text == "." && i + 1 < ts.len() && ts[i + 1].text != "(" { i += 2; }
        else if ts[i].text == "[" && i + 2 < ts.len() && ts[i + 2].text == "]" { i += 3; }
        else { return false; }
    }
    true
}
