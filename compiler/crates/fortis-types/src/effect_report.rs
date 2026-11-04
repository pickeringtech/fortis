//! The effect report (R30, LR 11.3, X-855 to X-857): `fortisc effects` and the claims `fortisc fmt --claims` adds.
//!
//! One row per function and method with a body (a lambda, a test, a `convert` member, a `cleanup` and a mixin's
//! members are not rows: a mixin's body is checked at each application, so it has no one summary), in source order.
//! Each row gives the effect set the checker computed for the body (its summary, never recomputed here), the claims
//! written on the declaration (its contracts, then its modifiers in canonical order), and the claims that would also
//! hold: `pure` and `noalloc`, by the rule `--lint-level strict` uses for E-EFF-070 (`supported`). A port of
//! checker/effect_report.py: both give the same rows, which conformance/tools/frontend_check.py compares on the
//! corpus and the pilot.

use std::collections::BTreeSet;

use fortis_diag::Json;
use fortis_syntax::view::N;
use fortis_syntax::{Parsed, Token};

use crate::decls::{DeclRef, Sig};
use crate::effects::{Summary, EFFECTS, PURE_FORBIDS};
use crate::facts::{Insertion, ORDER};
use crate::typer::Typer;

/// One row of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub file: String,
    pub line: usize,
    pub column: usize,
    /// `f`, or `Type.m` for a method
    pub name: String,
    pub exported: bool,
    /// a method that implements an interface member or a mixin's requirement
    pub implements: bool,
    /// the summary's effects, in the effect set's order (11.1)
    pub inferred: Vec<String>,
    /// the claims written: contracts, then modifiers in canonical order
    pub written: Vec<String>,
    /// the written claims with `adds` among them
    pub could_be: Vec<String>,
    /// `pure` and `noalloc` where they would also hold
    pub adds: Vec<String>,
}

impl Row {
    /// The row as its JSON record: the same keys as checker/effect_report.py's.
    pub fn json(&self) -> Json {
        let list = |v: &[String]| Json::Arr(v.iter().map(|s| Json::str(s)).collect());
        Json::obj([
            ("kind", Json::str("effects")), ("file", Json::str(&self.file)), ("line", Json::Int(self.line as i64)),
            ("column", Json::Int(self.column as i64)), ("name", Json::str(&self.name)), ("exported", Json::Bool(self.exported)),
            ("implements", Json::Bool(self.implements)), ("inferred", list(&self.inferred)), ("written", list(&self.written)),
            ("could_be", list(&self.could_be)), ("adds", list(&self.adds)),
        ])
    }
}

/// The functions and methods (`f`, `Type.m`) carrying a core `@observe(Schema)`: the plan rejects `noalloc` on them
/// (LR 11.4, E-EFF-030), so it is never proposed (D-964).
pub fn observed(ty: &Typer<'_>) -> BTreeSet<String> {
    crate::plans::observations(ty).into_iter().map(|(label, ..)| label).collect()
}

/// The claims among `pure` and `noalloc` that a body proves (LR 11.3): its summary has none of the effects the claim
/// excludes, not even a possible or unknown one; `pure` also needs a signature that takes no authority. A bodiless
/// declaration and a body with dependent operations prove nothing, and an observed function never proves `noalloc`
/// (LR 11.4). Shared by the effect report and E-EFF-070.
pub fn supported<'a>(ty: &Typer<'a>, sig: &Sig<'a>, summary: Option<&Summary>, observed: bool) -> Vec<String> {
    let Some(summary) = summary.filter(|s| sig.body.is_some() && s.terms.is_empty()) else { return Vec::new() };
    let effects = summary.effect_set();
    let mut out = Vec::new();
    if !PURE_FORBIDS.iter().any(|e| effects.contains(*e)) && ty.authority_params(sig).is_empty() {
        out.push("pure".to_string());
    }
    if !effects.contains("alloc") && !observed {
        out.push("noalloc".to_string());
    }
    out
}

/// Whether method `member` of type `d` implements a member of an interface `d` implements (directly, by an
/// `implement` block, or through the interface's parents) or a requirement of a mixin `d` applies (9.3, 9.6).
fn implements<'a>(ty: &Typer<'a>, d: &DeclRef<'a>, member: &str) -> bool {
    let mut interfaces = d.implements.clone();
    let key = crate::decls::named_of_decl(d, vec![]).named_ref().map(|n| n.interface_key());
    interfaces.extend(ty.dc.table.implement_blocks.iter().filter(|(_, target, _, _)| Some(target.interface_key()) == key).map(|(i, _, _, _)| i.clone()));
    for i in &interfaces {
        if let Some(idecl) = ty.dc.resolve_named(i, None) {
            if ty.effect_member(&idecl, member, &mut BTreeSet::new()).is_some() {
                return true;
            }
        }
    }
    d.mixins.iter().any(|mx| ty.dc.resolve_named(mx, None).is_some_and(|md| md.kind == "mixin" && md.methods.contains(&format!("requires:{member}"))))
}

fn position(sig: &Sig<'_>) -> (usize, usize) {
    sig.node.and_then(|n| n.direct_tokens().into_iter().find(|t| t.text == "func")).map_or((1, 1), |t| (t.line, t.col))
}

/// Claims as the grammar writes them: contracts first, then modifiers in canonical order.
fn ordered(contracts: &[String], words: &BTreeSet<String>) -> Vec<String> {
    contracts.iter().cloned().chain(ORDER.iter().filter(|w| words.contains(**w)).map(|w| w.to_string())).collect()
}

