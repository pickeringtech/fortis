//! What an editor shows of a coerced parameter (Language Reference 8.5, X-1413): the hover on a parameter written
//! `name: T coerced by c` (the type the body sees, the coercion's head, what callers pass and how it fails) and the
//! place "go to definition" opens for the coercion's name.

use fortis_syntax::lexer::Kind;
use fortis_syntax::Parsed;

use crate::check::{check_unit_with, Unit};
use crate::decls::{Coerced, Sig};
use crate::typer::Typer;
use crate::types::Type;

/// A coerced parameter under the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoercionView {
    /// Markdown for the hover.
    pub hover: String,
    /// The coercion's declaration: (its module's file as the checker names it, line, column), both 1-based; None
    /// for an intrinsic of the standard library, whose source the checker does not name.
    pub definition: Option<(String, usize, usize)>,
    /// What the hover covers: (line, first column, the column after the last), 1-based, from the parameter's name to
    /// the end of the coercion's name.
    pub span: (usize, usize, usize),
}

/// The coerced parameter at (line, column), both 1-based, of the module whose text is `src`, checked as `unit` says;
/// None where there is none, or where the module does not check.
pub fn at(parsed: &Parsed, src: &str, unit: Unit, line: usize, column: usize) -> Option<CoercionView> {
    check_unit_with(parsed, src, unit, |ty| view(ty, line, column)).1.flatten()
}

fn view(ty: &Typer<'_>, line: usize, column: usize) -> Option<CoercionView> {
    for d in ty.dc.table.decls.values() {
        if d.module != ty.dc.module_name {
            continue;
        }
        for sig in d.sig.iter().chain(d.methods.values()) {
            for c in &sig.coerced {
                let Some(span) = span_of(sig, c) else { continue };
                if span.0 == line && span.1 <= column && column < span.2 {
                    return Some(describe(ty, sig, c, span));
                }
            }
        }
    }
    None
}

/// From the parameter's name to the end of the coercion's name, when both are on one line.
fn span_of(sig: &Sig<'_>, c: &Coerced<'_>) -> Option<(usize, usize, usize)> {
    let pl = sig.node?.find("paramList")?;
    let p = pl.child_nodes("param").into_iter().find(|p| p.direct_tokens().iter().find(|t| t.kind == Kind::Lower).is_some_and(|t| t.text == c.param))?;
    let first = p.direct_tokens().into_iter().find(|t| t.kind == Kind::Lower)?;
    let last = *c.node.tokens().last()?;
    (first.line == last.line).then(|| (first.line, first.col, last.col + last.text.chars().count()))
}

fn describe(ty: &Typer<'_>, sig: &Sig<'_>, c: &Coerced<'_>, span: (usize, usize, usize)) -> CoercionView {
    let accepted = sig.params.iter().find(|p| p.0 == c.param).map(|p| p.1.show()).unwrap_or_default();
    let mut hover = format!("```fortis\n{}: {}\n", c.param, c.body.show());
    let mut definition = None;
    match c.target.as_deref() {
        Some(target) => {
            let (pn, pt, pm) = &target.params[0];
            let mode = if pm.is_empty() { String::new() } else { format!("{pm} ") };
            let ret = match &target.ret {
                Type::Loan { inner, origin, .. } => format!("{} from {origin}", inner.show()),
                t => t.show(),
            };
            let tried = if target.has_mod("try") { "try " } else { "" };
            hover.push_str(&format!("coerced by {tried}{}({pn}: {mode}{}) {ret}\n```\n", c.name(), pt.show()));
            let fails = if !target.has_mod("try") {
                "never fails".to_string()
            } else {
                let written = target.failures.clone();
                let inferred = ty.summaries.get(&format!("function {}", target.name)).filter(|_| written.is_none()).map(|s| s.failures.clone());
                match written.or(inferred) {
                    Some(fs) if !fs.open && !fs.identities.is_empty() => {
                        let names: Vec<String> = fs.identities.iter().map(|i| i.split('@').next().unwrap_or(i).to_string()).collect();
                        format!("fails {}", names.join(", "))
                    }
                    _ => "may fail".to_string(),
                }
            };
            hover.push_str(&format!("\ncallers pass `{accepted}`; the coercion {fails}, before the body runs (LR 8.5)"));
            definition = target.node.and_then(|n| n.tokens().first().map(|t| (t.line, t.col))).and_then(|(l, col)| {
                let owner = coercion_module(ty, c)?;
                let file = if owner == ty.dc.module_name { Some(ty.dc.file.clone()) } else { ty.dc.library().modules.get(&owner).map(|m| m.path.clone()) };
                file.map(|f| (f, l, col))
            });
        }
        None => hover.push_str(&format!("coerced by {}\n```\n\n`{}` is not a coercion this checker resolved", c.name(), c.name())),
    }
    CoercionView { hover, definition, span }
}

/// The module that declares the coercion a parameter names: its function's, or its type's.
fn coercion_module(ty: &Typer<'_>, c: &Coerced<'_>) -> Option<String> {
    if let Some(d) = ty.dc.table.decls.get(&c.name()) {
        return Some(d.module.clone());
    }
    let kids = c.node.kids();
    let tr = kids.first().and_then(|k| k.node()).filter(|n| n.name() == "typeRef")?;
    let tname = tr.tokens().iter().map(|t| t.text.as_str()).collect::<String>();
    ty.dc.table.decls.get(&tname).map(|d| d.module.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "coercion func clampWidth(n: Int) Int<0..1000> => Int.clamp(n, 0, 1000)\npure func rule(width: Int<0..1000> coerced by clampWidth) Int => width\n";

    #[test]
    fn a_coerced_parameter_shows_its_coercion_and_where_it_is() {
        let parsed = fortis_syntax::parse_module(SRC).unwrap();
        let v = at(&parsed, SRC, Unit::Alone("t.ft"), 2, 16).expect("the parameter `width`");
        assert!(v.hover.contains("width: Int<0..1000>"), "{}", v.hover);
        assert!(v.hover.contains("coerced by clampWidth(n: Int) Int<0..1000>"), "{}", v.hover);
        assert!(v.hover.contains("callers pass `Int`; the coercion never fails"), "{}", v.hover);
        assert_eq!(v.definition, Some(("t.ft".to_string(), 1, 1)));
        assert_eq!(v.span, (2, 16, 57));
    }

    #[test]
    fn nothing_is_shown_outside_a_coerced_parameter() {
        let parsed = fortis_syntax::parse_module(SRC).unwrap();
        assert!(at(&parsed, SRC, Unit::Alone("t.ft"), 1, 3).is_none());
        assert!(at(&parsed, SRC, Unit::Alone("t.ft"), 2, 57).is_none());
    }
}
