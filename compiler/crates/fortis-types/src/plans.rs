//! Plan compatibility (Language Reference 11.4; PROG-VM-04; LANG-11-03): a build-time step, separate from type
//! checking, whose records name the policy site.
//!
//! The current native observation plan builds a heap-backed completion frame for
//! every core `@observe`, including empty and all-trivial schemas. It conflicts
//! with `noalloc` at that policy site (E-EFF-030). `check` remains plan-independent;
//! `build`, `vm`, `native` and `test` check this before producing or running code.

use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};
use fortis_syntax::Parsed;

use crate::typer::Typer;

/// The plan-compatibility records of one typed module context: the module's declarations as its context loaded
/// them, so a package module sees the packages visible to it and an imported type (a sibling's alias of `Int`)
/// resolves exactly as the checker resolves it.
pub fn plan_records(ty: &Typer) -> Vec<Record> {
    let mut out = Vec::new();
    for (label, sig, (line, col), schema) in observations(ty) {
        if !ty.expanded_mods(sig).contains("noalloc") { continue; }
        // The actual native completion plan uses Vec/String even for
        // an empty frame. Field triviality cannot prove this noalloc.
        out.push(Record::new(
            "E-EFF-030",
            format!("`{label}` is declared `noalloc`, but its observation frame ({schema}) uses allocating storage in the native plan: the plan conflicts with the claim at this policy site; remove the observation policy, or drop `noalloc`"),
            "LANG-11-03", &ty.dc.file, line, col,
            Json::obj([("required_contract", Json::str("noalloc")), ("violating_effect", Json::str("alloc")), ("witness_path", Json::str(&format!("@observe({schema}) -> native observation frame")))]),
        ));
    }
    out
}

/// (label, signature, the `@` token's line and column, schema) of every core `@observe(Schema)` application in the
/// module, whatever the function claims: the plan check rejects the `noalloc` ones, and the effect report never
/// proposes `noalloc` for any of them (R30, D-964). checker/plans.py `observations` lists the same.
pub fn observations<'t, 'a>(ty: &'t Typer<'a>) -> Vec<(String, &'t crate::decls::Sig<'a>, (usize, usize), String)> {
    let mut out = Vec::new();
    // `@observe` is the prelude's aspect only where this module's table resolves the name to it: an aspect the
    // module declares or imports under that name attaches no core observation, and the IR builder records none
    // for it (fortis-mir `core_aspect`), so it has no plan to conflict with (11.8; D-314)
    if !ty.dc.table.get("observe").map_or(true, |d| d.module == "fortis.prelude") {
        return out;
    }
    for (_, d) in ty.dc.table.decls.iter() {
        if d.module != ty.dc.module_name { continue; }
        let mut applications = Vec::new();
        if d.kind == "func" {
            if let Some(sig) = d.sig.as_ref() { applications.push((d.name.clone(), sig, d.aspects.clone())); }
        }
        if let Some(node) = d.node {
            for member in node.kids().into_iter().filter_map(|c| c.node()) {
                if !matches!(member.name(), "classMember" | "enumMember" | "mixinMember") { continue; }
                let Some(head) = member.find("methodHead") else { continue };
                if let Some(sig) = d.methods.values().find(|sig| sig.node.is_some_and(|n| n.id() == head.id())) {
                    applications.push((format!("{}.{}", d.name, sig.name), sig, member.child_nodes("aspectUse")));
                }
            }
        }
        for (label, sig, aspects) in applications {
            for a in aspects {
                let ts = a.direct_tokens();
                if ts.get(1).map(|t| t.text.as_str()) != Some("observe") { continue; }
                let schema = a.find("argList").and_then(|al| al.tokens().into_iter().find(|t| t.text.starts_with(|c: char| c.is_uppercase()))).map(|t| t.text.clone());
                let Some(schema) = schema else { continue };
                if !ty.dc.table.get(&schema).is_some_and(|sd| sd.kind == "observation") { continue; }
                out.push((label.clone(), sig, (ts[0].line, ts[0].col), schema));
            }
        }
    }
    out
}

/// The plan-compatibility records of one module in its own context (no package visible to it).
pub fn check(parsed: &Parsed, file: &str) -> Vec<Record> {
    let (_, out) = crate::check::check_parsed_with(parsed, file, |ty| plan_records(ty));
    out
}

/// The plan-compatibility records of a file or of every module of a package directory.
pub fn check_path(p: &std::path::Path) -> Vec<Record> {
    if p.is_dir() {
        // each module of the package sees exactly the packages visible to it, as `check` gives them: a standalone
        // module's context cannot see a sibling's types (an alias of `Int`) and would wrongly hold its fields
        // allocating. All loaded packages use the application's plan. A package
        // that does not load falls to the per-file walk below (its manifest's records belong to `check`).
        let search = &fortis_names::project::search_dir(&p);
        if let Ok(ps) = fortis_names::resolve::PackageSet::load(p, search) {
            // Every dependency is lowered under this application's plan too.
            let (_, planned) = crate::check::check_package_set_typed(&ps, |ty, _, _, _| plan_records(ty));
            return planned.into_iter().flat_map(|(_, r)| r).collect();
        }
    }
    let mut files = Vec::new();
    if p.is_dir() {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(d) {
                let mut es: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                es.sort();
                for e in es {
                    if e.is_dir() {
                        walk(&e, out);
                    } else if e.extension().map_or(false, |x| x == "ft") {
                        out.push(e);
                    }
                }
            }
        }
        walk(&p.join("src"), &mut files);
    } else {
        files.push(p.to_path_buf());
    }
    let mut out = Vec::new();
    for f in files {
        let src = fortis_di::source(std::path::Path::new(&f)).unwrap_or_default();
        if let Ok(parsed) = fortis_syntax::parse_module(&src) {
            out.extend(check(&parsed, &shown(&f)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str) -> Vec<String> {
        let parsed = fortis_syntax::parse_module(src).expect("parse");
        check(&parsed, "t.ft").into_iter().map(|r| r.code).collect()
    }

    /// The plan step judges the core `@observe` only, resolved by identity (D-314): a module's own aspect named
    /// `observe` attaches no core observation, so a `noalloc` function carrying it has no plan conflict.
    #[test]
    fn user_aspect_named_observe_has_no_plan() {
        let own = include_str!("../../../../conformance/aspects/user_observe_plan.ft");
        assert!(codes(own).is_empty(), "{:?}", codes(own));
        let core = include_str!("../../../../conformance/programs/eff_noalloc_observe.ft");
        assert_eq!(codes(core), vec!["E-EFF-030".to_string()]);
    }
}
