//! project.yaml and package loading (Language Reference 4.1-4.3, 4.6): a port of conformance/tools/project.py.

use std::collections::{BTreeMap, BTreeSet};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fortis_syntax::view::{declarations, imports, DeclInfo, ImportInfo, N};
use fortis_syntax::{parse_module_located, Parsed};

pub const MANIFEST_KEYS: &[&str] = &["schema", "name", "version", "exports", "dependencies", "entry", "root", "kits", "targets", "lint"];

thread_local! { static TEST_MODULES: Cell<bool> = const { Cell::new(true) }; }

/// Whether this command's projection keeps test-only modules and test bodies (`run` and `build` strip them).
pub fn test_modules_included() -> bool {
    TEST_MODULES.with(Cell::get)
}

/// One command's package projection. Nested checks restore their caller's mode.
pub fn with_test_modules<T>(enabled: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore { fn drop(&mut self) { TEST_MODULES.with(|m| m.set(self.0)); } }
    let _restore = Restore(TEST_MODULES.with(|m| m.replace(enabled)));
    f()
}

/// Whether this command keeps test syntax (`check` and `test`); `run`, `build`, `vm` and `native` do not.
pub fn test_modules_enabled() -> bool { TEST_MODULES.with(Cell::get) }

/// Remove test syntax by grammar identity, preserving source positions.
pub fn program_tree(node: &mut fortis_syntax::Node) {
    use fortis_syntax::Child;
    node.children.retain(|c| !matches!(c, Child::Node(n) if matches!(n.name(), "testDecl" | "propertyDecl" | "examplesBlock")));
    for c in &mut node.children { if let Child::Node(n) = c { program_tree(n); } }
}

pub fn ignored_sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(base) = stack.pop() {
        let entries = std::fs::read_dir(&base).into_iter().flatten().filter_map(Result::ok);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name();
                if entry.file_type().map_or(false, |t| t.is_symlink()) || name == ".git"
                    || (base == dir && (name == "src" || name == "tests")) || path.join("project.yaml").is_file() { continue; }
                stack.push(path);
            } else if path.extension().map_or(false, |e| e == "ft") { out.push(path); }
        }
    }
    out.sort();
    out
}

#[derive(Debug)]
pub struct ManifestError(pub String);

#[derive(Clone, Debug)]
pub enum MValue {
    Str(String),
    List(Vec<String>),
    Map(Vec<(String, String)>),
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let b: Vec<char> = v.chars().collect();
    if b.len() >= 2 && b[0] == b[b.len() - 1] && (b[0] == '"' || b[0] == '\'') {
        return b[1..b.len() - 1].iter().collect();
    }
    v.to_string()
}

/// The manifest quotas (PROG-SEC-01): a manifest past them is refused with `E-LIM-003` before it is read.
pub const MAX_MANIFEST_BYTES: usize = 1 << 20;
pub const MAX_MANIFEST_LINES: usize = 10_000;

pub fn read_manifest(path: &Path) -> Result<Vec<(String, MValue)>, ManifestError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::InvalidData { "manifest is not UTF-8" } else { "cannot read manifest" };
        ManifestError(format!("{}: {reason}", path.display()))
    })?;
    if text.len() > MAX_MANIFEST_BYTES || text.lines().count() > MAX_MANIFEST_LINES {
        return Err(ManifestError(format!(
            "E-LIM-003: {}: a manifest of {} bytes and {} lines exceeds the budget of {MAX_MANIFEST_BYTES} bytes and {MAX_MANIFEST_LINES} lines",
            path.display(),
            text.len(),
            text.lines().count()
        )));
    }
    let mut out: Vec<(String, MValue)> = Vec::new();
    let mut current: Option<usize> = None;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        if line.starts_with("  ") && current.is_some() {
            let (k, v) = line.trim().split_once(':').unwrap_or((line.trim(), ""));
            let lint = out[current.unwrap()].0 == "lint";
            if let MValue::Map(m) = &mut out[current.unwrap()].1 {
                if lint && m.iter().any(|(key, _)| key == k.trim()) {
                    return Err(ManifestError(format!("{}: duplicate lint key `{}`", path.display(), k.trim())));
                }
                m.push((k.trim().to_string(), if lint { v.trim().to_string() } else { unquote(v) }));
            }
            continue;
        }
        current = None;
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let (k, v) = (k.trim().to_string(), v.trim());
        if k == "lint" && out.iter().any(|(key, _)| key == "lint") {
            return Err(ManifestError(format!("{}: duplicate lint section", path.display())));
        }
        if v.is_empty() {
            out.push((k, MValue::Map(vec![])));
            current = Some(out.len() - 1);
        } else if v.starts_with('[') {
            let inner = v.trim_matches(|c| c == '[' || c == ']');
            out.push((k, MValue::List(inner.split(',').filter(|x| !x.trim().is_empty()).map(unquote).collect())));
        } else {
            out.push((k, MValue::Str(unquote(v))));
        }
    }
    for req in ["name", "version"] {
        if !out.iter().any(|(k, _)| k == req) {
            return Err(ManifestError(format!("{}: manifest lacks {req}", path.display())));
        }
    }
    for (k, _) in &out {
        if !MANIFEST_KEYS.contains(&k.as_str()) {
            return Err(ManifestError(format!(
                "{}: `{k}` is not a key of fortis.project/v1; configuration cannot add or remove checks, contracts or predicates (PROG-FND-04)",
                path.display()
            )));
        }
    }
    lint_settings(&out).map_err(|e| ManifestError(format!("{}: {e}", path.display())))?;
    Ok(out)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LintSettings {
    pub configured: bool,
    pub strict: bool,
    pub local: bool,
}

