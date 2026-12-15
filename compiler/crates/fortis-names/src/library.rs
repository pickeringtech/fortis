//! The reference library (reference/library) and the per-package libraries of a package set: a port of the
//! `Library` and `LibraryModule` classes of conformance/tools/names.py.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use fortis_diag::paths::shown;
use fortis_syntax::view::{declarations, N};
use fortis_syntax::{parse_module, Parsed};

pub const CORE_MODULES: &[&str] = &["prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex"];

/// The standard package's modules, as an import names them after `fortis.`: the core modules, then the kits'
/// signature modules of reference/library/kits (`http.server`, `runtime`), which a package imports as a one-module
/// program does (D-1055). conformance/tools/resolve.py's `standard_modules` gives the same list.
pub fn standard_modules() -> Vec<String> {
    let mut out: Vec<String> = CORE_MODULES.iter().map(|s| s.to_string()).collect();
    let kits = repo_root().join("reference").join("library").join("kits");
    let mut found: Vec<String> = std::fs::read_dir(&kits)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| f.strip_prefix("fortis.").and_then(|m| m.strip_suffix(".ft")).map(str::to_string))
        .filter(|m| !CORE_MODULES.contains(&m.as_str()))
        .collect();
    found.sort();
    out.extend(found);
    out
}

/// Whether `fortis.` and these segments name a module of the standard package (tests/cases/names/standard_modules.json).
pub fn is_standard_module(path: &[String]) -> bool {
    standard_modules().contains(&path.join("."))
}

/// The installed toolchain root, shared with head elaboration.
pub fn repo_root() -> PathBuf { fortis_di::toolchain_root() }

#[derive(Clone, Debug)]
pub struct LibDecl {
    pub kind: &'static str,
    pub exported: bool,
    pub members: BTreeSet<String>,
}

pub struct LibraryModule {
    pub path: String,
    pub package: String,
    pub parsed: Arc<Parsed>,
    pub decls: BTreeMap<String, LibDecl>,
    /// the names of its exported extension methods (LR 9.9; X-1403)
    pub extensions: BTreeSet<String>,
    /// the package library a package module's signatures are read in (its own imports and dependency versions)
    pub library: Option<usize>,
}

impl LibraryModule {
    pub fn new(path: &str, package: &str, parsed: Arc<Parsed>, library: Option<usize>) -> LibraryModule {
        let mut decls = BTreeMap::new();
        let mut extensions = BTreeSet::new();
        {
            let root = N::new(&parsed.root, &parsed.toks);
            for d in declarations(root) {
                if let Some(name) = &d.name {
                    decls.insert(name.clone(), LibDecl { kind: d.kind, exported: d.exported, members: members_of(d.node) });
                } else if d.kind == "extend" {
                    extensions.extend(fortis_syntax::view::extension_names(d.node));
                }
            }
        }
        LibraryModule { path: path.to_string(), package: package.to_string(), parsed, decls, extensions, library }
    }
    pub fn tree(&self) -> N<'_> {
        N::new(&self.parsed.root, &self.parsed.toks)
    }
}

/// Associated functions, methods, fields, variants and constants declared directly in a class/enum/interface/mixin.
pub fn members_of(node: N) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for rule in ["classMember", "enumMember", "interfaceMember", "mixinMember", "implementMember"] {
        for m in node.child_nodes(rule) {
            if let Some(head) = m.find("methodHead") {
                if let Some(mn) = head.find("memberName") {
                    out.insert(mn.tokens()[0].text.clone());
                }
                continue;
            }
            if let Some(v) = m.find("variant") {
                out.insert(v.direct_tokens()[0].text.clone());
                continue;
            }
            if let Some(fd) = m.find("fieldDecl") {
                out.insert(fd.direct_tokens()[0].text.clone());
                continue;
            }
            if let Some(cd) = m.find("constDecl") {
                if let Some(t) = cd.direct_tokens().get(1) {
                    out.insert(t.text.clone());
                }
            }
        }
    }
    // Derivations generate associated entry points; the declaration checker judges their applicability and
    // identity (6.10, 6.13). Both conversion spellings retain `from` for v0.1 compatibility (X-552).
    let kids = node.kids();
    for (i, k) in kids.iter().enumerate() {
        if k.text_is("derive") {
            if let Some(list) = kids.get(i + 1).and_then(|c| c.node()) {
                if list.direct_tokens().iter().any(|t| t.text == "Default") {
                    out.insert("default".into());
                }
                if list.direct_tokens().iter().any(|t| t.text == "From" || t.text == "convert") {
                    out.insert("from".into());
                }
            }
        }
        // the JSON format's mixins provide `toJson` and the associated `fromJson` (6.10; X-903): the declaration
        // checker checks that the name is `fortis.codec.json`'s mixin
        if k.text_is("with") {
            let listed: Vec<String> = match kids.get(i + 1) {
                Some(c) => match c.node() {
                    Some(n) => n.tokens().iter().map(|t| t.text.clone()).collect(),
                    None => c.tok().map(|t| vec![t.text.clone()]).unwrap_or_default(),
                },
                None => vec![],
            };
            if listed.iter().any(|t| t == "JsonSerialised") {
                out.insert("toJson".into());
            }
            if listed.iter().any(|t| t == "JsonDeserialised") {
                out.insert("fromJson".into());
            }
        }
    }
    out
}

