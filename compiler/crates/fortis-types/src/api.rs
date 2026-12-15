//! The API-change report (LANG-11-05, 11.3): weakening an exported function's written modifiers is reported.
//!
//! Across a module boundary only written claims count, so an exported function's API includes the modifiers it
//! writes, with each named contract expanded. Removing `pure` or `noalloc`, or adding `async`, `try` or
//! `recovers`, is a weakening: callers that relied on the old signature may break. `check --api-baseline OLD`
//! compares a module (or a package, module by module) with its previous version and reports each weakening as an
//! `E-EFF-040` warning at the current declaration. Strengthening is not reported.

use std::collections::{BTreeMap, BTreeSet};

use fortis_diag::{Json, Record};
use fortis_syntax::Parsed;

/// An exported function or method: its qualified name, written modifiers (contracts expanded) and position.
#[derive(Clone, Debug)]
pub struct ApiFn {
    pub name: String,
    pub modifiers: BTreeSet<String>,
    pub line: usize,
    pub column: usize,
}

const CLAIMS: &[&str] = &["pure", "noalloc"];
const EFFECTS: &[&str] = &["async", "try", "recovers"];

/// The module's exported functions and the exported methods of its exported types.
pub fn exported(parsed: &Parsed, file: &str) -> BTreeMap<String, ApiFn> {
    crate::check::check_parsed_with(parsed, file, exported_typer).1
}

fn signatures<'t, 'a>(ty: &'t crate::typer::Typer<'a>) -> Vec<(String, &'t crate::decls::Sig<'a>, String)> {
    let mut sigs = Vec::new();
    for (name, d) in ty.dc.table.decls.iter() {
        if !d.exported || d.module != ty.module { continue; }
        if let Some(sig) = d.sig.as_ref().filter(|_| d.kind == "func") {
            sigs.push((name.clone(), sig, ty.function_label(d)));
        }
        for (member, sig) in d.methods.iter() {
            if sig.exported || d.kind == "interface" {
                sigs.push((format!("{name}.{member}"), sig, ty.method_label(d, member)));
            }
        }
    }
    sigs.sort_by(|a, b| a.0.cmp(&b.0));
    sigs
}

fn position(sig: &crate::decls::Sig<'_>) -> (usize, usize) {
    sig.node.and_then(|n| n.direct_tokens().into_iter().find(|t| t.text == "func")).map_or((1,1), |t| (t.line,t.col))
}

/// Read claims from an already checked module, preserving its package and contract context.
pub fn exported_typer(ty: &crate::typer::Typer<'_>) -> BTreeMap<String, ApiFn> {
    signatures(ty).into_iter().map(|(name, sig, _)| {
        let (line, column) = position(sig);
        (name.clone(), ApiFn { name, modifiers: ty.expanded_mods(sig), line, column })
    }).collect()
}

fn warning(code: &str, message: String, rule: &str, file: &str, pos: (usize, usize), required: &str, effect: &str, witness: &str) -> Record {
    let mut r = Record::new(code, message, rule, file, pos.0, pos.1, Json::obj([
        ("required_contract", Json::str(required)), ("violating_effect", Json::str(effect)), ("witness_path", Json::str(witness)),
    ]));
    r.severity = "warning";
    r
}

/// The lines of the class that a module's `application` head generates (Platform 2.3): nobody can write a claim or a
/// change there, since the code is not in the source, so no lint is reported on it (D-2411). checker/api.py's
/// `generated_lines`.
pub fn generated_lines(tree: fortis_syntax::view::N<'_>) -> BTreeSet<usize> {
    let names: BTreeSet<String> = fortis_di::application::heads_of_tree(tree).into_iter().map(|(h, _)| h.name).collect();
    let mut lines = BTreeSet::new();
    if names.is_empty() { return lines; }
    for d in fortis_syntax::view::declarations(tree) {
        if d.kind == "class" && d.name.as_ref().is_some_and(|n| names.contains(n)) {
            let ts = d.node.tokens();
            if let (Some(first), Some(last)) = (ts.first(), ts.last()) { lines.extend(first.line..=last.line); }
        }
    }
    lines
}

/// Optional diagnostics over the final summary and written bindings; never a typing rule.
pub fn lints(ty: &crate::typer::Typer<'_>, tree: fortis_syntax::view::N<'_>, strict: bool, local: bool) -> Vec<Record> {
    let mut out = Vec::new();
    let generated = if strict || local { generated_lines(tree) } else { BTreeSet::new() };
    if strict && !ty.dc.records.iter().any(|r| r.severity == "error") {
        let marked = crate::effect_report::observed(ty);
        for (name, sig, label) in signatures(ty) {
            if generated.contains(&position(sig).0) { continue; }
            let Some(summary) = ty.summaries.get(&label).filter(|_| sig.body.is_some()) else { continue };
            let mods = ty.expanded_mods(sig);
            // the effect report's rule (R30): a dependent operation is not an unconditional proof for a new API
            // claim, and the plan rejects `noalloc` on an observed function (D-964)
            let proved = crate::effect_report::supported(ty, sig, Some(summary), marked.contains(&name));
            for claim in CLAIMS {
                if !mods.contains(*claim) && proved.iter().any(|c| c == claim) {
                    out.push(warning("E-EFF-070", format!("exported `{name}` supports `{claim}` but does not write the claim"),
                        "LANG-11-05", &ty.dc.file, position(sig), claim, claim, &name));
                }
            }
        }
    }
    if local {
        for node in tree.find_all("letStmt") {
            let ts = node.direct_tokens();
            if ts.iter().any(|t| t.text == "mut") && ts.first().map_or(true, |t| !generated.contains(&t.line)) {
                let tok = ts.iter().find(|t| t.text == "let").unwrap();
                out.push(warning("E-EFF-080", "`let mut` warns under the no-local-mutation lint: bind a fresh name for each new value, or compute it with a fold (11.2; D-915)".into(),
                    "LANG-11-02", &ty.dc.file, (tok.line, tok.col), "no-local-mutation", "no-local-mutation", "let mut"));
            }
        }
    }
    out.sort_by_key(|r| (r.line,r.column));
    out
}

