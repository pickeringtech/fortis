//! The guarantee diff (v0.9 R3; PROG-PRD-03; DEL-51): `fortis diff OLD NEW` matches declarations by qualified name
//! across two checked states and writes one `guarantee` record per change, then a `diff-summary` record, in the
//! shape of reference/schemas/review.schema.json (X-1195; the readings are X-1200 to X-1203).
//!
//! The diff is one function over two checked states (R4): a `State` holds each declaration's guarantee facts, read
//! from the typer after its final pass (`module_items`), and `compare` judges two states. `file_state` and
//! `package_state` build a state the way `fortisc check` checks a file or a package directory; the daemon can build
//! one from its own typers with `module_items`, so the records of the batch tool and the daemon come from the same
//! code.
//!
//! **Declarations.** A function is `module.f`; a member of a type (a method, one a mixin contributes included, a field,
//! an associated constant, a conversion, the cleanup, an interface member or an `implement` block's member) is
//! `module.Type.m`; a type, an error, a contract, a constant and the other declarations are `module.Name`; and in a
//! package that declares an architecture, each module is a declaration of its own (`module`) for its layer. In a
//! package a module is its path, whether two package directories or two of its files are compared: a file that is a
//! module of a package is read from its package's state, so a file comparison and a package comparison give the same
//! records for it (X-1292). The module of a file in no package is the new file's name without `.ft`, on both sides
//! (two versions of one module). Tests are not declarations. A rename is a removal and an addition.
//!
//! **The groups**, in the order records are written:
//! 1. `authority`: the authorities a function's parameters take, directly or carried by their types as the checker
//!    counts them (`architecture::authority_types`, D-1745), and those its body uses (11.6); and the authorities a
//!    type reaches through its fields and variants;
//! 2. `effects`: a function's inferred effect set (11.1), `alloc` included;
//! 3. `failures`: the failure identities a function declares (`fails`), else those its body lets escape and `...`,
//!    since a caller in another module sees no written bound as open (8.4, X-805);
//! 4. `architecture`: a module's layer, an interface that is a port and a class that is an adapter (4.7);
//! 5. `claims`: the contracts and modifiers a head writes (11.2, 11.5);
//! 6. `coercions`: each coerced parameter with the coercion it names (8.5; D-3002), compared by the coercion's
//!    declaration, so one added, removed or named anew is a change of what the function computes from the same
//!    argument; the accepted type it gives the parameter is the head's, and a change to it is an `api` change;
//! 7. `refinements`: the range of each parameter, result and field, and of each type nested in one (a type argument,
//!    a tuple element, a record field, a function type's parameter or result; D-1925), one record per position;
//! 8. `visibility`: `export` written or not (4.4);
//! 9. `api`: a declaration added or removed, or its head changed (modifiers, failure clause, coercions and every
//!    refinement of a function's or a field's types are left to their own groups; a parameter's or a field's default
//!    is part of the head).
//!
//! **Places.** A record places a declaration at its name, where `fortis view` places it (D-1929); a method a mixin
//! contributes is placed in the mixin, in the mixin's file.
//!
//! **Identities.** An authority, a failure, a named contract and an adapter's port are compared by nominal identity
//! (`Name@package/module`), so two of one name in two modules are two; a record shows the name alone, unless another
//! of that name is among the declaration's facts in either version, when it shows the identity (D-1750, D-1924). Every
//! head, a function's, a field's, a type's, an error's, an alias's, a constant's (with its type) and any other
//! declaration's, is compared with every name of a package type in it qualified by its identity; it shows the names as
//! written, unless the two heads would then read the same, when each shows its module (`shop.a.Unit`; D-1751,
//! D-1923). The two versions are two versions of one package, so its own version is no part of an identity
//! (`Unit@shop/shop.a`), while a dependency's is (`unversioned`, D-1923).
//!
//! **Compatibility** (`judge`; LR 4.4, X-1291). A change no user can see is `none`: one to a declaration exported in
//! neither version that is not a member added to a type its users could already name, and any architecture change
//! (4.7 constrains the package's own modules). A change that brings a declaration into the API is `compatible`, and
//! one that takes it out is `breaking`. Any other change is `compatible` only when it is on LR 4.4's list of changes
//! that no use of the old version can observe, and `breaking` otherwise; `judge` and the callers that say whether
//! a change is on the list are the one place the rule lives.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fortis_diag::{Json, Record};
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;
use fortis_syntax::Parsed;

use crate::decls::{DeclRef, Sig};
use crate::effects::{Summary, EFFECTS};
use crate::facts::ORDER;
use crate::typer::Typer;
use crate::types::{Int, Type};

/// The groups, in the order the records are written (R3).
pub const GROUPS: [&str; 9] = ["authority", "effects", "failures", "architecture", "claims", "coercions", "refinements", "visibility", "api"];
/// The groups whose facts are a set of texts.
const SETS: [&str; 6] = ["authority", "effects", "failures", "architecture", "claims", "coercions"];
/// The claims a head may gain without breaking any use of it (LR 4.4's list, X-1291): a caller, a bound or a contract
/// may rely on a written `pure` or `noalloc` (11.2), and a function type takes a stronger callable (8.4).
const CLAIMS: [&str; 2] = ["pure", "noalloc"];

/// A place in one version: the file as the command shows it, and a 1-based line and column.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub file: String,
    pub line: usize,
    pub column: usize,
}

impl Site {
    fn json(&self) -> Json {
        Json::obj([("file", Json::str(&self.file)), ("line", Json::Int(self.line as i64)), ("column", Json::Int(self.column as i64))])
    }
}

/// One fact of a group, with the site that brings it and the checker's phrase for that site (`--explain`). `key` is
/// what the comparison reads (an authority's or a failure's nominal identity; else the text), `text` what a record
/// shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub key: String,
    pub text: String,
    pub site: Site,
    pub reason: String,
}

/// Which way a refined position faces (R3's variance).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Param,
    Result,
    Field,
}

/// A position that can carry a refinement: a parameter, the result or a field, with the outer refinement of its
/// type (`kind` empty when it has none; a missing bound is unbounded).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub name: String,
    pub role: Role,
    pub base: String,
    pub kind: String,
    pub lo: Option<Int>,
    pub hi: Option<Int>,
    pub text: String,
    pub site: Site,
    /// nested in the position's type (a type argument, a tuple element, a record field, a function type's parameter
    /// or result): any change to one is breaking for an exported declaration (D-1925)
    pub nested: bool,
}

/// A declaration's guarantee facts in one version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub kind: String,
    pub site: Site,
    pub exported: bool,
    /// a member's type (`module.Type`) and that type's kind and export; empty for a module's own declaration
    pub owner: String,
    pub owner_kind: String,
    pub owner_exported: bool,
    /// a method with a receiver, which no caller can take as a value (8.4): only its calls use it
    pub instance: bool,
    /// the set-valued groups (`SETS`), each in its own order
    pub facts: BTreeMap<&'static str, Vec<Fact>>,
    pub positions: Vec<Position>,
    /// the head the `api` group shows, with the names as written
    pub head: Option<String>,
    /// the head with every named type qualified by its identity, which the `api` group compares, and with each
    /// package type's module shown, which it shows when the two `head`s read the same (D-1751)
    pub head_key: Option<String>,
    pub head_labelled: Option<String>,
    /// `head_key` without the defaults of its parameters or field, and each default by name (key text): a default
    /// given where there was none is compatible, any other change to one is breaking (X-1291)
    pub core_key: Option<String>,
    pub defaults: BTreeMap<String, String>,
    /// the head's modifiers with each named contract expanded, and the contracts it names
    pub expanded: BTreeSet<String>,
    pub contracts: BTreeSet<String>,
}

impl Item {
    /// A member of an interface, which a user's class implements: every change to it is breaking.
    fn implemented_by_users(&self) -> bool {
        self.owner_kind == "interface"
    }
}

/// A checked state: every declaration, by qualified name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub items: BTreeMap<String, Item>,
}

impl State {
    pub fn new(items: impl IntoIterator<Item = Item>) -> State {
        State { items: items.into_iter().map(|i| (i.name.clone(), i)).collect() }
    }
}

/// One change: a `guarantee` record before rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub group: &'static str,
    pub change: &'static str,
    pub declaration: String,
    pub site: Site,
    pub old: Option<Site>,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub exported: bool,
    pub compatibility: &'static str,
    pub explain: Vec<(Site, String)>,
}

impl Change {
    /// The `guarantee` record; `explain` adds the checker's reasons.
    pub fn json(&self, explain: bool) -> Json {
        let list = |v: &[String]| Json::Arr(v.iter().map(|s| Json::str(s)).collect());
        let mut pairs = vec![
            ("kind", Json::str("guarantee")), ("group", Json::str(self.group)), ("change", Json::str(self.change)),
            ("declaration", Json::str(&self.declaration)), ("file", Json::str(&self.site.file)),
            ("line", Json::Int(self.site.line as i64)), ("column", Json::Int(self.site.column as i64)),
            ("before", list(&self.before)), ("after", list(&self.after)), ("exported", Json::Bool(self.exported)),
            ("compatibility", Json::str(self.compatibility)),
        ];
        if let Some(old) = &self.old {
            pairs.push(("old", old.json()));
        }
        if explain {
            let reasons = self.explain.iter().map(|(s, r)| {
                Json::obj([("file", Json::str(&s.file)), ("line", Json::Int(s.line as i64)), ("column", Json::Int(s.column as i64)), ("reason", Json::str(r))])
            });
            pairs.push(("explain", Json::Arr(reasons.collect())));
        }
        Json::obj(pairs)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Comparing two states

/// The changes from `old` to `new`, in group order, then by place and name.
pub fn compare(old: &State, new: &State) -> Vec<Change> {
    let names: BTreeSet<&String> = old.items.keys().chain(new.items.keys()).collect();
    let mut out = Vec::new();
    for name in names {
        let (o, n) = (old.items.get(name), new.items.get(name));
        // a member's type that users could already name in the old version: a member added to it may meet a name
        // of theirs (an `implement` block's method, E-TYP-070; a destructure, E-TYP-050)
        let named_before = n.filter(|n| !n.owner.is_empty()).and_then(|n| old.items.get(&n.owner)).is_some_and(|t| t.exported);
        compare_item(o, n, named_before, &mut out);
    }
    let rank = |g: &str| GROUPS.iter().position(|x| *x == g).unwrap_or(GROUPS.len());
    out.sort_by(|a, b| (rank(a.group), &a.site, &a.declaration, a.before.clone()).cmp(&(rank(b.group), &b.site, &b.declaration, b.before.clone())));
    out
}

/// `added` when the facts only grew, `removed` when they only shrank, `changed` otherwise.
pub fn set_change(before: &[String], after: &[String]) -> &'static str {
    let b: BTreeSet<&String> = before.iter().collect();
    let a: BTreeSet<&String> = after.iter().collect();
    if b.is_subset(&a) {
        "added"
    } else if a.is_subset(&b) {
        "removed"
    } else {
        "changed"
    }
}

/// The compatibility of one change (LR 4.4, X-1291). `listed` says whether the change is on LR 4.4's list of changes
/// no use of the old version can observe, as the caller judged it for its group; `member_added` whether it
/// adds a member to a type users could already name.
pub fn judge(group: &str, old_exported: Option<bool>, new_exported: Option<bool>, listed: bool, member_added: bool) -> &'static str {
    let (was, is) = (old_exported.unwrap_or(false), new_exported.unwrap_or(false));
    if group == "architecture" {
        return "none";
    }
    if member_added {
        // whatever its visibility: its name may already be a user's (E-TYP-070), or the type's destructure and
        // constructor now need it (E-TYP-050)
        return "breaking";
    }
    if !was && !is {
        return "none";
    }
    if !was {
        // the declaration enters the API: a new top-level one, or one made exported. A new member of a type users
        // already named is `member_added`, above.
        return "compatible";
    }
    if !is || !listed {
        return "breaking";
    }
    "compatible"
}

/// Whether a claims change only adds `pure` or `noalloc` (LR 4.4's list): no modifier lost, no other gained (`try`,
/// `async` and `recovers` change the call's type: `or fail`, `await`; 11.2), and no named contract removed. A
/// modifier gained, written or through a named contract, is on the list only for an instance method: a named or an
/// associated function is a value whose type carries it, so `let mut f = plain` then refuses `f = move g` for a `g`
/// without it (`E-TYP-040`; X-1307, D-2020).
pub fn claims_only_gained(old: &Item, new: &Item) -> bool {
    old.expanded.is_subset(&new.expanded)
        && new.expanded.difference(&old.expanded).all(|m| CLAIMS.contains(&m.as_str()))
        && (new.instance || old.expanded == new.expanded)
        && old.contracts.is_subset(&new.contracts)
}

/// Whether a changed head only gives defaults where there were none (LR 4.4's list): its head without defaults is
/// the same, and every old default is kept. A declaration with no such head (a type's) is never on the list.
pub fn only_defaults_given(old: &Item, new: &Item) -> bool {
    old.core_key.is_some()
        && old.core_key == new.core_key
        && new.defaults.len() > old.defaults.len()
        && old.defaults.iter().all(|(k, v)| new.defaults.get(k) == Some(v))
}

/// Whether a newtype's changed head only gains `derive Arithmetic` (LR 4.4's list; 6.9, X-1404): the derivation adds
/// operators and takes nothing a use of the old version had. Removing it is breaking.
pub fn only_arithmetic_gained(old: &Item, new: &Item) -> bool {
    old.kind == "type" && new.kind == "type" && matches!((&old.head_key, &new.head_key), (Some(o), Some(n)) if n.strip_suffix(" derive Arithmetic") == Some(o.as_str()))
}

fn keys(facts: &[Fact]) -> Vec<String> {
    facts.iter().map(|f| f.key.clone()).collect()
}

