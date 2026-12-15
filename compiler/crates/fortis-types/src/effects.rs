//! Effect summaries (DEL-19): a port of checker/effects.py.

use std::collections::{BTreeMap, BTreeSet};

use fortis_diag::paths::shown;
use fortis_syntax::Token;
use crate::types::FailureSet;

pub const EFFECTS: &[&str] = &["alloc", "io", "mutate", "nondet", "suspend", "block", "fail", "recovers"];
pub const PURE_FORBIDS: &[&str] = &["io", "mutate", "nondet", "suspend", "block"];
pub const AUTHORITIES: &[&str] = &["FileSystem", "Network", "Clock", "Random", "Environment", "Process", "Supervisor", "Console", "SecretAccess", "RawSql"];

/// The effects a standard package's data may give an operation, in the order a summary adds them; `fail`, `suspend` and
/// `recovers` change a function's type, so only its modifiers give them (11.2).
pub const DECLARABLE: &[&str] = &["nondet", "block", "mutate", "alloc", "io"];

/// A modifier and the effect it permits (11.2): `forbids` of that effect beside the modifier is a contradiction (11.5).
pub const PERMITS: &[(&str, &str)] = &[("async", "suspend"), ("try", "fail"), ("recovers", "recovers")];

/// One contradiction among a declaration's claims (11.5, E-EFF-050): its kind (`pure` beside a required capability,
/// a modifier beside `forbids` of the effect it permits, or one authority both required and excluded: "pure",
/// "forbids", "excludes"), the origins of its two sides (a contract's name, or "" for a function's written modifiers),
/// the claim (the capability or the modifier) and the effect.
pub struct Contradiction {
    pub kind: &'static str,
    pub first: String,
    pub second: String,
    pub claim: String,
    pub effect: String,
}

/// The contradictions among a declaration's claims (11.5, E-EFF-050), shared by the contract check and the function
/// check: a port of checker/effects.py `contract_contradictions`. `parts` lists (origin, items), items being a
/// contract's `modifiers`, `forbids`, `requires` and `excludes`. With `skip_own`, a pair whose two sides are one
/// contract's is left out, since that contract's own check reports it. Each is listed once, the written modifiers'
/// side first.
pub fn contract_contradictions(parts: &[(String, BTreeMap<String, BTreeSet<String>>)], skip_own: bool) -> Vec<Contradiction> {
    let empty = BTreeSet::new();
    let get = |m: &'_ BTreeMap<String, BTreeSet<String>>, k: &str| -> BTreeSet<String> { m.get(k).unwrap_or(&empty).clone() };
    let mut out = vec![];
    let mut seen: BTreeSet<(&'static str, String, String)> = BTreeSet::new();
    for (oa, a) in parts {
        for (ob, b) in parts {
            if skip_own && !oa.is_empty() && oa == ob {
                continue;
            }
            let (amods, areq) = (get(a, "modifiers"), get(a, "requires"));
            let (bforbids, breq, bexcl) = (get(b, "forbids"), get(b, "requires"), get(b, "excludes"));
            let mut found: Vec<(&'static str, String, String)> = vec![];
            if amods.contains("pure") {
                found.extend(breq.iter().map(|cap| ("pure", cap.clone(), "io".to_string())));
            }
            for (m, e) in PERMITS {
                if amods.contains(*m) && bforbids.contains(*e) {
                    found.push(("forbids", m.to_string(), e.to_string()));
                }
            }
            found.extend(areq.intersection(&bexcl).map(|cap| ("excludes", cap.clone(), "io".to_string())));
            for (kind, claim, effect) in found {
                if seen.insert((kind, ob.clone(), claim.clone())) {
                    out.push(Contradiction { kind, first: oa.clone(), second: ob.clone(), claim, effect });
                }
            }
        }
    }
    out
}

/// An operation as the effect data names it: (module, owner or None for a free function, name).
pub type OpKey = (String, Option<String>, String);

/// Every standard package's effect data (reference/library/effects/<package>.json; D-112), read once per process: the
/// one source, shared with checker/effects.py, for the effects a trusted operation's signature cannot show. Malformed
/// data stops the checker.
pub fn effect_data() -> &'static BTreeMap<OpKey, Vec<String>> {
    static D: std::sync::OnceLock<BTreeMap<OpKey, Vec<String>>> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let dir = fortis_names::library::repo_root().join("reference").join("library").join("effects");
        let packages: Vec<String> = fortis_names::compat::set().1.into_keys().collect();
        load_effect_data(&dir, &packages).unwrap_or_else(|e| panic!("{e}"))
    })
}