fn parse_file(path: &Path) -> Arc<Parsed> {
    let src = std::fs::read_to_string(path).unwrap_or_default();
    match parse_module(&src) {
        Ok(p) => Arc::new(p),
        Err(e) => panic!("reference library module {} does not parse: {:?}", shown(&path), e),
    }
}

/// The reference library's parsed modules, read once per process: (module key, package, file, tree).
fn reference_modules() -> &'static Vec<(String, String, String, Arc<Parsed>)> {
    static R: OnceLock<Vec<(String, String, String, Arc<Parsed>)>> = OnceLock::new();
    R.get_or_init(|| {
        let lib = repo_root().join("reference").join("library");
        let mut out = Vec::new();
        for m in CORE_MODULES {
            let p = lib.join(format!("{m}.ft"));
            if p.exists() {
                out.push((format!("fortis.{m}"), "fortis".to_string(), shown(&p), parse_file(&p)));
            }
        }
        for sub in ["kits", "examples"] {
            let d = lib.join(sub);
            if let Ok(rd) = std::fs::read_dir(&d) {
                let mut files: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|f| f.ends_with(".ft")).collect();
                files.sort();
                for f in files {
                    let key = f[..f.len() - 3].to_string();
                    let package = if sub == "kits" { "fortis".to_string() } else { format!("{}@0.0.0", key.rsplit_once('.').map_or(key.as_str(), |(a, _)| a)) };
                    out.push((key, package, shown(d.join(&f)), parse_file(&d.join(&f))));
                }
            }
        }
        out
    })
}

pub struct Library {
    pub modules: BTreeMap<String, Arc<LibraryModule>>,
    pub test_modules: BTreeSet<String>,
    pub test_files: BTreeSet<String>,
}

impl Library {
    pub fn new() -> Library {
        let mut modules = BTreeMap::new();
        for (key, package, file, parsed) in reference_modules() {
            let mut lm = LibraryModule::new(file, package, parsed.clone(), None);
            lm.path = file.clone();
            modules.insert(key.clone(), Arc::new(lm));
        }
        Library { modules, test_modules: BTreeSet::new(), test_files: BTreeSet::new() }
    }
    /// Package identity facts shared by batch and incremental name resolution.
    pub fn note_test_modules(&mut self, package: &crate::project::Package) {
        self.test_modules.extend(package.test_paths.iter().map(|m| format!("{}.{}", package.name, m)));
        if package.root.as_ref().map_or(false, |m| package.is_test_path(m)) {
            self.test_modules.insert(package.name.clone());
        }
        for (path, module) in &package.modules {
            if package.is_test_path(path) {
                self.test_files.insert(shown(&module.file));
                self.test_files.insert(crate::resolve::rel(&module.file));
            }
            for import in module.imports() {
                if package.is_test_import(&import.path) { self.test_modules.insert(import.path.join(".")); }
            }
        }
    }

    pub fn prelude(&self) -> Option<&Arc<LibraryModule>> {
        self.modules.get("fortis.prelude")
    }
}

impl Default for Library {
    fn default() -> Self {
        Library::new()
    }
}

/// The libraries of one check: a single module uses one; a package set has one per package identity.
pub struct Libraries {
    pub libs: Vec<Library>,
}