fn compare_item(old: Option<&Item>, new: Option<&Item>, named_before: bool, out: &mut Vec<Change>) {
    let Some(here) = new.or(old) else { return };
    let (old_exported, new_exported) = (old.map(|i| i.exported), new.map(|i| i.exported));
    let name = here.name.clone();
    let users_implement = here.implemented_by_users();
    let make = |group: &'static str, change: &'static str, before: Vec<String>, after: Vec<String>, listed: bool, member_added: bool, explain: Vec<(Site, String)>| Change {
        group, change, declaration: name.clone(), site: here.site.clone(), old: old.map(|o| o.site.clone()),
        before, after, exported: here.exported, compatibility: judge(group, old_exported, new_exported, listed, member_added), explain,
    };
    let empty = Vec::new();
    for group in SETS {
        let before = old.and_then(|i| i.facts.get(group)).unwrap_or(&empty);
        let after = new.and_then(|i| i.facts.get(group)).unwrap_or(&empty);
        let (bk, ak) = (keys(before), keys(after));
        if bk.iter().collect::<BTreeSet<_>>() == ak.iter().collect::<BTreeSet<_>>() {
            continue;
        }
        let change = set_change(&bk, &ak);
        // a fact shows its text, unless another fact of the group in either version has that text (D-1750)
        let shown = |f: &Fact| if before.iter().chain(after.iter()).any(|g| g.text == f.text && g.key != f.key) { f.key.clone() } else { f.text.clone() };
        let (b, a): (Vec<String>, Vec<String>) = (before.iter().map(shown).collect(), after.iter().map(shown).collect());
        let mut explain = Vec::new();
        for f in after.iter().filter(|f| !bk.contains(&f.key)) {
            explain.push(match (group, new) {
                ("claims", Some(n)) => (n.site.clone(), format!("the head now says `{}`", f.text)),
                _ => (f.site.clone(), f.reason.clone()),
            });
        }
        for f in before.iter().filter(|f| !ak.contains(&f.key)) {
            explain.push(match (group, new) {
                ("claims", Some(n)) => (n.site.clone(), format!("the head no longer says `{}`", f.text)),
                _ => (f.site.clone(), format!("no longer: {}", f.reason)),
            });
        }
        // LR 4.4's list: what a body uses, removed (a result that narrows); `pure` or `noalloc` gained
        let listed = !users_implement && match (group, old, new) {
            ("claims", Some(o), Some(n)) => claims_only_gained(o, n),
            ("authority" | "effects" | "failures", _, _) => change == "removed",
            _ => false,
        };
        out.push(make(group, change, b, a, listed, false, explain));
    }
    if let (Some(o), Some(n)) = (old, new) {
        for p in &n.positions {
            let Some(q) = o.positions.iter().find(|q| q.name == p.name && q.role == p.role && q.base == p.base) else { continue };
            if p.kind.is_empty() && q.kind.is_empty() {
                continue;
            }
            let (wider, narrower) = (contains(p, q), contains(q, p));
            let change = match (wider, narrower) {
                (true, true) => continue,
                (true, false) => "widened",
                (false, true) => "narrowed",
                _ => "changed",
            };
            let what = match p.role { Role::Param => "the parameter", Role::Result => "the result", Role::Field => "the field" };
            let explain = vec![(p.site.clone(), format!("{what} `{}`, before `{}`", p.text, q.text))];
            // LR 4.4's list: an instance method's result that narrows and parameter that widens. A named or an
            // associated function is a value whose type carries both, which must match where it is held: `let mut f =
            // small` then refuses `f = move wide` once `small`'s result narrows (8.4; X-1273, D-2031). A nested position
            // and a field are invariant (D-1925), and an interface member is implemented by users.
            let listed = !p.nested && !users_implement && match (p.role, change) {
                (Role::Result, "narrowed") => n.instance,
                (Role::Param, "widened") => n.instance,
                _ => false,
            };
            out.push(make("refinements", change, vec![q.text.clone()], vec![p.text.clone()], listed, false, explain));
        }
        if o.exported != n.exported {
            let show = |e: bool| vec![if e { "exported".to_string() } else { "private".to_string() }];
            let (change, why) = match (n.exported, n.kind == "module") {
                (true, true) => ("widened", "the manifest's `exports:` now lists the module"),
                (false, true) => ("narrowed", "the manifest's `exports:` no longer lists the module"),
                (true, false) => ("widened", "the head now says `export`"),
                (false, false) => ("narrowed", "the head no longer says `export`"),
            };
            out.push(make("visibility", change, show(o.exported), show(n.exported), false, false, vec![(n.site.clone(), why.to_string())]));
        }
        if (o.exported || n.exported) && o.head_key != n.head_key {
            // two heads that read the same name different types: each shows its types' modules (D-1751)
            let (oh, nh) = if o.head == n.head { (o.head_labelled.clone(), n.head_labelled.clone()) } else { (o.head.clone(), n.head.clone()) };
            let (b, a) = (oh.into_iter().collect(), nh.clone().into_iter().collect());
            let why = format!("the head is now `{}`", nh.unwrap_or_default());
            let listed = !users_implement && (only_defaults_given(o, n) || only_arithmetic_gained(o, n));
            out.push(make("api", "changed", b, a, listed, false, vec![(n.site.clone(), why)]));
        }
    } else {
        let head: Vec<String> = here.head.clone().into_iter().collect();
        if let Some(n) = new {
            // a member added to a type users already named breaks them whatever its own visibility (X-1291)
            if n.exported || named_before {
                let why = format!("the declaration `{}`", head.join(""));
                out.push(make("api", "added", vec![], head, false, named_before, vec![(here.site.clone(), why)]));
            }
        } else if here.exported {
            let why = format!("no longer: the declaration `{}`", head.join(""));
            out.push(make("api", "removed", head, vec![], false, false, vec![(here.site.clone(), why)]));
        }
    }
}

/// Whether every value `inner` admits, `outer` admits too: an unrefined position admits all of its base; a missing
/// bound is unbounded; two different kinds of refinement are not comparable.
pub fn contains(outer: &Position, inner: &Position) -> bool {
    if outer.kind.is_empty() {
        return true;
    }
    if inner.kind.is_empty() {
        return outer.lo.is_none() && outer.hi.is_none();
    }
    if outer.kind != inner.kind {
        return false;
    }
    let lo = match (outer.lo, inner.lo) { (None, _) => true, (Some(_), None) => false, (Some(a), Some(b)) => a <= b };
    let hi = match (outer.hi, inner.hi) { (None, _) => true, (Some(_), None) => false, (Some(a), Some(b)) => a >= b };
    lo && hi
}

// ---------------------------------------------------------------------------------------------------------------
// The records and their text

/// The `guarantee` records, then the `diff-summary` record; `old` and `new` are the command's arguments.
pub fn records(changes: &[Change], old: &str, new: &str, explain: bool) -> Vec<Json> {
    let mut out: Vec<Json> = changes.iter().map(|c| c.json(explain)).collect();
    out.push(summary(changes, old, new));
    out
}

/// `changed` counts the declarations with a change, `breaking` those with a breaking one, and `groups` the records
/// of each group that has any (X-1201).
pub fn summary(changes: &[Change], old: &str, new: &str) -> Json {
    let changed: BTreeSet<&String> = changes.iter().map(|c| &c.declaration).collect();
    let breaking: BTreeSet<&String> = changes.iter().filter(|c| c.compatibility == "breaking").map(|c| &c.declaration).collect();
    let mut groups = BTreeMap::new();
    for c in changes {
        *groups.entry(c.group).or_insert(0i64) += 1;
    }
    Json::obj([
        ("kind", Json::str("diff-summary")), ("old", Json::str(old)), ("new", Json::str(new)),
        ("changed", Json::Int(changed.len() as i64)), ("breaking", Json::Int(breaking.len() as i64)),
        ("groups", Json::Obj(groups.into_iter().map(|(g, n)| (g.to_string(), Json::Int(n))).collect())),
    ])
}

/// The text a terminal shows, rendered from the records alone (PROG-DIA-07); conformance/tools/diff_check.py
/// renders the same text from the JSON lines.
pub fn text(records: &[Json]) -> String {
    let s = |r: &Json, k: &str| r.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let n = |r: &Json, k: &str| match r.get(k) { Some(Json::Int(i)) => *i, _ => 0 };
    let list = |r: &Json, k: &str| {
        let items: Vec<String> = r.get(k).and_then(Json::as_arr).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        format!("{{{}}}", items.join(", "))
    };
    let mut out = String::new();
    for r in records {
        if s(r, "kind") == "guarantee" {
            let exported = if matches!(r.get("exported"), Some(Json::Bool(true))) { ", exported" } else { "" };
            out.push_str(&format!("{}:{}:{}: {} {}: {}: {} -> {} ({}{exported})\n", s(r, "file"), n(r, "line"), n(r, "column"),
                s(r, "group"), s(r, "change"), s(r, "declaration"), list(r, "before"), list(r, "after"), s(r, "compatibility")));
            for e in r.get("explain").and_then(Json::as_arr).map(|a| a.as_slice()).unwrap_or(&[]) {
                out.push_str(&format!("  {}:{}:{}: {}\n", s(e, "file"), n(e, "line"), n(e, "column"), s(e, "reason")));
            }
        } else if s(r, "kind") == "diff-summary" {
            let groups: Vec<String> = GROUPS.iter().filter_map(|g| r.get("groups").and_then(|m| m.get(g)).map(|c| format!("{g} {}", match c { Json::Int(i) => *i, _ => 0 }))).collect();
            if n(r, "changed") == 0 {
                out.push_str(&format!("diff {} {}: no guarantee changed\n", s(r, "old"), s(r, "new")));
            } else {
                out.push_str(&format!("diff {} {}: {} changed, {} breaking; {}\n", s(r, "old"), s(r, "new"),
                    plural(n(r, "changed"), "declaration"), n(r, "breaking"), groups.join(", ")));
            }
        }
    }
    out
}

fn plural(n: i64, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

// ---------------------------------------------------------------------------------------------------------------
// Reading a checked module's facts

/// A head or declaration as text: its tokens on one line, spaced as the formatter lays out a head, with a newline
/// that ends a statement or a member written `;` (so two statements never read as one expression).
pub fn render(tokens: &[&Token]) -> String {
    let kept: Vec<&Token> = tokens.iter().copied().filter(|t| !matches!(t.kind, Kind::Newline | Kind::Eof)).collect();
    let mut shown: Vec<&Token> = Vec::new();
    for (i, t) in kept.iter().enumerate() {
        if t.kind == Kind::Nl {
            let next = kept[i + 1..].iter().find(|n| n.kind != Kind::Nl);
            let after = shown.last().is_some_and(|p| p.kind != Kind::Nl && p.text != "{");
            if !after || next.is_none_or(|n| n.text == "}") {
                continue;
            }
        }
        shown.push(t);
    }
    let mut out = String::new();
    let mut prev: Option<&Token> = None;
    for t in shown {
        if t.kind == Kind::Nl {
            out.push(';');
            prev = Some(t);
            continue;
        }
        if let Some(p) = prev {
            // a range is written as a type shows it, `Int<0..10>` (D-1948)
            let glue_after = matches!(p.text.as_str(), "(" | "[" | "." | "@" | "<" | ".." | "..<") || p.kind == Kind::RefOpen;
            let glue_before = matches!(t.text.as_str(), ")" | "]" | "," | ":" | "." | "?" | ">" | ".." | "..<") || t.kind == Kind::RefClose
                || (matches!(t.text.as_str(), "(" | "[" | "<") && matches!(p.kind, Kind::Lower | Kind::Upper))
                || (t.kind == Kind::RefOpen);
            if !glue_after && !glue_before {
                out.push(' ');
            }
        }
        out.push_str(&t.text);
        prev = Some(t);
    }
    out
}

/// The facts of every declaration of the module `ty` checked. `module` names it in the diff (the file name, or
/// the module path in a package), `file` shows its file, `src` is its text (for `--explain`'s phrases), `layers`
/// gives each module's layer (its key, `pkg.path`) when the package declares an architecture, and `others` the
/// shown file and text of each other module of the package (its key), where a mixin a class applies may be, and
/// `exports` the module paths its package's `exports:` lists (None for a file in no package).
pub fn module_items(ty: &Typer<'_>, tree: N<'_>, src: &str, module: &str, file: &str, layers: Option<&BTreeMap<String, String>>, others: Option<&BTreeMap<String, (String, String)>>, exports: Option<&BTreeSet<String>>) -> Vec<Item> {
    let reader = Reader { ty, src: src.lines().collect(), module, file: file.to_string(), layers, others, exports, aspects: aspect_uses(tree) };
    reader.items()
}

struct Reader<'r, 'a> {
    ty: &'r Typer<'a>,
    src: Vec<&'r str>,
    module: &'r str,
    file: String,
    layers: Option<&'r BTreeMap<String, String>>,
    others: Option<&'r BTreeMap<String, (String, String)>>,
    /// the module paths the package's `exports:` lists; None for a file in no package
    exports: Option<&'r BTreeSet<String>>,
    /// the aspect applications written above each declaration, by its node (`aspect_uses`)
    aspects: BTreeMap<usize, Vec<Vec<Token>>>,
}

/// The aspect applications written above each top-level declaration of a module (`@ignorable`, `@retry(3)`), keyed by
/// the declaration's node: they are part of its head, since a caller meets what they do (removing `@ignorable`
/// makes a dropped result `E-TYP-140`).
pub fn aspect_uses(tree: N<'_>) -> BTreeMap<usize, Vec<Vec<Token>>> {
    let mut out = BTreeMap::new();
    for d in tree.walk().into_iter().filter(|n| n.name() == "declaration") {
        let uses: Vec<Vec<Token>> = d.child_nodes("aspectUse").into_iter().map(|u| u.tokens().into_iter().cloned().collect()).collect();
        if uses.is_empty() { continue; }
        for c in d.kids().into_iter().filter_map(|c| c.node()).filter(|c| c.name() != "aspectUse") {
            out.insert(c.id(), uses.clone());
        }
    }
    out
}

fn first_token<'a>(n: N<'a>) -> Option<&'a Token> {
    n.tokens().into_iter().find(|t| !matches!(t.kind, Kind::Newline | Kind::Nl))
}

/// The token that names a declaration: the one after its keyword (`func`, or the word of its kind), where
/// `fortis view`, `--why` and `--spec` place a declaration too (D-1929).
fn name_token<'a>(node: N<'a>, keyword: &str) -> Option<&'a Token> {
    let kids = node.kids();
    let at = kids.iter().position(|c| c.text_is(keyword))?;
    kids.get(at + 1).and_then(|c| c.tokens().into_iter().find(|t| !matches!(t.kind, Kind::Newline | Kind::Nl)))
}

