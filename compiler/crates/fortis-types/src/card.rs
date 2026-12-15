//! Summary cards (P15; LR 11.3; X-1411): a declaration's guarantee facts in one version, shown for one declaration.
//!
//! A card is no new analysis. It is the `Item` the guarantee diff reads for the declaration (`diff::module_items`:
//! authority, effects, failures and claims, each with the site that brings it and the checker's reason), rendered,
//! with one difference: the failures are the module-internal inferred set, what `fortis view` shows (X-805), and the
//! openness a caller in another module sees is stated apart, where the diff shows the cross-module set. So a card and
//! a review never disagree about a fact.
//!
//! `package_modules` and `file_module` check a package, or a file in no package, once, as `fortisc check` and `fortisc
//! diff` do, and hand every module's typer and items to a function: `fortisc doc`, `fortisc view --card` and the
//! language server build their cards and resolve documentation references there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fortis_diag::{Json, Record};
use fortis_syntax::view::N;
use fortis_syntax::Parsed;

use crate::diff::{self, Fact, Item};
use crate::types::{FailureSet, Type};
use crate::typer::Typer;

/// One authority on a card: the type, and the parameter or `self.field` that brings it (None when the body uses it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Authority {
    pub name: String,
    pub via: Option<String>,
}

/// A function's failures: the module-internal inferred set (or none when it is not `try`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fails {
    pub can_fail: bool,
    pub identities: Vec<String>,
    pub open: bool,
    pub written: bool,
}

/// A function's cost: the checker's `alloc`, `block` and `suspend`, a written `noalloc`, and the complexity its
/// documentation states (filled in by the documentation reader).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub alloc: bool,
    pub block: bool,
    pub suspend: bool,
    pub noalloc: bool,
    pub stated: Option<String>,
}

/// One fact with its site and reason, for `--explain`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub row: &'static str,
    pub fact: String,
    pub site: diff::Site,
    pub reason: String,
}

/// A summary card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub declaration: String,
    pub kind: String,
    pub site: diff::Site,
    pub head: String,
    pub authority: Vec<Authority>,
    /// (effect, evidence): `io`, `mutate`, `nondet`, `recovers`
    pub effects: Vec<(String, &'static str)>,
    pub claims: Vec<String>,
    pub fails: Option<Fails>,
    /// an error's code and payload
    pub error: Option<(String, Option<String>)>,
    pub cleanup: Option<bool>,
    pub cost: Option<Cost>,
    pub examples: Vec<String>,
    pub implements: Vec<String>,
    pub explain: Vec<Reason>,
}

/// The kinds of declaration a card is made for.
pub const CARD_KINDS: [&str; 9] = ["func", "method", "mixin method", "class", "enum", "error", "interface", "mixin", "type"];

/// The effects a card's effects row shows (11.1); `alloc`, `block` and `suspend` are its cost, `fail` its failures.
const SHOWN_EFFECTS: [&str; 4] = ["io", "mutate", "nondet", "recovers"];

fn quoted(reason: &str) -> Option<&str> {
    let a = reason.find('`')?;
    let rest = &reason[a + 1..];
    let b = rest.find('`')?;
    Some(&rest[..b])
}

/// The parameter a fact's reason names (`the parameter `console: Console``), by its name.
fn parameter_of(reason: &str) -> Option<String> {
    if !reason.starts_with("the parameter ") {
        return None;
    }
    let written = quoted(reason)?;
    let name = written.split(':').next()?.trim();
    let name = name.rsplit(' ').next().unwrap_or(name);
    Some(name.to_string())
}

/// A failure identity as a card shows it: the error's name, or the identity when another of that name is among them.
fn shown_identities(set: &FailureSet) -> Vec<String> {
    let name = |id: &str| id.split('@').next().unwrap_or(id).rsplit('.').next().unwrap_or(id).to_string();
    let ids: Vec<&String> = set.identities.iter().collect();
    let mut out: Vec<String> = ids.iter().map(|id| {
        let n = name(id);
        if ids.iter().filter(|o| name(o) == n).count() > 1 { id.to_string() } else { n }
    }).collect();
    out.sort();
    out
}

