//! Name resolution over parse trees (Language Reference 4.3-4.5; DEL-06/DEL-07): a port of the `Resolver` of
//! conformance/tools/names.py. Scopes live in an arena; a lambda's scope records the scope enclosing it, so an
//! uncaptured outer name is E-FUN-011 rather than E-NAM-001.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use fortis_diag::{Json, Record};
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{declarations, imports, DeclInfo, C, N};
use fortis_syntax::{parse_from, Parsed};

use crate::library::{members_of, Library, LibraryModule};
use crate::reading;

/// The entry point's modifiers (LR 4.6): the four forms, each of which may also carry `recovers` (X-155); the
/// grammar's modifier order is async, try, recovers.
pub const ENTRY_FORMS: &[&str] = &["", "async", "try", "async try", "recovers", "async recovers", "try recovers", "async try recovers"];

/// The declaration heads whose kit this toolchain does not install (LR 16, Platform 1.2; X-231): (head word,
/// kit, the package that defines it). The Dependency injection kit's `context` is installed (fortis-di), and so is
/// the Runtime host kit's `application` (fortis-di `application`; v0.3 R2, X-895).
const UNINSTALLED_HEADS: &[(&str, &str, &str)] = &[
    ("model", "Data", "fortis.data"),
    ("explore", "Developer tooling", ""),
    ("view", "Web UI", "fortis.web.ssr"),
    ("component", "Web UI", "fortis.web.components"),
];

/// A top-level `application` head (Platform 2.3), whose name the class it elaborates to declares.
pub fn is_application(d: &DeclInfo) -> bool {
    // the `application` head's word is a direct token of the head (X-891)
    d.kind == "head" && fortis_di::application::is_application(d.node)
}

/// What a check collects beside its records: whether the unused imports are errors, those, and the warnings on a lone
/// module's error codes.
type Lints = (bool, Vec<Record>, Vec<Record>);

thread_local! {
    static IMPORT_LINTS: RefCell<Option<Lints>> = const { RefCell::new(None) };
}

/// Collect lints separately, so they cannot stop an intermediate checking pass. The unused imports are given when nothing
/// else is wrong; the warnings on a lone module's error codes (10.3; X-1364) are given either way, as a package gives
/// them (`PackageSet::warning_records`).
pub fn with_import_lints(strict: bool, check: impl FnOnce() -> Vec<Record>) -> Vec<Record> {
    struct Restore(Option<Lints>);
    impl Drop for Restore {
        fn drop(&mut self) { IMPORT_LINTS.with(|slot| { slot.replace(self.0.take()); }); }
    }
    let _restore = Restore(IMPORT_LINTS.with(|slot| slot.replace(Some((strict, vec![], vec![])))));
    let mut records = check();
    if !records.iter().any(|r| r.severity == "error") {
        IMPORT_LINTS.with(|slot| { records.append(&mut slot.borrow_mut().as_mut().unwrap().1); });
    }
    IMPORT_LINTS.with(|slot| { records.append(&mut slot.borrow_mut().as_mut().unwrap().2); });
    records
}

/// The collector this thread's checks publish their import lints to: None outside `with_import_lints`, else its
/// `strict`. A check on another thread opens its own (`collecting_import_lints`) and hands them back here.
pub fn import_lints_collector() -> Option<bool> {
    IMPORT_LINTS.with(|slot| slot.borrow().as_ref().map(|(strict, _, _)| *strict))
}

/// `check` with a collector of its own, as `collector` (from `import_lints_collector`) describes the caller's: its
/// value, and the unused imports and the error-code warnings its checks published, for `publish_collected_lints`.
pub fn collecting_import_lints<T>(collector: Option<bool>, check: impl FnOnce() -> T) -> (T, Vec<Record>, Vec<Record>) {
    struct Restore(Option<Lints>);
    impl Drop for Restore {
        fn drop(&mut self) { IMPORT_LINTS.with(|slot| { slot.replace(self.0.take()); }); }
    }
    let restore = Restore(IMPORT_LINTS.with(|slot| slot.replace(collector.map(|strict| (strict, vec![], vec![])))));
    let value = check();
    let (records, codes) = IMPORT_LINTS.with(|slot| slot.borrow_mut().take()).map_or((vec![], vec![]), |(_, records, codes)| (records, codes));
    drop(restore);
    (value, records, codes)
}

/// The lints a check on another thread collected (`collecting_import_lints`), published to this thread's collector
/// as that check would have published them here.
pub fn publish_collected_lints(records: Vec<Record>, codes: Vec<Record>) {
    IMPORT_LINTS.with(|slot| {
        if let Some((_, mine, my_codes)) = slot.borrow_mut().as_mut() {
            mine.extend(records);
            my_codes.extend(codes);
        }
    });
}

/// A caller computing its own per-package lint policy must not publish into an outer collector.
pub fn without_import_lints<T>(check: impl FnOnce() -> T) -> T {
    struct Restore(Option<Lints>);
    impl Drop for Restore {
        fn drop(&mut self) { IMPORT_LINTS.with(|slot| { slot.replace(self.0.take()); }); }
    }
    let _restore = Restore(IMPORT_LINTS.with(|slot| slot.replace(None)));
    check()
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub kind: String,
    pub members: BTreeSet<String>,
    pub origin: String,
    pub module: Option<String>,
    pub has_module: bool,
    pub path: String,
    pub used: Rc<Cell<bool>>,
    pub test_only: bool,
}

fn info(kind: &str) -> Info {
    Info { kind: kind.to_string(), ..Default::default() }
}

struct Scope {
    parent: Option<usize>,
    names: BTreeMap<String, Info>,
    lambda_outer: Option<usize>,
    infer_captures: bool,
}

pub struct Resolver<'l> {
    lib: &'l Library,
    file: String,
    /// The module is checked on its own, as the entry module of an implicit one-module application (D-51.2);
    /// a module of a package is judged by the manifest's `entry` instead (resolve.rs `check_entry`).
    entry: bool,
    pub records: Vec<Record>,
    scopes: Vec<Scope>,
    module_scope: usize,
    enum_variants: BTreeSet<String>,
    test_scope: bool,
    pub defer_import_lints: bool,
    class_patterns: Vec<(usize, Token, bool)>,
    /// bare names the typer may read as variants of their expected enum (9.7): each with whether a variant of an enum
    /// in scope declared the name, which the typer may still read as another enum's (D-905, D-917)
    bare_names: Vec<((usize, usize), Record, bool)>,
    test_module: bool,
    import_bindings: Vec<(String, String, Token, Rc<Cell<bool>>)>,
    /// (name, module path, binding's use) of each braced import that may bring extension methods (LR 9.9; X-1403): the
    /// typer marks it used when a call resolves to one
    pub extension_imports: Vec<(String, String, Rc<Cell<bool>>)>,
    /// the warnings on a lone module's error codes; a module of a package is judged with its package's other modules, and
    /// `run` and `build` judge neither
    code_lints: Vec<Record>,
}

