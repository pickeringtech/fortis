//! Package sets and the import split (Language Reference 4.1-4.6): a port of conformance/tools/resolve.py.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fortis_diag::paths::{canonical, shown};
use fortis_diag::{Json, Record};
use fortis_syntax::error_codes;
use fortis_syntax::view::N;

use crate::project::{find_package_dir, ManifestError, Package};

/// 4.6's entry forms: `async` and `try` as needed, and `recovers` when the program discharges a failure it did not report
/// (10.4, 11.3; D-111, the user's decision of 26 Oct 2026), in the grammar's modifier order.
pub const MAIN_FORMS: &[&str] = &["", "try", "async", "async try", "recovers", "try recovers", "async recovers", "async try recovers"];

pub struct PackageSet {
    pub records: Vec<Record>,
    pub root_key: String,
    /// packages in discovery order: key (name, or name@version for a second version) -> package
    pub packages: Vec<(String, Package)>,
    pub identities: Vec<String>,
    pub root_dir: PathBuf,
}

/// An `E-LIM-…` record from a parser's quota error (`E-LIM-NNN: what exceeds the budget of B`).
pub fn limit_record(code: &str, message: &str, file: &str) -> Record {
    let text = message.split_once(": ").map_or(message, |x| x.1).to_string();
    let budget = text.split("the budget of ").nth(1).unwrap_or("").to_string();
    Record::new(code, text.clone(), "PROG-SEC-01", file, 1, 1, Json::obj([("budget", Json::str(&budget)), ("operation", Json::str(text.split(" exceeds").next().unwrap_or(&text)))]))
}

/// The record for a manifest that cannot be loaded: its quota (`E-LIM-003`) or a names error.
pub fn manifest_record(e: &crate::project::ManifestError, file: &str) -> Record {
    let limit = e.0.starts_with("E-LIM-003: ");
    let collision = e.0.starts_with("E-NAM-011: ");
    let message = e.0.strip_prefix("E-LIM-003: ").or_else(|| e.0.strip_prefix("E-NAM-011: ")).unwrap_or(&e.0);
    // a refusal of one line of the manifest names it, `project.yaml:LINE` (a repeated or mis-shaped key; D-1910)
    let at = |source: &str| source.rsplit_once(':').filter(|(file, line)| file.ends_with("project.yaml")
        && !line.starts_with('0') && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|(file, line)| Some((file.to_string(), line.parse::<usize>().ok()?)));
    let (source, detail, line) = match message.split_once(": ") {
        Some((source, detail)) if at(source).is_some() => { let (file, line) = at(source).unwrap(); (file, detail, line) }
        Some((source, detail)) if source.ends_with("project.yaml") => (source.to_string(), detail, 1),
        _ => (file.to_string(), message, 1),
    };
    let absolute = Path::new(&source);
    let file = rel(&absolute);
    // what the manifest quotes is written so that it can be seen (fortis-syntax `characters::visible`; D-2035)
    let message = fortis_syntax::characters::visible(&format!("{file}: {detail}"));
    if limit { return limit_record("E-LIM-003", &format!("E-LIM-003: {message}"), &file); }
    if !collision && detail.starts_with("`edition") {
        // an unknown edition names the editions this toolchain knows (4.8, X-1244)
        let known = if detail.contains("is not an edition this toolchain knows") || detail.contains("is stated twice") { crate::edition::known().iter().map(u32::to_string).collect() } else { vec![] };
        return Record::new("E-NAM-001", message, "LANG-04-11", &file, line, 1, nf("edition", known));
    }
    // a refused manifest breaks LR 4.1's manifest rule (LANG-04-10, D-1762); the tests/ collision keeps its own rule
    Record::new(if collision { "E-NAM-011" } else { "E-NAM-001" }, message, if collision { "LANG-04-03" } else { "LANG-04-10" }, &file, line, 1, nf("", vec![]))
}