/// The module-internal failure set of every function and method of the module `ty` checked, by its label (`function
/// f`, `method T.m`), and whether each is `try`: `fortis view`'s sets (X-805), from one check.
pub fn failure_sets(ty: &Typer<'_>) -> BTreeMap<String, (FailureSet, bool)> {
    let mut out = BTreeMap::new();
    for (_, d) in ty.dc.table.decls.iter().filter(|(_, d)| d.module == ty.module) {
        if let Some(sig) = &d.sig {
            let label = ty.function_label(d);
            out.insert(label.clone(), (ty.callee_summary(Some(d), sig, &label).failures, sig.has_mod("try")));
        }
        for (name, sig) in d.methods.iter() {
            let label = ty.method_label(d, name);
            out.insert(label.clone(), (ty.callee_summary(Some(d), sig, &label).failures, sig.has_mod("try")));
        }
    }
    out
}

/// The card of `item`, a declaration of the module `ty` checked; `module` is how the item's names begin (`orders` in
/// `orders.total`). None for a declaration with no card (a field, a constant, a conversion).
pub fn card(ty: &Typer<'_>, item: &Item, module: &str, sets: &BTreeMap<String, (FailureSet, bool)>) -> Option<Card> {
    if !CARD_KINDS.contains(&item.kind.as_str()) {
        return None;
    }
    let facts = |g: &str| item.facts.get(g).cloned().unwrap_or_default();
    let rest = item.name.strip_prefix(&format!("{module}.")).unwrap_or(&item.name).to_string();
    let (owner, own) = match rest.split_once('.') {
        Some((o, m)) => (Some(o.to_string()), m.to_string()),
        None => (None, rest.clone()),
    };
    let decl = ty.dc.table.decls.iter().map(|(_, d)| d).find(|d| d.module == ty.module && Some(&d.name) == owner.as_ref().or(Some(&own)));
    let mut c = Card {
        declaration: item.name.clone(),
        kind: if item.kind == "mixin method" { "method".into() } else { item.kind.clone() },
        site: item.site.clone(),
        head: item.head.clone().unwrap_or_default(),
        ..Default::default()
    };
    let explain = |c: &mut Card, row: &'static str, f: &Fact| c.explain.push(Reason { row, fact: f.text.clone(), site: f.site.clone(), reason: f.reason.clone() });
    let function = matches!(item.kind.as_str(), "func" | "method" | "mixin method");
    for f in facts("authority") {
        let mut via = parameter_of(&f.reason);
        if via.is_none() && function {
            // an authority a method's body uses through a field of `self`: the field whose type carries it
            via = decl.and_then(|d| d.fields.iter().find_map(|(name, (t, _, _))| {
                let mut found = Vec::new();
                crate::architecture::authority_types(&ty.dc, t, &mut BTreeSet::new(), &mut found);
                let direct = matches!(Typer::unshared(t), Type::Named(n) if n.name == f.text);
                (direct || found.iter().any(|n| n.name == f.text)).then(|| format!("self.{name}"))
            })).filter(|_| item.instance);
        }
        if !function && f.reason.starts_with("the field ") {
            via = quoted(&f.reason).and_then(|w| w.split(':').next()).map(|n| n.trim().to_string());
        }
        explain(&mut c, "authority", &f);
        c.authority.push(Authority { name: shown_generated(&f.text), via });
    }
    if function {
        let effects = facts("effects");
        let trusted = item.expanded.contains("trusted");
        for f in effects.iter().filter(|f| SHOWN_EFFECTS.contains(&f.text.as_str())) {
            c.effects.push((f.text.clone(), if trusted { "trusted" } else { "proved" }));
            explain(&mut c, "effects", f);
        }
        let has = |e: &str| effects.iter().any(|f| f.text == e);
        for f in effects.iter().filter(|f| matches!(f.text.as_str(), "alloc" | "block" | "suspend")) {
            explain(&mut c, "cost", f);
        }
        c.claims = facts("claims").into_iter().map(|f| f.text).collect();
        let label = match &owner {
            Some(o) => format!("method {o}.{own}"),
            None => format!("function {own}"),
        };
        let written = facts("failures").iter().any(|f| f.reason.starts_with("the head declares"));
        let can_fail = item.expanded.contains("try");
        let (set, _) = sets.get(&label).cloned().unwrap_or((FailureSet::default(), can_fail));
        for f in facts("failures").iter().filter(|f| f.text != "...") {
            explain(&mut c, "fails", f);
        }
        c.fails = Some(if can_fail {
            Fails { can_fail, identities: shown_identities(&set), open: set.open, written }
        } else {
            Fails { can_fail, identities: vec![], open: false, written }
        });
        c.cost = Some(Cost { alloc: has("alloc"), block: has("block"), suspend: has("suspend"), noalloc: item.expanded.contains("noalloc"), stated: None });
    } else if let Some(d) = decl {
        if d.kind == "error" {
            let payload: Vec<String> = d.payload.keys().zip(d.payload.values()).map(|(k, t)| format!("{k}: {}", t.show())).collect();
            c.error = Some((d.code.clone(), (!payload.is_empty()).then(|| payload.join(", "))));
        }
        if matches!(d.kind.as_str(), "class" | "enum") {
            let field_cleanup = d.fields.values().any(|(t, _, _)| ty.decl_of(t).is_some_and(|f| f.has_cleanup));
            c.cleanup = Some(d.has_cleanup || field_cleanup);
        }
    }
    Some(c)
}