/// A declaration's nominal identity, as `NamedT::interface_key` writes a type's (`Unit@shop@1.0.0/shop.a`); its name
/// alone for one of the standard library or of a single-file program.
fn identity_of(d: &crate::decls::Decl<'_>) -> String {
    let id = d.type_identity();
    if id.is_empty() { d.name.clone() } else { format!("{}@{id}", d.name) }
}

/// A displayed authority: its type name without the package identity.
fn shown_authority(key: &str) -> String {
    key.split('@').next().unwrap_or(key).to_string()
}

impl<'r, 'a> Reader<'r, 'a> {
    fn site(&self, t: &Token) -> Site {
        Site { file: self.file.clone(), line: t.line, column: t.col }
    }

    fn line_text(&self, line: usize) -> String {
        format!("`{}`", self.src.get(line.wrapping_sub(1)).map(|l| l.trim()).unwrap_or(""))
    }

    fn fact(&self, text: String, site: Site, reason: String) -> Fact {
        Fact { key: text.clone(), text, site, reason }
    }

    /// A fact compared by `key` (a nominal identity) and shown as `text`.
    fn keyed(&self, key: String, text: String, site: Site, reason: String) -> Fact {
        Fact { key, text, site, reason }
    }

    /// The declaration of another module of a package that the name at `tokens[i]` resolves to in this module, as its
    /// table resolves it: `alias.Name` (a name after `.` and a module alias) whole, else a name that no `.` precedes.
    /// None for a name of this module (the same on both sides of a diff), of the standard library or of a single-file
    /// program, and for any other token.
    fn package_decl(&self, tokens: &[&Token], i: usize) -> Option<(crate::decls::DeclRef<'a>, bool)> {
        let t = tokens[i];
        if t.kind != Kind::Upper {
            return None;
        }
        let table = &self.ty.dc.table;
        let of_package = |key: &str| table.get(key).filter(|d| !d.package.is_empty() && !d.type_identity().is_empty() && d.module != self.ty.module).cloned();
        if i >= 1 && tokens[i - 1].text == "." {
            let alias = (i >= 2 && tokens[i - 2].kind == Kind::Lower).then(|| format!("{}.{}", tokens[i - 2].text, t.text));
            return alias.as_deref().and_then(of_package).map(|d| (d, true));
        }
        of_package(&t.text).map(|d| (d, false))
    }