pub fn rel(p: &Path) -> String {
    let absolute = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut normal = std::path::PathBuf::new();
    for c in absolute.components() {
        match c {
            std::path::Component::CurDir => {},
            std::path::Component::ParentDir => { normal.pop(); },
            c => normal.push(c.as_os_str()),
        }
    }
    let root = crate::library::repo_root();
    shown(normal.strip_prefix(&root).unwrap_or(&normal))
}

/// The record a module of a package gets when another module's syntax record stops the package check before this
/// module is checked at all, names included (D-51.8): any syntax record, one after a parse that succeeds included
/// (`E-SYN-004`, `E-SYN-014`). conformance/tools/resolve.py's `NOT_NAME_CHECKED` is this text (X-1298).
pub const NOT_NAME_CHECKED: &str = "this module was not checked: another module of the package has a syntax error";

/// The line of a manifest's `name` key, as both checkers find it for a record about the name (1 when there is none):
/// the first top-level line, one that does not start with a blank, whose key, before its `:` and without blanks or
/// quotes, is `name`: a nested `name:` under `features:` is not the package's (D-3065). conformance/tools/resolve.py
/// `name_line`.
pub fn name_line(text: &str) -> usize {
    text.split('\n')
        .position(|l| !l.starts_with(char::is_whitespace) && l.split_once(':').is_some_and(|(k, _)| k.trim().trim_matches(|c| c == '"' || c == '\'') == "name"))
        .map_or(1, |i| i + 1)
}

fn nf(name: &str, cands: Vec<String>) -> Json {
    Json::obj([("name", Json::str(name)), ("candidates", Json::strs(cands))])
}

/// The first of 4.6's `List`, `String` and `Void` bound by a declaration or an import of `m`. The package resolver
/// has no scope origins, so a module-level binding of the name is not the prelude type.
fn entry_type_shadow(m: &crate::project::Module, which: &[&str]) -> Option<String> {
    which.iter().find(|n| !matches!(entry_origin(m, n).as_deref(), None | Some("prelude"))).map(|n| n.to_string())
}

/// Where the module's name `n` comes from (reading::param_findings): "module", an import path, "alias:<path>",
/// "prelude" for 4.6's prelude types, or None.
fn entry_origin(m: &crate::project::Module, n: &str) -> Option<String> {
    if m.decls().iter().any(|d| d.name.as_deref() == Some(n)) {
        return Some("module".into());
    }
    for imp in m.imports() {
        let path = imp.path.join(".");
        match &imp.members {
            None => {
                if imp.alias.as_deref().or_else(|| imp.path.last().map(|s| s.as_str())) == Some(n) {
                    return Some(format!("alias:{path}"));
                }
            }
            Some(ms) => {
                if ms.iter().any(|mm| mm == n) {
                    return Some(path);
                }
            }
        }
    }
    if ["List", "String", "Void"].contains(&n) {
        Some("prelude".into())
    } else {
        None
    }
}

/// The identity-to-directory mapping shared by resolution and both lock operations.
pub fn load_graph(root_dir: &Path, search: &Path) -> Result<(Vec<(String, Package)>, Vec<Record>), ManifestError> {
    load_graph_with(root_dir, search, &[])
}