/// A generated connection type of the data kit (`FortisDataStoredOrderConnectionType`) as a card shows it: the
/// model's connection, `Db or Tx` (the design's R2).
fn shown_generated(name: &str) -> String {
    if name.starts_with("FortisData") && name.ends_with("ConnectionType") { "Db or Tx".into() } else { name.to_string() }
}

impl Card {
    /// The card as JSON: the `card` record (reference/schemas/doc.schema.json) when `record`, else the object a
    /// `doc-entry` holds (no `kind`). `explain` adds each fact's site and reason.
    pub fn json(&self, record: bool, explain: bool) -> Json {
        let s = |x: &str| Json::str(x);
        let mut pairs: Vec<(&str, Json)> = vec![
            ("declaration", s(&self.declaration)), ("declaration_kind", s(&self.kind)), ("file", s(&self.site.file)),
            ("line", Json::Int(self.site.line as i64)), ("column", Json::Int(self.site.column as i64)), ("head", s(&self.head)),
            ("authority", Json::Arr(self.authority.iter().map(|a| Json::obj([("name", s(&a.name)), ("via", a.via.as_deref().map_or(Json::Null, s)), ("evidence", s("proved"))])).collect())),
            ("effects", Json::Arr(self.effects.iter().map(|(e, ev)| Json::obj([("name", s(e)), ("evidence", s(*ev))])).collect())),
            ("claims", Json::strs(self.claims.clone())),
            ("fails", self.fails.as_ref().map_or(Json::Null, |f| Json::obj([
                ("can_fail", Json::Bool(f.can_fail)), ("identities", Json::strs(f.identities.clone())), ("open", Json::Bool(f.open)),
                ("written", Json::Bool(f.written)), ("callers_see_open", Json::Bool(f.can_fail && !f.written)), ("evidence", s(if f.written { "written" } else { "proved" })),
            ]))),
            ("error", self.error.as_ref().map_or(Json::Null, |(code, payload)| Json::obj([("code", s(code)), ("payload", payload.as_deref().map_or(Json::Null, s))]))),
            ("cleanup", self.cleanup.map_or(Json::Null, Json::Bool)),
            ("cost", self.cost.as_ref().map_or(Json::Null, |c| Json::obj([
                ("alloc", Json::Bool(c.alloc)), ("block", Json::Bool(c.block)), ("suspend", Json::Bool(c.suspend)),
                ("noalloc", Json::Bool(c.noalloc)), ("stated", c.stated.as_deref().map_or(Json::Null, s)),
            ]))),
            ("examples", Json::strs(self.examples.clone())),
            ("implements", Json::strs(self.implements.clone())),
        ];
        if record {
            pairs.insert(0, ("kind", s("card")));
        }
        if explain {
            pairs.push(("explain", Json::Arr(self.explain.iter().map(|r| Json::obj([
                ("row", s(r.row)), ("fact", s(&r.fact)), ("file", s(&r.site.file)), ("line", Json::Int(r.site.line as i64)),
                ("column", Json::Int(r.site.column as i64)), ("reason", s(&r.reason)),
            ])).collect())));
        }
        Json::obj(pairs)
    }

