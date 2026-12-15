//! fortis-di: the Dependency injection kit's validator and elaboration (Platform 3; spike SP-08).
//!
//! `inject`, `provide` and `context` become ordinary declarations before the core checker runs: an `inject` slot
//! becomes a field (so the class's generated constructor takes it, and tests construct the consumer by hand), and a
//! `context` becomes a class per scope level with factory methods. The kit's own rules are about the provider
//! graph only (selection, placement, cycles); ownership, effects and failures of the wiring are the core's, judged
//! on the elaborated source, and a core diagnostic inside generated code is mapped back to the declaration it was
//! generated from.
//!
//! `source(path)` is what every reader of a module calls: a module that uses neither head reads as written.

pub mod application;
pub mod models;
pub mod emit;
pub mod plan;
pub mod scan;
pub mod schema;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use fortis_diag::paths::{canonical, shown};
use fortis_diag::{Json, Record};

/// Find the installed library by FORTIS_ROOT, executable ancestry, then working-directory ancestry.
pub fn toolchain_root() -> PathBuf {
    if let Ok(r) = std::env::var("FORTIS_ROOT") {
        return PathBuf::from(r);
    }
    // the toolchain root holds the standard library: found from this executable's location (it lives in
    // compiler/target/release/ or debug/), then from the working directory; never a path fixed at compile time, so the
    // compiler built in two directories is the same executable (PROG-NFR-22)
    let holds_library = |d: &Path| d.join("library").join("fortis").join("prelude.ft").is_file();
    let from = |start: Option<PathBuf>| start.and_then(|s| s.ancestors().find(|d| holds_library(d)).map(|d| d.to_path_buf()));
    from(std::env::current_exe().ok().and_then(|e| canonical(&e).ok())).or_else(|| from(std::env::current_dir().ok())).unwrap_or_else(|| PathBuf::from("."))
}

/// A finding of the kit's validator, located in the module being elaborated.
#[derive(Clone, Debug)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
    pub rule: &'static str,
    pub line: usize,
    pub col: usize,
    pub consumer: String,
    pub slot: String,
    pub candidates: Vec<String>,
    /// an edit that repairs the finding: (line, column, inserted text) and the correction's kind
    pub correction: Option<(usize, usize, String, &'static str)>,
}

impl Problem {
    pub fn new(code: &'static str, message: impl Into<String>, rule: &'static str, line: usize, col: usize) -> Problem {
        Problem { code, message: message.into(), rule, line, col, consumer: String::new(), slot: String::new(), candidates: vec![], correction: None }
    }
    pub fn with(mut self, consumer: &str, slot: &str, candidates: Vec<String>) -> Problem {
        self.consumer = consumer.into();
        self.slot = slot.into();
        self.candidates = candidates;
        self
    }
    pub fn fix(mut self, line: usize, col: usize, text: &str, kind: &'static str) -> Problem {
        self.correction = Some((line, col, text.into(), kind));
        self
    }
    pub fn record(&self, file: &str) -> Record {
        let mut r = Record::new(
            self.code,
            self.message.clone(),
            self.rule,
            file,
            self.line,
            self.col,
            Json::obj([("consumer", Json::str(&self.consumer)), ("slot", Json::str(&self.slot)), ("candidates", Json::strs(self.candidates.clone()))]),
        );
        if let Some((line, col, text, kind)) = &self.correction {
            let edit = Json::obj([
                ("file", Json::str(file)),
                ("line", Json::Int(*line as i64)),
                ("column", Json::Int(*col as i64)),
                ("end_line", Json::Int(*line as i64)),
                ("end_column", Json::Int(*col as i64)),
                ("replacement", Json::str(text)),
            ]);
            r.correction = Some(Json::obj([("edits", Json::Arr(vec![edit])), ("kind", Json::str(*kind))]));
        }
        r
    }
}

pub struct Elaborated {
    pub text: String,
    /// for each line of `text` (from 1), the line of the source it comes from
    pub origins: Vec<usize>,
    /// the source's line count: a line beyond it is generated
    pub source_lines: usize,
    pub plans: Vec<Json>,
    pub problems: Vec<Problem>,
}