pub fn lint_settings(manifest: &[(String, MValue)]) -> Result<LintSettings, String> {
    let Some((_, value)) = manifest.iter().find(|(key, _)| key == "lint") else { return Ok(LintSettings::default()); };
    let MValue::Map(lint) = value else { return Err("lint must be a map".into()); };
    for (key, _) in lint {
        if !["level", "enable"].contains(&key.as_str()) { return Err(format!("unknown lint key `{key}`")); }
    }
    let get = |key: &str, default: &str| lint.iter().find(|(k, _)| k == key).map(|(_,v)| v.clone()).unwrap_or_else(|| default.into());
    let level = unquote(&get("level", "baseline"));
    if !["baseline", "strict"].contains(&level.as_str()) { return Err("lint.level must be baseline or strict".into()); }
    let enable = get("enable", "[]");
    if !enable.starts_with('[') || !enable.ends_with(']') { return Err("lint.enable must be a list of lint names".into()); }
    let values: Vec<_> = enable[1..enable.len()-1].split(',').filter(|x| !x.trim().is_empty()).map(unquote).collect();
    for value in &values {
        if value != "no-local-mutation" { return Err(format!("unknown lint name `{value}`")); }
    }
    Ok(LintSettings { configured: true, strict: level == "strict", local: values.iter().any(|v| v == "no-local-mutation") })
}

pub struct Module {
    pub path: String,
    pub file: PathBuf,
    pub parsed: Option<Arc<Parsed>>,
    pub error: Option<(String, usize, usize)>,
}

impl Module {
    pub fn tree(&self) -> Option<N<'_>> {
        self.parsed.as_ref().map(|p| N::new(&p.root, &p.toks))
    }
    pub fn decls(&self) -> Vec<DeclInfo<'_>> {
        self.tree().map(declarations).unwrap_or_default()
    }
    pub fn imports(&self) -> Vec<ImportInfo<'_>> {
        self.tree().map(imports).unwrap_or_default()
    }
}

pub struct Package {
    pub dir: PathBuf,
    pub name: String,
    pub version: String,
    pub exports: Vec<String>,
    pub entry: Option<String>,
    pub root: Option<String>,
    pub dependencies: Vec<(String, String)>,
    pub modules: BTreeMap<String, Module>,
    pub include_tests: bool,
    pub test_paths: BTreeSet<String>,
    pub ignored: Vec<PathBuf>,
    pub lint: LintSettings,
}