/// `load_graph` with `held` files added to each package's layout as if saved (`Package::load_with`; X-1293).
pub fn load_graph_with(root_dir: &Path, search: &Path, held: &[PathBuf]) -> Result<(Vec<(String, Package)>, Vec<Record>), ManifestError> {
    let root = Package::load_with(root_dir, held)?;
    let mut packages = vec![(root.name.clone(), root)];
    let mut records = vec![];
    let mut todo = vec![0usize];
    while let Some(i) = todo.pop() {
        let deps = packages[i].1.dependencies.clone();
        let pdir = packages[i].1.dir.clone();
        let pid = packages[i].1.identity();
        for (dep, ver) in deps {
            // a standard package: one of the published compatibility set, at the set's version (PLAT-01-01)
            if crate::compat::is_standard(&dep) {
                if let Some(r) = crate::compat::check(&dep, &ver, &pdir.join("project.yaml")) {
                    records.push(r);
                }
                continue;
            }
            let d = find_package_dir(search, &dep, Some(&ver));
            let d = match d {
                Some(d) => d,
                None => {
                    records.push(Record::new("E-NAM-001", fortis_syntax::characters::visible(&format!("dependency {dep}@{ver} of {pid} not found")), "LANG-04-03", &rel(&pdir.join("project.yaml")), 1, 1, nf(&dep, vec![])));
                    continue;
                }
            };
            let p = Package::load_with(&d, held)?;
            if p.identity() != format!("{dep}@{ver}") {
                records.push(Record::new("E-NAM-001", fortis_syntax::characters::visible(&format!("dependency {dep}@{ver} of {pid}: the package found is {}", p.identity())), "LANG-04-03", &rel(&pdir.join("project.yaml")), 1, 1, nf(&dep, vec![p.identity()])));
                continue;
            }
            if let Some((_, previous)) = packages.iter().find(|(_, q)| q.identity() == p.identity()) {
                if canonical(&previous.dir).ok() != canonical(&p.dir).ok() {
                    let mut candidates = vec![rel(&previous.dir), rel(&p.dir)];
                    candidates.sort();
                    records.push(Record::new("E-NAM-001", fortis_syntax::characters::visible(&format!("package identity {} resolves to more than one directory", p.identity())), "LANG-04-03", &rel(&pdir.join("project.yaml")), 1, 1, nf(&p.identity(), candidates)));
                }
                continue;
            }
            let key = if packages.iter().any(|(k, _)| *k == p.name) { p.identity() } else { p.name.clone() };
            packages.push((key, p));
            todo.push(packages.len() - 1);
        }
    }
    Ok((packages, records))
}

impl PackageSet {
    pub fn load(root_dir: &Path, search: &Path) -> Result<PackageSet, ManifestError> {
        PackageSet::load_with(root_dir, search, &[])
    }

    /// The package set with `held` files added to its packages' layouts as if saved (`Package::load_with`): the
    /// workspace's unsaved modules are modules of the set by the loader's own rules (X-1293). Their texts are the
    /// caller's to give; each module is first parsed from disk, as `load` parses it.
    pub fn load_with(root_dir: &Path, search: &Path, held: &[PathBuf]) -> Result<PackageSet, ManifestError> {
        let (packages, records) = load_graph_with(root_dir, search, held)?;
        let mut ps = PackageSet { root_key: packages[0].0.clone(), identities: packages.iter().map(|(_, p)| p.identity()).collect(), packages, records, root_dir: root_dir.to_path_buf() };
        let model_packages=ps.packages.iter().map(|(_,p)|fortis_di::models::SourcePackage{
            dir:p.dir.clone(),name:p.name.clone(),version:p.version.clone(),root:p.root.clone(),
            exports:p.exports.iter().cloned().collect(),dependencies:p.dependencies.iter().cloned().collect(),
            modules:p.modules.iter().map(|(name,m)|(name.clone(),std::path::PathBuf::from(&m.file))).collect(),
        }).collect();
        fortis_di::models::with_packages(model_packages,||{
            for (_, p) in ps.packages.iter_mut() { p.parse_all(); }
        });
        // a lockfile pins the resolution: it is verified before anything uses the package set (PROG-ARC-04); a command
        // that reads text leaves its pins out, never its refusal of the lockfile's text (X-1297; D-2039)
        for record in crate::lock::load_records(root_dir, search, crate::lock::Pins::InProcess, false) {
            if crate::lock::text_only() && crate::lock::is_pin(&record) { continue; }
            if !ps.records.iter().any(|r| r.to_json_line() == record.to_json_line()) { ps.records.push(record); }
        }
        Ok(ps)
    }