    /// The card's rows, in order: (row, value, where it comes from, the explanation row it lists). A row with
    /// nothing to say says `none`, so an absent fact never looks like a missing one.
    pub fn rows(&self) -> Vec<(&'static str, String, &'static str, &'static str)> {
        let mut out = Vec::new();
        let none = |v: Vec<String>| if v.is_empty() { "none".to_string() } else { v.join(", ") };
        out.push(("authority", none(self.authority.iter().map(|a| match &a.via { Some(v) => format!("{} ({v})", a.name), None => a.name.clone() }).collect()), "proved", "authority"));
        if self.fails.is_some() {
            let mut effects: Vec<String> = self.claims.iter().filter(|c| c.as_str() == "pure" || c.as_str() == "noalloc" || c.starts_with(|ch: char| ch.is_uppercase())).cloned().collect();
            effects.extend(self.effects.iter().map(|(e, _)| e.clone()));
            let evidence = if self.effects.iter().any(|(_, ev)| *ev == "trusted") { "trusted" } else { "proved" };
            out.push(("effects", none(effects), evidence, "effects"));
        }
        if let Some(f) = &self.fails {
            let value = if !f.can_fail {
                "none".to_string()
            } else {
                let mut v = f.identities.join(", ");
                if f.open { v = if v.is_empty() { "open".into() } else { format!("{v}, and others (open)") }; }
                if v.is_empty() { v = "nothing the body lets escape".into(); }
                if !f.written && !f.open { v.push_str("; callers in other modules see it open"); }
                v
            };
            out.push(("fails", value, if f.written { "written" } else { "proved" }, "fails"));
        }
        if let Some((code, payload)) = &self.error {
            out.push(("error", match payload { Some(p) => format!("code {code}; payload {p}"), None => format!("code {code}") }, "written", ""));
        }
        if let Some(c) = self.cleanup {
            out.push(("cleanup", if c { "destroying a value runs a cleanup".into() } else { "none".into() }, "proved", ""));
        }
        if let Some(c) = &self.cost {
            let mut parts = Vec::new();
            if c.alloc { parts.push("allocates".to_string()); }
            if c.block { parts.push("blocks the thread".to_string()); }
            if c.suspend { parts.push("suspends".to_string()); }
            if c.noalloc { parts.push("noalloc".to_string()); }
            let proved = if parts.is_empty() { "none".to_string() } else { parts.join("; ") };
            let value = match &c.stated { Some(s) => format!("{proved}; {s}, stated"), None => proved };
            out.push(("cost", value, if c.stated.is_some() { "proved; stated" } else { "proved" }, "cost"));
        }
        if !self.examples.is_empty() {
            out.push(("examples", self.examples.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", "), "checked", ""));
        }
        if !self.implements.is_empty() {
            out.push(("implements", self.implements.join(", "), "linked", ""));
        }
        out
    }

    /// The text `fortis view --card` prints: the declaration's place, head and name, then a row per fact with where it
    /// comes from. `explain` adds each fact's site and reason under its row.
    pub fn text(&self, explain: bool) -> String {
        let mut out = format!("{}:{}:{}: {}  {}\n", self.site.file, self.site.line, self.site.column, self.head, self.declaration);
        for (name, value, evidence, key) in self.rows() {
            out.push_str(&format!("  {name:<10} {value:<64} {evidence}\n"));
            if explain && !key.is_empty() {
                for r in self.explain.iter().filter(|r| r.row == key) {
                    out.push_str(&format!("    {}:{}:{}: {}: {}\n", r.site.file, r.site.line, r.site.column, r.fact, r.reason));
                }
            }
        }
        out
    }

    /// The rows as a Markdown list, for the language server's hover: each fact, then where it comes from.
    pub fn markdown(&self) -> String {
        self.rows().into_iter().map(|(name, value, evidence, _)| format!("- **{name}** {value} *({evidence})*\n")).collect()
    }
}