    /// Head tokens as text with each name of a package type qualified (D-1923), as `qualified` qualifies a type: by
    /// its identity (`Unit@shop@1.0.0/shop.a`, what the comparison reads) when `identity`, else by its module
    /// (`shop.a.Unit`, what a record shows when two heads read the same).
    fn qualified_head(&self, tokens: &[&Token], identity: bool) -> String {
        let mut out: Vec<Token> = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            let mut t = (*t).clone();
            if let Some((d, dotted)) = self.package_decl(tokens, i) {
                if dotted {
                    out.truncate(out.len().saturating_sub(2));
                }
                let module = d.type_identity().rsplit('/').next().unwrap_or_default().to_string();
                t.text = if identity { identity_of(&d) } else { format!("{module}.{}", d.name) };
            }
            out.push(t);
        }
        render(&out.iter().collect::<Vec<_>>())
    }

    /// The item with the aspect applications written on it at the front of its head, each as written, and compared
    /// with its package types qualified (so any change to them is a changed head).
    fn with_aspects(&self, uses: &[Vec<&Token>], mut item: Item) -> Item {
        if uses.is_empty() {
            return item;
        }
        let front = |f: &dyn Fn(&[&Token]) -> String| uses.iter().map(|u| f(u)).collect::<Vec<_>>().join(" ") + " ";
        let (shown, key, labelled) = (front(&|t| render(t)), front(&|t| self.qualified_head(t, true)), front(&|t| self.qualified_head(t, false)));
        item.head = item.head.map(|h| format!("{shown}{h}"));
        item.head_key = item.head_key.map(|h| format!("{key}{h}"));
        item.core_key = item.core_key.map(|h| format!("{key}{h}"));
        item.head_labelled = item.head_labelled.map(|h| format!("{labelled}{h}"));
        item
    }

    /// The aspect applications written above a top-level declaration.
    fn declared_aspects(&self, d: &DeclRef<'a>) -> Vec<Vec<&Token>> {
        d.node.and_then(|n| self.aspects.get(&n.id())).map(|u| u.iter().map(|t| t.iter().collect()).collect()).unwrap_or_default()
    }

    fn items(&self) -> Vec<Item> {
        let ty = self.ty;
        let mut out = Vec::new();
        // a module of a package is a declaration of its own: exported when its package's `exports:` lists it, so
        // that another package can import it (4.1), and with its layer when the package declares an architecture
        if self.layers.is_some() || self.exports.is_some() {
            let head = format!("module {}", self.module);
            let mut item = Item {
                name: self.module.to_string(), kind: "module".into(), site: Site { file: self.file.clone(), line: 1, column: 1 },
                exported: self.exports.is_some_and(|e| e.contains(self.module)),
                head: Some(head.clone()), head_key: Some(head.clone()), head_labelled: Some(head.clone()), core_key: Some(head),
                ..Default::default()
            };
            if let Some(layer) = self.layers.and_then(|l| l.get(&ty.module)) {
                let reason = format!("the module is in the layer `{layer}`");
                item.facts.insert("architecture", vec![self.fact(format!("layer {layer}"), item.site.clone(), reason)]);
            }
            out.push(item);
        }
        let mut decls: Vec<&DeclRef<'a>> = ty.dc.table.decls.values().filter(|d| d.module == ty.module && d.node.is_some()).collect();
        decls.sort_by_key(|d| d.node.and_then(first_token).map(|t| (t.line, t.col)));
        for d in decls {
            match d.kind.as_str() {
                "func" => {
                    if let Some(sig) = &d.sig {
                        let summary = ty.summaries.get(&ty.function_label(d));
                        let item = self.function(format!("{}.{}", self.module, d.name), "func", sig, summary, d.exported);
                        out.push(self.with_aspects(&self.declared_aspects(d), item));
                    }
                }
                "class" | "enum" | "interface" => {
                    out.push(self.with_aspects(&self.declared_aspects(d), self.type_item(d)));
                    out.extend(self.members(d));
                }
                "test" | "property" | "unknown" => {}
                _ => out.push(self.with_aspects(&self.declared_aspects(d), self.other(d))),
            }
        }
        out.extend(self.implemented());
        out.extend(self.extended());
        out
    }

    /// The module's extension methods (LR 4.4, 9.9; X-1403): each a declaration of the module's surface, compared as a
    /// method and named by its target, so a member added is compatible and one removed, renamed or retargeted breaking.
    fn extended(&self) -> Vec<Item> {
        let ty = self.ty;
        let mut out = Vec::new();
        for e in ty.dc.table.extensions.iter().filter(|e| e.module == ty.module && e.via.is_none()) {
            let summary = ty.summaries.get(&e.label());
            out.push(self.function(format!("{}.{}.{}", self.module, e.target.show(), e.sig.name), "method", &e.sig, summary, e.sig.exported));
        }
        out
    }

    /// The `api` and `claims` facts of a function or method head, and its authority, effects, failures and
    /// refinements.
    fn function(&self, name: String, kind: &str, sig: &Sig<'a>, summary: Option<&Summary>, exported: bool) -> Item {
        let ty = self.ty;
        let head = sig.node;
        // the declaration is placed at its name (D-1929)
        let named = head.and_then(|h| name_token(h, "func").or_else(|| h.direct_tokens().into_iter().find(|t| t.text == "func")));
        let site = named.map(|t| self.site(t)).unwrap_or(Site { file: self.file.clone(), line: 1, column: 1 });
        let mut item = Item { name, kind: kind.into(), site: site.clone(), exported, ..Default::default() };
        let params: Vec<N<'a>> = head.and_then(|h| h.find("paramList")).map(|l| l.child_nodes("param")).unwrap_or_default();
        let param_node = |pname: &str| params.iter().copied().find(|p| p.child_node("selfParam").is_none() && p.direct_tokens().first().is_some_and(|t| t.text == pname));
        // authority: the parameters that take one, or whose type carries one as the checker counts it (E-ARC-003's
        // `authority_types`, D-1745), then what the body uses through calls (11.6); each by its nominal identity
        let mut authority: Vec<Fact> = Vec::new();
        for (pname, t, _) in &sig.params {
            let (at, written) = match param_node(pname) {
                Some(p) => (first_token(p).map(|t| self.site(t)).unwrap_or(site.clone()), render(&p.tokens())),
                None => (site.clone(), format!("{pname}: {}", t.show())),
            };
            if ty.is_authority(t) {
                let key = match Typer::unshared(t) { Type::Named(n) => Some(n.interface_key()), Type::TypeParam(p) => Some(p.clone()), _ => None };
                if let Some(key) = key.filter(|k| !authority.iter().any(|f| f.key == *k)) {
                    authority.push(self.keyed(key.clone(), shown_authority(&key), at.clone(), format!("the parameter `{written}`")));
                }
            }
            let mut carried = Vec::new();
            crate::architecture::authority_types(&ty.dc, t, &mut BTreeSet::new(), &mut carried);
            for n in carried {
                let key = n.interface_key();
                if authority.iter().any(|f| f.key == key) { continue; }
                authority.push(self.keyed(key, n.name.clone(), at.clone(), format!("the parameter `{written}` carries `{}`", n.name)));
            }
        }
        if let Some(s) = summary {
            for key in &s.authorities {
                if authority.iter().any(|f| f.key == *key) { continue; }
                let shown = shown_authority(key);
                authority.push(self.keyed(key.clone(), shown.clone(), site.clone(), format!("the body uses `{shown}`")));
            }
        }
        item.facts.insert("authority", authority);
        // effects: the summary's set, in the effect set's order (11.1)
        if let Some(s) = summary.filter(|_| sig.body.is_some()) {
            let set = s.effect_set();
            let effects = EFFECTS.iter().filter(|e| set.contains(**e)).map(|e| {
                let (at, reason) = match s.sites.get(*e) {
                    Some(t) => (self.site(t), self.line_text(t.line)),
                    None => (site.clone(), "the body".to_string()),
                };
                self.fact(e.to_string(), at, reason)
            }).collect();
            item.facts.insert("effects", effects);
        }
        // failures: the declared clause, else what the body lets escape (10.3), as a caller in another module sees
        // them: a set with no written bound is open across a module boundary (8.4, X-805), so it ends in `...`, and
        // removing a written bound widens what callers see (a function value's `fails` bound no longer holds)
        let declared = sig.failures.as_ref();
        let inferred = summary.filter(|s| s.has("fail") && sig.body.is_some()).map(|s| &s.failures);
        if let Some(fs) = declared.or(inferred) {
            // an identity is `Name@package/module`, compared whole; the record shows the error's name (`...` for an
            // open set), or the identity when another of that name is among the facts (D-1750)
            let mut names: Vec<String> = fs.identities.iter().cloned().collect();
            if fs.open || declared.is_none() { names.push("...".into()); }
            let body = sig.body.map(|b| b.tokens()).unwrap_or_default();
            let failures = names.into_iter().map(|key| {
                let id = key.split('@').next().unwrap_or(&key).to_string();
                if declared.is_some() {
                    let clause = head.and_then(|h| h.find("failureClause"));
                    let at = clause.and_then(first_token).map(|t| self.site(t)).unwrap_or(site.clone());
                    return self.keyed(key.clone(), id, at, format!("the head declares `{}`", clause.map(|c| render(&c.tokens())).unwrap_or_default()));
                }
                let simple = id.rsplit('.').next().unwrap_or(&id).to_string();
                let at = body.windows(2).find(|w| w[0].text == "fail" && w[1].text == simple).map(|w| w[0])
                    .or_else(|| summary.and_then(|s| s.sites.get("fail")));
                match at {
                    Some(t) => self.keyed(key.clone(), id, self.site(t), self.line_text(t.line)),
                    None => self.keyed(key.clone(), id, site.clone(), "the body".into()),
                }
            }).collect();
            item.facts.insert("failures", failures);
        }
        // claims: the contracts and modifiers the head writes (11.2, 11.5)
        let mods: Vec<&Token> = head.and_then(|h| h.child_node("modifiers")).map(|m| m.tokens()).unwrap_or_default();
        // a named contract is compared by its identity, as a failure is: two contracts of one name in two modules are
        // two (D-1924's sweep); it shows its name
        let contracts: Vec<(String, String)> = mods.iter().enumerate().filter(|(_, t)| t.text.starts_with(|c: char| c.is_uppercase()))
            .map(|(i, t)| (self.package_decl(&mods, i).map_or(t.text.clone(), |(d, _)| identity_of(&d)), t.text.clone())).collect();
        // `coercion` is a claim too (8.5): a parameter elsewhere may name the function only while the head writes it, and
        // it implies `pure` (D-3002; the outside review's Antigravity finding of 10 December)
        let modifiers = ORDER.iter().chain(std::iter::once(&"coercion")).filter(|o| mods.iter().any(|w| w.text == **o)).map(|o| o.to_string());
        let named_claims = contracts.iter().map(|(key, w)| self.keyed(key.clone(), w.clone(), site.clone(), format!("the head says `{w}`")));
        let claims = named_claims.chain(modifiers.map(|w| self.fact(w.clone(), site.clone(), format!("the head says `{w}`")))).collect();
        item.facts.insert("claims", claims);
        item.contracts = contracts.into_iter().map(|(key, _)| key).collect();
        item.expanded = ty.expanded_mods(sig);
        item.facts.insert("coercions", self.coercions(sig, &param_node, &site));
        // refinements: each parameter's and the result's outer range
        for (pname, t, _) in &sig.params {
            let at = param_node(pname).and_then(first_token).map(|t| self.site(t)).unwrap_or(site.clone());
            item.positions.extend(positions(pname, Role::Param, t, at));
        }
        item.positions.extend(positions("result", Role::Result, &sig.ret, site.clone()));
        // each parameter's default is part of the head (X-1292): shown as written, compared with its package types
        // qualified, as the head's types are
        let (mut shown, mut keyed, mut labelled) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for (pname, _, _) in &sig.params {
            if let Some(expr) = param_node(pname).and_then(|p| p.child_node("constExpr")) {
                let toks = expr.tokens();
                shown.insert(pname.clone(), render(&toks));
                keyed.insert(pname.clone(), self.qualified_head(&toks, true));
                labelled.insert(pname.clone(), self.qualified_head(&toks, false));
            }
        }
        item.instance = sig.receiver.is_some();
        item.head = Some(signature_with(sig, &|t| t.show(), &shown));
        item.head_key = Some(signature_with(sig, &|t| qualified(t, true).show(), &keyed));
        item.head_labelled = Some(signature_with(sig, &|t| qualified(t, false).show(), &labelled));
        item.core_key = Some(signature_with(sig, &|t| qualified(t, true).show(), &BTreeMap::new()));
        item.defaults = keyed;
        item
    }

    /// The `coercions` facts of a head (8.5; D-3002): each coerced parameter with the coercion it names, shown as written
    /// (`n coerced by half`) and compared by the coercion's declaration, the module that declares it included, so two
    /// coercions of one name in two modules are two.
    fn coercions(&self, sig: &Sig<'a>, param_node: &dyn Fn(&str) -> Option<N<'a>>, site: &Site) -> Vec<Fact> {
        sig.coerced.iter().map(|c| {
            let written = c.name();
            let (at, text) = match param_node(&c.param) {
                Some(p) => (first_token(p).map(|t| self.site(t)).unwrap_or(site.clone()), render(&p.tokens())),
                None => (site.clone(), format!("{} coerced by {written}", c.param)),
            };
            let key = format!("{} coerced by {}", c.param, self.coercion_identity(&written));
            self.keyed(key, format!("{} coerced by {written}", c.param), at, format!("the parameter `{text}`"))
        }).collect()
    }

    /// The declaration a `coerced by` names, as this module resolves it: `module.name` for a function of the module, of
    /// an import or of a module imported whole (`widths.clamp`), and `module.Type.name` for an associated function
    /// (`Text.lower`); the name as written when it resolves to nothing the table holds.
    fn coercion_identity(&self, written: &str) -> String {
        let table = &self.ty.dc.table;
        if let Some(d) = table.get(written).filter(|d| d.kind == "func") {
            return format!("{}.{}", d.module, d.name);
        }
        if let Some((owner, member)) = written.rsplit_once('.') {
            if let Some(d) = table.get(owner).filter(|d| d.kind != "func") {
                return format!("{}.{}.{member}", d.module, d.name);
            }
        }
        written.to_string()
    }

    /// A class's, enum's or interface's own item: its head, and the authorities it reaches.
    fn type_item(&self, d: &DeclRef<'a>) -> Item {
        let ty = self.ty;
        let node = d.node.unwrap();
        let keyword = node.direct_tokens().into_iter().find(|t| t.text == d.kind);
        let site = name_token(node, &d.kind).or(keyword).or_else(|| first_token(node)).map(|t| self.site(t)).unwrap_or_default();
        let mut item = Item { name: format!("{}.{}", self.module, d.name), kind: d.kind.clone(), site: site.clone(), exported: d.exported, ..Default::default() };
        // the head up to the body's brace; an enum's variants are part of it. Each is compared with its package types
        // qualified (D-1923), as a function's head is.
        let brace = node.direct_tokens().into_iter().find(|t| t.text == "{");
        let head_tokens: Vec<&Token> = node.tokens().into_iter().take_while(|t| !brace.is_some_and(|b| std::ptr::eq(*t, b))).collect();
        let variants: Vec<Vec<&Token>> = if d.kind == "enum" { node.find_all("variant").into_iter().map(|v| v.tokens()).collect() } else { vec![] };
        // a class's fields are members of their own: its constructor and its destructure name each field (9.2), so
        // their order is no part of its head, while a positional variant payload's is
        let show = |f: &dyn Fn(&[&Token]) -> String| {
            let head = f(&head_tokens);
            if d.kind == "enum" { format!("{head} {{ {} }}", variants.iter().map(|v| f(v)).collect::<Vec<_>>().join(", ")) } else { head }
        };
        item.head_key = Some(show(&|t| self.qualified_head(t, true)));
        item.head_labelled = Some(show(&|t| self.qualified_head(t, false)));
        item.head = Some(show(&|t| render(t)));
        if d.kind != "interface" {
            let mut found_types = Vec::new();
            crate::architecture::authority_types(&ty.dc, &crate::decls::named_of_decl(d, vec![]), &mut BTreeSet::new(), &mut found_types);
            found_types.sort_by_key(|n| (n.name.clone(), n.interface_key()));
            let fields = node.find_all("fieldDecl");
            let mut authority = Vec::new();
            for n in &found_types {
                let (key, a) = (n.interface_key(), n.name.clone());
                let found = fields.iter().find(|f| {
                    let fname = f.direct_tokens().first().map(|t| t.text.clone()).unwrap_or_default();
                    d.fields.get(&fname).is_some_and(|(t, _, _)| {
                        let mut inner = Vec::new();
                        crate::architecture::authority_types(&ty.dc, t, &mut BTreeSet::new(), &mut inner);
                        inner.iter().any(|i| i.interface_key() == key)
                    })
                });
                authority.push(match found {
                    Some(f) => self.keyed(key.clone(), a.clone(), first_token(*f).map(|t| self.site(t)).unwrap_or(site.clone()), format!("the field `{}`", render(&f.tokens()))),
                    None => self.keyed(key.clone(), a.clone(), site.clone(), format!("the type carries `{a}`")),
                });
            }
            item.facts.insert("authority", authority);
        }
        if let Some(layers) = self.layers {
            let layer = |module: &str| layers.get(module).cloned().unwrap_or_default();
            let mut roles = Vec::new();
            let here = layer(&d.module);
            if d.kind == "interface" && (here == "domain" || here == "application") {
                roles.push(self.fact("port".into(), site.clone(), format!("an interface in the layer `{here}`")));
            }
            if d.kind == "class" && here == "adapters" {
                for i in &d.implements {
                    let Some(port) = ty.dc.resolve_named(i, None) else { continue };
                    let there = layer(&port.module);
                    if port.kind == "interface" && (there == "domain" || there == "application") {
                        // by the port's identity: two ports of one name in two modules are two (D-1924)
                        let (key, text) = (format!("adapter for {}", identity_of(&port)), format!("adapter for {}", port.name));
                        roles.push(self.keyed(key, text, site.clone(), format!("a class in the layer `adapters` implementing `{}`", port.name)));
                    }
                }
                if !roles.is_empty() {
                    for a in item.facts.get("authority").cloned().unwrap_or_default() {
                        roles.push(self.keyed(format!("adapter authority {}", a.key), format!("adapter authority {}", a.text), a.site.clone(), a.reason.clone()));
                    }
                }
            }
            item.facts.insert("architecture", roles);
        }
        item
    }

    /// A type's members, each an item of its own, private ones included (a member added to an exported type breaks
    /// its users whatever its visibility, X-1291): a class's or an enum's methods, those its mixins contribute (with
    /// the visibility each is written with, 4.4, 9.6), fields, associated constants, conversions and cleanup; an
    /// interface's methods and constants.
    fn members(&self, d: &DeclRef<'a>) -> Vec<Item> {
        let ty = self.ty;
        let node = d.node.unwrap();
        let owner = format!("{}.{}", self.module, d.name);
        let tag = |mut item: Item| {
            item.owner = owner.clone();
            item.owner_kind = d.kind.clone();
            item.owner_exported = d.exported;
            item
        };
        let own: BTreeSet<usize> = node.walk().into_iter().filter(|n| n.name() == "methodHead").map(|n| n.id()).collect();
        let mut out = Vec::new();
        for (member, sig) in d.methods.iter() {
            if member.contains(':') || !sig.node.is_some_and(|n| own.contains(&n.id())) { continue; }
            let exported = d.exported && (sig.exported || d.kind == "interface");
            let summary = ty.summaries.get(&ty.method_label(d, member));
            let uses: Vec<Vec<&Token>> = sig.aspects.iter().map(|u| u.tokens()).collect();
            out.push(tag(self.with_aspects(&uses, self.function(format!("{owner}.{member}"), "method", sig, summary, exported))));
        }
        for mx in d.mixins.iter().filter(|_| d.kind != "interface") {
            let Some(md) = ty.dc.resolve_named(mx, None).filter(|m| m.kind == "mixin") else { continue };
            let there = self.elsewhere(&md.module);
            for (member, sig) in md.methods.iter() {
                let name = format!("{owner}.{member}");
                if member.contains(':') || d.methods.contains(member) || out.iter().any(|i: &Item| i.name == name) { continue; }
                let summary = ty.summaries.get(&ty.method_label(d, member));
                let mut item = there.function(name, "method", sig, summary, d.exported && sig.exported);
                item.kind = "mixin method".into();
                out.push(tag(item));
            }
        }
        if d.kind == "interface" {
            for m in node.child_nodes("interfaceMember").into_iter().filter(|m| m.find("methodHead").is_none()) {
                let toks = m.tokens();
                let Some(name) = m.direct_tokens().get(1).copied() else { continue };
                out.push(tag(self.member_text(format!("{owner}.{}", name.text), "const", name, &toks, d.exported)));
            }
            return out;
        }
        for m in member_nodes(node) {
            let before = out.len();
            // an enum's member is a class member wrapped in `enumMember`, whose own node holds its `export` (D-2021)
            let member = m.child_node("classMember").unwrap_or(m);
            let exp = member.kids().iter().any(|c| c.text_is("export"));
            if let Some(f) = m.find("fieldDecl") {
                let Some(name) = f.direct_tokens().first().copied() else { continue };
                let Some((t, exported, _)) = d.fields.get(&name.text) else { continue };
                let site = self.site(name);
                let mut item = Item { name: format!("{owner}.{}", name.text), kind: "field".into(), site: site.clone(), exported: d.exported && *exported, ..Default::default() };
                item.positions.extend(positions(&name.text, Role::Field, t, site));
                // its initialiser is part of its head (X-1292), as a parameter's default is. The head is compared
                // without the field's range, whose change is a `refinements` record, and shown with it, as written
                // (D-2027)
                let init = f.child_node("constExpr").map(|e| e.tokens());
                let with = |head: String, init: Option<String>| init.map_or(head.clone(), |i| format!("{head} = {i}"));
                let core = format!("{}: {}", name.text, qualified(&bare(t), true).show());
                item.head = Some(with(format!("{}: {}", name.text, t.show()), init.as_ref().map(|i| render(i))));
                item.head_key = Some(with(core.clone(), init.as_ref().map(|i| self.qualified_head(i, true))));
                item.head_labelled = Some(with(format!("{}: {}", name.text, qualified(t, false).show()), init.as_ref().map(|i| self.qualified_head(i, false))));
                item.core_key = Some(core);
                if let Some(i) = &init {
                    item.defaults.insert(name.text.clone(), self.qualified_head(i, true));
                }
                out.push(tag(item));
            } else if let Some(c) = m.find("constDecl").filter(|_| m.find("methodHead").is_none()) {
                let Some(name) = c.direct_tokens().get(1).copied() else { continue };
                let mut item = self.member_text(format!("{owner}.{}", name.text), "const", name, &c.tokens(), d.exported && exp);
                if let Some(t) = d.constants.get(&name.text).filter(|t| crate::types::known(t)) {
                    item.head_key = item.head_key.map(|k| format!("{k} ({})", qualified(t, true).show()));
                    item.head_labelled = item.head_labelled.map(|k| format!("{k} ({})", qualified(t, false).show()));
                    item.core_key = item.head_key.clone();
                }
                out.push(tag(item));
            } else if let Some(c) = m.find("convertDecl") {
                // a conversion: its whole text, body included, since its effects are its users' at each `as` (6.13)
                let head: Vec<&Token> = c.tokens().into_iter().take_while(|t| t.text != "{" && t.text != "=>").collect();
                let at = c.tokens().into_iter().find(|t| t.text == "convert");
                let Some(at) = at else { continue };
                let name = format!("{owner}.{}", render(&head).trim_start_matches("try ").trim_end_matches("(self)").trim_end_matches("(owned self)").to_string());
                let name = name.split('(').next().unwrap_or(&name).trim().to_string();
                out.push(tag(self.member_text(name, "conversion", at, &c.tokens(), d.exported && exp)));
            } else if let Some(c) = m.find("cleanupDecl") {
                // the cleanup runs wherever a user drops a value of the type, so its effects are theirs (11.3)
                let Some(at) = c.tokens().first().copied() else { continue };
                let site = self.site(at);
                let mut item = Item { name: format!("{owner}.cleanup"), kind: "cleanup".into(), site: site.clone(), exported: d.exported, instance: true, ..Default::default() };
                let head = "cleanup(editable self)".to_string();
                (item.head, item.head_key, item.head_labelled, item.core_key) = (Some(head.clone()), Some(head.clone()), Some(head.clone()), Some(head));
                if let Some(s) = ty.summaries.get(&format!("cleanup {}", d.name)) {
                    item.facts.insert("effects", self.effect_facts(s, &site));
                    let used = s.authorities.iter().map(|key| {
                        let shown = shown_authority(key);
                        self.keyed(key.clone(), shown.clone(), site.clone(), format!("the cleanup uses `{shown}`"))
                    }).collect();
                    item.facts.insert("authority", used);
                }
                out.push(tag(item));
            }
            // the aspect applications written on the member are part of its head
            let uses: Vec<Vec<&Token>> = member.child_nodes("aspectUse").into_iter().map(|u| u.tokens()).collect();
            for i in before..out.len() {
                let item = std::mem::take(&mut out[i]);
                out[i] = self.with_aspects(&uses, item);
            }
        }
        out
    }

    /// A member compared as its text (an associated constant, a conversion), placed at `name`.
    fn member_text(&self, name: String, kind: &str, at: &Token, toks: &[&Token], exported: bool) -> Item {
        let key = self.qualified_head(toks, true);
        Item {
            name, kind: kind.into(), site: self.site(at), exported,
            head: Some(render(toks)), head_key: Some(key.clone()), head_labelled: Some(self.qualified_head(toks, false)), core_key: Some(key),
            ..Default::default()
        }
    }

    /// The effect facts of a summary, in the effect set's order (11.1), each at the site that brings it.
    fn effect_facts(&self, s: &Summary, site: &Site) -> Vec<Fact> {
        let set = s.effect_set();
        EFFECTS.iter().filter(|e| set.contains(**e)).map(|e| {
            let (at, reason) = match s.sites.get(*e) {
                Some(t) => (self.site(t), self.line_text(t.line)),
                None => (site.clone(), "the body".to_string()),
            };
            self.fact(e.to_string(), at, reason)
        }).collect()
    }

    /// The reader for another module's declarations (a mixin a class of this module applies): its file and text from
    /// `others`, or this module's when it is this module; a module of no file the state knows (a dependency's) is
    /// shown by its name.
    fn elsewhere(&self, module: &str) -> Reader<'r, 'a> {
        if module == self.ty.module {
            return Reader { ty: self.ty, src: self.src.clone(), module: self.module, file: self.file.clone(), layers: self.layers, others: self.others, exports: self.exports, aspects: self.aspects.clone() };
        }
        match self.others.and_then(|o| o.get(module)) {
            Some((file, src)) => Reader { ty: self.ty, src: src.lines().collect(), module: self.module, file: file.clone(), layers: self.layers, others: self.others, exports: self.exports, aspects: BTreeMap::new() },
            None => Reader { ty: self.ty, src: Vec::new(), module: self.module, file: module.to_string(), layers: self.layers, others: self.others, exports: self.exports, aspects: BTreeMap::new() },
        }
    }

    /// Any other declaration (an error, a contract, a constant, a type, a mixin, an aspect, an observation): its
    /// visibility and its whole text as its head. A mixin's and an aspect's bodies are their users' code (a class
    /// that applies the mixin, a function the aspect wraps), so a change to one is a change to the declaration.
    fn other(&self, d: &DeclRef<'a>) -> Item {
        let node = d.node.unwrap();
        let keyword = node.direct_tokens().into_iter().find(|t| t.kind == Kind::Kw).or_else(|| first_token(node));
        let whole = node.tokens();
        // compared with its package types qualified (D-1923), and a constant with its type, which its initialiser can
        // give without naming it
        let (mut key, mut labelled) = (self.qualified_head(&whole, true), self.qualified_head(&whole, false));
        if d.kind == "const" {
            if let Some(t) = d.alias.clone().filter(crate::types::known).or_else(|| self.ty.inferred_const(&d.module, &d.name)) {
                key = format!("{key} ({})", qualified(&t, true).show());
                labelled = format!("{labelled} ({})", qualified(&t, false).show());
            }
        }
        // placed at its name (D-1929)
        let site = name_token(node, &d.kind).or(keyword).map(|t| self.site(t)).unwrap_or_default();
        Item {
            name: format!("{}.{}", self.module, d.name), kind: d.kind.clone(), site,
            exported: d.exported, head_key: Some(key.clone()), core_key: Some(key), head_labelled: Some(labelled), head: Some(render(&whole)), ..Default::default()
        }
    }

    /// The members of the module's `implement` blocks, as methods of their target (`module.Type.m`).
    fn implemented(&self) -> Vec<Item> {
        let ty = self.ty;
        let mut dc = None;
        let mut out = Vec::new();
        for (_, target, module, node) in ty.dc.table.implement_blocks.iter() {
            if *module != ty.module { continue; }
            let target_decl = ty.dc.resolve_named(target, None);
            for m in node.child_nodes("implementMember") {
                let Some(head) = m.find("methodHead") else { continue };
                let sig = dc.get_or_insert_with(|| ty.dc.clone()).signature(head, true, m.find("funcBody"));
                let exported = m.direct_tokens().iter().any(|t| t.text == "export");
                let summary = ty.summaries.get(&format!("method {}.{}", target.name, sig.name));
                let uses: Vec<Vec<&Token>> = m.child_nodes("aspectUse").into_iter().map(|u| u.tokens()).collect();
                let mut item = self.with_aspects(&uses, self.function(format!("{}.{}.{}", self.module, target.name, sig.name), "method", &sig, summary, exported));
                // a member of its target type: added to a type users already named, it may meet a name of theirs
                if let Some(t) = &target_decl {
                    item.owner = format!("{}.{}", self.module_shown(&t.module), t.name);
                    item.owner_kind = t.kind.clone();
                    item.owner_exported = t.exported;
                }
                out.push(item);
            }
        }
        out
    }

    /// How the diff names a module of this state (`module` for this one; a package module by its path).
    fn module_shown(&self, key: &str) -> String {
        if key == self.ty.module {
            return self.module.to_string();
        }
        let name = self.ty.package.split('@').next().unwrap_or_default();
        key.strip_prefix(&format!("{name}.")).unwrap_or(key).to_string()
    }
}