/// The failure kinds of the core operations no signature lists (LR 6.4, 6.13, 8.1; X-1401), from
/// reference/library/failure-kinds.json, which the reference checker reads too (checker/effects.py `failure_kinds`):
/// each fallible built-in conversion's kinds by its row's kind, and each operator's checked operation.
type FailureKinds = (BTreeMap<String, Vec<String>>, BTreeMap<String, String>, BTreeMap<String, Vec<String>>);

fn failure_kinds() -> &'static FailureKinds {
    use fortis_diag::Json;
    static DATA: std::sync::OnceLock<FailureKinds> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        let path = fortis_names::library::repo_root().join("reference/library/failure-kinds.json");
        let data = Json::parse(&std::fs::read_to_string(path).expect("failure kinds")).expect("failure kind JSON");
        assert_eq!(data.get("schema").and_then(Json::as_str), Some("fortis.failure-kinds/v1"));
        let Some(Json::Obj(rows)) = data.get("conversions") else { panic!("failure kind conversions") };
        let conversions = rows.iter().map(|(kind, kinds)| (kind.clone(), kinds.as_arr().expect("kinds").iter().map(|k| k.as_str().expect("kind").to_string()).collect())).collect();
        let Some(Json::Obj(rows)) = data.get("operators") else { panic!("failure kind operators") };
        let operators = rows.iter().map(|(op, name)| (op.clone(), name.as_str().expect("checked operation").to_string())).collect();
        let Some(Json::Obj(rows)) = data.get("results") else { panic!("failure kind results") };
        let results = rows.iter().map(|(operation, kinds)| (operation.clone(), kinds.as_arr().expect("kinds").iter().map(|k| k.as_str().expect("kind").to_string()).collect())).collect();
        (conversions, operators, results)
    })
}

/// The failure set of a fallible conversion of row `kind` (6.13; X-1401): closed, the row's kinds, for a built-in row;
/// open for a kind the data does not name, a conversion a type declares.
pub fn conversion_failures(kind: &str) -> crate::types::FailureSet {
    match failure_kinds().0.get(kind) {
        Some(kinds) => crate::types::FailureSet { identities: kinds.iter().cloned().collect(), open: false },
        None => crate::types::FailureSet::open(),
    }
}

/// The checked operation an operator of a checked region is (`+` is `add`, 6.4), or None.
pub fn checked_operation(op: &str) -> Option<&'static str> {
    failure_kinds().1.get(op).map(String::as_str)
}

/// The failure set of the `Failure` a prelude operation returns as a value (`Failures.aggregate`, 10.6; X-1401), or
/// None where the data names none.
pub fn result_failures(operation: &str) -> Option<crate::types::FailureSet> {
    failure_kinds().2.get(operation).map(|kinds| crate::types::FailureSet { identities: kinds.iter().cloned().collect(), open: false })
}

/// Current target patterns which are not inline (X-812), shared with the reference checker.
pub fn lowering_allocates(pattern: &str) -> bool {
    use fortis_diag::Json;
    static DATA: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        let path = fortis_names::library::repo_root().join("reference/library/lowering-effects.json");
        let data = Json::parse(&std::fs::read_to_string(path).expect("lowering effects")).expect("lowering effect JSON");
        assert_eq!(data.get("schema").and_then(Json::as_str), Some("fortis.lowering-effects/v1"));
        data.get("allocating").and_then(Json::as_arr).expect("allocating patterns").iter()
            .map(|row| row.as_str().expect("allocation pattern").to_string()).collect()
    }).contains(pattern)
}

/// Dependent operations derived from Fortis library bodies; source freshness is checked by both unit suites.
type ParametricRows = BTreeMap<OpKey, Vec<(String, String, BTreeMap<String, String>)>>;

pub fn parametric_data() -> &'static ParametricRows { &parametric_metadata().1 }
pub fn parametric_modules() -> &'static BTreeSet<String> { &parametric_metadata().0 }