/// The weakenings from `old` to `new`, as records against `file`.
pub fn compare(old: &BTreeMap<String, ApiFn>, new: &BTreeMap<String, ApiFn>, file: &str) -> Vec<Record> {
    let show = |m: &BTreeSet<String>| if m.is_empty() { "no modifiers".to_string() } else { m.iter().cloned().collect::<Vec<_>>().join(" ") };
    let mut out = Vec::new();
    for (name, n) in new {
        let Some(o) = old.get(name) else { continue };
        let mut changes = Vec::new();
        for c in CLAIMS {
            if o.modifiers.contains(*c) && !n.modifiers.contains(*c) {
                changes.push((format!("removes `{c}`"), c.to_string()));
            }
        }
        for e in EFFECTS {
            if !o.modifiers.contains(*e) && n.modifiers.contains(*e) {
                changes.push((format!("adds `{e}`"), e.to_string()));
            }
        }
        for (what, word) in changes {
            let mut r = Record::new(
                "E-EFF-040",
                format!("API change: exported `{name}` {what}; callers that relied on its previous signature may break"),
                "LANG-11-05",
                file,
                n.line,
                n.column,
                Json::obj([
                    ("required_contract", Json::str(&show(&o.modifiers))),
                    ("violating_effect", Json::str(&word)),
                    ("witness_path", Json::str(&format!("{name}: {} -> {}", show(&o.modifiers), show(&n.modifiers)))),
                ]),
            );
            r.severity = "warning";
            out.push(r);
        }
    }
    out.sort_by_key(|r| (r.line, r.column));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(src: &str) -> BTreeMap<String, ApiFn> {
        exported(&fortis_syntax::parse_module(src).unwrap(), "t.ft")
    }

    #[test]
    fn weakening_is_reported_and_strengthening_is_not() {
        let old = api("export pure func a(x: Int) Int => x\nexport func b(x: Int) Int => x\n");
        let new = api("export func a(x: Int) Int => x\nexport pure func b(x: Int) Int => x\n");
        let r = compare(&old, &new, "t.ft");
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].code.as_str(), r[0].line, r[0].severity), ("E-EFF-040", 1, "warning"));
        assert!(compare(&new, &new, "t.ft").is_empty());
    }

    #[test]
    fn private_functions_are_not_api() {
        assert!(api("pure func hidden(x: Int) Int => x\n").is_empty());
    }
}

/// Command options for warning-only analysis. The default invokes no extra checking.
#[derive(Clone, Debug, Default)]
pub struct WarningOptions {
    pub baseline: Option<String>,
    pub strict: bool,
    pub local: bool,
    pub level_explicit: bool,
    pub enable_explicit: bool,
}
static RUN_OVERRIDE: std::sync::Mutex<Option<WarningOptions>> = std::sync::Mutex::new(None);

/// The flags of this run: a project-linted check made later in the same run (test, run, build) honours them.
pub fn set_run_options(options: &WarningOptions) { *RUN_OVERRIDE.lock().unwrap() = Some(options.clone()); }
pub fn run_options() -> WarningOptions { RUN_OVERRIDE.lock().unwrap().clone().unwrap_or_default() }

impl WarningOptions {
    pub fn with_project(&self, settings: fortis_names::project::LintSettings) -> Self {
        let mut out = self.clone();
        if !self.level_explicit { out.strict = settings.strict; }
        if !self.enable_explicit { out.local = settings.local; }
        out
    }
    pub fn parse(args: &[String]) -> Result<(Self, Vec<String>), String> {
        let mut out = Self::default();
        let mut rest = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if !["--api-baseline", "--lint-level", "--lint"].contains(&arg) {
                rest.push(args[i].clone()); i += 1; continue;
            }
            let value = args.get(i + 1).filter(|v| !v.starts_with("--")).ok_or_else(|| format!("{arg} needs a value"))?;
            match arg {
                "--api-baseline" => out.baseline = Some(value.clone()),
                "--lint-level" => {
                    if !["baseline", "strict"].contains(&value.as_str()) { return Err("--lint-level must be baseline or strict".into()); }
                    out.strict = value == "strict";
                    out.level_explicit = true;
                }
                _ => {
                    if value != "no-local-mutation" { return Err("--lint supports no-local-mutation".into()); }
                    out.local = true;
                    out.enable_explicit = true;
                }
            }
            i += 2;
        }
        Ok((out, rest))
    }
}