    pub fn root(&self) -> &Package {
        &self.packages[0].1
    }

    fn record(&mut self, code: &str, msg: String, rule: &str, file: &Path, line: usize, col: usize, fields: Json) {
        // a manifest's names and versions are quoted so that they can be seen (D-2035)
        self.records.push(Record::new(code, fortis_syntax::characters::visible(&msg), rule, &rel(file), line, col, fields));
    }

    /// Packages the import split may name from `pkg`: itself and its declared dependencies (pinned version).
    pub fn visible_packages(&self, pkg: usize) -> Vec<(String, usize)> {
        let p = &self.packages[pkg].1;
        let mut out = vec![(p.name.clone(), pkg)];
        for (dep, ver) in &p.dependencies {
            if crate::compat::is_standard(dep) {
                continue;
            }
            for (i, (_, q)) in self.packages.iter().enumerate() {
                if q.name == *dep && q.version == *ver {
                    if let Some(e) = out.iter_mut().find(|(n, _)| n == dep) {
                        e.1 = i;
                    } else {
                        out.push((dep.clone(), i));
                    }
                }
            }
        }
        out
    }

    fn visible_get(&self, pkg: usize, name: &str) -> Option<usize> {
        self.visible_packages(pkg).into_iter().find(|(n, _)| n == name).map(|(_, i)| i)
    }

    /// The refusal of each package of the set named in the standard library's namespace, `fortis` or `fortis.…`
    /// (LR 4.1; D-3021): that namespace is the toolchain's own, whose packages are never read from a folder. A
    /// package named so was taken for the standard library (its types lost their identity, its body-less functions
    /// their effects), and one named `fortis` put its modules in place of the library's (`src/host.ft` for
    /// `fortis.host`). The record is `E-NAM-001` at the manifest's `name` line, and the check goes on, so that each
    /// of the package's own findings is reported too. conformance/tools/resolve.py `namespace_records`.
    pub fn namespace_records(&self) -> Vec<Record> {
        let mut out = Vec::new();
        for (_, p) in &self.packages {
            if !crate::compat::is_standard(&p.name) {
                continue;
            }
            let manifest = p.dir.join("project.yaml");
            let line = name_line(&std::fs::read_to_string(&manifest).unwrap_or_default());
            let rest = p.name.strip_prefix("fortis.").unwrap_or("");
            let suggest = if rest.is_empty() { String::new() } else { format!(", such as `{rest}`") };
            let message = format!("{}: package name `{}` is in the standard library's namespace: `fortis` and every `fortis.…` name belong to the toolchain's own packages (4.1); give the package a name of its own{suggest}", rel(&manifest), p.name);
            let candidates = if rest.is_empty() { vec![] } else { vec![rest.to_string()] };
            out.push(Record::new("E-NAM-001", fortis_syntax::characters::visible(&message), "LANG-04-10", &rel(&manifest), line, 1, nf(&p.name, candidates)));
        }
        out
    }

    fn check_prefix_ambiguity(&mut self, pkg: usize) {
        let mut names: Vec<String> = self.visible_packages(pkg).into_iter().map(|(n, _)| n).collect();
        names.push("fortis".into());
        names.sort();
        names.dedup();
        let pdir = self.packages[pkg].1.dir.clone();
        for a in &names {
            for b in &names {
                if b != a && b.starts_with(&format!("{a}.")) {
                    let rest = &b[a.len() + 1..];
                    let mods: Vec<String> = if a == "fortis" {
                        crate::library::standard_modules()
                    } else {
                        let i = self.visible_get(pkg, a).unwrap();
                        self.packages[i].1.modules.keys().cloned().collect()
                    };
                    if mods.iter().any(|m| m == rest || m.starts_with(&format!("{rest}."))) {
                        self.record(
                            "E-NAM-010",
                            format!("package {b} is also module path {rest} of package {a}: the import split is ambiguous"),
                            "LANG-04-03",
                            &pdir.join("project.yaml"),
                            1,
                            1,
                            nf(b, vec![a.clone(), b.clone()]),
                        );
                    }
                }
            }
        }
    }