impl<'l> Resolver<'l> {
    pub fn new(lib: &'l Library, file: &str, entry: bool) -> Resolver<'l> {
        Resolver { lib, file: file.to_string(), entry, records: vec![], scopes: vec![], module_scope: 0, enum_variants: BTreeSet::new(), test_scope: false, defer_import_lints: false, class_patterns: vec![], bare_names: vec![], test_module: lib.test_files.contains(file), import_bindings: vec![], extension_imports: vec![], code_lints: vec![] }
    }

    // A variant spelling is not a reference to an unrelated import (D-855).
    fn use_pattern_names(&mut self, pat: N<'_>, scope: usize) {
        let ts = pat.direct_tokens();
        if ts.first().is_some_and(|t| t.text == "is") && ts.len() > 1 {
            self.use_name(scope, ts[1]);
        } else if ts.first().is_some_and(|t| t.kind == Kind::Upper) {
            self.class_patterns.push((scope, ts[0].clone(), self.test_scope));
        }
        if let Some(range) = pat.child_node("rangePattern") {
            self.resolve_expr(C::N(range), scope);
        }
        if let Some(fields) = pat.child_node("patternFields") {
            for field in fields.child_nodes("patternField") {
                if let Some(sub) = field.find("pattern") {
                    self.use_pattern_names(sub, scope);
                }
            }
        }
        for sub in pat.child_nodes("pattern") {
            self.use_pattern_names(sub, scope);
        }
    }

    fn use_name(&mut self, scope: usize, tok: &Token) -> Option<Info> {
        let info = self.lookup(scope, &tok.text)?.clone();
        info.used.set(true);
        if info.test_only && !(self.test_scope || self.test_module) {
            let path = if info.path.is_empty() { &info.origin } else { &info.path };
            let name = &tok.text;
            self.rec("E-TYP-120", format!("test-only import `{name}` from {path} used outside a test or property body"), "LANG-14-04", tok,
                Json::obj([("expected_type", Json::str("a test or property body")), ("actual_type", Json::str("program code")), ("primary_span", Json::str(name)), ("import", Json::str(path))]));
        }
        Some(info)
    }

    /// A call the typer resolved to an imported extension method uses the braced import that brought it (9.9; X-1403).
    pub fn use_extensions(&self, used: &BTreeSet<(String, String)>) {
        for (name, path, flag) in &self.extension_imports {
            if used.contains(&(path.clone(), name.clone())) {
                flag.set(true);
            }
        }
    }

    pub fn unused_imports(&self, strict: bool) -> Vec<Record> {
        // a package's module is named as its other records name it, however the command spelt the package (D-2363)
        let file = if self.entry { self.file.clone() } else { crate::resolve::rel(std::path::Path::new(&self.file)) };
        self.import_bindings.iter().filter(|(_, _, _, used)| !used.get()).map(|(name, path, tok, _)| {
            let mut r = Record::new("E-NAM-007", format!("unused import `{name}` from {path}"),
                "LANG-04-03", &file, tok.line, tok.col, Self::nf(name, vec![path.clone()]));
            r.severity = if strict { "error" } else { "warning" }.into();
            r
        }).collect()
    }

    fn rec(&mut self, code: &str, msg: String, rule: &str, tok: &Token, fields: Json) {
        self.records.push(Record::new(code, msg, rule, &self.file, tok.line, tok.col, fields));
    }

    fn nf(name: &str, candidates: Vec<String>) -> Json {
        Json::obj([("name", Json::str(name)), ("candidates", Json::strs(candidates))])
    }

    /// The candidates of a member a module does not declare: the members another module can name, its exported ones.
    fn exported(lm: &LibraryModule) -> Vec<String> {
        lm.decls.iter().filter(|(_, d)| d.exported).map(|(k, _)| k.clone()).collect()
    }

    fn scope(&mut self, parent: Option<usize>) -> usize {
        self.scopes.push(Scope { parent, names: BTreeMap::new(), lambda_outer: None, infer_captures: false });
        self.scopes.len() - 1
    }

    fn lookup(&self, mut s: usize, n: &str) -> Option<&Info> {
        loop {
            if let Some(i) = self.scopes[s].names.get(n) {
                return Some(i);
            }
            match self.scopes[s].parent {
                Some(p) => s = p,
                None => return None,
            }
        }
    }

    /// `n`, looked up from scope `s`, is a module-level name: a declaration, an import, a module alias or the prelude.
    fn module_level(&self, mut s: usize, n: &str) -> bool {
        loop {
            if self.scopes[s].names.contains_key(n) {
                return s == self.module_scope;
            }
            match self.scopes[s].parent {
                Some(p) => s = p,
                None => return false,
            }
        }
    }

    fn declare(&mut self, s: usize, n: &str, i: Info) {
        self.scopes[s].names.insert(n.to_string(), i);
    }

    /// An import binds `n` (LR 4.3): a name an earlier import has bound is rejected, as the package resolver
    /// rejects it (resolve.rs `check_module`); a later local declaration that collides is the declarations' check.
    fn bind_import(&mut self, bound: &mut BTreeMap<String, String>, n: &str, path: &str, tok: &Token) {
        if let Some(prev) = bound.get(n).cloned() {
            // the candidate is the first binding: a later import of the same name does not replace it (LR 4.3)
            self.rec("E-NAM-001", format!("import binds {n} twice or collides with a declaration"), "LANG-04-03", tok, Self::nf(n, vec![prev]));
            return;
        }
        bound.insert(n.to_string(), path.to_string());
    }

    /// A module checked on its own is the entry module of an implicit one-module application (`fortis run
    /// FILE.ft` runs its `main`): the `main` it declares, exported or not (X-345), must have one of the four forms of
    /// LR 4.6, each of which may also carry `recovers` (X-155), and each parameter must be one the runtime supplies by
    /// type (`E-NAM-005`, `E-NAM-006`). A module of a package is judged by the manifest's `entry` instead (resolve.rs
    /// `check_entry`); a module with no `main` function and no exported `main` is a library module (D-51.2).
    fn check_entry(&mut self, decls: &[DeclInfo]) {
        if !self.entry {
            return;
        }
        // the function named main is the entry point (LR 4.6), `export` implied. A module that has none, and exports
        // no other declaration named main, is a library module. An exported non-function main is not: the entry must
        // be a function of 4.6.
        let mains: Vec<&DeclInfo> = decls.iter().filter(|d| d.name.as_deref() == Some("main") && (d.kind == "func" || d.exported)).collect();
        let Some(main) = mains.iter().find(|d| d.kind == "func").or(mains.first()).copied() else { return };
        let form = reading::ENTRY_FORM;
        if main.kind != "func" {
            let Some(tok) = &main.token else { return };
            self.rec("E-NAM-001", format!("exported main is a {}, not one of the forms of 4.6", main.kind), "LANG-04-06", tok, Self::nf("main", vec![form.into()]));
            return;
        }
        let Some(head) = main.node.find("funcHead") else { return };
        let words = head.find("modifiers").map(|mm| mm.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let Some(sig) = head.find("funcSignature") else { return };
        let ret = sig.find("returnType").map(|r| r.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if !ENTRY_FORMS.contains(&words.as_str()) || !(ret == "Void" || ret.is_empty()) || sig.find("typeParams").is_some() || sig.find("whereClause").is_some() {
            let text = sig.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
            let Some(tok) = &main.token else { return };
            self.rec("E-NAM-001", format!("main has signature `{words} func main{text}`, not one of the forms of 4.6"), "LANG-04-06", tok, Self::nf("main", vec![form.into()]));
            return;
        }
        // the token text can match while `Void` names a module-level declaration or import. 4.6's forms use the
        // prelude's Void, and its `List[String]` the prelude's List and String (D-51.2)
        if let Some(n) = self.entry_type_shadowed(&["Void"]) {
            let Some(tok) = &main.token else { return };
            self.rec("E-NAM-001", format!("main's `{n}` is not the prelude {n}, so the signature is not one of the forms of 4.6"), "LANG-04-06", tok, Self::nf("main", vec![form.into()]));
            return;
        }
        let module_scope = self.module_scope;
        let origin = |n: &str| -> Option<String> {
            let info = self.scopes[module_scope].names.get(n)?;
            if info.kind == "module" && !info.path.is_empty() {
                return Some(format!("alias:{}", info.path));
            }
            Some(info.origin.clone())
        };
        let findings = reading::param_findings(sig, &origin);
        for (code, msg, tok, fields) in findings {
            self.rec(code, msg, "LANG-04-06", tok, fields);
        }
    }

    /// The first of 4.6's `List`, `String` and `Void` that a module-level binding has replaced. An unbound name is
    /// the prelude's when the prelude is loaded, and a missing prelude is not reported here.
    fn entry_type_shadowed(&self, which: &[&str]) -> Option<String> {
        let names = &self.scopes[self.module_scope].names;
        for &n in which {
            if let Some(info) = names.get(n) {
                if info.origin != "prelude" {
                    return Some(n.to_string());
                }
            }
        }
        None
    }

    // ---- module level -----------------------------------------------------
    pub fn resolve_module(&mut self, mtree: N) -> Vec<Record> {
        fortis_di::models::authorize_tree(&self.file, mtree);
        let m = self.scope(None);
        self.module_scope = m;
        if let Some(p) = self.lib.prelude() {
            for (n, d) in &p.decls {
                self.declare(m, n, Info { kind: d.kind.to_string(), members: d.members.clone(), origin: "prelude".into(), ..Default::default() });
                if d.kind == "enum" {
                    self.enum_variants.extend(d.members.iter().cloned());
                }
            }
        }
        let mut bound: BTreeMap<String, String> = BTreeMap::new();   // the names the imports bind: importing one name twice is an error (LR 4.3, D-51.4)
        // a file beside a package, outside its `src/` and `tests/`, is no module of it (4.2): its imports of the package
        // or of a dependency of the package can never resolve (X-1293; D-1954)
        let outside = if self.file.is_empty() { None } else { crate::project::outside_package(std::path::Path::new(&self.file)) };
        for imp in imports(mtree) {
            let path = imp.path.join(".");
            let libmod: Option<Arc<LibraryModule>> = self.lib.modules.get(&path).cloned();
            let test_only = self.lib.test_modules.contains(&path);
            // a program projection strips the test bodies that use a test-only import, and program code may not use
            // one (E-TYP-120), so it is not linted there: the full check judges it (D-914)
            // the imports the source does not write are never reported unused: the one the `application` head's
            // elaboration writes so that a test reads what a running server's client answers (R13, X-932), which the
            // generated class does not name, and the standard prelude under the alias a list literal's call names
            // (fortis-syntax `lists`; X-1379), which a module whose only literal is in a hole does not name either
            let elaborated = (path == "fortis.http.client" && imp.alias.as_deref() == Some(fortis_di::application::CLIENT_ALIAS))
                || (path == "fortis.prelude" && imp.alias.as_deref() == Some(fortis_syntax::lists::STANDARD_ALIAS));
            let linted = !(test_only && !crate::project::test_modules_included()) && !elaborated;
            if libmod.is_none() && !test_only && imp.path.first().is_some_and(|p| p == "fortis") {
                // every program depends on the standard library, and the toolchain holds all of it: a module path in the
                // `fortis` package that names none of its modules imports nothing (4.3; D-953, X-863)
                let cands = self.lib.modules.keys().filter(|k| k.starts_with("fortis.")).cloned().collect();
                self.rec("E-NAM-001", format!("there is no module {path}: the fortis package does not declare it (4.3)"), "LANG-04-03", imp.token, Self::nf(&path, cands));
            }
            if let Some(package) = outside.as_ref().filter(|_| libmod.is_none() && !test_only) {
                if let Some(owner) = crate::project::outside_import(&imp.path, package) {
                    let message = format!("{path} is in package {owner}, which this file cannot import: the file lies outside the `src/` and `tests/` of package {}, so it is no module of it (4.2)", package.0);
                    self.rec("E-NAM-001", message, "LANG-04-01", imp.token, Self::nf(&path, vec![]));
                }
            }
            match &imp.members {
                None => {
                    let alias = imp.alias.clone().unwrap_or_else(|| imp.path.last().unwrap().clone());
                    self.bind_import(&mut bound, &alias, &path, imp.token);
                    self.declare(m, &alias, Info { kind: "module".into(), module: libmod.as_ref().map(|_| path.clone()), has_module: libmod.is_some(), path: path.clone(), test_only, ..Default::default() });
                    if linted { self.import_bindings.push((alias.clone(), path.clone(), imp.token.clone(), self.scopes[m].names[&alias].used.clone())); }
                }
                Some(members) => {
                    for mm in members {
                        if libmod.as_ref().is_some_and(|lm| !lm.decls.contains_key(mm) && lm.extensions.contains(mm)) {
                            // an extension name only: it binds no name of the module's namespace, and two such imports of one
                            // name may stand together when their targets do not overlap (9.9); the typer marks it used
                            let used = Rc::new(Cell::new(false));
                            self.extension_imports.push((mm.clone(), path.clone(), used.clone()));
                            if linted { self.import_bindings.push((mm.clone(), path.clone(), imp.token.clone(), used)); }
                            continue;
                        }
                        if let Some(lm) = &libmod {
                            if !lm.decls.contains_key(mm) {
                                let cands = lm.decls.keys().cloned().collect();
                                self.rec("E-NAM-001", format!("{path} declares no {mm}"), "LANG-04-03", imp.token, Self::nf(mm, cands));
                            }
                        }
                        self.bind_import(&mut bound, mm, &path, imp.token);
                        let d = libmod.as_ref().and_then(|lm| lm.decls.get(mm)).cloned();
                        self.declare(
                            m,
                            mm,
                            Info { kind: d.as_ref().map_or("imported".into(), |d| d.kind.to_string()), members: d.as_ref().map_or_else(BTreeSet::new, |d| d.members.clone()), origin: path.clone(), test_only, ..Default::default() },
                        );
                        if libmod.as_ref().is_some_and(|lm| lm.extensions.contains(mm)) {
                            self.extension_imports.push((mm.clone(), path.clone(), self.scopes[m].names[mm].used.clone()));
                        }
                        if linted { self.import_bindings.push((mm.clone(), path.clone(), imp.token.clone(), self.scopes[m].names[mm].used.clone())); }
                        if let Some(d) = d {
                            if d.kind == "enum" {
                                self.enum_variants.extend(d.members.iter().cloned());
                            }
                        }
                    }
                }
            }
        }
        // A block uses the import that installs its binding as well as the named members (LR 3.8, 16).
        for installed in fortis_syntax::blocks::BINDINGS {
            if mtree.tokens().iter().any(|t| t.kind == Kind::Block && fortis_syntax::blocks::scan_block(&t.text, 0, t.line, t.col).is_ok_and(|b| b.tag == installed.tag)) {
                let mut bindings = self.import_bindings.iter().filter(|(_, path, _, _)| path == installed.module);
                let anchor = bindings.clone().find(|(name, _, _, _)| name == installed.anchor).or_else(|| bindings.next());
                if let Some((_, _, _, used)) = anchor {
                    used.set(true);
                }
            }
        }
        let decls = declarations(mtree);
        for d in &decls {
            // the class an `application` head elaborates to declares its name (Platform 2.3)
            if let Some(n) = d.name.as_ref().filter(|_| !is_application(d)) {
                if let Some(existing) = self.scopes[m].names.get(n) {
                    if existing.origin != "prelude" {
                        self.rec("E-NAM-001", format!("{n} is declared twice or collides with an import"), "LANG-04-03", d.token.unwrap(), Self::nf(n, vec![]));
                    }
                }
                let members = members_of(d.node);
                if d.kind == "enum" {
                    self.enum_variants.extend(members.iter().cloned());
                }
                self.declare(m, n, Info { kind: d.kind.to_string(), members, origin: "module".into(), ..Default::default() });
            }
        }
        self.check_entry(&decls);
        if self.entry && crate::project::test_modules_enabled() {
            self.code_lints = fortis_syntax::error_codes::warnings(&[(String::new(), self.file.clone(), decls.clone())], "");
            // and each escape of a string that 3.6 does not give (D-1911)
            self.code_lints.extend(fortis_syntax::escapes::warnings(&self.file, mtree.tokens()));
        }
        for d in &decls {
            self.test_scope = matches!(d.kind, "test" | "property");
            self.resolve_decl(d);
        }
        self.test_scope = false;
        if !self.defer_import_lints { self.publish_import_lints(); }
        std::mem::take(&mut self.records)
    }

    fn publish_import_lints(&self) {
        IMPORT_LINTS.with(|slot| {
            if let Some((strict, records, codes)) = slot.borrow_mut().as_mut() {
                if self.records.is_empty() {
                    records.extend(self.unused_imports(*strict));
                }
                codes.extend(self.code_lints.iter().cloned());
            }
        });
    }

    /// A bare variant uses the import that binds its enum, by identity, not by spelling: `resolved` maps each bare
    /// name the typer read as a variant of its expected enum (9.7) to that enum's (module, name). An operand of `==`
    /// or `!=` (`compared`) takes its enum from the other operand, so it is declared whether or not this module
    /// imports the enum (D-905).
    pub fn finish_bare_variants(&mut self, resolved: &BTreeMap<(usize, usize), (String, String)>, compared: &BTreeSet<(usize, usize)>) -> Vec<Record> {
        for (at, mut record, in_scope) in std::mem::take(&mut self.bare_names) {
            if compared.contains(&at) {
                continue;
            }
            if !in_scope {
                self.records.push(record);
            } else if let Some((module, enum_name)) = resolved.get(&at).filter(|(m, e)| !self.binds_enum(m, e)) {
                // an enum in scope declares the name, but the typer read it as a variant of the expected enum, which this
                // module neither declares nor imports: 9.7 lets the bare form out only where that enum is in scope (D-917)
                let n = record.fields.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                record.message = format!("`{n}` is read as a variant of {enum_name}, the expected type, but {enum_name} is not declared or imported here: import {enum_name} from {module} (9.7)");
                if let Json::Obj(fields) = Self::nf(&n, vec![format!("{module}.{enum_name}")]) {
                    record.fields = fields;
                }
                self.records.push(record);
            }
        }
        let enums: BTreeSet<&(String, String)> = resolved.values().collect();
        for (name, path, _, used) in &self.import_bindings {
            let bound = self.lib.modules.get(path);
            let binds = |(module, enum_name): &&(String, String)| {
                name == enum_name
                    && (path == module || bound.zip(self.lib.modules.get(module)).is_some_and(|(a, b)| Arc::ptr_eq(a, b)))
            };
            if enums.iter().any(binds) {
                used.set(true);
            }
        }
        std::mem::take(&mut self.records)
    }

    /// The module scope binds the enum `module`.`enum_name` by its name: this module declares it, the prelude does, or
    /// an import binds it, by identity (9.7, D-917). An import of a module the library does not hold is already an error.
    fn binds_enum(&self, module: &str, enum_name: &str) -> bool {
        let Some(info) = self.scopes[self.module_scope].names.get(enum_name) else { return false };
        if info.kind == "imported" {
            return true;
        }
        if info.kind != "enum" {
            return false;
        }
        if info.origin == "module" || info.origin == "prelude" {
            return true;
        }
        let bound = self.lib.modules.get(&info.origin);
        info.origin == module || bound.zip(self.lib.modules.get(module)).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// Only the typed class identity distinguishes a destructure from a variant (D-855).
    pub fn finish_class_patterns(&mut self, resolved: &BTreeSet<(usize, usize)>) -> Vec<Record> {
        let saved = self.test_scope;
        for (scope, tok, test_scope) in std::mem::take(&mut self.class_patterns) {
            if resolved.contains(&(tok.line, tok.col)) {
                self.test_scope = test_scope;
                self.use_name(scope, &tok);
            }
        }
        self.test_scope = saved;
        self.publish_import_lints();
        std::mem::take(&mut self.records)
    }

    /// The names an `application` head writes (Platform 2.3): its state's type, its routes, its readiness checks, its counted schemas (X-930) and its jobs (X-1410),
    /// each a use of the declaration, import or module alias it starts with; the kit's validator judges what each
    /// one is (fortis-types `heads`).
    fn resolve_application(&mut self, node: N, scope: usize) {
        if !fortis_di::application::is_application(node) {
            return;
        }
        let (h, _) = fortis_di::application::head_of_node(node, false);
        for r in h.state.iter().chain(h.caller.iter()).chain(h.routes.iter()).chain(h.readiness.iter()).chain(h.metrics.iter()).chain(h.jobs.iter()) {
            let first = &r.parts[0];
            let kind = if first.starts_with(|c: char| c.is_ascii_uppercase()) { Kind::Upper } else { Kind::Lower };
            let tok = Token { generated: None, rewritten: "", kind, text: first.clone(), line: r.line, col: r.col, interps: vec![], closes_type_args: false, holes: Default::default() };
            self.check_root(&tok, scope);
        }
    }

    /// A head whose kit this toolchain does not install cannot be validated or elaborated, so it is rejected,
    /// naming the kit (LR 16, E-NAM-034; D-90, X-231). `context` is the Dependency injection kit's, which the
    /// toolchain elaborates before the check (fortis-di).
    fn check_head(&mut self, node: N) {
        // Structured heads have direct head-word tokens (application: X-891; model: X-970).
        let word = node.child_node("headWord").and_then(|h| h.tokens().first().copied()).or_else(|| node.direct_tokens().into_iter().find(|t| t.text == "application" || t.text == "model"));
        let Some(word) = word else { return };
        if word.text == "model" { return; } // validated and elaborated by fortis-di::models before core checking
        let prefix = node.direct_tokens().into_iter().find(|t| ["server", "client", "hybrid"].contains(&t.text.as_str()));
        if let (true, Some(prefix)) = (word.text == "context", prefix) {
            // the installed kit defines `context` without a prefix, and elaborates only that form
            self.rec(
                "E-NAM-034",
                format!(
                    "`{} context` is a head form no installed kit defines: the Dependency injection kit's `context` takes no `server`, `client` or `hybrid` prefix, so the declaration can be neither validated nor elaborated (LR 16)",
                    prefix.text
                ),
                "PROG-DEL-04",
                word,
                Self::nf(&format!("{} context", prefix.text), vec!["context".to_string()]),
            );
            return;
        }
        let Some((_, kit, package)) = UNINSTALLED_HEADS.iter().find(|(w, _, _)| *w == word.text) else { return };
        let place = if package.is_empty() { String::new() } else { format!(" (`{package}`)") };
        self.rec(
            "E-NAM-034",
            format!(
                "`{}` is a head of the {kit} kit{place}, which this toolchain does not install: the declaration can be neither validated nor elaborated, so it is not accepted (LR 16)",
                word.text
            ),
            "PROG-DEL-04",
            word,
            Self::nf(&word.text, if package.is_empty() { vec![] } else { vec![package.to_string()] }),
        );
    }

    fn resolve_decl(&mut self, d: &DeclInfo) {
        let node = d.node;
        let kind = d.kind;
        let ms = self.module_scope;
        let scope = self.scope(Some(ms));
        for aspect in &d.aspects { self.use_aspect(*aspect, scope); }
        for tp in node.find_all("typeParams") {
            for t in tp.tokens() {
                if t.kind == Kind::Upper {
                    self.declare(scope, &t.text, info("typeparam"));
                }
            }
        }
        if let Some(lp) = node.find("lifetimeParam") {
            if let Some(t) = lp.tokens().get(2) {
                self.declare(scope, &t.text, info("lifetime"));
            }
        }
        if kind == "head" {
            if is_application(d) {
                self.resolve_application(node, scope);
            } else {
                self.check_head(node);
            }
            return;
        }
        if kind == "extend" {
            // an extension's target and members resolve as a class's (9.9)
            let rules: BTreeSet<&str> = ["extendMember"].into_iter().collect();
            self.check_types_in(node, scope, &rules);
            for m in node.child_nodes("extendMember") {
                self.resolve_member(m, scope);
            }
            return;
        }
        let member_rules: BTreeSet<&str> = ["classMember", "enumMember", "interfaceMember", "mixinMember", "implementMember"].into_iter().collect();
        if ["class", "enum", "interface", "mixin", "implement"].contains(&kind) {
            self.check_types_in(node, scope, &member_rules);
            for rule in ["classMember", "enumMember", "interfaceMember", "mixinMember", "implementMember"] {
                for m in node.child_nodes(rule) {
                    self.resolve_member(m, scope);
                }
            }
            return;
        }
        if kind == "func" {
            self.resolve_callable(node.find("funcHead").unwrap(), node.find("funcBody"), scope, false);
            return;
        }
        if kind == "aspect" {
            self.resolve_aspect(node, scope);
            return;
        }
        if kind == "test" || kind == "property" {
            let s2 = self.scope(Some(scope));
            let ts = node.direct_tokens();
            if let Some(i) = ts.iter().position(|t| t.text == "as") {
                self.declare(s2, &ts[i + 1].text, info("row"));
            }
            if let Some(pl) = node.find("paramList") {
                self.declare_params(pl, s2);
            }
            for b in node.child_nodes("block") {
                self.resolve_block(b, s2);
            }
            for cr in node.find_all("caseRow") {
                if let Some(r) = cr.find("recordLit") {
                    self.resolve_expr(C::N(r), s2);
                }
            }
            return;
        }
        if kind == "contract" {
            // `requires capability C` and `excludes capability C` name an authority type: a use of the binding that
            // names it, an import included (LR 4.3: a use in a contract counts; 11.5)
            for item in node.find_all("contractItem") {
                let ts = item.tokens();
                if ts.len() == 3 && ts[1].text == "capability" && ts[2].kind == Kind::Upper {
                    let tok = ts[2].clone();
                    self.use_name(scope, &tok);
                }
            }
        }
        self.check_types_beside(node, scope);
        if kind == "error" {
            self.check_error_message(node);
        }
        for c in node.kids() {
            if let Some(n) = c.node() {
                if n.name() == "constExpr" || n.name() == "expr" {
                    self.resolve_expr(c, scope);
                }
            }
        }
    }

    fn use_aspect(&mut self, node: N, scope: usize) {
        let route = node.direct_tokens().iter().find(|t| t.kind == Kind::Lower).is_some_and(|tok| {
            self.use_name(scope, tok).is_some_and(|binding| binding.origin == "fortis.http.server"
                && ["http", "get", "post", "put", "patch", "delete"].contains(&tok.text.as_str()))
        });
        for arg in node.find_all("arg") {
            self.resolve_expr(C::N(arg), scope);
            // HTTP failure-map keys name errors; ordinary record labels name no binding (D-1200).
            if route && arg.direct_tokens().first().is_some_and(|t| t.text == "failures") {
                if let Some(record) = arg.find("recordLit") {
                    for key in record.child_nodes("ident") {
                        if let Some(tok) = key.tokens().first() { self.use_name(scope, tok); }
                    }
                }
            }
        }
    }

    fn resolve_member(&mut self, m: N, scope: usize) {
        for aspect in m.child_nodes("aspectUse") { self.use_aspect(aspect, scope); }
        let s = self.scope(Some(scope));
        let head = if m.name() == "extendMember" { m.child_node("funcHead") } else { m.find("methodHead") };
        if let Some(head) = head {
            let body = m.find("funcBody");
            self.resolve_callable(head, body, s, true);
            return;
        }
        let empty = BTreeSet::new();
        if let Some(cv) = m.find("convertDecl") {
            // a `convert` member (6.13, X-551): its head type resolves as a signature's; its body resolves as a
            // method body: `convert to T` has `self`, `convert from S(s)` binds the one parameter
            let kids = cv.kids();
            let tr_i = kids.iter().position(|c| c.is("typeRef")).unwrap();
            self.check_types_in(kids[tr_i].node().unwrap(), s, &empty);
            if kids[tr_i - 1].tok().map_or(false, |t| t.text == "to") {
                self.declare(s, "self", info("self"));
            } else {
                let pname = kids[tr_i + 1..].iter().filter_map(|c| c.tok()).find(|t| t.kind == Kind::Lower).unwrap();
                self.declare(s, &pname.text, info("param"));
            }
            if let Some(body) = cv.find("funcBody") {
                match body.kid(0).and_then(|c| c.node()) {
                    Some(b) if b.name() == "block" => self.resolve_block(b, s),
                    _ => {
                        if let Some(e) = body.find("expr") {
                            self.resolve_expr(C::N(e), s);
                        }
                    }
                }
            }
            return;
        }
        if let Some(v) = m.find("variant") {
            self.check_types_in(v, s, &empty);
            return;
        }
        for fd in m.child_nodes("fieldDecl") {
            self.check_types_beside(fd, s);
            if let Some(ce) = fd.child_node("constExpr") {
                self.resolve_expr(C::N(ce), s);
            }
        }
        if let Some(cd) = m.find("constDecl") {
            self.check_types_beside(cd, s);
            if let Some(ce) = cd.child_node("constExpr") {
                self.resolve_expr(C::N(ce), s);
            }
        }
        if let Some(cl) = m.find("cleanupDecl") {
            self.declare(s, "self", info("self"));
            if let Some(b) = cl.find("block") {
                self.resolve_block(b, s);
            }
        }
    }

    fn resolve_aspect(&mut self, node: N, scope: usize) {
        let s = self.scope(Some(scope));
        self.declare(s, "self", info("param")); // receiver checked at each application (LR 11.8)
        if let Some(ap) = node.find("aspectParams") {
            self.declare_params(ap, s);
        }
        let empty = BTreeSet::new();
        for part in node.find_all("aspectPart") {
            let ts = part.direct_tokens();
            let words: Vec<&str> = ts.iter().map(|t| t.text.as_str()).collect();
            let s2 = self.scope(Some(s));
            if words.first() == Some(&"needs") && ts.len() > 1 && ts[1].kind == Kind::Lower {
                self.declare(s, &ts[1].text, info("needs"));
                self.check_types_in(part, s, &empty);
            } else if words.first() == Some(&"after") {
                self.declare(s2, &ts[2].text, info("binding"));
            } else if words.first() == Some(&"on") {
                self.declare(s2, &ts[3].text, info("binding"));
            }
            for b in part.child_nodes("block") {
                self.resolve_block(b, s2);
            }
        }
        let ts = node.direct_tokens();
        for pair in ts.windows(2) {
            if pair[0].text == "=" { self.use_name(scope, pair[1]); break; }
        }
        for al in node.child_nodes("argList") {
            self.resolve_expr(C::N(al), s);
        }
    }

    fn declare_params(&mut self, pl: N, scope: usize) {
        let mut ps = pl.find_all("param");
        ps.extend(pl.find_all("lambdaParam"));
        for p in ps {
            if let Some(rp) = p.find("restParam") {
                self.declare(scope, &rp.tokens()[1].text, info("param"));
                continue;
            }
            let ts: Vec<&Token> = p.direct_tokens().into_iter().filter(|t| t.text != "...").collect();
            if let Some(t0) = ts.first() {
                if t0.kind == Kind::Lower {
                    if p.name() == "lambdaParam" {
                        self.declare_binding(t0, scope, "param");
                    } else {
                        self.declare(scope, &t0.text, info("param"));
                    }
                }
            }
            if p.find("selfParam").is_some() {
                self.declare(scope, "self", info("self"));
            }
            self.check_types_beside(p, scope);
            if let Some(cn) = p.child_node("coercedBy").and_then(|cb| cb.child_node("coercionName")) {
                self.resolve_coercion_name(cn, scope);
            }
            if let Some(ce) = p.child_node("constExpr") {
                self.resolve_expr(C::N(ce), scope);
            }
        }
    }

    /// The name after `coerced by` (8.5, X-1413), resolved as a callee's: `c`, `alias.c`; a type's associated function,
    /// `Type.c`, has its type checked with the parameter's types. conformance/tools/names.py's `resolve_coercion_name`.
    fn resolve_coercion_name(&mut self, cn: N, scope: usize) {
        let kids = cn.kids();
        let Some(root) = kids.first().and_then(|k| k.tok()) else { return };
        let info = self.check_root(root, scope);
        if kids.len() == 3 {
            if let (Some(info), Some(member)) = (&info, kids[2].tok()) {
                self.check_module_member(info, member);
            }
        } else {
            self.module_value(info.as_ref(), root);
        }
    }

    fn resolve_callable(&mut self, head: N, body: Option<N>, scope: usize, is_method: bool) {
        let s = self.scope(Some(scope));
        for tp in head.find_all("typeParams") {
            for t in tp.tokens() {
                if t.kind == Kind::Upper {
                    self.declare(s, &t.text, info("typeparam"));
                }
            }
        }
        let sig = head.find("funcSignature");
        let pl = sig.and_then(|s| s.find("paramList"));
        if is_method {
            self.declare(s, "self", info("self"));
        }
        if let Some(pl) = pl {
            self.declare_params(pl, s);
        }
        if let Some(mods) = head.find("modifiers") {
            for t in mods.tokens() {
                if t.kind == Kind::Upper && self.use_name(scope, t).is_none() {
                    self.rec("E-NAM-001", format!("contract `{}` is not declared", t.text), "LANG-04-08", t, Self::nf(&t.text, vec![]));
                }
            }
        }
        let empty = BTreeSet::new();
        if let Some(sig) = sig {
            if let Some(rt) = sig.find("returnType") {
                self.check_types_in(rt, s, &empty);
            }
            if let Some(fc) = sig.find("failureClause") {
                self.check_types_in(fc, s, &empty);
            }
            if let Some(wc) = sig.find("whereClause") {
                self.check_types_in(wc, s, &empty);
            }
        }
        if let Some(body) = body {
            let b = body.kid(0).and_then(|c| c.node()).filter(|n| n.name() == "block");
            if let Some(b) = b {
                self.resolve_block(b, s);
            } else if let Some(e) = body.find("expr") {
                self.resolve_expr(C::N(e), s);
            }
        }
    }

    // ---- statements -------------------------------------------------------
    fn resolve_block(&mut self, block: N, scope: usize) {
        let s = self.scope(Some(scope));
        for st in block.child_nodes("statement") {
            self.resolve_statement(st, s);
        }
    }

    fn declare_binding(&mut self, tok: &Token, scope: usize, kind: &str) {
        if let Some(existing) = self.lookup(scope, &tok.text) {
            if existing.kind != "prelude" && existing.origin != "prelude" {
                let k = if existing.kind.is_empty() { "?".to_string() } else { existing.kind.clone() };
                self.rec("E-NAM-003", format!("`{}` shadows a visible binding", tok.text), "LANG-04-05", tok, Self::nf(&tok.text, vec![k]));
            }
        }
        self.declare(scope, &tok.text, info(kind));
    }

    fn resolve_statement(&mut self, st: N, scope: usize) {
        let inner = st.kid(0).unwrap();
        let empty = BTreeSet::new();
        let inner = match inner {
            C::T(_) => {
                for c in st.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    }
                }
                let ts = st.direct_tokens();
                let words: Vec<&str> = ts.iter().map(|t| t.text.as_str()).collect();
                if words.first() == Some(&"report") {
                    if let Some(i) = words.iter().position(|w| *w == "as") {
                        self.declare_binding(ts[i + 1], scope, "receipt");
                    }
                }
                return;
            }
            C::N(n) => n,
        };
        match inner.name() {
            "letStmt" => {
                let ts = inner.direct_tokens();
                let pat = inner.child_node("pattern").or_else(|| inner.child_node("destructurePattern"));
                for c in inner.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("type") {
                        self.check_types_in(c.node().unwrap(), scope, &empty);
                    }
                }
                if let Some(pl) = inner.child_node("place") {
                    self.resolve_place(pl, scope);
                }
                if let Some(pat) = pat {
                    self.use_pattern_names(pat, scope);
                    for b in pattern_bindings(pat) {
                        self.declare_binding(b, scope, "let");
                    }
                } else if let Some(nm) = ts.iter().find(|t| t.kind == Kind::Lower) {
                    self.declare_binding(nm, scope, "let");
                }
            }
            "assignStmt" => {
                if let Some(pl) = inner.find("place") {
                    self.resolve_place(pl, scope);
                }
                if let Some(e) = inner.find("expr") {
                    self.resolve_expr(C::N(e), scope);
                }
            }
            "ifStmt" => {
                for c in inner.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("block") {
                        self.resolve_block(c.node().unwrap(), scope);
                    }
                }
            }
            "whileStmt" | "loopStmt" | "deferStmt" => {
                if inner.name() == "whileStmt" {
                    if let Some(e) = inner.find("expr") {
                        self.resolve_expr(C::N(e), scope);
                    }
                }
                if let Some(b) = inner.find("block") {
                    self.resolve_block(b, scope);
                }
            }
            "forStmt" => {
                let ts = inner.direct_tokens();
                let var = ts[ts.iter().position(|t| t.text == "for").unwrap() + 1];
                for c in inner.kids() {
                    if c.is("expr") || c.is("rangeExpr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("place") {
                        self.resolve_place(c.node().unwrap(), scope);
                    }
                }
                let s2 = self.scope(Some(scope));
                if var.text != "_" {
                    self.declare_binding(var, s2, "for");
                }
                if let Some(b) = inner.find("block") {
                    self.resolve_block(b, s2);
                }
            }
            "scopeStmt" => {
                let s2 = self.scope(Some(scope));
                let name = inner.direct_tokens()[1].text.clone();
                self.declare(s2, &name, info("scope"));
                if let Some(b) = inner.find("block") {
                    self.resolve_block(b, s2);
                }
            }
            "captureStmt" => {
                if let Some(e) = inner.find("expr") {
                    self.resolve_expr(C::N(e), scope);
                }
            }
            "recordStmt" => {
                if let Some(al) = inner.find("argList") {
                    self.resolve_expr(C::N(al), scope);
                }
            }
            "expectStmt" => {
                if let Some(e) = inner.child_node("expr") { self.resolve_expr(C::N(e), scope); }
                if let Some(tr) = inner.child_node("typeRef") { self.check_types_in(tr, scope, &BTreeSet::new()); }
            }
            "block" => self.resolve_block(inner, scope),
            "exprStmt" => match reading::log_call(inner) {
                // a log statement (LR 13): `log` names nothing here, so it is the statement, not a name
                Some((_, level, al)) if self.lookup(scope, "log").is_none() => {
                    if !reading::LOG_LEVELS.contains(&level.text.as_str()) {
                        let cands = reading::LOG_LEVELS.iter().map(|l| format!("log.{l}")).collect();
                        self.rec("E-NAM-001", format!("`log.{}` is not a log statement: the levels are info, warn and error (13)", level.text), "LANG-13-04", level, Self::nf(&format!("log.{}", level.text), cands));
                    }
                    if let Some(al) = al {
                        self.resolve_expr(C::N(al), scope);
                    }
                }
                _ => self.resolve_expr(C::N(inner), scope),
            },
            _ => {
                for c in inner.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    }
                }
            }
        }
    }

    // ---- expressions ---------------------------------------------------------
    fn resolve_place(&mut self, place: N, scope: usize) {
        let ts = place.direct_tokens();
        let root = ts[0];
        if root.text == "self" {
            if self.lookup(scope, "self").is_none() {
                self.rec("E-NAM-001", "`self` outside a method".into(), "LANG-04-08", root, Self::nf("self", vec![]));
            }
            return;
        }
        let info = self.check_root(root, scope);
        let kids = place.kids();
        if let (Some(info), true) = (&info, kids.len() > 2 && kids[1].text_is(".") && kids[2].is("memberName")) {
            let mt = kids[2].node().unwrap().tokens()[0];
            self.check_module_member(info, mt);
        } else {
            // the alias alone or indexed: a module is not a value
            self.module_value(info.as_ref(), root);
        }
    }

    /// A module alias standing alone in a place or a constant expression: a module is not a value (4.5; D-36), as
    /// the typer reports it in an expression.
    fn module_value(&mut self, info: Option<&Info>, tok: &Token) {
        let Some(mi) = info else { return };
        if mi.kind != "module" {
            return;
        }
        let cands = if mi.has_module { self.lib.modules.get(mi.module.as_ref().unwrap()).map(|lm| Self::exported(lm)).unwrap_or_default() } else { vec![] };
        self.rec(
            "E-NAM-001",
            format!("`{}` names the module {}, which is not a value: name a member as `{}.member`", tok.text, mi.path, tok.text),
            "LANG-04-03",
            tok,
            Self::nf(&tok.text, cands),
        );
    }

    /// `alias.member` in a type, a constant expression or a place: the aliased module must declare the member and
    /// export it (D-36; an expression's is the typer's, which knows whether a local shadows the alias).
    fn check_module_member(&mut self, mi: &Info, tok: &Token) {
        if mi.kind != "module" || !mi.has_module {
            return;
        }
        let Some(lm) = self.lib.modules.get(mi.module.as_ref().unwrap()).cloned() else { return };
        match lm.decls.get(&tok.text) {
            None => self.rec("E-NAM-001", format!("{} declares no {}", mi.path, tok.text), "LANG-04-03", tok, Self::nf(&tok.text, Self::exported(&lm))),
            Some(d) if !d.exported && !fortis_di::models::intrinsic_allowed(&self.file, tok, &mi.path, &tok.text) => self.rec("E-NAM-004", format!("{} does not export `{}`", mi.path, tok.text), "LANG-04-09", tok, Self::nf(&tok.text, Self::exported(&lm))),
            _ => {}
        }
    }

    fn check_root(&mut self, tok: &Token, scope: usize) -> Option<Info> {
        if let Some(i) = self.use_name(scope, tok) {
            return Some(i.clone());
        }
        if let Some(outer) = self.lambda_outer(scope) {
            let mut nearest = scope;
            while self.scopes[nearest].lambda_outer.is_none() {
                nearest = self.scopes[nearest].parent.unwrap();
            }
            if self.scopes[nearest].infer_captures {
                return self.check_root(tok, outer);
            }
            if self.lookup(outer, &tok.text).is_some() {
                self.rec(
                    "E-FUN-011",
                    format!("`{}` is not in the lambda's capture list", tok.text),
                    "LANG-08-03",
                    tok,
                    Json::obj([("violation", Json::str("uncaptured name")), ("capture_span", Json::str(&tok.text)), ("use_span", Json::str(&tok.text))]),
                );
                return None;
            }
        }
        let first = tok.text.chars().next().map(|c| c.to_lowercase().to_string()).unwrap_or_default();
        let cands: Vec<String> = self.scopes[self.module_scope].names.keys().filter(|k| k.to_lowercase().starts_with(&first)).take(6).cloned().collect();
        // a map literal's key is a value, not a field's name (6.2; X-1415)
        let key = if tok.rewritten == "map key" { "; a map literal's key is a value: a record is written with braces, `{ name: … }` (6.2)" } else { "" };
        self.rec("E-NAM-001", format!("`{}` is not declared{key}", tok.text), "LANG-04-08", tok, Self::nf(&tok.text, cands));
        if let Some(best) = self.closest(scope, &tok.text) {
            let end = tok.col + tok.text.chars().count();
            let edit = Json::obj([
                ("file", Json::str(&self.file)),
                ("line", Json::Int(tok.line as i64)),
                ("column", Json::Int(tok.col as i64)),
                ("end_line", Json::Int(tok.line as i64)),
                ("end_column", Json::Int(end as i64)),
                ("replacement", Json::str(&best)),
            ]);
            self.records.last_mut().unwrap().correction = Some(Json::obj([("kind", Json::str(format!("rename to `{best}`"))), ("edits", Json::Arr(vec![edit]))]));
        }
        None
    }

    /// The visible name nearest to `name` (at most two edits away, a unique best), for a rename correction.
    fn closest(&self, scope: usize, name: &str) -> Option<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut s = Some(scope);
        while let Some(i) = s {
            for k in self.scopes[i].names.keys() {
                if !seen.contains(k) {
                    seen.push(k.clone());
                }
            }
            s = self.scopes[i].parent;
        }
        let mut best: Vec<(usize, String)> = seen.into_iter().filter(|k| k != name).map(|k| (levenshtein(name, &k), k)).filter(|(d, _)| *d <= 2).collect();
        best.sort();
        match best.as_slice() {
            [(d, k), rest @ ..] if rest.first().map_or(true, |(d2, _)| d2 > d) => Some(k.clone()),
            _ => None,
        }
    }

    fn lambda_outer(&self, scope: usize) -> Option<usize> {
        let mut s = Some(scope);
        while let Some(i) = s {
            if let Some(o) = self.scopes[i].lambda_outer {
                return Some(o);
            }
            s = self.scopes[i].parent;
        }
        None
    }

    fn find_all_skipping<'a>(node: N<'a>, rule: &str, skip: &BTreeSet<&str>) -> Vec<N<'a>> {
        let mut out = Vec::new();
        fn go<'a>(n: N<'a>, root: N<'a>, rule: &str, skip: &BTreeSet<&str>, out: &mut Vec<N<'a>>) {
            if skip.contains(n.name()) && !n.same(root) {
                return;
            }
            if n.name() == rule {
                out.push(n);
            }
            for c in n.kids() {
                if let Some(m) = c.node() {
                    go(m, root, rule, skip, out);
                }
            }
        }
        go(node, node, rule, skip, &mut out);
        out
    }

    fn check_types_in(&mut self, node: N, scope: usize, skip: &BTreeSet<&str>) {
        // A lambda's written types name the enclosing generic function's type parameters, as its body's values have
        // them (8.2; D-1438, D-1610); `dynamic T` of one is then E-TYP-172, not an undeclared name.
        for tr in Self::find_all_skipping(node, "typeRef", skip) {
            let ts = tr.direct_tokens();
            if ts.len() == 1 && self.lookup(scope, &ts[0].text).is_none() {
                if self.lambda_outer(scope).and_then(|s| self.lookup(s, &ts[0].text)).is_some_and(|i| i.kind == "typeparam") {
                    continue;
                }
            }
            self.check_typeref(tr, scope);
        }
        self.check_refinements(node, scope, skip);
        self.check_origins(node, scope, skip);
    }

    fn check_refinements(&mut self, node: N, scope: usize, skip: &BTreeSet<&str>) {
        for refinement in Self::find_all_skipping(node, "refinement", skip) {
            if let Some(range) = refinement.find("range") {
                self.resolve_expr(C::N(range), scope);
            }
        }
    }

    /// The types of a declaration with an initialiser (a field, a constant, a parameter): every child but its own
    /// `constExpr`, which `resolve_expr` reads as a value, so a bare variant there takes the declared type (9.7).
    /// An error's `message` is a template whose `${name}` may name only the payload's fields (LR 10.3; D-340): any
    /// other name is undeclared there, and the rendered message would show it unfilled.
    fn check_error_message(&mut self, node: N) {
        let ts = node.direct_tokens();
        let Some(tok) = (0..ts.len().saturating_sub(2)).find(|&i| ts[i].text == "message" && ts[i + 1].text == ":" && ts[i + 2].kind == Kind::Str).map(|i| ts[i + 2].clone()) else { return };
        let payload: Vec<String> = node.find("fieldList").map(|fl| fl.direct_tokens().into_iter().filter(|t| t.kind == Kind::Lower).map(|t| t.text.clone()).collect()).unwrap_or_default();
        let ename = ts.iter().find(|t| t.kind == Kind::Upper).map(|t| t.text.clone()).unwrap_or_default();
        let mut rest: &str = if tok.text.len() >= 2 { &tok.text[1..tok.text.len() - 1] } else { "" };
        while let Some(at) = rest.find("${") {
            let after = &rest[at + 2..];
            let Some(end) = after.find('}') else { break };
            let nm = after[..end].to_string();
            rest = &after[end + 1..];
            if !payload.contains(&nm) {
                self.rec(
                    "E-NAM-001",
                    format!("the message of error {ename} names `${{{nm}}}`, which is not a payload field: a message template may name only the payload's fields (10.3)"),
                    "LANG-04-08",
                    &tok,
                    Self::nf(&nm, payload.clone()),
                );
            }
        }
    }

    fn check_types_beside(&mut self, node: N, scope: usize) {
        let empty = BTreeSet::new();
        for c in node.kids() {
            if let Some(n) = c.node() {
                if n.name() != "constExpr" {
                    self.check_types_in(n, scope, &empty);
                }
            }
        }
    }

    /// One typeRef's own root: `[alias "."] UpperIdent` (its type arguments are typeRefs of their own).
    fn check_typeref(&mut self, tr: N, scope: usize) {
        let ts = tr.direct_tokens();
        if ts.len() >= 2 && ts[0].kind == Kind::Lower && ts[1].text == "." {
            let m = self.use_name(scope, ts[0]);
            match m {
                None => {
                    self.rec("E-NAM-001", format!("module alias `{}` is not imported", ts[0].text), "LANG-04-03", ts[0], Self::nf(&ts[0].text, vec![]));
                }
                Some(mi) => {
                    if let Some(t2) = ts.get(2) {
                        self.check_module_member(&mi, t2);
                    }
                }
            }
            return;
        }
        if let Some(up) = ts.iter().find(|t| t.kind == Kind::Upper) {
            if up.text != "Self" && self.use_name(scope, up).is_none() && !self.outer_type_param(scope, &up.text) {
                self.rec("E-NAM-001", format!("type `{}` is not declared", up.text), "LANG-04-08", up, Self::nf(&up.text, vec![]));
            }
        }
    }

    /// `n` names a type parameter of the function around the lambda `scope` is in: a lambda is not generic, and the
    /// types written in it may name the enclosing function's type parameters, as its omitted ones do (8.2; D-1438).
    fn outer_type_param(&self, scope: usize, n: &str) -> bool {
        let mut outer = self.lambda_outer(scope);
        while let Some(o) = outer {
            if let Some(info) = self.lookup(o, n) {
                return info.kind == "typeparam";
            }
            outer = self.lambda_outer(o);
        }
        false
    }

    fn check_origins(&mut self, node: N, scope: usize, skip: &BTreeSet<&str>) {
        for org in Self::find_all_skipping(node, "origin", skip) {
            let t = org.tokens()[0];
            if t.kind == Kind::Lower && t.text != "static" && self.lookup(scope, &t.text).is_none() {
                self.rec("E-NAM-001", format!("loan origin `{}` is not a parameter or lifetime", t.text), "LANG-07-06", t, Self::nf(&t.text, vec![]));
            }
        }
    }

    fn interpolation_holes(&mut self, tok: &Token) -> Vec<(String, Arc<Parsed>)> {
        let cs: Vec<char> = tok.text.chars().collect();
        let body: Vec<char> = cs[1..cs.len() - 1].to_vec();
        let (mut i, mut out) = (0usize, Vec::new());
        while i < body.len() {
            if body[i] == '\\' {
                i += 2;
                continue;
            }
            if body[i] == '$' && i + 1 < body.len() && body[i + 1] == '{' {
                let (mut depth, mut j) = (1i32, i + 2);
                while j < body.len() && depth > 0 {
                    if body[j] == '{' {
                        depth += 1;
                    } else if body[j] == '}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                let src: String = body[i + 2..j.saturating_sub(1).max(i + 2)].iter().collect();
                if let Ok(p) = parse_from(&src, "expr") {
                    out.push((src, Arc::new(p)));
                }
                i = j;
            } else {
                i += 1;
            }
        }
        out
    }

    fn resolve_expr(&mut self, node: C, scope: usize) {
        let node = match node {
            C::T(t) => {
                if t.kind == Kind::Block {
                    // a fenced block's holes are Fortis, read at their place in the file, as names.py reads them (LR 3.8);
                    // a hole that does not parse is the binding's E-SYN-013
                    for (src, line, col) in &t.interps {
                        let Ok(mut hole) = parse_from(src, "expr") else { continue };
                        for tok in &mut hole.toks {
                            if tok.line == 1 {
                                tok.col += col - 1;
                            }
                            tok.line += line - 1;
                        }
                        let hole = Arc::new(hole);
                        self.resolve_expr(C::N(N::new(&hole.root, &hole.toks)), scope);
                    }
                    return;
                }
                if t.kind == Kind::Str && t.text.contains("${") {
                    let mut places = &t.interps[..];
                    for (src, hole) in self.interpolation_holes(t) {
                        let (before, deferred) = (self.records.len(), self.bare_names.len());
                        self.resolve_expr(C::N(N::new(&hole.root, &hole.toks)), scope);
                        for r in &mut self.records[before..] {
                            r.line = t.line;
                            r.column = t.col;
                            r.correction = None; // its edits are relative to the hole, not the file
                        }
                        // the typer reads a hole's tokens moved to the hole's place in the file (typer `parse_hole`, D-143)
                        let at = places.iter().position(|p| p.0 == src);
                        let (line, col) = at.map_or((t.line, t.col), |k| (places[k].1, places[k].2));
                        if let Some(k) = at {
                            places = &places[k + 1..];
                        }
                        for (pos, r, _) in &mut self.bare_names[deferred..] {
                            r.line = t.line;
                            r.column = t.col;
                            r.correction = None;
                            *pos = (pos.0 + line - 1, pos.1 + if pos.0 == 1 { col - 1 } else { 0 });
                        }
                    }
                }
                return;
            }
            C::N(n) => n,
        };
        let empty = BTreeSet::new();
        match node.name() {
            "lambda" => {
                let ms = self.module_scope;
                let s = self.scope(Some(ms));
                self.scopes[s].lambda_outer = Some(scope);
                self.scopes[s].infer_captures = node.child_node("captureList").is_none();
                // the lambda's own parts, not a nested lambda's (D-34)
                if let Some(cl) = node.child_node("captureList") {
                    for cap in cl.find_all("capture") {
                        let pl = cap.find("place");
                        let t = match pl {
                            Some(pl) => pl.direct_tokens()[0],
                            None => cap.direct_tokens()[0],
                        };
                        if !self.module_level(scope, &t.text) {
                            match pl {
                                Some(pl) => self.resolve_place(pl, scope),
                                None => {
                                    self.check_root(t, scope);
                                }
                            }
                        }
                        if self.module_level(scope, &t.text) {
                            // an entry names a local or parameter; a module-level name is not a capture, and the body
                            // names it directly (8.3, X-230), so it is not bound here (and this is its one record)
                            self.rec(
                                "E-FUN-011",
                                format!("`{}` is a module-level name, not a local or parameter: it is not a capture (8.3)", t.text),
                                "LANG-08-03",
                                t,
                                Json::obj([("violation", Json::str("capture of a module-level name")), ("capture_span", Json::str(&t.text)), ("use_span", Json::str(&t.text))]),
                            );
                            continue;
                        }
                        self.declare(s, &t.text, info("capture"));
                    }
                }
                if let Some(lp) = node.child_node("lambdaParams") {
                    self.declare_params(lp, s);
                }
                if let Some(rt) = node.child_node("type") {
                    self.check_types_in(rt, s, &empty);
                }
                // an expression body written without a return type has no `funcBody`: its `=>` and expression are
                // the lambda's own (8.2, X-345), and the first `expr` under the lambda is that body
                let body = node.child_node("funcBody").or_else(|| node.child_node("lambdaBlock")).or_else(|| node.direct_tokens().iter().any(|t| t.text == "=>").then_some(node));
                if let Some(body) = body {
                    let b = body.kid(0).and_then(|c| c.node()).filter(|n| n.name() == "block");
                    if let Some(b) = b {
                        self.resolve_block(b, s);
                    } else if let Some(e) = body.find("expr") {
                        self.resolve_expr(C::N(e), s);
                    }
                }
            }
            "matchExpr" => {
                for c in node.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("place") {
                        self.resolve_place(c.node().unwrap(), scope);
                    }
                }
                for arm in node.child_nodes("matchArm") {
                    let s = self.scope(Some(scope));
                    // the alternatives of an or-pattern `A | B` (9.8): a name declared once
                    let mut seen: Vec<String> = Vec::new();
                    for pat in arm.child_nodes("pattern") {
                        self.use_pattern_names(pat, s);
                        for b in pattern_bindings(pat) {
                            if !seen.contains(&b.text) {
                                seen.push(b.text.clone());
                                self.declare_binding(b, s, "pattern");
                            }
                        }
                    }
                    for c in arm.kids() {
                        if c.is("expr") {
                            self.resolve_expr(c, s);
                        } else if c.is("block") {
                            self.resolve_block(c.node().unwrap(), s);
                        }
                    }
                }
            }
            "ifExpr" => {
                for c in node.kids() {
                    if c.is("expr") || c.is("ifExpr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("block") {
                        self.resolve_block(c.node().unwrap(), scope);
                    }
                }
            }
            "block" => self.resolve_block(node, scope),
            "outcomeExpr" => {
                let kids = node.kids();
                self.resolve_expr(kids[0], scope);
                let words: Vec<&str> = kids.iter().filter_map(|k| k.tok()).map(|t| t.text.as_str()).collect();
                if words.contains(&"catch") {
                    let s = self.scope(Some(scope));
                    if let Some(ident) = kids.iter().filter_map(|k| k.tok()).find(|t| t.kind == Kind::Lower) {
                        self.declare_binding(ident, s, "catch");
                    }
                    // the handler, not a lambda's block in the left operand (D-941)
                    if let Some(b) = node.child_node("block") {
                        self.resolve_block(b, s);
                    }
                } else {
                    for k in &kids[1..] {
                        self.resolve_expr(*k, scope);
                    }
                }
            }
            "primaryExpr" => {
                let ts = node.direct_tokens();
                if let Some(t0) = ts.first() {
                    if t0.kind == Kind::Lower || t0.text == "self" {
                        self.check_root(t0, scope);
                        return;
                    }
                }
                let tr = node.find("typeRef");
                let first_is_tr = match (tr, node.kid(0)) {
                    (Some(tr), Some(C::N(k0))) => k0.same(tr),
                    _ => false,
                };
                if first_is_tr {
                    let tr = tr.unwrap();
                    let trs = tr.direct_tokens();
                    let up = trs.iter().find(|t| t.kind == Kind::Upper).copied();
                    if trs.len() >= 2 && trs[0].kind == Kind::Lower && trs[1].text == "." {
                        self.check_typeref(tr, scope); // the head only: its type arguments follow, its arguments below
                    } else if let Some(up) = up {
                        let inf = self.use_name(scope, up);
                        let kids = node.kids();
                        let mut member: Option<&Token> = None;
                        for (i, k) in kids.iter().enumerate() {
                            if k.text_is(".") && i + 1 < kids.len() {
                                member = Some(match kids[i + 1] {
                                    C::T(t) => t,
                                    C::N(n) => n.tokens()[0],
                                });
                                break;
                            }
                        }
                        match inf {
                            None => {
                                // a bare enum variant in a position where the enum is known (LR 9.7)
                                let in_scope = member.is_none() && self.enum_variants.contains(&up.text);
                                let first = up.text.chars().next().unwrap().to_string();
                                let cands: Vec<String> = self.enum_variants.iter().filter(|v| v.starts_with(&first)).take(6).cloned().collect();
                                let record = Record::new("E-NAM-001", format!("`{}` is not declared", up.text), "LANG-04-08", &self.file, up.line, up.col, Self::nf(&up.text, cands));
                                if member.is_none() && self.defer_import_lints {
                                    // the expected type may name an enum this module does not import (9.7, D-905), or another
                                    // enum than the one in scope that declares the name (D-917): the typer decides
                                    self.bare_names.push(((up.line, up.col), record, in_scope));
                                } else if !in_scope {
                                    self.records.push(record);
                                }
                            }
                            Some(i) => {
                                if let Some(member) = member {
                                    let has_members = !i.members.is_empty();
                                    let missing = has_members && !i.members.contains(&member.text);
                                    let cond = (missing && (i.kind == "class" || i.kind == "enum") && (i.origin == "prelude" || i.origin == "module")) || (missing && i.origin.starts_with("fortis."));
                                    // The typer checks eligibility and identity; a legacy `from` can be supplied
                                    // by an implement block outside this declaration's own members (X-552).
                                    if cond && !["validate", "fromText", "fromBytes", "from"].contains(&member.text.as_str()) {
                                        let cands: Vec<String> = i.members.iter().take(8).cloned().collect();
                                        self.rec("E-NAM-001", format!("`{}` has no member `{}`", up.text, member.text), "LANG-04-08", member, Self::nf(&format!("{}.{}", up.text, member.text), cands));
                                    }
                                }
                            }
                        }
                    }
                    // type arguments and refinements inside the typeRef, each once
                    for sub in tr.find_all("typeRef") {
                        if !sub.same(tr) {
                            self.check_typeref(sub, scope);
                        }
                    }
                    self.check_refinements(tr, scope, &empty);
                    self.check_origins(tr, scope, &empty);
                    for c in node.kids() {
                        if c.is("argList") {
                            self.resolve_expr(c, scope);
                        }
                    }
                    return;
                }
                self.recurse(node, scope);
            }
            "typeRef" => self.check_types_in(node, scope, &empty),
            "place" => self.resolve_place(node, scope),
            "arg" => {
                for c in node.kids() {
                    if c.is("expr") {
                        self.resolve_expr(c, scope);
                    } else if c.is("place") {
                        self.resolve_place(c.node().unwrap(), scope);
                    }
                }
            }
            "recordLit" => {
                for c in node.kids() {
                    if c.is("expr") || c.is("constExpr") {
                        self.resolve_expr(c, scope);
                    }
                }
            }
            "postfix" => {
                for c in node.kids() {
                    if c.is("expr") || c.is("argList") || c.is("methodCall") {
                        self.resolve_expr(c, scope);
                    }
                }
            }
            "methodCall" => {
                if let Some(al) = node.find("argList") {
                    self.resolve_expr(C::N(al), scope);
                }
            }
            "constTerm" => {
                let ts = node.direct_tokens();
                if let Some(C::N(tr)) = node.kid(0) {
                    let trs = tr.direct_tokens();
                    let bare = tr.name() == "typeRef"
                        && trs.first().is_some_and(|t| t.kind == Kind::Upper && self.enum_variants.contains(&t.text) && self.lookup(scope, &t.text).is_none())
                        && !ts.iter().any(|t| t.text == ".");
                    if bare {
                        // a bare enum variant, in a field, constant or parameter default whose declared type the typer
                        // checks it against (LR 9.7), as in an expression
                        for sub in tr.find_all("typeRef") {
                            if !sub.same(tr) {
                                self.check_typeref(sub, scope);
                            }
                        }
                        self.check_refinements(tr, scope, &empty);
                    self.check_origins(tr, scope, &empty);
                        for c in node.kids().into_iter().skip(1) {
                            self.resolve_expr(c, scope);
                        }
                        return;
                    }
                }
                if let Some(t0) = ts.first() {
                    if t0.kind == Kind::Lower {
                        let qualified = ts.len() > 1 && ts[1].text == ".";
                        let root = self.check_root(t0, scope);
                        if !qualified {
                            self.module_value(root.as_ref(), t0);
                            return;
                        }
                        if let (Some(mi), Some(mn)) = (root, node.child_node("memberName")) {
                            self.check_module_member(&mi, mn.tokens()[0]);
                        }
                    }
                }
                self.recurse(node, scope);
            }
            _ => self.recurse(node, scope),
        }
    }

    fn recurse(&mut self, node: N, scope: usize) {
        for c in node.kids() {
            self.resolve_expr(c, scope);
        }
    }
}

/// The names a pattern binds (names.py `pattern_bindings`).
pub fn pattern_bindings<'a>(pat: N<'a>) -> Vec<&'a Token> {
    let mut out = Vec::new();
    let ts = pat.direct_tokens();
    let words: Vec<&str> = ts.iter().map(|t| t.text.as_str()).collect();
    if let Some(i) = words.iter().position(|w| *w == "as") {
        out.push(ts[i + 1]);
    }
    if words.first() == Some(&"otherwise") && ts.len() >= 3 {
        out.push(ts[2]);
    }
    if ts.len() == 1 && ts[0].kind == Kind::Lower && ts[0].text != "_" {
        out.push(ts[0]);
    }
    let pfs = pat.child_node("patternFields").map(|n| n.child_nodes("patternField")).unwrap_or_default();
    for pf in pfs {
        // its own fields: a nested pattern's are its sub-pattern's
        if let Some(sub) = pf.find("pattern") {
            out.extend(pattern_bindings(sub));
        }
    }
    for sub in pat.child_nodes("pattern") {
        out.extend(pattern_bindings(sub));
    }
    out
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}