/// Elaborate one module, given every module of its package (the module itself included) and the package's
/// `name@version`.
pub fn elaborate(file: &str, text: &str, package: &[scan::Module], package_id: &str) -> Elaborated {
    let here = scan::module(file, text);
    let mut problems = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<(String, usize)> = lines.iter().enumerate().map(|(i, l)| (l.to_string(), i + 1)).collect();
    // `inject` slots become fields where they are written: only the word `inject` (and `lazy`) leaves the line, so
    // no other line moves and a slot keeps its place among the fields (Platform 3.1, as revised by SP-08)
    for c in &here.classes {
        for s in &c.slots {
            if s.lazy {
                problems.push(Problem::new("E-DI-011", format!("`inject lazy {}`: lazy edges are not in DI schema v1 (Platform 3.4)", s.name), "PLAT-03-03", s.line, s.col).with(&c.name, &s.name, vec![]));
            }
            // `inject` and a following `lazy` leave the line at the slot's own column, wherever the slot is on it
            let chars: Vec<char> = out[s.line - 1].0.chars().collect();
            let at = s.col - 1;
            let word = |from: usize, w: &str| chars.get(from..from + w.len()).map_or(false, |x| x.iter().collect::<String>() == w);
            if word(at, "inject") {
                let mut end = at + "inject".len();
                while end < chars.len() && chars[end] == ' ' {
                    end += 1;
                }
                if word(end, "lazy") && chars.get(end + 4).map_or(false, |c| *c == ' ') {
                    end += 4;
                    while end < chars.len() && chars[end] == ' ' {
                        end += 1;
                    }
                }
                out[s.line - 1].0 = chars[..at].iter().chain(chars[end..].iter()).collect();
            }
        }
    }
    // contexts: parsed, resolved, removed from the text and generated after it
    let mut contexts = BTreeMap::new();
    let declared: std::collections::BTreeSet<&str> = here.classes.iter().map(|c| c.name.as_str()).collect();
    // the classes every context generates, so two contexts cannot generate one name (`C` and `CApplication`)
    let mut generated_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for h in &here.contexts {
        for g in std::iter::once(h.name.clone()).chain(std::iter::once(format!("{}Provenance", h.name))).chain(schema::LEVELS.iter().filter(|l| **l != "transient").map(|l| plan::level_class(&h.name, l))) {
            generated_by.entry(g).or_default().push(h.name.clone());
        }
    }
    for h in &here.contexts {
        let c = schema::parse(h, &mut problems);
        for l in h.line..=h.end_line.min(out.len()) {
            out[l - 1].0 = String::new();
        }
        if contexts.contains_key(&c.name) {
            problems.push(Problem::new("E-DI-010", format!("the context {} is declared twice", c.name), "PLAT-03-01", h.line, 1));
            continue;
        }
        // the names the elaboration declares may not be the module's own
        let mut generated = vec![c.name.clone(), format!("{}Provenance", c.name)];
        generated.extend(schema::LEVELS.iter().filter(|l| **l != "transient").map(|l| plan::level_class(&c.name, l)));
        if let Some(clash) = generated.iter().find(|g| declared.contains(g.as_str())) {
            problems.push(Problem::new("E-DI-010", format!("the context {} declares the class {clash}, which the module declares already", c.name), "PLAT-03-01", h.line, 1));
            continue;
        }
        if let Some(clash) = generated.iter().find(|g| generated_by.get(*g).map_or(false, |v| v.iter().any(|o| *o != c.name))) {
            let other = generated_by[clash].iter().find(|o| **o != c.name).cloned().unwrap_or_default();
            problems.push(Problem::new("E-DI-010", format!("the contexts {} and {other} both declare the class {clash}", c.name), "PLAT-03-01", h.line, 1));
            continue;
        }
        contexts.insert(c.name.clone(), c);
    }
    let w = plan::World::new(&here, package, package_id.split('@').next().unwrap_or(""));
    let mut plans = Vec::new();
    let mut generated: Vec<(String, usize)> = Vec::new();
    for c in contexts.values() {
        if let Some(r) = plan::resolve(c, &contexts, &w, &mut problems) {
            plans.push(plan::plan_json(&r, package_id));
            let provenance = here.imports.iter().any(|i| i.path == ["fortis", "di", "provenance"]);
            let mut g = emit::Gen::new(&r, &w, provenance);
            generated.push((String::new(), c.line));
            generated.extend(g.lines());
        }
    }
    // `import fortis.di.provenance` is the live-provenance switch the generated code consumes (Platform 3.5): it
    // leaves the elaborated text as a context does, so the core does not report it as an unused import (D-902)
    if !generated.is_empty() {
        for i in here.imports.iter().filter(|i| i.path == ["fortis", "di", "provenance"]) {
            if out.get(i.line - 1).map_or(false, |l| l.0.trim_start().starts_with("import ")) {
                out[i.line - 1].0 = String::new();
            }
        }
    }
    let source_lines = out.len();
    if !generated.is_empty() {
        out.push((format!("// fortis: generated by fortis.di (DI schema v1) from the contexts of this module"), source_lines));
        out.extend(generated);
    }
    Elaborated { text: out.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("\n"), origins: out.iter().map(|x| x.1).collect(), source_lines, plans, problems }
}