    fn split(&self, pkg: usize, segs: &[String]) -> (Option<String>, Vec<String>) {
        let mut visible: Vec<String> = self.visible_packages(pkg).into_iter().map(|(n, _)| n).collect();
        visible.push("fortis".into());
        for i in (1..=segs.len()).rev() {
            let cand = segs[..i].join(".");
            if visible.contains(&cand) {
                return (Some(cand), segs[i..].to_vec());
            }
        }
        (None, segs.to_vec())
    }

    fn check_module(&mut self, pkg: usize, modkey: &str) {
        let (file, decl_names, imps) = {
            let m = &self.packages[pkg].1.modules[modkey];
            let decl_names: Vec<String> = m.decls().iter().filter_map(|d| d.name.clone()).collect();
            let imps: Vec<(Vec<String>, Option<String>, Option<Vec<String>>, usize, usize)> =
                m.imports().iter().map(|i| (i.path.clone(), i.alias.clone(), i.members.clone(), i.token.line, i.token.col)).collect();
            (m.file.clone(), decl_names, imps)
        };
        let mut bound: BTreeMap<String, String> = BTreeMap::new();
        for (path, alias, members, line, col) in imps {
            let (pkg_name, rest) = self.split(pkg, &path);
            let pkg_name = match pkg_name {
                None => {
                    let cands = self.visible_packages(pkg).into_iter().map(|(n, _)| n).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
                    self.record("E-NAM-001", format!("import {} names no declared package", path.join(".")), "LANG-04-03", &file, line, col, nf(&path.join("."), cands));
                    continue;
                }
                Some(p) => p,
            };
            let mut target_exports: Option<Vec<String>> = None;
            // a listed name may name the module's exported extension methods (4.3, 9.9; X-1403): such a name binds nothing
            // in the module's namespace, so it neither collides nor counts as bound twice
            let mut target_extensions: std::collections::BTreeSet<String> = Default::default();
            let modname;
            if pkg_name == "fortis" {
                if !crate::library::is_standard_module(&rest) {
                    self.record("E-NAM-001", format!("fortis has no module {}", rest.join(".")), "LANG-04-03", &file, line, col, nf(&rest.join("."), crate::library::standard_modules()));
                    continue;
                }
                modname = rest.join(".");
            } else {
                let ti = self.visible_get(pkg, &pkg_name).unwrap();
                let tp = &self.packages[ti].1;
                modname = if !rest.is_empty() { rest.join(".") } else { tp.root.clone().unwrap_or_default() };
                if modname.is_empty() {
                    let cands = tp.modules.keys().cloned().collect();
                    self.record("E-NAM-001", format!("package {pkg_name} has no root module; name a module"), "LANG-04-03", &file, line, col, nf(&pkg_name, cands));
                    continue;
                }
                if tp.is_test_path(&modname) {
                    if ti != pkg {
                        self.record("E-NAM-001", format!("test-only module {modname} of {pkg_name} is private to its package"), "LANG-04-03", &file, line, col, nf(&modname, vec![]));
                        continue;
                    }
                    if !tp.include_tests { continue; }
                }
                let target = tp.modules.get(&modname);
                if target.is_none() {
                    let cands = tp.modules.keys().cloned().collect();
                    self.record("E-NAM-001", format!("package {pkg_name} has no module {modname}"), "LANG-04-03", &file, line, col, nf(&modname, cands));
                    continue;
                }
                if ti != pkg && !tp.exports.contains(&modname) {
                    let mut cands = tp.exports.clone();
                    cands.sort();
                    self.record("E-NAM-001", format!("module {modname} of {pkg_name} is not in its exports"), "LANG-04-03", &file, line, col, nf(&modname, cands));
                    continue;
                }
                let t = target.unwrap();
                target_exports = Some(t.decls().iter().filter(|d| d.exported && d.name.is_some()).map(|d| d.name.clone().unwrap()).collect());
                target_extensions = t.decls().iter().filter(|d| d.kind == "extend").flat_map(|d| fortis_syntax::view::extension_names(d.node)).collect();
            }
            let names: Vec<String> = match &members {
                None => vec![alias.clone().unwrap_or_else(|| path.last().unwrap().clone())],
                Some(ms) => {
                    if let Some(exported) = &target_exports {
                        let mut ex = exported.clone();
                        ex.sort();
                        ex.dedup();
                        for m in ms {
                            if !exported.contains(m) && !target_extensions.contains(m) {
                                self.record("E-NAM-001", format!("{pkg_name}.{modname} exports no {m}"), "LANG-04-04", &file, line, col, nf(m, ex.clone()));
                            }
                        }
                        ms.iter().filter(|m| exported.contains(m) || !target_extensions.contains(*m)).cloned().collect()
                    } else {
                        ms.clone()
                    }
                }
            };
            for n in names {
                if bound.contains_key(&n) || decl_names.contains(&n) {
                    // the candidate is the first binding: a later import of the same name does not replace it (LR 4.3)
                    let c = bound.get(&n).cloned().unwrap_or_else(|| "declaration".into());
                    self.record("E-NAM-001", format!("import binds {n} twice or collides with a declaration"), "LANG-04-03", &file, line, col, nf(&n, vec![c]));
                }
                bound.entry(n).or_insert_with(|| path.join("."));
            }
        }
        // the module is judged by its own package's edition (4.8, X-1244): a form that edition retires is refused
        let p = &self.packages[pkg].1;
        let entry = p.entry.as_deref() == Some(modkey) && !p.exports.iter().any(|e| e == modkey);
        let retired: Vec<(usize, usize, usize, String)> = p.modules[modkey].tree()
            .map(|t| crate::edition::retired_forms(t, entry, p.edition).into_iter().map(|(x, m)| (x.line, x.col, crate::edition::removal_end(t, x), m)).collect())
            .unwrap_or_default();
        for (line, col, end, message) in retired {
            self.record("E-NAM-001", message, "LANG-04-11", &file, line, col, nf("main", vec![]));
            // the record's correction removes the retired `export` (4.8; D-2084)
            let edit = Json::obj([
                ("file", Json::str(rel(&file))),
                ("line", Json::Int(line as i64)),
                ("column", Json::Int(col as i64)),
                ("end_line", Json::Int(line as i64)),
                ("end_column", Json::Int(end as i64)),
                ("replacement", Json::str("")),
            ]);
            self.records.last_mut().unwrap().correction = Some(Json::obj([("kind", Json::str("remove `export`")), ("edits", Json::Arr(vec![edit]))]));
        }
    }