fn parametric_metadata() -> &'static (BTreeSet<String>, ParametricRows) {
    use fortis_diag::Json;
    static DATA: std::sync::OnceLock<(BTreeSet<String>, ParametricRows)> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        let path = fortis_names::library::repo_root().join("reference/library/parametric-effects.json");
        let data = Json::parse(&std::fs::read_to_string(path).expect("parametric effects")).expect("parametric effect JSON");
        assert_eq!(data.get("schema").and_then(Json::as_str), Some("fortis.parametric-effects/v1"));
        let mut out: ParametricRows = BTreeMap::new();
        let intrinsic_path = fortis_names::library::repo_root().join("reference/library/intrinsic-terms.json");
        let intrinsic = Json::parse(&std::fs::read_to_string(intrinsic_path).expect("intrinsic terms")).expect("intrinsic term JSON");
        assert_eq!(intrinsic.get("schema").and_then(Json::as_str), Some("fortis.intrinsic-terms/v1"));
        for row in data.get("operations").and_then(Json::as_arr).expect("operations").iter()
            .chain(intrinsic.get("operations").and_then(Json::as_arr).expect("intrinsic operations")) {
            let r = row.as_arr().expect("operation");
            assert_eq!(r.len(), 6);
            let text = |i: usize| r[i].as_str().filter(|s| !s.is_empty()).expect("dependent operation name").to_string();
            let owner = match &r[1] { Json::Null => None, _ => Some(text(1)) };
            let Json::Obj(claims) = &r[5] else { panic!("claims") };
            let claims = claims.iter().map(|(effect, claim)| {
                assert!(EFFECTS.contains(&effect.as_str()));
                (effect.clone(), claim.as_str().expect("claim").to_string())
            }).collect();
            out.entry((text(0), owner, text(2))).or_default().push((text(3), text(4), claims));
        }
        let Json::Obj(sources) = data.get("sources").expect("sources") else { panic!("sources") };
        let modules = sources.keys().map(|p| p.trim_start_matches("library/").trim_end_matches(".ft").replace('/', ".")).collect();
        (modules, out)
    })
}

/// The standard package a module belongs to: the longest package name that is the module or prefixes it.
pub fn owning_package<'p>(module: &str, packages: &'p [String]) -> Option<&'p String> {
    packages.iter().filter(|p| module == p.as_str() || module.starts_with(&format!("{p}."))).max_by_key(|p| p.len())
}