impl Package {
    pub fn load(dir: &Path) -> Result<Package, ManifestError> {
        let m = read_manifest(&dir.join("project.yaml"))?;
        let get = |k: &str| m.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
        let s = |v: Option<MValue>| match v {
            Some(MValue::Str(s)) => Some(s),
            _ => None,
        };
        let exports = match get("exports") {
            Some(MValue::List(l)) => l,
            _ => vec![],
        };
        let dependencies = match get("dependencies") {
            Some(MValue::Map(m)) => m,
            _ => vec![],
        };
        let include_tests = TEST_MODULES.with(Cell::get);
        let mut modules = BTreeMap::new();
        let mut test_paths = BTreeSet::new();
        let src = dir.join("src");
        let tests = dir.join("tests");
        if tests.is_dir() && src.join("tests").is_dir() {
            return Err(ManifestError(format!("E-NAM-011: {}/project.yaml: `tests/` and `src/tests/` cannot coexist: both use the package's tests module path", dir.display())));
        }
        for (source, prefix) in [(src, ""), (tests, "tests.")] {
            let mut stack = vec![source.clone()];
            while let Some(d) = stack.pop() {
                let mut entries: Vec<PathBuf> = std::fs::read_dir(&d).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
                entries.sort();
                for p in entries {
                    if p.is_dir() {
                        if !p.is_symlink() { stack.push(p); }
                    } else if p.extension().map_or(false, |e| e == "ft") {
                        let rel = p.strip_prefix(&source).unwrap().with_extension("");
                        let key = format!("{prefix}{}", rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("."));
                        if !prefix.is_empty() {
                            if modules.get(&key).map_or(false, |m: &Module| m.file.starts_with(dir.join("src"))) {
                                return Err(ManifestError(format!("E-NAM-011: {}/project.yaml: test-only module path {key} also belongs to src/", dir.display())));
                            }
                            test_paths.insert(key.clone());
                        }
                        if prefix.is_empty() || include_tests {
                            modules.insert(key.clone(), Module { path: key, file: p.clone(), parsed: None, error: None });
                        }
                    }
                }
            }
        }
        let package = Package {
            lint: lint_settings(&m).expect("validated manifest"),
            dir: dir.to_path_buf(),
            name: s(get("name")).unwrap_or_default(),
            version: s(get("version")).unwrap_or_default(),
            exports,
            entry: s(get("entry")),
            root: s(get("root")),
            dependencies,
            modules,
            include_tests,
            test_paths,
            ignored: if include_tests { ignored_sources(dir) } else { vec![] },
        };
        if let Some(entry) = package.entry.as_ref().filter(|e| package.is_test_path(e)) {
            return Err(ManifestError(format!("{}/project.yaml: entry module {entry} is test-only; the entry must be under src/", dir.display())));
        }
        Ok(package)
    }

    pub fn is_test_path(&self, path: &str) -> bool {
        self.test_paths.contains(path) || (!self.include_tests && path.starts_with("tests.") && !self.modules.contains_key(path) && !self.dir.join("src/tests").is_dir())
    }

    /// Classify the resolved import, using the manifest's longest package prefix.
    pub fn is_test_import(&self, path: &[String]) -> bool {
        for split in (1..=path.len()).rev() {
            let owner = path[..split].join(".");
            if owner == self.name {
                let module = if split == path.len() { self.root.clone().unwrap_or_default() } else { path[split..].join(".") };
                return self.is_test_path(&module);
            }
            if owner == "fortis" || self.dependencies.iter().any(|(dep, _)| *dep == owner) { return false; }
        }
        false
    }

    pub fn identity(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    pub fn parse_all(&mut self) {
        for m in self.modules.values_mut() {
            // a module is read as the core sees it: elaborated when it uses the DI kit's heads (fortis-di)
            let src = fortis_di::source(std::path::Path::new(&m.file)).unwrap_or_default();
            match parse_module_located(&src) {
                Ok(mut p) => {
                    if !self.include_tests { program_tree(&mut p.root); }
                    m.parsed = Some(Arc::new(p));
                },
                Err(e) => m.error = Some(e),
            }
        }
    }
}

pub fn find_package_dir(search: &Path, name: &str, version: Option<&str>) -> Option<PathBuf> {
    if let Some(v) = version {
        let c = search.join(format!("{name}@{v}"));
        if c.is_dir() {
            return Some(c);
        }
    }
    let c = search.join(name);
    if c.is_dir() {
        Some(c)
    } else {
        None
    }
}


#[cfg(test)]
mod test_modules {
    use super::*;

    #[test]
    fn mode_restored_after_nested_panic() {
        with_test_modules(false, || {
            let failure = std::panic::catch_unwind(|| with_test_modules(true, || {
                assert!(TEST_MODULES.with(Cell::get));
                panic!("unwind");
            }));
            assert!(failure.is_err());
            assert!(!TEST_MODULES.with(Cell::get));
        });
        assert!(TEST_MODULES.with(Cell::get));
    }

    #[test]
    fn projection_keeps_function_tokens_and_removes_all_test_bodies() {
        let mut parsed = fortis_syntax::parse_module("func value() Int => (7)\nexamples { test \"example\" { expect true } }\ntest \"separate\" { expect false }\n").unwrap();
        let tokens = |parsed: &fortis_syntax::Parsed| {
            let declarations = declarations(N::new(&parsed.root, &parsed.toks));
            declarations[0].node.tokens().iter().map(|t| (t.text.clone(), t.line, t.col)).collect::<Vec<_>>()
        };
        let before = tokens(&parsed);
        program_tree(&mut parsed.root);
        assert_eq!(declarations(N::new(&parsed.root, &parsed.toks)).iter().map(|d| d.kind).collect::<Vec<_>>(), vec!["func"]);
        assert_eq!(tokens(&parsed), before);
    }
}