/// A class's or an enum's member nodes, in order.
fn member_nodes(node: N<'_>) -> Vec<N<'_>> {
    node.kids().into_iter().filter_map(|c| c.node()).filter(|m| m.name() == "classMember" || m.name() == "enumMember").collect()
}

/// A position's refinements: its outer one (the type with a loan and an optional stripped), then each one nested in
/// its type's arguments, tuple elements, record fields and function types (D-1925), named by its path from the
/// position (`xs[0]`, `p.1`, `g(0)`, `g->`) and shown with the position's whole type. Empty when the position can
/// carry none.
fn positions(name: &str, role: Role, t: &Type, site: Site) -> Vec<Position> {
    let mut t = crate::types::strip(t);
    // the text is the position's whole type, an optional's `?` included (D-1948)
    let text = if role == Role::Result { t.show() } else { format!("{name}: {}", t.show()) };
    if let Type::Optional(inner) = t { t = inner; }
    let mut out = Vec::new();
    leaf(name, role, false, t, &text, &site, &mut out);
    nested(name, role, t, &text, &site, &mut out);
    out
}

/// One position over `t`: its refinement, or none (`kind` empty) for a named type; nothing for another type.
fn leaf(name: &str, role: Role, inner: bool, t: &Type, text: &str, site: &Site, out: &mut Vec<Position>) {
    let (base, kind, lo, hi) = match t {
        Type::Refined { base, lo, hi, kind } => (base.show(), kind.clone(), *lo, *hi),
        Type::Named(n) => (n.show(), String::new(), None, None),
        _ => return,
    };
    out.push(Position { name: name.into(), role, base, kind, lo, hi, text: text.into(), site: site.clone(), nested: inner });
}

/// The positions nested in `t`, each then walked in turn.
fn nested(path: &str, role: Role, t: &Type, text: &str, site: &Site, out: &mut Vec<Position>) {
    let inner = |p: String, t: &Type, out: &mut Vec<Position>| {
        let mut t = crate::types::strip(t);
        if let Type::Optional(i) = t { t = i; }
        leaf(&p, role, true, t, text, site, out);
        nested(&p, role, t, text, site, out);
    };
    match crate::types::strip(t) {
        Type::Named(n) | Type::Refined { base: n, .. } | Type::Dynamic(n) => {
            for (i, a) in n.args.iter().enumerate() { inner(format!("{path}[{i}]"), a, out); }
        }
        Type::Optional(i) => nested(path, role, i, text, site, out),
        Type::Tuple(items) => {
            for (i, a) in items.iter().enumerate() { inner(format!("{path}.{i}"), a, out); }
        }
        Type::Record(fields) => {
            for (k, a) in fields { inner(format!("{path}.{k}"), a, out); }
        }
        Type::Fn { params, ret, .. } => {
            for (i, a) in params.iter().enumerate() { inner(format!("{path}({i})"), a, out); }
            inner(format!("{path}->"), ret, out);
        }
        _ => {}
    }
}

/// A type with every refinement left out, nested ones too: what the `api` group compares, the `refinements` group
/// judging each refinement (D-1925).
pub fn bare(t: &Type) -> Type {
    let named = |n: &crate::types::NamedT| {
        let mut n = n.clone();
        n.args = n.args.iter().map(bare).collect();
        n
    };
    match t {
        Type::Refined { base, .. } => Type::Named(named(base)),
        Type::Named(n) => Type::Named(named(n)),
        Type::Dynamic(n) => Type::Dynamic(named(n)),
        Type::Optional(i) => Type::Optional(Box::new(bare(i))),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(bare(inner)), mode: mode.clone(), origin: origin.clone() },
        Type::Tuple(items) => Type::Tuple(items.iter().map(bare).collect()),
        Type::Record(fields) => Type::Record(fields.iter().map(|(k, v)| (k.clone(), bare(v))).collect()),
        Type::Fn { params, ret, kind, modifiers, origin, dynamic, identity, capture_origins, param_modes, failures, deferred } => Type::Fn {
            params: params.iter().map(bare).collect(), ret: Box::new(bare(ret)), kind: kind.clone(), modifiers: modifiers.clone(),
            origin: origin.clone(), dynamic: *dynamic, identity: identity.clone(), capture_origins: capture_origins.clone(), param_modes: param_modes.clone(),
            failures: failures.clone(), deferred: deferred.clone(),
        },
        _ => t.clone(),
    }
}

/// A type with each named type of a package qualified (D-1751): by its whole identity (`Unit@shop@1.0.0/shop.a`,
/// what the comparison reads) when `identity`, else by its module (`shop.a.Unit`, what a record shows). A type of the
/// standard library or the prelude keeps its name.
pub fn qualified(t: &Type, identity: bool) -> Type {
    let q = |n: &crate::types::NamedT| -> crate::types::NamedT {
        let mut n = n.clone();
        n.args = n.args.iter().map(|a| qualified(a, identity)).collect();
        if !n.package.is_empty() {
            n.name = if identity { n.interface_key() } else { format!("{}.{}", n.package.rsplit('/').next().unwrap_or(&n.package), n.name) };
        }
        n
    };
    match t {
        Type::Named(n) => Type::Named(q(n)),
        Type::Refined { base, lo, hi, kind } => Type::Refined { base: q(base), lo: *lo, hi: *hi, kind: kind.clone() },
        Type::Dynamic(n) => Type::Dynamic(q(n)),
        Type::Optional(i) => Type::Optional(Box::new(qualified(i, identity))),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(qualified(inner, identity)), mode: mode.clone(), origin: origin.clone() },
        Type::Tuple(items) => Type::Tuple(items.iter().map(|i| qualified(i, identity)).collect()),
        Type::Record(fields) => Type::Record(fields.iter().map(|(k, v)| (k.clone(), qualified(v, identity))).collect()),
        Type::Fn { params, ret, kind, modifiers, origin, dynamic, identity: id, capture_origins, param_modes, failures, deferred } => Type::Fn {
            params: params.iter().map(|p| qualified(p, identity)).collect(), ret: Box::new(qualified(ret, identity)), kind: kind.clone(), modifiers: modifiers.clone(),
            origin: origin.clone(), dynamic: *dynamic, identity: id.clone(), capture_origins: capture_origins.clone(), param_modes: param_modes.clone(),
            failures: failures.clone(), deferred: deferred.clone(),
        },
        _ => t.clone(),
    }
}

/// A function's head for the `api` group: its name, type parameters, receiver, parameters (each with its default)
/// and result, with each position's outer refinement left out (the `refinements` group judges it), and no modifiers
/// or failure clause.
pub fn signature_text(sig: &Sig<'_>) -> String {
    signature_with(sig, &|t| t.show(), &BTreeMap::new())
}

/// `signature_text` with each type shown by `show` (its outer refinement already left out), and each parameter's
/// default text from `defaults`.
pub fn signature_with(sig: &Sig<'_>, show: &dyn Fn(&Type) -> String, defaults: &BTreeMap<String, String>) -> String {
    let erase = |t: &Type| -> String {
        match t {
            Type::Optional(inner) => format!("{}?", show(&bare(inner))),
            Type::Loan { inner, mode, origin } => format!("{mode} {} from {origin}", show(&bare(inner))),
            _ => show(&bare(t)),
        }
    };
    let tps = if sig.type_params.is_empty() { String::new() } else { format!("[{}]", sig.type_params.join(", ")) };
    let mut params: Vec<String> = sig.receiver.iter().cloned().collect();
    params.extend(sig.params.iter().map(|(n, t, m)| {
        let default = defaults.get(n).map_or(String::new(), |d| format!(" = {d}"));
        if m.is_empty() { format!("{n}: {}{default}", erase(t)) } else { format!("{n}: {m} {}{default}", erase(t)) }
    }));
    let wheres = if sig.where_.is_empty() { String::new() } else {
        format!(" where {}", sig.where_.iter().map(|(p, b)| format!("{p} implements {}", show(&b.as_type()))).collect::<Vec<_>>().join(", "))
    };
    format!("func {}{tps}({}) {}{wheres}", sig.name, params.join(", "), erase(&sig.ret))
}

// ---------------------------------------------------------------------------------------------------------------
// Checked states, as `fortisc check` checks a file or a package

/// The state of one file that is no module of a package (a single-file program): `parsed` and `src` are its text,
/// checked as `unit` says. Err holds the records of a file that does not check. A module of a package is read from
/// its package's state instead (`module_state`).
pub fn file_state(parsed: &Parsed, src: &str, unit: crate::check::Unit, module: &str, shown: &str) -> Result<State, Vec<Record>> {
    let tree = N::new(&parsed.root, &parsed.toks);
    let (records, items) = crate::check::check_unit_with(parsed, src, unit, |ty| module_items(ty, tree, src, module, shown, None, None, None));
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    match items {
        Some(items) if errors.is_empty() => Ok(State::new(items)),
        _ => Err(errors),
    }
}

/// The layer of each module of the root package (`pkg.path` -> layer, the entry module `root`), when its manifest
/// declares an architecture that reads.
pub fn layers(ps: &fortis_names::resolve::PackageSet) -> Option<BTreeMap<String, String>> {
    let root = ps.root();
    let config = crate::architecture::block(root.architecture.as_ref()?).ok()?;
    let mut out = BTreeMap::new();
    for path in root.modules.keys() {
        if root.is_test_path(path) { continue; }
        let key = format!("{}.{path}", root.name);
        if root.entry.as_deref() == Some(path.as_str()) {
            out.insert(key, "root".to_string());
            continue;
        }
        for layer in crate::architecture::LAYERS {
            if config[layer].iter().any(|prefix| crate::architecture::matches(prefix, &key)) {
                out.insert(key.clone(), layer.to_string());
            }
        }
    }
    Some(out)
}