/// What a check hands to `package_modules`' and `file_module`'s function for one module.
pub struct ModuleFacts<'s> {
    /// the module as the diff names it (`orders`), and its key in the checker (`shop.orders`)
    pub module: &'s str,
    pub key: &'s str,
    /// its file as shown, and its text
    pub file: &'s str,
    pub src: &'s str,
    /// its declarations' guarantee facts (`diff::module_items`)
    pub items: Vec<Item>,
}

/// A package's facts as one check gives them: its root package's identity, name and modules, and what `f` made of
/// each module of it (test modules aside), by the module's path.
pub struct Checked<R> {
    pub name: String,
    pub modules: BTreeMap<String, R>,
}

/// The package at `dir` checked once, as `fortisc check` checks it; `f` runs over every module of its root package (test
/// modules aside) with that module's typer, its tree and its facts. `show` gives a module's file as shown, and
/// `overlay` an editor's text for one module's file. Err holds the records of a package that does not check (none
/// when the overlay does not parse).
pub fn package_modules<R>(dir: &Path, show: &dyn Fn(&Path) -> String, overlay: Option<(&Path, &str)>, mut f: impl FnMut(&Typer<'_>, N<'_>, ModuleFacts<'_>) -> R) -> Result<Checked<R>, Vec<Record>> {
    let search = &fortis_names::project::search_dir(&dir);
    let mut ps = fortis_names::resolve::PackageSet::load(dir, search)
        .map_err(|e| vec![fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&dir.join("project.yaml")))])?;
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    // an editor's text in place of one module's file, as `check::check_unit_with` reads a package's module
    if let Some((file, text)) = overlay {
        let again = std::sync::Arc::new(fortis_syntax::parse_module(text).map_err(|_| Vec::new())?);
        let target = canonical(file);
        for (_, pkg) in ps.packages.iter_mut() {
            for m in pkg.modules.values_mut() {
                if canonical(&m.file) == target {
                    m.parsed = Some(again.clone());
                    m.error = None;
                }
            }
        }
    }
    let resolved = ps.run();
    if resolved.iter().any(|r| r.severity == "error") {
        return Err(resolved.into_iter().filter(|r| r.severity == "error").collect());
    }
    let root_id = ps.root().identity();
    let layers = diff::layers(&ps);
    let root = ps.root();
    let name = root.name.clone();
    let mut files: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (path, m) in &root.modules {
        let text = match overlay {
            Some((file, text)) if canonical(file) == canonical(&m.file) => text.to_string(),
            _ => std::fs::read_to_string(&m.file).unwrap_or_default(),
        };
        files.insert(format!("{}.{path}", root.name), (show(&canonical(&m.file)), text));
    }
    let exports: BTreeSet<String> = root.exports.iter().cloned().collect();
    let (records, built) = crate::check::check_package_set_typed(&ps, |ty, tree, key, package| {
        if package.identity() != root_id { return None; }
        let path = key.strip_prefix(&format!("{}.", package.name)).unwrap_or(key).to_string();
        if package.modules.get(&path).is_none() || package.is_test_path(&path) { return None; }
        let (file, src) = files.get(key)?;
        let items = diff::module_items(ty, tree, src, &path, file, layers.as_ref(), Some(&files), Some(&exports));
        let items = diff::unversioned(diff::State::new(items), &root_id, &name).items.into_values().collect();
        Some((path.clone(), f(ty, tree, ModuleFacts { module: &path, key, file, src, items })))
    });
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Checked { name, modules: built.into_iter().filter_map(|(_, r)| r).collect() })
}