/// Read the effect data of `dir`: one file per standard package, `<package>.json`, holding rows for that package's
/// modules only.
pub fn load_effect_data(dir: &std::path::Path, packages: &[String]) -> Result<BTreeMap<OpKey, Vec<String>>, String> {
    use fortis_diag::Json;
    let mut rows = BTreeMap::new();
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("effect data {}: {e}", shown(&dir)))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|f| f.ends_with(".json"))
        .collect();
    files.sort();
    for f in files {
        let where_ = format!("effect data {f}");
        let text = std::fs::read_to_string(dir.join(&f)).map_err(|e| format!("{where_}: {e}"))?;
        let d = Json::parse(&text).map_err(|e| format!("{where_}: {e}"))?;
        let keys_ok = |j: &Json, allowed: &[&str]| matches!(j, Json::Obj(m) if m.keys().all(|k| allowed.contains(&k.as_str())));
        if d.get("schema").and_then(|s| s.as_str()) != Some("fortis.effects/v1") || !keys_ok(&d, &["schema", "package", "about", "operations"]) {
            return Err(format!("{where_}: not a fortis.effects/v1 document"));
        }
        let pkg = d.get("package").and_then(|p| p.as_str()).unwrap_or("").to_string();
        if !packages.contains(&pkg) || f != format!("{pkg}.json") {
            return Err(format!("{where_}: names package {pkg:?}, which is not a standard package of the compatibility set or not the file's name"));
        }
        let ops = d.get("operations").and_then(|o| o.as_arr()).ok_or_else(|| format!("{where_}: no operations list"))?;
        for r in ops {
            let has = |k: &str| r.get(k).is_some();
            if !keys_ok(r, &["module", "owner", "name", "effects", "why"]) || !(has("module") && has("owner") && has("name") && has("effects")) {
                return Err(format!("{where_}: a row needs module, owner, name and effects (and may give why): {}", r.to_line()));
            }
            let module = r.get("module").and_then(|m| m.as_str()).unwrap_or("");
            if owning_package(module, packages) != Some(&pkg) {
                return Err(format!("{where_}: module {module:?} is not one of package {pkg}'s"));
            }
            let owner = match r.get("owner") {
                Some(Json::Null) => None,
                Some(Json::Str(o)) if !o.is_empty() => Some(o.clone()),
                _ => return Err(format!("{where_}: malformed owner, name or why in {}", r.to_line())),
            };
            let name = match r.get("name") {
                Some(Json::Str(n)) if !n.is_empty() => n.clone(),
                _ => return Err(format!("{where_}: malformed owner, name or why in {}", r.to_line())),
            };
            if r.get("why").map_or(false, |w| w.as_str().is_none()) {
                return Err(format!("{where_}: malformed owner, name or why in {}", r.to_line()));
            }
            let effs: Vec<String> = r.get("effects").and_then(|e| e.as_arr()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let n_given = r.get("effects").and_then(|e| e.as_arr()).map_or(0, |a| a.len());
            let distinct: std::collections::BTreeSet<&String> = effs.iter().collect();
            if effs.len() != n_given || distinct.len() != effs.len() || effs.iter().any(|e| !DECLARABLE.contains(&e.as_str())) || r.get("effects").and_then(|e| e.as_arr()).is_none() {
                return Err(format!("{where_}: {module} {}.{name}: effects must be a list of distinct {}", owner.clone().unwrap_or("None".into()), DECLARABLE.join(", ")));
            }
            // an operation that has none of the effects says so, and why: every trusted operation has its row, so a
            // missing one is never read as "none" (D-3140)
            if effs.is_empty() && r.get("why").and_then(|w| w.as_str()).map_or(true, |w| w.trim().is_empty()) {
                return Err(format!("{where_}: {module} {}.{name}: an empty effects list needs its why, the reason the operation has none", owner.clone().unwrap_or("None".into())));
            }
            let key = (module.to_string(), owner.clone(), name.clone());
            if rows.contains_key(&key) {
                return Err(format!("{where_}: {module} {}.{name} is listed twice", owner.unwrap_or("None".into())));
            }
            rows.insert(key, DECLARABLE.iter().filter(|e| effs.iter().any(|x| x == *e)).map(|e| e.to_string()).collect());
        }
    }
    Ok(rows)
}

#[derive(Clone, Debug, Default)]
pub struct Deferred {
    pub pool_safe: bool,
    /// the parameter values (`$callable:p`, `$future:p`) whose own proofs the pool proof still waits on: a
    /// parameter's value is proved where the call binds it (12.5; D-1612)
    pub pool_params: BTreeSet<String>,
    pub poll: Summary,
    pub destroy: Summary,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub cancels: bool,
    pub cancel_params: BTreeSet<String>,
    pub cancel_guards: Vec<(crate::types::Type, bool, BTreeSet<String>)>,
    /// effect -> "proved" | "trusted", in the order effects were first added
    pub effects: Vec<(String, String)>,
    pub footprint: BTreeSet<String>,
    /// effect, or `fail IDENTITY` -> the first token that introduced it
    pub sites: BTreeMap<String, Token>,
    pub authorities: BTreeSet<String>,
    /// Opaque permissions: every authority except these; None is an exact summary.
    pub authority_exclusions: Option<BTreeSet<String>>,
    pub auth_paths: BTreeSet<String>,
    pub needs_auth: bool,
    pub terms: BTreeMap<(String, String), BTreeMap<String, String>>,
    /// effects that are not certain (PROG-DIA-02, X-132): `possible` when only a callback's type permits the
    /// effect, `unknown` when it comes through a foreign `trusted` function that does not claim its absence; an
    /// effect absent here is certain (proved, or declared by a trusted summary)
    pub uncertain: BTreeMap<String, String>,
    pub failures: FailureSet,
    pub returned: Option<crate::types::Type>,
}