/// The state of a package directory: every module of its root package (test modules aside), each shown as
/// `shown` joined with its path in the package. Err holds the records of a package that does not check.
pub fn package_state(dir: &Path, shown: &Path) -> Result<State, Vec<Record>> {
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let base = canonical(dir);
    let show = |file: &Path| fortis_diag::paths::shown(shown.join(file.strip_prefix(&base).unwrap_or(file)));
    package_items(dir, &show, None)
}

/// The state of one module of a package, `module` its path (`shop.orders`), read from the package's state as
/// `package_state` reads it, so that comparing two of its files gives what comparing the two packages gives for it
/// (its layer, its package's own identity without its version; X-1292). Its file is shown as `shown`, and any other
/// module's file (a mixin's, where a method it contributes is placed) as `shown` shows the package's directory, as
/// `package_state` would show it. Err holds the records of a package that does not check.
pub fn module_state(dir: &Path, module: &str, shown: &str) -> Result<State, Vec<Record>> {
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let base = canonical(dir);
    // the package's directory as `shown` writes it: `shown` less the file's path in the package, the file the walk
    // gives the module (`src/a.b.ft` for `a.b` as well as `src/a/b.ft`, `tests/t.ft` for `tests.t`; D-2023), never
    // one spelled back from its dotted path
    let walked = fortis_names::project::Layout::read(dir).modules(dir).ok()
        .and_then(|ms| ms.into_iter().find(|(key, _, _)| key == module))
        .and_then(|(_, file, _)| file.strip_prefix(dir).ok().map(fortis_diag::paths::joined));
    let rel = walked.unwrap_or_else(|| format!("src/{}.ft", module.replace('.', "/")));
    let prefix = shown.strip_suffix(&rel).map(str::to_string);
    let show = |f: &Path| {
        let rel = fortis_diag::paths::shown(f.strip_prefix(&base).unwrap_or(f));
        prefix.as_ref().map_or(rel.clone(), |p| format!("{p}{rel}"))
    };
    package_items(dir, &show, Some((module, shown)))
}

/// The items of the root package's modules (`only`: one module's, shown as its file); `show` gives the file of every
/// other module, which a mixin's method is placed in.
fn package_items(dir: &Path, show: &dyn Fn(&Path) -> String, only: Option<(&str, &str)>) -> Result<State, Vec<Record>> {
    let search = &fortis_names::project::search_dir(&dir);
    let mut ps = fortis_names::resolve::PackageSet::load(dir, search)
        .map_err(|e| vec![fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&dir.join("project.yaml")))])?;
    let resolved = ps.run();
    if resolved.iter().any(|r| r.severity == "error") {
        return Err(resolved.into_iter().filter(|r| r.severity == "error").collect());
    }
    let root_id = ps.root().identity();
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let layers = layers(&ps);
    // each module's file as shown, and its text
    let root = ps.root();
    let mut files: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (path, m) in &root.modules {
        let file = match only { Some((module, shown)) if module == path => shown.to_string(), _ => show(&canonical(&m.file)) };
        files.insert(format!("{}.{path}", root.name), (file, std::fs::read_to_string(&m.file).unwrap_or_default()));
    }
    let exports: BTreeSet<String> = root.exports.iter().cloned().collect();
    let (records, built) = crate::check::check_package_set_typed(&ps, |ty, tree, key, package| {
        if package.identity() != root_id { return Vec::new(); }
        let path = key.strip_prefix(&format!("{}.", package.name)).unwrap_or(key);
        if package.modules.get(path).is_none() || package.is_test_path(path) || only.is_some_and(|(m, _)| m != path) { return Vec::new(); }
        let Some((file, src)) = files.get(key) else { return Vec::new() };
        module_items(ty, tree, src, path, file, layers.as_ref(), Some(&files), Some(&exports))
    });
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    let name = ps.root().name.clone();
    Ok(unversioned(State::new(built.into_iter().flat_map(|(_, items)| items)), &root_id, &name))
}