/// A file in no package, checked once as `fortisc check` checks it (`unit`), its one module named `module` and its
/// file shown as `shown`; `f` as for `package_modules`. Err holds the records of a file that does not check.
pub fn file_module<R>(parsed: &Parsed, src: &str, unit: crate::check::Unit, module: &str, shown: &str, f: impl FnOnce(&Typer<'_>, N<'_>, ModuleFacts<'_>) -> R) -> Result<R, Vec<Record>> {
    let tree = N::new(&parsed.root, &parsed.toks);
    let (records, value) = crate::check::check_unit_with(parsed, src, unit, |ty| {
        let items = diff::module_items(ty, tree, src, module, shown, None, None, None);
        f(ty, tree, ModuleFacts { module, key: &ty.module.clone(), file: shown, src, items })
    });
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    match value {
        Some(v) if errors.is_empty() => Ok(v),
        _ => Err(errors),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(src: &str) -> BTreeMap<String, Card> {
        let parsed = fortis_syntax::parse_module(src).unwrap();
        file_module(&parsed, src, crate::check::Unit::Alone("t.ft"), "t", "t.ft", |ty, _, facts| {
            let sets = failure_sets(ty);
            facts.items.iter().filter_map(|i| card(ty, i, "t", &sets)).map(|c| (c.declaration.clone(), c)).collect()
        }).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn a_function_card_has_its_authority_effects_failures_and_cost() {
        let src = "import fortis.host { Console }\n\nerror Empty {\n  code: \"t.empty\"\n}\n\nexport try func first(console: Console, xs: List[Int]) Int {\n  console.print(\"looking\")\n  if xs.count() == 0 {\n    fail Empty()\n  }\n  return xs.at(0) or fail\n}\n\nexport pure func same(x: Int) Int => x\n";
        let cs = cards(src);
        let first = &cs["t.first"];
        assert_eq!(first.authority, vec![Authority { name: "Console".into(), via: Some("console".into()) }]);
        assert!(first.effects.iter().any(|(e, _)| e == "io"), "{first:?}");
        let fails = first.fails.as_ref().unwrap();
        assert!(fails.can_fail && fails.identities == vec!["CollectionIndex".to_string(), "Empty".to_string()] && !fails.open && !fails.written, "{fails:?}");
        assert_eq!(cs["t.Empty"].error, Some(("t.empty".into(), None)));
        let twice = &cs["t.same"];
        assert_eq!(twice.claims, vec!["pure".to_string()]);
        assert!(!twice.fails.as_ref().unwrap().can_fail);
        assert!(twice.text(false).contains("fails      none"), "{}", twice.text(false));
    }

    #[test]
    fn a_type_card_has_its_authority_and_cleanup() {
        let src = "import fortis.host { Console }\n\nexport class Out {\n  console: Console\n}\n\nexport class Plain {\n  n: Int\n}\n";
        let cs = cards(src);
        assert_eq!(cs["t.Out"].authority, vec![Authority { name: "Console".into(), via: Some("console".into()) }]);
        assert_eq!(cs["t.Plain"].cleanup, Some(false));
        assert!(cs["t.Plain"].fails.is_none() && cs["t.Plain"].cost.is_none());
    }
}