    fn check_entry(&mut self) {
        let (entry, dir) = (self.root().entry.clone(), self.root().dir.clone());
        let entry = match entry {
            Some(e) => e,
            None => return,
        };
        let res = {
            let pkg = self.root();
            match pkg.modules.get(&entry) {
                None => Err(vec![("E-NAM-001", format!("entry module {entry} does not exist"), dir.join("project.yaml"), 1, 1, nf(&entry, pkg.modules.keys().cloned().collect()))]),
                Some(m) => {
                    let decls = m.decls();
                    let mains: Vec<_> = decls.iter().filter(|d| d.kind == "func" && d.name.as_deref() == Some("main")).collect();
                    if mains.is_empty() {
                        // the entry module's function main is the entry, exported or not (4.6, X-345)
                        Err(vec![("E-NAM-001", format!("entry module {entry} declares no main"), m.file.clone(), 1, 1, nf("main", decls.iter().filter_map(|d| d.name.clone()).collect()))])
                    } else {
                        let head = mains[0].node.find("funcHead").unwrap();
                        let words = head.find("modifiers").map(|m| m.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                        let sig = head.find("funcSignature").unwrap();
                        let ret = sig.find("returnType").map(|r| r.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                        let form = crate::reading::ENTRY_FORM;
                        let tok = mains[0].token.unwrap();
                        if !MAIN_FORMS.contains(&words.as_str()) || !(ret == "Void" || ret.is_empty()) || sig.find("typeParams").is_some() || sig.find("whereClause").is_some() {
                            let text = sig.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
                            Err(vec![("E-NAM-001", format!("main has signature `{words} func main{text}`, not one of the forms of 4.6"), m.file.clone(), tok.line, tok.col, nf("main", vec![form.into()]))])
                        } else if entry_type_shadow(m, &["Void"]).is_some() {
                            // the token text can match while `Void` names a declaration or import of this module.
                            // 4.6's forms use the prelude types (D-51.2)
                            Err(vec![("E-NAM-001", "main's `Void` is not the prelude Void, so the signature is not one of the forms of 4.6".to_string(), m.file.clone(), tok.line, tok.col, nf("main", vec![form.into()]))])
                        } else {
                            let found = crate::reading::param_findings(sig, &|n: &str| entry_origin(m, n));
                            if found.is_empty() {
                                Ok(())
                            } else {
                                Err(found.into_iter().map(|(code, msg, t, fields)| (code, msg, m.file.clone(), t.line, t.col, fields)).collect())
                            }
                        }
                    }
                }
            }
        };
        if let Err(found) = res {
            for (code, msg, file, line, col, fields) in found {
                self.record(code, msg, "LANG-04-06", &file, line, col, fields);
            }
        }
    }

    /// The module key of the set's entry module: its root package's `entry` (4.6), or None for a library.
    pub fn entry_key(&self) -> Option<String> {
        let r = self.root();
        r.entry.as_ref().map(|e| format!("{}.{e}", r.name))
    }

    /// The warnings that follow the package resolver's records, with or without an error among them: the source files
    /// every package ignores (4.2), then the codes of the root package's errors (10.3; X-1364). `run` and `build` read a
    /// package without its tests, and give neither. The daemon gives them in the same place (fortis-query-db's
    /// `Pkg::check`).
    pub fn warning_records(&self) -> Vec<Record> {
        let root = self.root();
        let modules: Vec<_> = root.modules.iter().filter(|(_, m)| m.parsed.is_some() && root.include_tests).map(|(path, m)| (path.clone(), rel(&m.file), m.decls())).collect();
        let mut records = self.ignored_records();
        records.extend(error_codes::warnings(&modules, &root.name));
        // and each escape of a string that 3.6 does not give (D-1911), module by module
        for m in root.modules.values().filter(|_| root.include_tests) {
            if let Some(parsed) = &m.parsed {
                records.extend(fortis_syntax::escapes::warnings(&rel(&m.file), &parsed.toks));
            }
        }
        records
    }

    /// The warning at each source file that nothing reads; one in the folder the package's application serves is published
    /// (`files:`, Platform 2.3, X-1366), not ignored.
    fn ignored_records(&self) -> Vec<Record> {
        let served = |p: &crate::project::Package, file: &Path| {
            let heads = p.modules.values().filter_map(|m| m.parsed.as_ref()).flat_map(|m| fortis_di::application::heads_of_tree(N::new(&m.root, &m.toks)));
            heads.filter_map(|(h, _)| h.files).any(|f| file.starts_with(f.split('/').fold(p.dir.clone(), |d, n| d.join(n))))
        };
        self.packages.iter().flat_map(|(_, p)| p.ignored.iter().filter(|file| !served(p, file)).map(|file| {
            let name = shown(file.strip_prefix(&p.dir).unwrap_or(file));
            let mut r = Record::new("E-NAM-008", "ignored source file outside src/ and tests/", "LANG-04-02", &rel(file), 1, 1, nf(&name, vec!["src/".into(), "tests/".into()]));
            r.severity = "warning".into();
            r
        })).collect()
    }

    /// Each module's syntax records, in package and module order, the judgement a lone file gets however the module is
    /// reached (D-1764, D-1767): a module that does not parse has its file records (`E-SYN-001` with its correction,
    /// `E-SYN-000` with its tokens, `fortis_syntax::ModuleError`), and one that parses is judged after its grammar
    /// (`E-SYN-004`, `E-SYN-014`, the interpolation holes: `fortis_syntax::check::module_records`; D-1757, X-1226), as
    /// conformance/tools/resolve.py's `run` judges it.
    fn syntax_records(&mut self) {
        let mut found = Vec::new();
        for (_, p) in &self.packages {
            for m in p.modules.values() {
                let file = rel(&m.file);
                if let Some(e) = &m.error {
                    let mut records = e.records.clone();
                    if records.is_empty() {
                        records.push(Record::new("E-SYN-000", e.message.clone(), "LANG-03-02", &file, e.line, e.col, Json::obj([("expected_tokens", Json::strs(Vec::<String>::new())), ("found_token", Json::str(""))])));
                    }
                    fortis_syntax::check::name_records(&mut records, &file);
                    if let Some((name, code)) = &e.unnamed {
                        // a code suggested for an error without one is the package's to judge (10.3; X-1364)
                        let module: Vec<String> = m.path.split('.').map(str::to_string).collect();
                        error_codes::suggest_again(&mut records, code, &error_codes::suggested(&error_codes::code_module(&module, &p.name), name, &p.error_codes()));
                    }
                    found.extend(records);
                } else if let Some(parsed) = &m.parsed {
                    found.extend(fortis_syntax::check::module_records(&file, parsed, p.include_tests));
                }
            }
        }
        self.records.extend(found);
    }

    pub fn run(&mut self) -> Vec<Record> {
        self.syntax_records();
        self.check_prefix_ambiguity(0);
        if !self.records.is_empty() {
            let mut records = self.records.clone();
            records.extend(self.warning_records());
            return records;
        }
        for i in 0..self.packages.len() {
            let keys: Vec<String> = self.packages[i].1.modules.iter().filter(|(_, m)| m.parsed.is_some()).map(|(k, _)| k.clone()).collect();
            for k in keys {
                self.check_module(i, &k);
            }
        }
        self.check_entry();
        let mut records = self.records.clone();
        records.extend(self.warning_records());
        records
    }

    /// `run` in parts, for a host that keeps the set and re-runs one module's part after an edit (the daemon,
    /// SP-12). Each returns the records its part of `run` adds and leaves `records` as it found it. The load's own
    /// records, the syntax errors and the prefix ambiguity come first; when there are any, `run` stops there.
    pub fn opening_records(&mut self) -> Vec<Record> {
        let saved = self.records.clone();
        self.syntax_records();
        self.check_prefix_ambiguity(0);
        std::mem::replace(&mut self.records, saved)
    }

    /// The import checks of one parsed module, as `run` makes them.
    pub fn module_records(&mut self, pkg: usize, key: &str) -> Vec<Record> {
        let saved = std::mem::take(&mut self.records);
        self.check_module(pkg, key);
        std::mem::replace(&mut self.records, saved)
    }

    /// The entry module's check, as `run` ends.
    pub fn entry_records(&mut self) -> Vec<Record> {
        let saved = std::mem::take(&mut self.records);
        self.check_entry();
        std::mem::replace(&mut self.records, saved)
    }

    pub fn module_tree(&self, pkg: usize, key: &str) -> Option<N<'_>> {
        self.packages[pkg].1.modules.get(key).and_then(|m| m.tree())
    }
}