impl Summary {
    /// Add an effect that is not certain; a certain occurrence of the same effect, before or after, wins.
    pub fn add_uncertain(&mut self, effect: &str, label: &str, kind: &str, tok: Option<&Token>) {
        if effect == "fail" { self.fail(&FailureSet::open(), tok); }
        let certain = self.has(effect) && !self.uncertain.contains_key(effect);
        self.add_keeping(effect, label, tok);
        if !certain {
            let k = self.uncertain.entry(effect.to_string()).or_insert_with(|| kind.to_string());
            // a possible effect is stronger evidence than an unknown one
            if kind == "possible" {
                *k = kind.to_string();
            }
        }
    }
    /// The status a claim excluding `effect` has (Programme 7.1): violated, unproved or unknown.
    pub fn status(&self, effect: &str) -> &'static str {
        match self.uncertain.get(effect).map(|s| s.as_str()) {
            Some("possible") => "unproved",
            Some(_) => "unknown",
            None => "violated",
        }
    }
    pub fn has(&self, e: &str) -> bool {
        self.effects.iter().any(|(k, _)| k == e)
    }
    pub fn add(&mut self, effect: &str, label: &str, tok: Option<&Token>) {
        if effect == "fail" { self.fail(&FailureSet::open(), tok); }
        self.uncertain.remove(effect);
        self.add_keeping(effect, label, tok);
    }
    pub fn fails_with(&mut self, fs: &FailureSet, tok: Option<&Token>, label: &str) {
        self.uncertain.remove("fail");
        self.add_keeping("fail", label, tok);
        self.fail(fs, tok);
    }
    fn fail(&mut self, fs: &FailureSet, tok: Option<&Token>) {
        self.failures = self.failures.join(fs);
        if let Some(t) = tok {
            self.fail_sites(fs, t);
        }
    }
    /// `tok` is where each of these failures enters the function, unless an earlier token is (D-2325).
    pub fn fail_sites(&mut self, fs: &FailureSet, tok: &Token) {
        for identity in fs.identities.iter().map(String::as_str).chain(fs.open.then_some("...")) {
            self.sites.entry(format!("fail {identity}")).or_insert_with(|| tok.clone());
        }
    }
    /// The first place in the source where a failure that `bound` leaves out enters the function (E-EFF-060; D-2325); the
    /// first failure's when none is known.
    pub fn site_outside(&self, bound: &FailureSet) -> Option<&Token> {
        let outside = self.failures.identities.difference(&bound.identities).map(String::as_str).chain(self.failures.open.then_some("..."));
        outside.filter_map(|i| self.sites.get(&format!("fail {i}"))).min_by_key(|t| (t.line, t.col)).or_else(|| self.sites.get("fail"))
    }
    fn add_keeping(&mut self, effect: &str, label: &str, tok: Option<&Token>) {
        match self.effects.iter_mut().find(|(k, _)| k == effect) {
            None => self.effects.push((effect.to_string(), label.to_string())),
            Some(e) => {
                if e.1 == "trusted" && label == "proved" {
                    e.1 = label.to_string();
                }
            }
        }
        if let Some(t) = tok {
            self.sites.entry(effect.to_string()).or_insert_with(|| t.clone());
        }
    }
    pub fn imports(&mut self, other: &Summary, tok: Option<&Token>, skip: &[&str]) {
        self.cancel_params.extend(other.cancel_params.iter().cloned());
        for guard in &other.cancel_guards { if !self.cancel_guards.contains(guard) { self.cancel_guards.push(guard.clone()); } }
        self.cancels |= other.cancels;
        let (saved_failures, open_site) = (self.failures.clone(), self.sites.contains_key("fail ..."));
        for (e, lab) in &other.effects {
            if !skip.contains(&e.as_str()) {
                match other.uncertain.get(e) {
                    Some(kind) => self.add_uncertain(e, lab, kind, tok),
                    None => self.add(e, lab, tok),
                }
            }
        }
        // the loop's `fail` is any failure's; what `other` fails with is known, and so is where each enters
        self.failures = saved_failures;
        if !open_site {
            self.sites.remove("fail ...");
        }
        if !skip.contains(&"fail") {
            self.fail(&other.failures, tok);
        }
        self.authorities.extend(other.authorities.iter().cloned());
        if let Some(excluded) = &other.authority_exclusions {
            self.authority_exclusions = Some(match &self.authority_exclusions {
                None => excluded.clone(), Some(own) => own.intersection(excluded).cloned().collect(),
            });
        }
        self.auth_paths.extend(other.auth_paths.iter().cloned());
        self.needs_auth = self.needs_auth || other.needs_auth;
    }
    pub fn may_use_authority(&self, key: &str) -> bool {
        self.authorities.contains(key) || self.authority_exclusions.as_ref().is_some_and(|excluded| !excluded.contains(key))
    }
    pub fn remove(&mut self, e: &str) {
        if e == "fail" {
            self.failures = FailureSet::default();
            self.sites.retain(|k, _| !k.starts_with("fail "));
        }
        self.effects.retain(|(k, _)| k != e);
        self.sites.remove(e);
        self.uncertain.remove(e);
    }
    pub fn effect_set(&self) -> BTreeSet<String> {
        self.effects.iter().map(|(k, _)| k.clone()).collect()
    }
}