/// The state with the package's own identity written without its version (`Unit@shop/shop.a` for
/// `Unit@shop@1.0.0/shop.a`): the diff compares two versions of one package, so its own version is no part of a
/// type's, an error's or an authority's identity there, while a dependency's still is (D-1923).
pub fn unversioned(mut state: State, id: &str, name: &str) -> State {
    let (from, to) = (format!("@{id}/"), format!("@{name}/"));
    let fix = |s: &mut String| {
        if s.contains(&from) {
            *s = s.replace(&from, &to);
        }
    };
    for item in state.items.values_mut() {
        for facts in item.facts.values_mut() {
            for f in facts.iter_mut() {
                fix(&mut f.key);
                fix(&mut f.text);
            }
        }
        for s in item.head_key.iter_mut().chain(item.head_labelled.iter_mut()).chain(item.head.iter_mut()).chain(item.core_key.iter_mut()).chain(item.defaults.values_mut()) {
            fix(s);
        }
        item.contracts = std::mem::take(&mut item.contracts).into_iter().map(|mut c| { fix(&mut c); c }).collect();
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(src: &str) -> State {
        let parsed = fortis_syntax::parse_module(src).unwrap();
        file_state(&parsed, src, crate::check::Unit::Alone("t.ft"), "t", "t.ft").unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn changes(old: &str, new: &str) -> Vec<(String, String, String, Vec<String>, Vec<String>, String)> {
        compare(&state(old), &state(new)).into_iter().map(|c| (c.group.to_string(), c.change.to_string(), c.declaration, c.before, c.after, c.compatibility.to_string())).collect()
    }

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_unchanged_module_has_no_changes() {
        let src = "export pure func a(x: Int) Int => x\n";
        assert!(changes(src, src).is_empty());
        // layout and comments are not guarantees
        assert!(changes(src, "// a comment\nexport pure func a(x: Int) Int {\n  return x\n}\n").is_empty());
    }

    #[test]
    fn a_lost_claim_is_a_breaking_claims_change() {
        let got = changes("export pure func a(x: Int) Int => x\n", "export func a(x: Int) Int => x\n");
        assert_eq!(got, vec![("claims".into(), "removed".into(), "t.a".into(), v(&["pure"]), v(&[]), "breaking".into())]);
    }

    #[test]
    fn a_gained_claim_is_compatible_on_an_instance_method_and_private_changes_are_none() {
        let old = "export class Box {\n  n: Int\n  export func a(self, x: Int) Int => x\n  func b(self, x: Int) Int => x\n}\n";
        let new = "export class Box {\n  n: Int\n  export pure func a(self, x: Int) Int => x\n  pure func b(self, x: Int) Int => x\n}\n";
        let got = changes(old, new);
        assert_eq!(got.iter().map(|c| (c.2.as_str(), c.5.as_str())).collect::<Vec<_>>(), vec![("t.Box.a", "compatible"), ("t.Box.b", "none")]);
    }

    /// D-2020: a named or an associated function is a value whose type carries `pure` and `noalloc`: gaining one,
    /// written or through a named contract, breaks `let mut f = plain` followed by `f = move g` (E-TYP-040).
    #[test]
    fn a_gained_claim_on_a_function_value_is_breaking() {
        assert_eq!(judged("export func a(x: Int) Int => x\n", "export pure func a(x: Int) Int => x\n"), vec![row("claims", "added", "t.a", "breaking")]);
        assert_eq!(judged("export func a(x: Int) Int => x\n", "export noalloc func a(x: Int) Int => x\n"), vec![row("claims", "added", "t.a", "breaking")]);
        let assoc = |m: &str| format!("export class Box {{\n  n: Int\n  export {m}func make(k: Int) Int => k\n}}\n");
        assert_eq!(judged(&assoc(""), &assoc("pure ")), vec![row("claims", "added", "t.Box.make", "breaking")]);
        let contract = "export contract Calm {\n  pure\n  noalloc\n}\n";
        assert_eq!(judged(&format!("{contract}export func a(x: Int) Int => x\n"), &format!("{contract}export Calm func a(x: Int) Int => x\n")), vec![row("claims", "added", "t.a", "breaking")]);
        // a named contract that adds no modifier the head lacked leaves the function's type as it was
        assert_eq!(judged(&format!("{contract}export pure noalloc func a(x: Int) Int => x\n"), &format!("{contract}export Calm pure noalloc func a(x: Int) Int => x\n")), vec![row("claims", "added", "t.a", "compatible")]);
        // an instance method keeps the list: no caller takes it as a value
        let inst = |m: &str| format!("export class Box {{\n  n: Int\n  export {m}func f(self) Int => 1\n}}\n");
        assert_eq!(judged(&inst(""), &inst("pure noalloc ")), vec![row("claims", "added", "t.Box.f", "compatible")]);
    }

    /// D-2027: an added field's text keeps its range, as written; a range changed alone is a `refinements` record and
    /// no `api` one.
    #[test]
    fn a_field_s_text_keeps_its_range() {
        let added = changes("export class Box {\n  export n: Int\n}\n", "export class Box {\n  export n: Int\n  export d: Int<0..5> = 1\n}\n");
        assert_eq!(added, vec![("api".into(), "added".into(), "t.Box.d".into(), v(&[]), v(&["d: Int<0..5> = 1"]), "breaking".into())]);
        let ranged = judged("export class Box {\n  export d: Int<0..5>\n}\n", "export class Box {\n  export d: Int<0..9>\n}\n");
        assert_eq!(ranged, vec![row("refinements", "widened", "t.Box.d", "breaking")]);
    }

    /// D-2021: an enum's exported constant and conversion are part of its surface, as a class's are.
    #[test]
    fn an_enum_s_exported_constant_and_conversion_are_compared() {
        let e = |body: &str| format!("export enum E {{\n  A\n{body}}}\n");
        let with_const = e("  export const n = 1\n");
        assert_eq!(judged(&with_const, &e("")), vec![row("api", "removed", "t.E.n", "breaking")]);
        assert_eq!(judged(&with_const, &e("  export const n = 2\n")), vec![row("api", "changed", "t.E.n", "breaking")]);
        assert_eq!(judged(&with_const, &e("  const n = 1\n")), vec![row("visibility", "narrowed", "t.E.n", "breaking")]);
        let with_conv = e("  export convert to Int(self) => 1\n");
        assert_eq!(judged(&with_conv, &e("")), vec![row("api", "removed", "t.E.convert to Int", "breaking")]);
        // a private one is a member users may meet by name: adding it is breaking, removing it is no record
        assert_eq!(judged(&e(""), &e("  const n = 1\n")), vec![row("api", "added", "t.E.n", "breaking")]);
        assert_eq!(judged(&e("  const n = 1\n"), &e("")), vec![]);
    }

    #[test]
    fn an_added_effect_is_breaking_and_a_removed_one_compatible() {
        let old = "export func a(x: Int) Int => x\n";
        let new = "export func a(x: Int) Int => List.of(x).count()\n";
        let got = changes(old, new);
        assert!(got.contains(&("effects".into(), "added".into(), "t.a".into(), v(&[]), v(&["alloc"]), "breaking".into())), "{got:?}");
        let back = changes(new, old);
        assert!(back.contains(&("effects".into(), "removed".into(), "t.a".into(), v(&["alloc"]), v(&[]), "compatible".into())), "{back:?}");
    }

    #[test]
    fn an_authority_parameter_is_an_authority_and_an_api_change() {
        let old = "export func a() Void {\n}\n";
        let new = "import fortis.host { Console }\n\nexport func a(console: Console) Void {\n  console.print(\"hi\")\n}\n";
        let got = changes(old, new);
        let groups: Vec<&str> = got.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(groups, vec!["authority", "effects", "api"], "{got:?}");
        assert_eq!((got[0].1.as_str(), got[0].4.clone(), got[0].5.as_str()), ("added", v(&["Console"]), "breaking"));
        let ex = compare(&state(old), &state(new));
        assert_eq!(ex[0].explain, vec![(Site { file: "t.ft".into(), line: 3, column: 15 }, "the parameter `console: Console`".to_string())]);
        assert_eq!(ex[1].explain[0].1, "`console.print(\"hi\")`");
    }

    #[test]
    fn refinements_follow_the_variance_of_their_position() {
        let old = "export func a(x: Int<0..10>) Int<0..10> => x\n";
        let wider = "export func a(x: Int<0..20>) Int<0..10> => 0\n";
        let got = changes(old, wider);
        // a module function's parameter widened is breaking: a function value's parameter must match (X-1291)
        assert!(got.contains(&("refinements".into(), "widened".into(), "t.a".into(), v(&["x: Int<0..10>"]), v(&["x: Int<0..20>"]), "breaking".into())), "{got:?}");
        assert!(got.iter().all(|c| c.0 != "api"), "the outer refinement is not the head's: {got:?}");
        let narrower = changes(wider, old);
        assert!(narrower.contains(&("refinements".into(), "narrowed".into(), "t.a".into(), v(&["x: Int<0..20>"]), v(&["x: Int<0..10>"]), "breaking".into())), "{narrower:?}");
        let result = changes("export func r(x: Int<0..10>) Int<0..10> => x\n", "export func r(x: Int<0..10>) Int<0..20> => x\n");
        assert!(result.contains(&("refinements".into(), "widened".into(), "t.r".into(), v(&["Int<0..10>"]), v(&["Int<0..20>"]), "breaking".into())), "{result:?}");
    }

    #[test]
    fn visibility_and_api_records_partition_the_changes() {
        let got = changes("func a() Void {\n}\n", "export func a() Void {\n}\n");
        assert_eq!(got, vec![("visibility".into(), "widened".into(), "t.a".into(), v(&["private"]), v(&["exported"]), "compatible".into())]);
        let added = changes("export func a() Void {\n}\n", "export func a() Void {\n}\n\nexport func b() Void {\n}\n");
        assert_eq!(added, vec![("api".into(), "added".into(), "t.b".into(), v(&[]), v(&["func b() Void"]), "compatible".into())]);
        let removed = changes("export func a() Void {\n}\n\nexport func b() Void {\n}\n", "export func a() Void {\n}\n");
        assert_eq!(removed, vec![("api".into(), "removed".into(), "t.b".into(), v(&["func b() Void"]), v(&[]), "breaking".into())]);
    }

    #[test]
    fn set_changes_and_the_judgement() {
        assert_eq!(set_change(&v(&["a"]), &v(&["a", "b"])), "added");
        assert_eq!(set_change(&v(&["a", "b"]), &v(&["b"])), "removed");
        assert_eq!(set_change(&v(&["a"]), &v(&["b"])), "changed");
        // exported in neither version: none; into the API: compatible; out of it: breaking
        assert_eq!(judge("effects", Some(false), Some(false), false, false), "none");
        assert_eq!(judge("effects", None, Some(true), false, false), "compatible");
        assert_eq!(judge("effects", Some(true), None, true, false), "breaking");
        assert_eq!(judge("architecture", Some(true), Some(true), false, false), "none");
        // exported in both: on the list or breaking
        assert_eq!(judge("claims", Some(true), Some(true), true, false), "compatible");
        assert_eq!(judge("claims", Some(true), Some(true), false, false), "breaking");
        // a member added to a type users named breaks them, private or not
        assert_eq!(judge("api", None, Some(false), false, true), "breaking");
        assert_eq!(judge("api", None, Some(true), false, true), "breaking");
    }

    /// The compatibility of one change: (old, new) -> each record's (group, change, declaration, compatibility).
    fn judged(old: &str, new: &str) -> Vec<(String, String, String, String)> {
        changes(old, new).into_iter().map(|c| (c.0, c.1, c.2, c.5)).collect()
    }

    fn row(g: &str, c: &str, d: &str, k: &str) -> (String, String, String, String) {
        (g.into(), c.into(), d.into(), k.into())
    }

    /// D-3002: a coercion written on a parameter, removed from one or named anew is a `coercions` change of its own,
    /// with the coercion's names before and after: breaking for an exported function or method, since the same argument
    /// then gives the body another value, and `none` for a private one. A new accepted type is a new head as before.
    #[test]
    fn a_coercion_is_a_guarantee_of_its_own() {
        let co = "export coercion func half(n: Int) Int => n / 2\nexport coercion func quarter(n: Int) Int => n / 4\nexport coercion func count(t: String) Int => t.scalarCount()\n";
        let f = |c: &str| format!("{co}export pure func shown(n: Int{c}) String => \"${{n}}\"\n");
        let coerced = |c: &str, before: &[&str], after: &[&str], k: &str| ("coercions".to_string(), c.to_string(), "t.shown".to_string(), v(before), v(after), k.to_string());
        assert_eq!(changes(&f(""), &f(" coerced by half")), vec![coerced("added", &[], &["n coerced by half"], "breaking")]);
        assert_eq!(changes(&f(" coerced by half"), &f("")), vec![coerced("removed", &["n coerced by half"], &[], "breaking")]);
        assert_eq!(changes(&f(" coerced by half"), &f(" coerced by quarter")), vec![coerced("changed", &["n coerced by half"], &["n coerced by quarter"], "breaking")]);
        // a new accepted type changes the call too: the head shows it, and the `api` change stays breaking
        let both = changes(&f(" coerced by half"), &f(" coerced by count"));
        assert_eq!(both.iter().map(|c| (c.0.as_str(), c.1.as_str(), c.5.as_str())).collect::<Vec<_>>(), vec![("coercions", "changed", "breaking"), ("api", "changed", "breaking")], "{both:?}");
        assert_eq!(both[1].3, v(&["func shown(n: Int) String"]));
        assert_eq!(both[1].4, v(&["func shown(n: String) String"]));
        // an exported type's exported method; a private function's change is no one else's
        let m = |c: &str| format!("{co}export class Box {{\n  n: Int\n  export pure func show(self, n: Int{c}) String => \"${{n}}\"\n}}\n");
        assert_eq!(judged(&m(""), &m(" coerced by half")), vec![row("coercions", "added", "t.Box.show", "breaking")]);
        let private = |c: &str| format!("{co}pure func hidden(n: Int{c}) String => \"${{n}}\"\n");
        assert_eq!(judged(&private(""), &private(" coerced by half")), vec![row("coercions", "added", "t.hidden", "none")]);
    }

    /// `coercion` is a claim (8.5): written or removed is a breaking `claims` change, since a parameter elsewhere may name
    /// the function only while its head writes it (the outside review's Antigravity finding of 10 December).
    #[test]
    fn the_coercion_modifier_is_a_claim() {
        let f = |m: &str| format!("export {m}func half(n: Int) Int => n / 2\n");
        let got = changes(&f("coercion "), &f(""));
        assert_eq!(got, vec![("claims".into(), "removed".into(), "t.half".into(), v(&["coercion"]), v(&[]), "breaking".into())]);
        let got = changes(&f(""), &f("coercion "));
        assert_eq!(got.iter().map(|c| (c.0.as_str(), c.1.as_str(), c.5.as_str())).collect::<Vec<_>>(), vec![("claims", "added", "breaking")], "{got:?}");
        let got = changes(&f("coercion "), &f("pure "));
        assert_eq!(got.iter().map(|c| (c.0.as_str(), c.3.clone(), c.4.clone())).collect::<Vec<_>>(), vec![("claims", v(&["coercion"]), v(&["pure"]))], "{got:?}");
    }

    /// X-1291: LR 4.4's list, entry by entry. Each change here is one no use of the old version can observe.
    #[test]
    fn the_listed_changes_are_compatible() {
        // a declaration added, or made exported
        assert_eq!(judged("export func a() Int => 1\n", "export func a() Int => 1\nexport func b() Int => 2\n"), vec![row("api", "added", "t.b", "compatible")]);
        assert_eq!(judged("func a() Int => 1\n", "export func a() Int => 1\n"), vec![row("visibility", "widened", "t.a", "compatible")]);
        assert_eq!(judged("export class Box {\n  n: Int\n  func f(self) Int => 1\n}\n", "export class Box {\n  n: Int\n  export func f(self) Int => 1\n}\n"), vec![row("visibility", "widened", "t.Box.f", "compatible")]);
        // what a body uses, removed
        assert_eq!(judged("export func a(x: Int) Int => List.of(x).count()\n", "export func a(x: Int) Int => x\n"), vec![row("effects", "removed", "t.a", "compatible")]);
        // `pure` or `noalloc` gained by an instance method (D-2020: a function's is breaking)
        let inst = |m: &str| format!("export class Box {{\n  n: Int\n  export {m}func a(self, x: Int) Int => x\n}}\n");
        assert_eq!(judged(&inst(""), &inst("pure noalloc ")), vec![row("claims", "added", "t.Box.a", "compatible")]);
        // an instance method's result narrowed and parameter widened (D-2031: a function's narrowed result is breaking)
        let result = |range: &str| format!("export class Box {{\n  n: Int\n  export func r(self, x: Int) Int<{range}> => 1\n}}\n");
        assert_eq!(judged(&result("0..10"), &result("0..5")), vec![row("refinements", "narrowed", "t.Box.r", "compatible")]);
        assert_eq!(judged("export func r(x: Int) Int<0..10> => 1\n", "export func r(x: Int) Int<0..5> => 1\n"), vec![row("refinements", "narrowed", "t.r", "breaking")]);
        let assoc = |range: &str| format!("export class Box {{\n  n: Int\n  export func r(x: Int) Int<{range}> => 1\n}}\n");
        assert_eq!(judged(&assoc("0..10"), &assoc("0..5")), vec![row("refinements", "narrowed", "t.Box.r", "breaking")]);
        let box_ = |range: &str| format!("export class Box {{\n  n: Int\n  export func scale(self, k: Int<{range}>) Int => k\n}}\n");
        assert_eq!(judged(&box_("0..10"), &box_("0..20")), vec![row("refinements", "widened", "t.Box.scale", "compatible")]);
        // a default given where there was none
        assert_eq!(judged("export func f(x: Int) Int => x\n", "export func f(x: Int = 1) Int => x\n"), vec![row("api", "changed", "t.f", "compatible")]);
        assert_eq!(judged("export class Box {\n  export n: Int\n}\n", "export class Box {\n  export n: Int = 1\n}\n"), vec![row("api", "changed", "t.Box.n", "compatible")]);
        // `derive Arithmetic` written on a newtype (6.9, X-1404); removed, it is breaking
        assert_eq!(judged("export type Pence = Int<0..>\n", "export type Pence = Int<0..> derive Arithmetic\n"), vec![row("api", "changed", "t.Pence", "compatible")]);
        assert_eq!(judged("export type Pence = Int<0..> derive Arithmetic\n", "export type Pence = Int<0..>\n"), vec![row("api", "changed", "t.Pence", "breaking")]);
    }

    /// X-1291: every change that is on no list entry is breaking: the round-3 findings and their variants.
    #[test]
    fn every_other_change_is_breaking() {
        // each record is judged on its own: what the body no longer uses is compatible, beside the breaking ones
        let breaking = |old: &str, new: &str, want: &[(&str, &str, &str)]| {
            let got: Vec<_> = judged(old, new).into_iter().filter(|r| r.3 != "compatible").collect();
            let want: Vec<_> = want.iter().map(|(g, c, d)| row(g, c, d, "breaking")).collect();
            assert_eq!(got, want, "{old} -> {new}");
        };
        // `try`, `async` and `recovers` removed: each changes the call (`or fail`, `await`; Claude W 1)
        breaking("error E {\n  code: \"t.e\"\n}\nexport try func f(n: Int) Int {\n  if n == 0 { fail E() }\n  return n\n}\n", "error E {\n  code: \"t.e\"\n}\nexport func f(n: Int) Int => n\n",
            &[("claims", "removed", "t.f")]);
        breaking("export async func f() Int => 1\n", "export func f() Int => 1\n", &[("claims", "removed", "t.f")]);
        breaking("export recovers func f() Int => 1\n", "export func f() Int => 1\n", &[("claims", "removed", "t.f")]);
        // a member added to an exported interface, class or enum (Claude W 2): implementors, destructures and a
        // user's `implement` block meet it; a field added changes the constructor too
        breaking("export interface S {\n  func a(self) Int\n}\n", "export interface S {\n  func a(self) Int\n  func b(self) Int\n}\n", &[("api", "added", "t.S.b")]);
        breaking("export class Box {\n  export n: Int\n}\n", "export class Box {\n  export n: Int\n  export d: Int = 1\n}\n", &[("api", "added", "t.Box.d")]);
        breaking("export class Box {\n  export n: Int\n}\n", "export class Box {\n  export n: Int\n  func label(self) Int => 1\n}\n", &[("api", "added", "t.Box.label")]);
        breaking("export enum C {\n  Red\n}\n", "export enum C {\n  Red\n  Blue\n}\n", &[("api", "changed", "t.C")]);
        // a cleanup added: a class with one cannot be destructured (9.7)
        breaking("export class Box {\n  export n: Int\n}\n", "export class Box {\n  export n: Int\n  cleanup(editable self) {\n    self.n = 0\n  }\n}\n", &[("api", "added", "t.Box.cleanup")]);
        // a module function's parameter widened: a function value's parameter must match (E-TYP-040)
        breaking("export func f(x: Int<0..10>) Int => 1\n", "export func f(x: Int<0..20>) Int => 1\n", &[("refinements", "widened", "t.f")]);
        // an interface member gains `pure`, or widens: its implementors must follow
        breaking("export interface S {\n  func a(self) Int\n}\n", "export interface S {\n  pure func a(self) Int\n}\n", &[("claims", "added", "t.S.a")]);
        // a default removed or changed (Codex tools 2)
        breaking("export func f(x: Int = 1) Int => x\n", "export func f(x: Int) Int => x\n", &[("api", "changed", "t.f")]);
        breaking("export func f(x: Int = 1) Int => x\n", "export func f(x: Int = 2) Int => x\n", &[("api", "changed", "t.f")]);
        breaking("export class Box {\n  export n: Int = 1\n}\n", "export class Box {\n  export n: Int\n}\n", &[("api", "changed", "t.Box.n")]);
        // an aspect application removed: a caller that drops the result is E-TYP-140
        breaking("@ignorable\nexport func f() Int => 1\n", "export func f() Int => 1\n", &[("api", "changed", "t.f")]);
        breaking("export class Box {\n  export n: Int\n  @ignorable\n  export func f(self) Int => 1\n}\n", "export class Box {\n  export n: Int\n  export func f(self) Int => 1\n}\n", &[("api", "changed", "t.Box.f")]);
        // an associated constant removed or changed (Codex tools 3)
        breaking("export class Box {\n  export n: Int\n  export const origin = 1\n}\n", "export class Box {\n  export n: Int\n}\n", &[("api", "removed", "t.Box.origin")]);
        breaking("export class Box {\n  export n: Int\n  export const origin = 1\n}\n", "export class Box {\n  export n: Int\n  export const origin = 2\n}\n", &[("api", "changed", "t.Box.origin")]);
        // an exported method a private mixin contributes, removed or weakened (Codex tools 4)
        breaking("mixin M {\n  export pure func f(self) Int => 1\n}\nexport class Box with M {\n  n: Int\n}\n", "mixin M {\n  export func f(self) Int => 1\n}\nexport class Box with M {\n  n: Int\n}\n",
            &[("claims", "removed", "t.Box.f")]);
        breaking("mixin M {\n  export func f(self) Int => 1\n}\nexport class Box with M {\n  n: Int\n}\n", "mixin M {\n}\nexport class Box with M {\n  n: Int\n}\n", &[("api", "removed", "t.Box.f")]);
    }

    /// X-1291: a change no user can see is `none`, and a private member removed from an exported type is no record.
    #[test]
    fn a_change_no_user_sees_is_none() {
        assert_eq!(judged("func a() Int => 1\n", "func a() Int => List.of(1).count()\n"), vec![row("effects", "added", "t.a", "none")]);
        assert_eq!(judged("export class Box {\n  n: Int\n  func f(self) Int => 1\n}\n", "export class Box {\n  n: Int\n}\n"), vec![]);
        // a private member's own change, in an exported type
        assert_eq!(judged("export class Box {\n  n: Int\n  func f(self) Int => 1\n}\n", "export class Box {\n  n: Int\n  func f(self) Int => List.of(1).count()\n}\n"), vec![row("effects", "added", "t.Box.f", "none")]);
        // a member added to a type added at once is part of that type's addition
        let got = judged("export func a() Int => 1\n", "export func a() Int => 1\nexport class Box {\n  export n: Int\n  func f(self) Int => 1\n}\n");
        assert_eq!(got, vec![row("api", "added", "t.Box", "compatible"), row("api", "added", "t.Box.n", "compatible")]);
    }

    #[test]
    fn containment_of_ranges() {
        let p = |kind: &str, lo: Option<Int>, hi: Option<Int>| Position { name: "x".into(), role: Role::Param, base: "Int".into(), kind: kind.into(), lo, hi, text: String::new(), site: Site::default(), nested: false };
        assert!(contains(&p("", None, None), &p("range", Some(0), Some(1))));
        assert!(!contains(&p("range", Some(0), Some(1)), &p("", None, None)));
        assert!(contains(&p("range", Some(0), None), &p("range", Some(1), Some(5))));
        assert!(!contains(&p("range", Some(2), None), &p("range", Some(1), Some(5))));
        assert!(!contains(&p("scalars", None, None), &p("range", Some(1), Some(5))));
    }

    #[test]
    fn the_summary_counts_declarations_and_groups_and_the_text_renders_from_records() {
        let changes = compare(&state("export pure func a(x: Int) Int => x\n"), &state("export func a(x: Int) Int => x\n"));
        let recs = records(&changes, "old.ft", "new.ft", true);
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[1].to_line(), r#"{"breaking": 1, "changed": 1, "groups": {"claims": 1}, "kind": "diff-summary", "new": "new.ft", "old": "old.ft"}"#);
        for r in &recs { assert!(fortis_diag::validate_review(r).is_empty(), "{:?}", fortis_diag::validate_review(r)); }
        assert_eq!(text(&recs), "t.ft:1:13: claims removed: t.a: {pure} -> {} (breaking, exported)\n  t.ft:1:13: the head no longer says `pure`\ndiff old.ft new.ft: 1 declaration changed, 1 breaking; claims 1\n");
        assert_eq!(text(&records(&[], "a", "b", false)), "diff a b: no guarantee changed\n");
    }

    /// A mixin's body is its users' code (the classes that apply it), so a change to it is a change to the mixin;
    /// an applying class's contributed method is a member of its own, with its facts.
    #[test]
    fn a_mixin_is_compared_whole_and_its_methods_are_members_of_the_class() {
        let old = "export mixin Named {\n  export func name(self) Int => 1\n}\n";
        let got = changes(old, "export mixin Named {\n  export func name(self) Int => List.of(2).count()\n}\n");
        assert_eq!(got.iter().map(|c| (c.0.as_str(), c.1.as_str(), c.2.as_str(), c.5.as_str())).collect::<Vec<_>>(), vec![("api", "changed", "t.Named", "breaking")], "{got:?}");
        let class = |body: &str| format!("mixin M {{\n  export func f(self) Int => {body}\n}}\nexport class Box with M {{\n  n: Int\n}}\n");
        let got = changes(&class("1"), &class("List.of(1).count()"));
        assert!(got.contains(&("effects".into(), "added".into(), "t.Box.f".into(), v(&[]), v(&["alloc"]), "breaking".into())), "{got:?}");
        // placed in the mixin
        let state = state(&class("1"));
        assert_eq!((state.items["t.Box.f"].site.line, state.items["t.Box.f"].kind.as_str()), (2, "mixin method"));
    }

    /// The whole surface: an associated constant, a conversion and a cleanup are members; a parameter's and a field's
    /// defaults are in their heads; the `?` of an optional and a range are shown as a type shows them (D-1948).
    #[test]
    fn the_whole_surface_is_read() {
        let s = state("export class Box {\n  export n: Int = 3\n  export const limit: Int = 10\n  export func scale(self, k: Int = 2) Int => k\n  export convert to Int {\n    return self.n\n  }\n}\nexport func h(x: Int<0..10>?) Int => 0\n");
        let names: Vec<&str> = s.items.keys().map(String::as_str).collect();
        assert_eq!(names, ["t.Box", "t.Box.convert to Int", "t.Box.limit", "t.Box.n", "t.Box.scale", "t.h"]);
        assert_eq!(s.items["t.Box"].head.as_deref(), Some("class Box"));
        assert_eq!(s.items["t.Box.n"].head.as_deref(), Some("n: Int = 3"));
        assert_eq!(s.items["t.Box.scale"].head.as_deref(), Some("func scale(self, k: Int = 2) Int"));
        assert!(s.items["t.Box.scale"].instance && !s.items["t.h"].instance);
        assert_eq!(s.items["t.h"].positions[0].text, "x: Int<0..10>?");
        assert_eq!(render(&fortis_syntax::lexer::lex("Int<0 .. 10>").unwrap().iter().collect::<Vec<_>>()), "Int<0..10>");
        let cleanup = state("import fortis.host { Console }\nexport class Log {\n  export console: Console\n  cleanup(editable self) {\n    self.console.print(\"bye\")\n  }\n}\n");
        assert_eq!(cleanup.items["t.Log.cleanup"].facts["effects"].iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["alloc", "io"]);
    }

    /// D-1929: a record places a declaration at its name, as `fortis view` does: a function's, a type's, a field's
    /// and any other declaration's.
    #[test]
    fn a_declaration_is_placed_at_its_name() {
        let old = "export func f() Int => 1\n";
        let new = "export func f() Int => 1\n\nexport class Box {\n  export n: Int\n}\n\nexport const limit = 3\n\nexport error Gone {\n  code: \"t.gone\"\n}\n\nexport pure func g() Int => 2\n";
        let sites: BTreeSet<(String, usize, usize)> = compare(&state(old), &state(new)).into_iter().map(|c| (c.declaration, c.site.line, c.site.column)).collect();
        assert_eq!(sites, BTreeSet::from([("t.Box".into(), 3, 14), ("t.Box.n".into(), 4, 10), ("t.limit".into(), 7, 14), ("t.Gone".into(), 9, 14), ("t.g".into(), 13, 18)]));
    }

    /// D-1925: a refinement nested in a type argument, a tuple element or a function type is a `refinements` record of
    /// its own, for a private declaration too; it is invariant (any change breaking when exported), and the `api` head
    /// leaves it out.
    #[test]
    fn nested_refinements_are_positions() {
        let old = "func a(xs: List[Int<0..10>]) Int => 1\nfunc b(g: fn(Int<0..10>) Int) Int => 1\nfunc c(p: (Int<0..10>, Int)) Int => 1\nexport func d(xs: List[Int<0..10>]) Int => 1\nexport func e() List[Int<0..10>] => List.of(1)\n";
        let new = old.replace("Int<0..10>", "Int<0..100>");
        let got = changes(old, &new);
        assert_eq!(got, vec![
            ("refinements".into(), "widened".into(), "t.a".into(), v(&["xs: List[Int<0..10>]"]), v(&["xs: List[Int<0..100>]"]), "none".into()),
            ("refinements".into(), "widened".into(), "t.b".into(), v(&["g: fn(Int<0..10>) Int"]), v(&["g: fn(Int<0..100>) Int"]), "none".into()),
            ("refinements".into(), "widened".into(), "t.c".into(), v(&["p: (Int<0..10>, Int)"]), v(&["p: (Int<0..100>, Int)"]), "none".into()),
            ("refinements".into(), "widened".into(), "t.d".into(), v(&["xs: List[Int<0..10>]"]), v(&["xs: List[Int<0..100>]"]), "breaking".into()),
            ("refinements".into(), "widened".into(), "t.e".into(), v(&["List[Int<0..10>]"]), v(&["List[Int<0..100>]"]), "breaking".into()),
        ]);
        // a nested refinement removed is a change of that position, and the bare head is the same
        let removed = changes("func a(xs: List[Int<0..10>]) Int => 1\n", "func a(xs: List[Int]) Int => 1\n");
        assert_eq!(removed.iter().map(|c| (c.0.as_str(), c.1.as_str())).collect::<Vec<_>>(), vec![("refinements", "widened")]);
        let positions = positions("xs", Role::Param, &crate::types::Type::Tuple(vec![crate::types::int(), crate::types::refined(crate::types::NamedT { name: "Int".into(), args: vec![], package: String::new(), origin: String::new(), failures: None, deferred: None }, Some(0), Some(1), "range")]), Site::default());
        assert_eq!(positions.iter().map(|p| (p.name.as_str(), p.nested, p.kind.as_str())).collect::<Vec<_>>(), vec![("xs.0", true, ""), ("xs.1", true, "range")]);
        assert_eq!(bare(&crate::types::Type::Tuple(vec![positions_type()])).show(), "(List[Int])");
    }

    fn positions_type() -> Type {
        let int = crate::types::NamedT { name: "Int".into(), args: vec![], package: String::new(), origin: String::new(), failures: None, deferred: None };
        Type::Named(crate::types::NamedT { name: "List".into(), args: vec![crate::types::refined(int, Some(0), Some(9), "range")], package: String::new(), origin: String::new(), failures: None, deferred: None })
    }

    /// The state of a corpus case's version (conformance/diff/CASE/SIDE), a package.
    fn corpus(case: &str, side: &str) -> State {
        let dir = fortis_names::library::repo_root().join("conformance/diff").join(case).join(side);
        package_state(&dir, &dir).unwrap_or_else(|e| panic!("{case}/{side}: {e:?}"))
    }

    /// D-1923: every head is compared with its package types qualified: a class's `implements`, an enum's payload, an
    /// alias, an error's payload and a constant (by its initialiser's type) change when the one imported name now
    /// names another module's type, as a function's head does; D-1924's sweep: a named contract by its identity.
    #[test]
    fn every_head_qualifies_its_package_types() {
        let got: Vec<(String, String)> = compare(&corpus("spelled", "old"), &corpus("spelled", "new")).into_iter().map(|c| (c.declaration, c.group.to_string())).collect();
        let want: Vec<(String, String)> = [("use.lost", "failures"), ("use.twice", "claims"), ("use.Wrap", "api"), ("use.Choice", "api"), ("use.Alias", "api"), ("use.Boom", "api"), ("use.origin", "api")]
            .iter().map(|(d, g)| (d.to_string(), g.to_string())).collect();
        assert_eq!(got, want);
        // the heads read the same, so each shows its types' modules
        let wrap = compare(&corpus("spelled", "old"), &corpus("spelled", "new")).into_iter().find(|c| c.declaration == "use.Wrap").unwrap();
        assert_eq!((wrap.before, wrap.after), (v(&["class Wrap implements shop.a.Port"]), v(&["class Wrap implements shop.b.Port"])));
    }

    /// D-1923: two versions of one package are compared without its own version, so a version bump alone changes
    /// no identity; a dependency's version stays part of its types' identities.
    #[test]
    fn the_packages_own_version_is_no_part_of_an_identity() {
        assert_eq!(compare(&corpus("version-bump", "old"), &corpus("version-bump", "new")), vec![]);
        let item = |s: &State| s.items["use.lost"].facts["failures"][0].key.clone();
        assert_eq!(item(&corpus("version-bump", "new")), "Missing@shop/shop.a");
        let mut state = State::new([Item { name: "m.f".into(), head_key: Some("func f(x: Unit@dep@2.0.0/dep.a, y: Unit@shop@1.0.0/shop.a) Int".into()), ..Default::default() }]);
        state = unversioned(state, "shop@1.0.0", "shop");
        assert_eq!(state.items["m.f"].head_key.as_deref(), Some("func f(x: Unit@dep@2.0.0/dep.a, y: Unit@shop/shop.a) Int"));
    }

    /// D-1924: an adapter is keyed by its port's identity, so two ports of one name in two modules are two.
    #[test]
    fn an_adapter_is_keyed_by_its_ports_identity() {
        let changes = compare(&corpus("ports", "old"), &corpus("ports", "new"));
        let arch = changes.iter().find(|c| c.group == "architecture").expect("an architecture record");
        assert_eq!((arch.declaration.as_str(), arch.change), ("adapters.Memory", "changed"));
        assert_eq!(arch.before, v(&["adapter for Port@shop/shop.a"]));
        assert_eq!(arch.after, v(&["adapter for Port@shop/shop.b"]));
    }

    /// D-2023: a module's file is the one the walk gives it, never one spelled back from its dotted path: the
    /// mixin's methods of `a.b` (`src/a.b.ft`) are placed in each version's own `src/named.ft`, as the package
    /// comparison places them, and a test-only module gives what the package gives for it, nothing.
    #[test]
    fn a_module_s_file_is_the_walk_s() {
        let root = fortis_names::library::repo_root().join("conformance/diff/module-files");
        let side = |v: &str, module: &str, file: &str| {
            let dir = root.join(v);
            let shown = format!("{}/{file}", dir.display());
            module_state(&dir, module, &shown).unwrap_or_else(|e| panic!("{v}: {e:?}"))
        };
        let changes = compare(&side("old", "a.b", "src/a.b.ft"), &side("new", "a.b", "src/a.b.ft"));
        let name = changes.iter().find(|c| c.declaration == "a.b.Box.name").expect("a.b.Box.name");
        assert_eq!(name.site.file, format!("{}/src/named.ft", root.join("new").display()));
        assert_eq!(name.old.as_ref().unwrap().file, format!("{}/src/named.ft", root.join("old").display()));
        assert_eq!(compare(&side("old", "tests.check", "tests/check.ft"), &side("new", "tests.check", "tests/check.ft")), vec![]);
    }

    #[test]
    fn heads_render_without_layout() {
        let parsed = fortis_syntax::parse_module("class Box[T] implements Shape {\n  export x: Int\n}\n").unwrap();
        let tree = N::new(&parsed.root, &parsed.toks);
        let class = tree.find("classDecl").unwrap();
        let head: Vec<&Token> = class.tokens().into_iter().take_while(|t| t.text != "{").collect();
        assert_eq!(render(&head), "class Box[T] implements Shape");
    }
}