/// The claims the declaration's head writes: its contract names and its modifier words (a signature's modifiers also
/// hold those its contracts expand to).
fn written(sig: &Sig<'_>) -> (Vec<String>, BTreeSet<String>) {
    let words: Vec<String> = sig.node.and_then(|n| n.child_node("modifiers")).map(|m| m.tokens().iter().map(|t| t.text.clone()).collect()).unwrap_or_default();
    (words.iter().filter(|w| w.starts_with(|c: char| c.is_uppercase())).cloned().collect(), words.into_iter().filter(|w| ORDER.contains(&w.as_str())).collect())
}

/// The report's rows for the module `ty` checked, in source order, shown as `file`.
pub fn rows<'a>(ty: &Typer<'a>, file: &str) -> Vec<Row> {
    let marked = observed(ty);
    // (name, signature, summary label, exported, implements); an `implement` block's members have no table entry,
    // so their signatures are read again from the block, as the typer reads them
    let mut dc = None;
    let mut functions: Vec<(String, Sig<'a>, String, bool, bool)> = Vec::new();
    for d in ty.dc.table.decls.values() {
        if d.module != ty.module { continue; }
        if d.kind == "func" {
            if let Some(sig) = d.sig.as_ref().filter(|s| s.body.is_some()) {
                functions.push((d.name.clone(), sig.clone(), format!("function {}", d.name), d.exported, false));
            }
        } else if d.kind == "class" || d.kind == "enum" {
            for (member, sig) in d.methods.iter() {
                if sig.body.is_none() || sig.node.is_none() { continue; }
                functions.push((format!("{}.{member}", d.name), sig.clone(), format!("method {}.{member}", d.name), sig.exported, implements(ty, d, member)));
            }
        }
    }
    for (_, target, module, node) in ty.dc.table.implement_blocks.iter() {
        if *module != ty.module { continue; }
        for m in node.child_nodes("implementMember") {
            let Some(head) = m.find("methodHead") else { continue };
            let sig = dc.get_or_insert_with(|| ty.dc.clone()).signature(head, true, m.find("funcBody"));
            if sig.body.is_some() {
                let exported = m.direct_tokens().iter().any(|t| t.text == "export");
                functions.push((format!("{}.{}", target.name, sig.name), sig.clone(), format!("method {}.{}", target.name, sig.name), exported, true));
            }
        }
    }
    let mut out = Vec::new();
    for (name, sig, label, exported, implements) in functions {
        let summary = ty.summaries.get(&label);
        let effects = summary.map(|s| s.effect_set()).unwrap_or_default();
        let (contracts, modifiers) = written(&sig);
        let claimed = ty.expanded_mods(&sig);
        let adds: Vec<String> = supported(ty, &sig, summary, marked.contains(&name)).into_iter().filter(|c| !claimed.contains(c)).collect();
        let (line, column) = position(&sig);
        let mut with = modifiers.clone();
        with.extend(adds.iter().cloned());
        out.push(Row {
            file: file.to_string(), line, column, name, exported, implements,
            inferred: EFFECTS.iter().filter(|e| effects.contains(**e)).map(|e| e.to_string()).collect(),
            written: ordered(&contracts, &modifiers), could_be: ordered(&contracts, &with), adds,
        });
    }
    out.sort_by_key(|r| (r.line, r.column));
    out
}

/// The rows as aligned text, as the owner's preview shows them; a report over several files names each file.
pub fn text(rows: &[Row]) -> String {
    if rows.is_empty() { return String::new(); }
    let cells: Vec<[String; 4]> = rows.iter().map(|r| [
        r.name.clone(),
        format!("inferred {{{}}}", r.inferred.join(", ")),
        format!("written {}", if r.written.is_empty() { "-".to_string() } else { r.written.join(" ") }),
        if r.adds.is_empty() { "(as written)".to_string() } else { format!("could be: {}", r.could_be.join(" ")) },
    ]).collect();
    let widths: Vec<usize> = (0..3).map(|i| cells.iter().map(|c| c[i].chars().count()).max().unwrap_or(0)).collect();
    let several = rows.iter().any(|r| r.file != rows[0].file);
    let mut out = String::new();
    for (i, (r, c)) in rows.iter().zip(&cells).enumerate() {
        if several && (i == 0 || rows[i - 1].file != r.file) {
            if i > 0 { out.push('\n'); }
            out.push_str(&r.file);
            out.push('\n');
        }
        for j in 0..3 {
            out.push_str(&c[j]);
            out.push_str(&" ".repeat(widths[j] - c[j].chars().count() + 3));
        }
        out.push_str(&c[3]);
        out.push('\n');
    }
    out
}

/// The insertions that write each row's `adds` into its declaration head, in canonical modifier order (each word
/// goes before the first written modifier that follows it, or before `func`). `rows` are the module's own.
pub fn claim_insertions(parsed: &Parsed, rows: &[&Row]) -> Vec<Insertion> {
    let root = N::new(&parsed.root, &parsed.toks);
    let mut out = Vec::new();
    for n in root.walk() {
        if !matches!(n.name(), "funcHead" | "methodHead") { continue; }
        let Some(func) = n.direct_tokens().into_iter().find(|t| t.text == "func") else { continue };
        let Some(row) = rows.iter().find(|r| (r.line, r.column) == (func.line, func.col)) else { continue };
        let written: Vec<&Token> = n.child_node("modifiers").map(|m| m.tokens()).unwrap_or_default();
        let words: Vec<&Token> = written.into_iter().filter(|t| ORDER.contains(&t.text.as_str())).collect();
        let want: BTreeSet<String> = row.adds.iter().cloned().collect();
        crate::facts::complete(&words, func, &want, "claim", &mut out);
    }
    out
}