impl Summary {
    /// Equality in the finite summary lattice, excluding source witnesses and insertion order.
    pub fn term(&mut self, parameter: &str, operation: &str, claims: &BTreeMap<String, String>) {
        let constraints = self.terms.entry((parameter.into(), operation.into())).or_default();
        for (effect, claim) in claims {
            let old = constraints.entry(effect.clone()).or_insert_with(|| claim.clone());
            if claim < old { *old = claim.clone(); }
        }
    }

    pub fn constrain(&mut self, claims: &BTreeMap<String, String>) {
        for (parameter, operation) in self.terms.keys().cloned().collect::<Vec<_>>() {
            self.term(&parameter, &operation, claims);
        }
    }

    pub fn same_facts(&self, other: &Self) -> bool {
        self.cancel_params == other.cancel_params && self.cancel_guards.len() == other.cancel_guards.len() && self.cancel_guards.iter().all(|g| other.cancel_guards.contains(g)) && self.cancels == other.cancels && self.failures == other.failures && self.effects.iter().cloned().collect::<BTreeMap<_, _>>() == other.effects.iter().cloned().collect::<BTreeMap<_, _>>()
            && self.footprint == other.footprint && self.authorities == other.authorities
            && self.authority_exclusions == other.authority_exclusions && self.auth_paths == other.auth_paths && self.needs_auth == other.needs_auth && self.uncertain == other.uncertain && self.terms == other.terms
            && crate::future_effects::same_returned(self.returned.as_ref(), other.returned.as_ref())
    }

    /// The reference's `Summary.show()`: effects sorted, `(trusted)` marked, then the write footprint.
    pub fn show(&self) -> String {
        let mut es: Vec<&(String, String)> = self.effects.iter().collect();
        es.sort();
        let inner: Vec<String> = es.iter().map(|(e, l)| if l == "proved" { e.clone() } else { format!("{e} (trusted)") }).collect();
        let mut s = format!("{{{}}}", inner.join(", "));
        if !self.footprint.is_empty() {
            let fp: Vec<String> = self.footprint.iter().map(|f| format!("'{f}'")).collect();
            s.push_str(&format!(" footprint [{}]", fp.join(", ")));
        }
        if !self.terms.is_empty() {
            let terms: Vec<_> = self.terms.iter().map(|((parameter, operation), claims)| {
                let mut term = format!("{parameter}.{operation}");
                if !claims.is_empty() {
                    let constraints: Vec<_> = claims.iter().map(|(e, c)| format!("{e}: {c}")).collect();
                    term.push_str(&format!(" forbids {{{}}}", constraints.join(", ")));
                }
                term
            }).collect();
            s.push_str(&format!(" terms [{}]", terms.join(", ")));
        }
        if let Some(excluded) = &self.authority_exclusions {
            let names: Vec<_> = excluded.iter().map(|a| format!("'{a}'")).collect();
            s.push_str(&format!(" authority_permissions any except [{}]", names.join(", ")));
        }
        s.push_str(&crate::future_effects::returned_text(self.returned.as_ref()));
        s
    }
}

/// Every function's summary in one stable text form (compared byte for byte with checker/effects.py).
pub fn summaries_text(summaries: &std::collections::BTreeMap<String, Summary>) -> String {
    let mut out = String::new();
    for (label, s) in summaries {
        let auth: Vec<String> = s.authorities.iter().map(|a| format!("'{a}'")).collect();
        out.push_str(&format!("{label}: {} authorities [{}] needs_auth {} fails {}\n", s.show(), auth.join(", "), if s.needs_auth { "True" } else { "False" }, s.failures.show()));
    }
    out
}