/// The package a module belongs to: (root, `name@version`), or None for a lone file.
fn package_of(path: &Path) -> Option<(PathBuf, String)> {
    let mut d = path.parent();
    while let Some(dir) = d {
        let manifest = dir.join("project.yaml");
        if manifest.exists() {
            let text = std::fs::read_to_string(&manifest).unwrap_or_default();
            let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}:")).map(|v| v.trim().trim_matches('"').to_string())).unwrap_or_default();
            return Some((dir.to_path_buf(), format!("{}@{}", field("name"), field("version"))));
        }
        d = dir.parent();
    }
    None
}

fn ft_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut es: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        es.sort();
        for p in es {
            if p.is_dir() {
                ft_files(&p, out);
            } else if p.extension().map_or(false, |e| e == "ft") {
                out.push(p);
            }
        }
    }
}

struct Entry {
    origins: Vec<usize>,
    source_lines: usize,
    records: Vec<Record>,
    plans: Vec<Json>,
}

fn registry() -> &'static Mutex<HashMap<String, Entry>> {
    static R: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key(path: &Path) -> String {
    shown(canonical(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// A module's text as the core reads it: elaborated when it uses the kit's syntax, as written otherwise.
pub fn source(path: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    Ok(source_text(path, text))
}

/// As `source`, for text already read. The Runtime host kit's `application` head is elaborated first (Platform 2.3;
/// `application`), then the Dependency injection kit's heads, whose origins are composed with the first's.
/// Application and dependency-injection elaboration only, for checker frontends that own model expansion.
pub fn source_before_models(path: &Path, text: String) -> String {
    forget(path);
    application_source_text(path, text)
}

pub fn source_text(path: &Path, text: String) -> String {
    // Models are last so private intrinsic provenance names the final ordinary source's token positions.
    registry().lock().unwrap().remove(&key(path));
    models::forget(path);
    let text = application_source_text(path, text);
    if !records(path).is_empty() { models::forget(path); return text; }
    let model = models::elaborate_at(&text,Some(path));
    if model.text==text && model.problems.is_empty() { return text; }
    let file = shown(&path);
    if !model.problems.is_empty() {
        let mut reg = registry().lock().unwrap();
        let prior = reg.remove(&key(path));
        let mut records: Vec<_> = model.problems.iter().map(|p|p.record(&file)).collect();
        if let Some(p) = &prior { for r in &mut records { r.line=p.origins.get(r.line.saturating_sub(1)).copied().unwrap_or(r.line); } }
        reg.insert(key(path), Entry { origins: vec![], source_lines: prior.map_or(model.source_lines,|p|p.source_lines), records, plans: vec![] });
        models::forget(path);
        return text;
    }
    models::register(path, &model);
    let mut reg=registry().lock().unwrap();
    let prior=reg.remove(&key(path));
    let mut origins=model.origins.clone().unwrap_or_default();
    let mut source_lines=model.source_lines;
    let mut plans=vec![];
    if let Some(p)=prior {
        for o in &mut origins { *o=p.origins.get(o.saturating_sub(1)).copied().unwrap_or(*o); }
        // over an application's elaboration, the source keeps the lines the models insert ahead of it, as
        // checker/heads.py's `elaborate` counts them, so the module's last line is not taken for generated code
        // (D-3014)
        let added = if text.contains(application::MARKER) { model.source_lines.saturating_sub(text.split('\n').count()) } else { 0 };
        source_lines=p.source_lines + added; plans=p.plans;
    }
    reg.insert(key(path),Entry {origins,source_lines,records:vec![],plans});
    model.text
}

fn application_source_text(path: &Path, text: String) -> String {
    let app = application::elaborate_at(&text, path);
    if app.origins.is_none() && app.problems.is_empty() {
        return di_source_text(path, text);
    }
    let file = shown(&path);
    // an entry left by an earlier read of this module is replaced, never composed again
    registry().lock().unwrap().remove(&key(path));
    if !app.problems.is_empty() {
        // a malformed head is reported by the kit's findings alone, as a failed DI elaboration is (D-90)
        let records = app.problems.iter().map(|p| p.record(&file)).collect();
        registry().lock().unwrap().insert(key(path), Entry { origins: vec![], source_lines: app.source_lines, records, plans: vec![] });
        return text;
    }
    let origins = app.origins.unwrap_or_default();
    let elaborated = di_source_text(path, app.text);
    let mut reg = registry().lock().unwrap();
    match reg.get_mut(&key(path)) {
        Some(e) => {
            // the DI kit read the elaborated text: its origins and records name that text's lines
            e.origins = e.origins.iter().map(|o| origins.get(o.saturating_sub(1)).copied().unwrap_or(*o)).collect();
            e.source_lines = app.source_lines;
            for r in e.records.iter_mut() {
                r.line = origins.get(r.line.saturating_sub(1)).copied().unwrap_or(r.line);
            }
        }
        None => {
            reg.insert(key(path), Entry { origins, source_lines: app.source_lines, records: vec![], plans: vec![] });
        }
    }
    elaborated
}

fn di_source_text(path: &Path, text: String) -> String {
    if !scan::uses_di(&text) {
        return text;
    }
    let file = shown(&path);
    let (modules, id) = match package_of(path) {
        Some((root, id)) => {
            let mut files = Vec::new();
            ft_files(&root.join("src"), &mut files);
            let ms: Vec<scan::Module> = files.iter().filter_map(|f| std::fs::read_to_string(f).ok().map(|t| scan::module(&shown(&f), &t))).collect();
            (ms, id)
        }
        None => (vec![], String::new()),
    };
    let e = elaborate(&file, &text, &modules, &id);
    let records = e.problems.iter().map(|p| p.record(&file)).collect();
    registry().lock().unwrap().insert(key(path), Entry { origins: e.origins, source_lines: e.source_lines, records, plans: e.plans });
    e.text
}

/// Drop what `source` recorded for a module: a long-running host (a development session) that compiles many
/// sources calls it once it has read a source's records, origins and plans, so the registry stays bounded.
pub fn forget(path: &Path) {
    models::forget(path);
    registry().lock().unwrap().remove(&key(path));
}

/// The kit's findings for a module read through `source`.
pub fn records(path: &Path) -> Vec<Record> {
    registry().lock().unwrap().get(&key(path)).map(|e| e.records.clone()).unwrap_or_default()
}

/// The source line of each line of a module's elaborated text (from 1).
pub fn origins(path: &Path) -> Vec<usize> {
    registry().lock().unwrap().get(&key(path)).map(|e| e.origins.clone()).unwrap_or_default()
}

/// The source boundary used by generated-line diagnostics.
pub fn source_lines(path: &Path) -> usize {
    registry().lock().unwrap().get(&key(path)).map(|e|e.source_lines).unwrap_or(0)
}

/// The plans (static provenance) of a module read through `source`.
pub fn plans(path: &Path) -> Vec<Json> {
    registry().lock().unwrap().get(&key(path)).map(|e| e.plans.clone()).unwrap_or_default()
}

/// The records of modules read through `source`, as every surface reports them (the batch commands and the query
/// database alike): a module whose elaboration failed is reported by the kit's findings alone, as a module that
/// does not parse is by its syntax error; every other record found in generated code moves to the declaration it
/// was generated from.
pub fn report(recs: &mut Vec<Record>, files: &[PathBuf]) {
    report_with(recs, files, &|p: &Path| shown(&p));
}

/// As `report`, with the kit's records naming their files as `name` does, the way the caller's core records name
/// them (fortisc: relative to the repository, however the command named the package), so that a failed module's
/// core records are recognised and both kinds of record name a file alike (D-90). The kit's findings follow the
/// core's in one order, by file, line and column, whatever order the modules were read in.
pub fn report_with(recs: &mut Vec<Record>, files: &[PathBuf], name: &dyn Fn(&Path) -> String) {
    let mut di = Vec::new();
    for f in files {
        for mut r in records(f) {
            r.file = name(Path::new(&r.file));
            di.push(r);
        }
    }
    di.sort_by(|a, b| (a.file.as_str(), a.line, a.column).cmp(&(b.file.as_str(), b.line, b.column)));
    let failed: std::collections::BTreeSet<String> = di.iter().map(|r| r.file.clone()).collect();
    // `name` is a display spelling, not a path relative to the current directory. A package's module checked on its own is
    // named by the command as it was spelt and by the core's records as the package names it, from the checkout or by its
    // whole path: the two are one file (D-2364)
    let file_of = |r: &Record| files.iter().find(|f| name(f) == r.file).or_else(|| files.iter().find(|f| !r.file.is_empty() && Path::new(&key(f)).ends_with(&r.file)));
    recs.retain(|r| !failed.contains(&r.file) && !file_of(r).is_some_and(|f| failed.contains(&name(f))));
    for r in recs.iter_mut() {
        if let Some(file) = file_of(r) {
            let named = std::mem::replace(&mut r.file, shown(file));
            remap(r);
            r.file = named;
        } else { remap(r); }
    }
    recs.extend(di);
}

/// The fields of a record that name a place in its module as `LINE:COLUMN` (an obligation's origin: E-OBL, E-ERR-001).
/// They move with the record (D-2800). conformance/tools/elaboration.py's `POSITION_FIELDS`.
pub const POSITION_FIELDS: [&str; 1] = ["obligation_origin"];

/// The source line of line `line` of an elaborated text whose lines come from `origins` (from 1): the one mapping every
/// record's line, its correction's edits and its position fields go through (D-1735, D-2377, D-2800), as fortis-mir's
/// `Program::source_line` is for runtime records. conformance/tools/elaboration.py's `source_line`.
pub fn source_line(origins: &[usize], line: usize) -> usize {
    line.checked_sub(1).and_then(|i| origins.get(i)).copied().unwrap_or(line)
}

/// A record's message with each place it names in its module's text (`at L:C`, a lambda's `@L:C`, `at line L`) moved
/// to the source's line, as the record's own line is (D-1735, D-2800): the message and the record never disagree.
/// conformance/tools/elaboration.py's `message_lines`.
pub fn message_lines(message: &str, origins: &[usize]) -> String {
    let chars: Vec<char> = message.chars().collect();
    let word = |i: usize| i > 0 && (chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_');
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| chars.get(i + k) == Some(&c));
    let digits = |i: usize| (i..chars.len()).take_while(|&k| chars[k].is_ascii_digit()).count();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < chars.len() {
        let place = if !word(i) && starts(i, "at line ") && digits(i + 8) > 0 {
            Some(("at line ", i + 8, false))
        } else if !word(i) && starts(i, "at ") {
            Some(("at ", i + 3, true))
        } else if chars[i] == '@' {
            Some(("@", i + 1, true))
        } else {
            None
        };
        if let Some((lead, at, column)) = place {
            let n = digits(at);
            let followed = !column || (chars.get(at + n) == Some(&':') && digits(at + n + 1) > 0);
            if n > 0 && followed {
                if let Ok(line) = chars[at..at + n].iter().collect::<String>().parse::<usize>() {
                    out.push_str(lead);
                    out.push_str(&source_line(origins, line).to_string());
                    i = at + n;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// A core record located in generated code moves to the declaration it was generated from, and keeps the
/// generated line it was found on as `generated_line`. Every field that names a line of the elaborated text moves with it.
pub fn remap(r: &mut Record) {
    let reg = registry().lock().unwrap();
    let Some(e) = reg.get(&key(Path::new(&r.file))) else { return };
    if !e.origins.is_empty() {
        r.message = message_lines(&r.message, &e.origins);
    }
    for name in POSITION_FIELDS {
        if let Some(Json::Str(at)) = r.fields.get_mut(name) {
            if let Some((line, column)) = at.split_once(':').and_then(|(l, c)| Some((l.parse::<usize>().ok()?, c.to_string()))) {
                *at = format!("{}:{column}", source_line(&e.origins, line));
            }
        }
    }
    if r.line > e.source_lines {
        if let Some(&o) = e.origins.get(r.line - 1) {
            r.fields.insert("generated_line".into(), Json::Int(r.line as i64));
            r.line = o;
            r.column = 1;
            // an edit of generated code is no edit the reader can make
            r.correction = None;
        }
    } else if let Some(&o) = e.origins.get(r.line - 1) {
        r.line = o;
        // the correction's edits name elaborated lines too: they move with the record (D-1037)
        if let Some(Json::Obj(c)) = &mut r.correction {
            if let Some(Json::Arr(edits)) = c.get_mut("edits") {
                for edit in edits.iter_mut() {
                    let Json::Obj(fields) = edit else { continue };
                    for k in ["line", "end_line"] {
                        if let Some(Json::Int(n)) = fields.get_mut(k) {
                            if let Some(&o) = usize::try_from(*n).ok().filter(|n| *n >= 1).and_then(|n| e.origins.get(n - 1)) {
                                *n = o as i64;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod source_line_tests {
    use super::*;

    #[test]
    fn a_message_names_the_source_lines() {
        let origins: Vec<usize> = [1, 1, 1, 1, 1].into_iter().chain(1..30).collect();
        let said = ["made at 16:3 is", "first at 12:5: each", "at line 9 names", "lambda@10:11 and what 7:2", "Int<1..65535>", "pkg@1.2.0", "at 3:x", "at "];
        let got: Vec<String> = said.iter().map(|m| message_lines(m, &origins)).collect();
        assert_eq!(got, ["made at 11:3 is", "first at 7:5: each", "at line 4 names", "lambda@5:11 and what 7:2", "Int<1..65535>", "pkg@1.2.0", "at 3:x", "at "]);
    }

    #[test]
    fn a_line_maps_through_its_origins_and_any_other_stays() {
        let origins = [3, 3, 1, 2, 4];
        assert_eq!((0..7).map(|n| source_line(&origins, n)).collect::<Vec<_>>(), [0, 3, 3, 1, 2, 4, 6]);
    }

    /// D-2800, D-2377: under an `application` head, a record's position field and its correction's edits move with it.
    #[test]
    fn every_line_of_a_record_moves_with_it() {
        let folder = std::env::temp_dir().join(format!("fortis-di-lines-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("lines.ft");
        let text = "import fortis.http.server { PublicApi, get }\nclass State {}\n@get(\"/ok\")\nexport PublicApi func ok() Int => 7\napplication Probe {\n  state: State\n  routes: [ok]\n}\n";
        std::fs::write(&path, text).unwrap();
        let elaborated = source(&path).unwrap();
        assert!(elaborated.lines().nth(8) == Some("export PublicApi func ok() Int => 7"), "{elaborated}");
        let file = shown(&path);
        let mut r = Record::new("E-ERR-001", "m", "LANG-10-01", &file, 9, 3, Json::obj([("obligation_origin", Json::str("9:11"))]));
        r.correction = Some(Json::obj([("kind", Json::str("k")), ("edits", Json::Arr(vec![Json::obj([("line", Json::Int(9)), ("end_line", Json::Int(9))])]))]));
        remap(&mut r);
        assert_eq!((r.line, r.fields.get("obligation_origin").and_then(Json::as_str)), (4, Some("4:11")));
        let edit = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(Json::as_arr).and_then(|e| e.first()).cloned().unwrap();
        assert_eq!((edit.get("line").and_then(Json::as_i64), edit.get("end_line").and_then(Json::as_i64)), (Some(4), Some(4)));
        forget(&path);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

#[cfg(test)]
mod provenance_import_tests {
    use super::elaborate;

    const WIRING: &str = "import fortis.host { Supervisor }\nimport fortis.di.provenance\n\nexport class Step {\n  size: Int = 1\n}\n\ncontext App {\n  provide Step\n}\n";

    #[test]
    fn a_consumed_provenance_import_leaves_the_elaborated_text() {
        // D-902: the import is the live-provenance switch the generated code consumes (Platform 3.5)
        let e = elaborate("wiring.ft", WIRING, &[], "sample@1.0.0");
        assert!(e.problems.is_empty(), "{:?}", e.problems.iter().map(|p| &p.message).collect::<Vec<_>>());
        let lines: Vec<&str> = e.text.split('\n').collect();
        assert_eq!(lines[0], "import fortis.host { Supervisor }");
        assert_eq!(lines[1], "", "the import's line stays, empty, so no source line moves");
        assert_eq!(e.source_lines, WIRING.split('\n').count());
        assert!(e.text.contains("record AppProvenance("), "{}", e.text);
    }

    #[test]
    fn an_unconsumed_provenance_import_stays() {
        // without a context nothing is generated, so nothing consumed the import and the core judges it
        let text = "import fortis.di.provenance\n\nexport class Step {\n  size: Int = 1\n}\n";
        let e = elaborate("plain.ft", text, &[], "sample@1.0.0");
        assert_eq!(e.text.split('\n').next(), Some("import fortis.di.provenance"));
    }
}