/// The summary of a trusted (bodiless) library signature: `name` of `owner` (None for a free function) declared in
/// `module`, with the Authority types its parameters take.
pub fn library_summary(module: Option<&str>, owner: Option<&str>, name: &str, modifiers: &[String], implements_authority: bool, receiver: Option<&str>, authority_params: &BTreeSet<String>) -> Summary {
    let mut s = Summary { cancels: module == Some("fortis.prelude") && owner.is_none() && name == "checkpoint", ..Summary::default() };
    if let Some(module) = module {
        if let Some(terms) = parametric_data().get(&(module.into(), owner.map(str::to_string), name.into())) {
            for (parameter, operation, claims) in terms { s.term(parameter, operation, claims); }
        }
    }

    let has = |m: &str| modifiers.iter().any(|x| x == m);
    if has("try") {
        s.add("fail", "trusted", None);
    }
    if has("async") {
        s.add("suspend", "trusted", None);
    }
    if has("recovers") {
        s.add("recovers", "trusted", None);
    }
    if let Some(module) = module {
        if let Some(effs) = effect_data().get(&(module.to_string(), owner.map(|o| o.to_string()), name.to_string())) {
            for e in effs {
                s.add(e, "trusted", None);
                if e == "io" {
                    s.needs_auth = true;
                }
            }
        }
    }
    // a method of a capability or authority, or an operation that takes one, performs I/O through it (11.6; D-112)
    if !has("pure") && ((implements_authority && receiver.is_some()) || !authority_params.is_empty()) {
        s.add("io", "trusted", None);
        s.needs_auth = true;
        s.authorities.extend(authority_params.iter().cloned());
        if implements_authority && receiver.is_some() { if let Some(owner) = owner { s.authorities.insert(owner.into()); } }
    }
    if module == Some("fortis.host") && owner == Some("File") {
        s.needs_auth = false; // the opened handle retains its source authority (X-812)
        s.authorities.insert("FileSystem".into());
    }
    if module == Some("fortis.http.client") && owner == Some("Client") && s.has("io") {
        s.needs_auth = false; // a client retains the authority of the Network it came from, as a File does (R13, X-932)
        s.authorities.insert("Network".into());
    }
    if module == Some("fortis.security.testing") && owner == Some("TestIssuer") && s.has("io") {
        s.needs_auth = false; // a test's issuer retains the Network it was started on, as a client does (X-1417; D-2872)
        s.authorities.insert("Network".into());
    }
    if module == Some("fortis.mail") && owner == Some("Mailer") && s.has("io") {
        s.needs_auth = false; // a mailer retains the authority of the Network and the Clock it came from, as a client does (X-1419)
        s.authorities.insert("Network".into());
        s.authorities.insert("Clock".into());
    }
    if receiver == Some("editable self") && !has("pure") {
        s.footprint.insert("self".into());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &std::path::Path, f: &str, text: &str) {
        std::fs::write(dir.join(f), text).unwrap();
    }

    /// The shipped data is well formed and moves the old tables' rows: spot checks of each effect.
    #[test]
    fn the_shipped_data_loads() {
        let d = effect_data();
        let get = |m: &str, o: Option<&str>, n: &str| d.get(&(m.to_string(), o.map(|x| x.to_string()), n.to_string())).cloned().unwrap_or_default();
        assert_eq!(get("fortis.host", Some("Clock"), "now"), vec!["nondet"]);
        assert_eq!(get("fortis.prelude", Some("Mutex"), "lockBlocking"), vec!["block"]);
        assert_eq!(get("fortis.host", Some("FileSystem"), "readText"), vec!["block", "alloc"]);
        assert_eq!(get("fortis.prelude", Some("AtomicInt"), "store"), vec!["mutate"]);
        assert_eq!(get("fortis.prelude", None, "annotate"), vec!["alloc"]);
        assert!(get("fortis.prelude", Some("List"), "count").is_empty());
    }

    /// Every row names an operation its module declares in the reference library (library_check.py also checks that a
    /// core module's is a `trusted` intrinsic, without a Fortis body).
    #[test]
    fn every_row_names_a_library_operation() {
        let lib = fortis_names::Library::new();
        for (module, owner, name) in effect_data().keys() {
            let m = lib.modules.get(module).unwrap_or_else(|| panic!("effect data names module {module}, which the reference library lacks"));
            let found = match owner {
                Some(o) => m.decls.get(o).map_or(false, |d| d.members.contains(name)),
                None => m.decls.get(name).map_or(false, |d| d.kind == "func"),
            };
            assert!(found, "effect data names {module} {}.{name}, which the module does not declare", owner.clone().unwrap_or_default());
        }
    }

    /// Malformed data is refused, naming the file.
    #[test]
    fn malformed_data_is_refused() {
        let dir = std::env::temp_dir().join(format!("fortis-effects-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pk = vec!["fortis".to_string(), "fortis.runtime".to_string()];
        let row = |r: &str| format!("{{\"schema\": \"fortis.effects/v1\", \"package\": \"fortis\", \"operations\": [{r}]}}");
        let cases = [
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["nondet"]}"#), true),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["fail"]}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": []}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": [], "why": " "}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": [], "why": "reads a register"}"#), true),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": "alloc"}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.runtime", "owner": "App", "name": "run", "effects": ["block"]}"#), false),
            ("fortis.json", row(r#"{"module": "acme.app", "owner": null, "name": "go", "effects": ["io"]}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["nondet"], "extra": 1}"#), false),
            ("fortis.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["nondet"]}, {"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["alloc"]}"#), false),
            ("acme.json", row(r#"{"module": "fortis.host", "owner": "Clock", "name": "now", "effects": ["nondet"]}"#), false),
        ];
        for (i, (f, text, ok)) in cases.iter().enumerate() {
            for e in std::fs::read_dir(&dir).unwrap() {
                std::fs::remove_file(e.unwrap().path()).unwrap();
            }
            write(&dir, f, text);
            assert_eq!(load_effect_data(&dir, &pk).is_ok(), *ok, "case {i}: {text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Cancellation facts derived from the same library bodies as the parametric effects.
pub fn cancellation_data() -> &'static BTreeMap<OpKey, Summary> {
    use fortis_diag::Json;
    use crate::types::{Type, NamedT};
    fn ty(value: &Json) -> Type {
        let a = value.as_arr().expect("cancellation type");
        match a[0].as_str().unwrap() {
            "parameter" => Type::TypeParam(a[1].as_str().unwrap().into()),
            "named" => Type::Named(NamedT { name: a[1].as_str().unwrap().into(), args: a[2].as_arr().unwrap().iter().map(ty).collect(), package: a[3].as_str().unwrap().into(), origin: String::new(), failures: None, deferred: None }),
            "optional" => Type::Optional(Box::new(ty(&a[1]))),
            "tuple" => Type::Tuple(a[1].as_arr().unwrap().iter().map(ty).collect()),
            "record" => Type::Record(a[1].as_arr().unwrap().iter().map(|v| { let v = v.as_arr().unwrap(); (v[0].as_str().unwrap().into(), ty(&v[1])) }).collect()),
            _ => panic!("unsupported cancellation type"),
        }
    }
    fn names(v: &Json) -> BTreeSet<String> { v.as_arr().unwrap().iter().map(|x| x.as_str().unwrap().into()).collect() }
    static DATA: std::sync::OnceLock<BTreeMap<OpKey, Summary>> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        let path = fortis_names::library::repo_root().join("reference/library/parametric-effects.json");
        let document = Json::parse(&std::fs::read_to_string(path).expect("parametric effects")).expect("parametric JSON");
        let mut out = BTreeMap::new();
        for row in document.get("cancellation").and_then(Json::as_arr).into_iter().flatten() {
            let r = row.as_arr().unwrap();
            let guards = r[5].as_arr().unwrap().iter().map(|g| { let g = g.as_arr().unwrap(); (ty(&g[0]), g[1].as_bool().unwrap(), names(&g[2])) }).collect();
            out.insert((r[0].as_str().unwrap().into(), r[1].as_str().map(str::to_string), r[2].as_str().unwrap().into()), Summary { cancels: r[3].as_bool().unwrap(), cancel_params: names(&r[4]), cancel_guards: guards, ..Summary::default() });
        }
        out
    })
}
