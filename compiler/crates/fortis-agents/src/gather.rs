//! The facts of a package's part, read from what the toolchain already derives (the design's 3.3, "Read from"; no
//! new analysis):
//!
//! - the documentation model (`fortis doc --model`, every declaration with its card): the modules, their summaries
//!   and authority, the exported errors, the purpose, what `main` takes and what the state's fields hold;
//! - the typed IR's route table (`Program.http`, which the VM and native code serve and `fortis openapi` reads): the
//!   routes, their access, parameters, answers and `failures:`, and the authenticators the program builds;
//! - the `application` head as the kit reads it: its state and `caller:`; the schemas its `metrics:` counts; its
//!   `jobs:` (`HttpApp.jobs`), each with its timing, payload, `retry:` and the queues that enqueue it;
//! - the checked architecture (`fortis view --architecture`);
//! - the manifest: name, edition, exports, entry, dependencies, `specs:`.
//!
//! The package is checked by each of these, so a package that does not check gives its records and no facts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fortis_diag::Record;
use fortis_mir::model::{HttpApp, HttpParam, HttpRoute, Program, TypeKind};
use fortis_names::project::MValue;
use fortis_types::types::{strip, Type};
use fortis_view::model::{Entry, Model, Options};

use crate::facts::*;

/// Why a package has no facts: it does not check (its records), or which of its `application` heads to describe is not
/// said (a usage message: it declares several, or none of the name asked for).
#[derive(Debug)]
pub enum NotGathered {
    Records(Vec<Record>),
    Usage(String),
}

/// The facts of the package at `dir`, describing its `application` head `application`: a package that declares several
/// must name one, as `fortis openapi --application` does. Call it on a thread of the checker's stack
/// (`fortis_types::CHECK_STACK`), as fortisc runs every command.
pub fn gather(dir: &Path, application: Option<&str>) -> Result<Facts, NotGathered> {
    let shown = fortis_diag::paths::shown(dir);
    let model = fortis_view::model::package(dir, &shown, Options { private: true, strict: false }).map_err(NotGathered::Records)?;
    let search = fortis_names::project::search_dir(dir);
    let mut ps = fortis_names::resolve::PackageSet::load(dir, &search)
        .map_err(|e| NotGathered::Records(vec![fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&dir.join("project.yaml")))]))?;
    let architecture = if ps.root().architecture.is_some() { Some(architecture(&mut ps).map_err(NotGathered::Records)?) } else { None };
    let manifest = fortis_names::project::read_manifest(&dir.join("project.yaml")).unwrap_or_default();
    let heads = heads(ps.root());
    let names = || heads.iter().map(|(_, h)| h.name.clone()).collect::<Vec<_>>().join(", ");
    let chosen = match (application, heads.len()) {
        (Some(_), 0) => return Err(NotGathered::Usage(format!("{shown} declares no application head; --application names one"))),
        (Some(name), _) => match heads.iter().position(|(_, h)| h.name == name) {
            Some(i) => Some(i),
            None => return Err(NotGathered::Usage(format!("{shown} declares no application {name}; its heads are {}", names()))),
        },
        (None, 0) => None,
        (None, 1) => Some(0),
        (None, _) => return Err(NotGathered::Usage(format!("{shown} declares several application heads ({}): name one with --application NAME", names()))),
    };
    let program = if chosen.is_some() { Some(program(dir, &search).map_err(NotGathered::Records)?) } else { None };
    let cards = Cards::new(&model, &ps);
    let texts = Texts::new(&ps);
    Ok(facts(&model, &cards, &texts, ps.root(), &manifest, &heads, chosen, program.as_ref(), architecture))
}

/// The cards of declarations by their module: the package's own from its documentation model, a dependency's from the
/// dependency's own model (the derivation `fortis doc --model` makes there), read once when first asked.
struct Cards<'a> {
    root: &'a Model,
    /// each dependency but `fortis`: its name and folder
    packages: Vec<(String, PathBuf)>,
    loaded: RefCell<HashMap<String, Option<Model>>>,
}

impl<'a> Cards<'a> {
    fn new(root: &'a Model, ps: &fortis_names::resolve::PackageSet) -> Cards<'a> {
        let packages = ps.packages.iter().skip(1).filter(|(_, p)| p.name != "fortis").map(|(_, p)| (p.name.clone(), p.dir.clone())).collect();
        Cards { root, packages, loaded: RefCell::new(HashMap::new()) }
    }

    /// The card of the declaration a reader writes `name` (`Shop`, `Shop.send`, `work`) in the module `module`
    /// (qualified: `shop.orders`, `dep.worker`), of one of the kinds given; never one of another module.
    fn card(&self, module: &str, name: &str, kinds: &[&str]) -> Option<fortis_types::card::Card> {
        let find = |m: &Model| m.modules.iter().filter(|x| x.qualified == module).flat_map(|x| x.entries.iter()).find(|e| kinds.contains(&e.kind) && written_name(e) == name).and_then(|e| e.card.clone());
        if self.root.modules.iter().any(|x| x.qualified == module) {
            return find(self.root);
        }
        let (package, dir) = self.packages.iter().filter(|(p, _)| module.starts_with(&format!("{p}."))).max_by_key(|(p, _)| p.len())?;
        let mut loaded = self.loaded.borrow_mut();
        let model = loaded.entry(package.clone()).or_insert_with(|| fortis_view::model::package(dir, &fortis_diag::paths::shown(dir), Options { private: true, strict: false }).ok());
        model.as_ref().and_then(find)
    }

    /// The card of the one declaration of the package written `name`, of one of the kinds given; None when no module
    /// or more than one declares it.
    fn card_of_root(&self, name: &str, kinds: &[&str]) -> Option<fortis_types::card::Card> {
        let found: Vec<&Entry> = self.root.modules.iter().flat_map(|m| m.entries.iter()).filter(|e| kinds.contains(&e.kind) && written_name(e) == name).collect();
        match found.as_slice() {
            [one] => one.card.clone(),
            _ => None,
        }
    }
}

/// The source of each module of the package and its dependencies, by the name the typed IR gives it (`shop.orders`),
/// read as `fortis openapi` reads it for an aspect's arguments as written.
struct Texts {
    files: HashMap<String, PathBuf>,
    read: RefCell<HashMap<String, Option<fortis_openapi::docs::Docs>>>,
}

impl Texts {
    fn new(ps: &fortis_names::resolve::PackageSet) -> Texts {
        let files = ps.packages.iter().flat_map(|(_, p)| p.modules.values().map(move |m| (format!("{}.{}", p.name, m.path), m.file.clone()))).collect();
        Texts { files, read: RefCell::new(HashMap::new()) }
    }

    /// The arguments of the aspects on `owner.name` in `module` as written: (the argument's name, its tokens).
    fn arguments(&self, module: &str, owner: &str, name: &str) -> Vec<(String, Vec<String>)> {
        let mut read = self.read.borrow_mut();
        let docs = read.entry(module.to_string()).or_insert_with(|| self.files.get(module).and_then(|f| std::fs::read_to_string(f).ok()).map(|t| fortis_openapi::docs::Docs::read(&t)));
        docs.as_ref().map(|d| d.arguments(owner, name)).unwrap_or_default()
    }
}

/// The `application` heads the root package's modules declare: (the module's path, the head), in module order.
fn heads(root: &fortis_names::project::Package) -> Vec<(String, fortis_di::application::Head)> {
    let mut out = Vec::new();
    for (path, m) in &root.modules {
        if root.is_test_path(path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&m.file) else { continue };
        if !fortis_di::application::uses_application(&text) {
            continue;
        }
        let Ok(parsed) = fortis_syntax::parse_module(&text) else { continue };
        for (h, _) in fortis_di::application::heads_of_tree(fortis_syntax::view::N::new(&parsed.root, &parsed.toks)) {
            out.push((path.clone(), h));
        }
    }
    out
}

/// The package's typed IR without its tests, linked with the library (whose kits declare the errors a route's
/// `failures:` can name).
fn program(dir: &Path, search: &Path) -> Result<Program, Vec<Record>> {
    let root = fortis_names::library::repo_root();
    let (lib, core) = fortis_mir::cache::library(&root);
    let built = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("fortis-agents-build".into())
            .stack_size(fortis_mir::LIBRARY_STACK)
            .spawn_scoped(scope, || fortis_names::project::with_test_modules(false, || fortis_mir::build_package(dir, search, &lib)))
            .expect("start the build thread")
            .join()
            .expect("the build thread")
    });
    built.map(|p| fortis_mir::link(p, &core)).map_err(|(records, errors)| {
        let mut records = records;
        if records.is_empty() {
            records.extend(errors.iter().map(|e| Record::new("E-INT-001", format!("not built: {}", e.message), "PROG-AGT-01", &fortis_diag::paths::shown(dir), e.line as usize, 1, fortis_diag::Json::obj(Vec::<(String, fortis_diag::Json)>::new()))));
        }
        records
    })
}

fn architecture(ps: &mut fortis_names::resolve::PackageSet) -> Result<Architecture, Vec<Record>> {
    let style = match &ps.root().architecture {
        Some(MValue::Map(pairs)) => pairs.iter().find(|(k, _)| k == "style").map(|(_, v)| v.trim_matches('"').to_string()),
        _ => None,
    }
    .unwrap_or_else(|| "hexagonal".into());
    let packages: Vec<String> = ps.packages.iter().skip(1).map(|(_, p)| p.name.clone()).collect();
    let layout = fortis_types::architecture::layout(ps)?;
    let from = |module: &str| -> Option<String> {
        if module.starts_with(&format!("{}.", layout.package)) {
            return None;
        }
        packages.iter().filter(|p| module.starts_with(&format!("{p}."))).max_by_key(|p| p.len()).cloned()
    };
    let mut layers: Vec<(String, Vec<(String, Option<String>, Vec<String>)>)> = Vec::new();
    for layer in fortis_types::architecture::LAYERS {
        let modules = layout.modules.iter().filter(|(l, _, _)| l == layer).map(|(_, m, held)| (m.clone(), from(m), held.clone())).collect();
        layers.push((layer.to_string(), modules));
    }
    layers.push(("root".into(), layout.root.iter().map(|e| (format!("{}.{e}", layout.package), None, Vec::new())).collect()));
    // an adapter is written `module.Class` short of the root's name: a module of the package is qualified with its
    // name, a dependency's is already whole (`dep_ad.impls`)
    let own: std::collections::BTreeSet<String> = ps.root().modules.keys().cloned().collect();
    let ports = layout
        .ports
        .iter()
        .map(|(module, name, adapters)| Port {
            name: name.clone(),
            module: module.clone(),
            adapters: adapters
                .iter()
                .map(|(a, _)| {
                    let (m, class) = a.rsplit_once('.').unwrap_or(("", a));
                    let module = if m.is_empty() { layout.package.clone() } else if own.contains(m) { format!("{}.{m}", layout.package) } else { m.to_string() };
                    (class.to_string(), module)
                })
                .collect(),
        })
        .collect();
    Ok(Architecture { style, layers, ports })
}

/// A file of the package, as it writes it: `src/billing/errors.ft` for the module `billing.errors`.
fn module_file(path: &str) -> String {
    format!("src/{}.ft", path.replace('.', "/"))
}

fn summary_of(e: &Entry) -> Option<String> {
    e.doc.as_ref().map(|d| d.summary.trim().to_string()).filter(|s| !s.is_empty())
}

/// The declaration's name as a reader writes it: `main`, `Store.open`.
fn written_name(e: &Entry) -> String {
    match &e.member_of {
        Some(owner) => format!("{owner}.{}", e.name),
        None => e.name.clone(),
    }
}

/// What the host mints for each request and run (the HTTP kit's `ServerContext` types; a run's `TaskContext` and each
/// `Queue[T]`, Platform 5.5): authority by the checker's rule, but no grant of the package's own, and the Routes table
/// shows the parameter that takes it.
const REQUEST_CONTEXT: [&str; 4] = ["RequestContext", "Logger", "TaskContext", "Queue"];

/// The authority a card's declaration takes through its parameters, each once, in parameter order: not what its body
/// makes or reaches through `self` (its type holds that), nor the request's context.
fn taken(card: &fortis_types::card::Card) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for a in &card.authority {
        let parameter = a.via.as_deref().is_some_and(|via| !via.starts_with("self."));
        if parameter && !REQUEST_CONTEXT.contains(&a.name.as_str()) && !v.contains(&a.name) {
            v.push(a.name.clone());
        }
    }
    v
}

/// What a module's declarations take and hold: (what its `main` takes, what its other functions take and `main` does
/// not, each type that holds authority with what it holds). Orders that a routine edit could move (a helper added, a
/// declaration moved) are code point orders; `main`'s is its parameters'.
fn holders(entries: &[Entry]) -> (Vec<String>, Vec<String>, Vec<(String, Vec<String>)>) {
    let (mut main, mut takes, mut holds) = (Vec::new(), std::collections::BTreeSet::new(), Vec::new());
    for e in entries {
        let Some(card) = &e.card else { continue };
        match e.kind {
            "func" if e.name == "main" && e.member_of.is_none() => main = taken(card),
            "func" | "method" => takes.extend(taken(card)),
            "class" | "enum" if !card.authority.is_empty() => {
                let held: std::collections::BTreeSet<String> = card.authority.iter().map(|a| a.name.clone()).collect();
                holds.push((written_name(e), held.into_iter().collect::<Vec<_>>()));
            }
            _ => {}
        }
    }
    let takes = takes.into_iter().filter(|a| !main.contains(a)).collect();
    holds.sort();
    (main, takes, holds)
}

/// The parameters of a function's head as written: `try func main(network: Network, args: List[String])` gives
/// (`network`, `Network`) and (`args`, `List[String]`).
fn head_params(head: &str) -> Vec<(String, String)> {
    let Some(open) = head.find('(') else { return Vec::new() };
    let (mut depth, mut close) = (0i32, head.len());
    for (i, c) in head[open..].char_indices() {
        match c {
            '(' | '[' | '<' | '{' => depth += 1,
            ')' | ']' | '>' | '}' => {
                depth -= 1;
                if depth == 0 {
                    close = open + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &head[open + 1..close.min(head.len())];
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    let mut push = |s: &str| {
        if let Some((n, t)) = s.split_once(':') {
            let n = n.split_whitespace().last().unwrap_or("").to_string();
            out.push((n, t.trim().split(" = ").next().unwrap_or("").trim().to_string()));
        }
    };
    for (i, c) in inner.char_indices() {
        match c {
            '(' | '[' | '<' | '{' => depth += 1,
            ')' | ']' | '>' | '}' => depth -= 1,
            ',' if depth == 0 => {
                push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    push(&inner[start..]);
    out
}

/// Every fact of the part.
#[allow(clippy::too_many_arguments)]
fn facts(model: &Model, cards: &Cards, texts: &Texts, root: &fortis_names::project::Package, manifest: &[(String, MValue)], heads: &[(String, fortis_di::application::Head)], chosen: Option<usize>, prog: Option<&Program>, architecture: Option<Architecture>) -> Facts {
    let qualified = |path: &str| format!("{}.{path}", root.name);
    let exports: Vec<String> = root.exports.iter().map(|p| qualified(p)).collect();
    // the modules that declare `extend` blocks, whose methods no card describes (D-2842)
    let extends: std::collections::BTreeSet<String> = root
        .modules
        .iter()
        .filter(|(_, m)| {
            m.parsed.as_ref().is_some_and(|p| fortis_syntax::view::declarations(fortis_syntax::view::N::new(&p.root, &p.toks)).iter().any(|d| d.kind == "extend"))
        })
        .map(|(path, _)| path.clone())
        .collect();
    // the modules, in path order
    let modules: Vec<Module> = model
        .modules
        .iter()
        .map(|m| {
            let (main, takes, holds) = holders(&m.entries);
            Module {
                name: m.qualified.clone(),
                path: m.module.clone(),
                file: module_file(&m.module),
                exported: m.exported,
                main,
                takes,
                holds,
                says: m.doc.as_ref().map(|d| d.summary.trim().to_string()).filter(|s| !s.is_empty()),
                extends: extends.contains(&m.module),
            }
        })
        .collect();
    // the exported errors: every `errors` module's first, in path and source order
    let mut errors: Vec<Error> = Vec::new();
    for errors_first in [true, false] {
        for (m, doc) in modules.iter().zip(&model.modules) {
            if m.errors() != errors_first {
                continue;
            }
            for e in doc.entries.iter().filter(|e| e.kind == "error" && e.exported && e.member_of.is_none()) {
                let (code, payload) = match e.card.as_ref().and_then(|c| c.error.clone()) {
                    Some((code, payload)) => (code, payload),
                    None => (e.code.clone().unwrap_or_default(), None),
                };
                errors.push(Error { code, name: e.name.clone(), module: m.name.clone(), file: m.file.clone(), in_errors: m.errors(), payload, says: summary_of(e) });
            }
        }
    }
    // the entry, its `main`, and the purpose
    let entry = root.entry.clone();
    let main = entry.as_ref().and_then(|path| model.modules.iter().find(|m| &m.module == path)).and_then(|m| m.entries.iter().find(|e| e.name == "main" && e.member_of.is_none() && e.kind == "func"));
    let main_takes: Vec<String> = main.and_then(|e| e.card.as_ref()).map(taken).unwrap_or_default();
    let main_args = main.is_some_and(|e| head_params(&e.head).iter().any(|(_, t)| t == "List[String]"));
    let purpose_module = match &entry {
        Some(e) => Some(e.clone()),
        None => root.exports.first().cloned(),
    };
    let purpose = purpose_module.as_ref().and_then(|p| model.modules.iter().find(|m| &m.module == p)).and_then(|m| m.doc.as_ref()).map(|d| d.summary.trim().to_string()).filter(|s| !s.is_empty());
    let purpose_file = purpose_module.as_deref().map_or_else(|| "src/main.ft".to_string(), module_file);
    let dependencies: Vec<(String, String)> = root.dependencies.iter().filter(|(n, _)| n != "fortis").cloned().collect();
    let specs = manifest.iter().any(|(k, _)| k == "specs");
    let mut f = Facts {
        name: root.name.clone(),
        edition: root.edition.max(1),
        form: if entry.is_some() { Form::Program } else { Form::Library },
        exports,
        entry: entry.as_ref().map(|e| qualified(e)),
        purpose,
        purpose_file,
        main_takes,
        main_args,
        state: None,
        caller: None,
        schemes: Vec::new(),
        others: Vec::new(),
        routes: Vec::new(),
        operations: Vec::new(),
        boundaries: Vec::new(),
        jobs: Vec::new(),
        errors,
        modules,
        architecture,
        metrics: None,
        dependencies,
        specs,
    };
    if let (Some(prog), Some(i)) = (prog, chosen) {
        let (module, head) = &heads[i];
        f.others = heads.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, (m, h))| (h.name.clone(), qualified(m))).collect();
        service(&mut f, model, cards, texts, root, prog, module, head);
    }
    f
}

/// The facts of a service: its head, its routes, its counted schemas and the authenticators it builds.
#[allow(clippy::too_many_arguments)]
fn service(f: &mut Facts, model: &Model, cards: &Cards, texts: &Texts, root: &fortis_names::project::Package, prog: &Program, module: &str, head: &fortis_di::application::Head) {
    let ir_module = format!("{}.{module}", root.name);
    let app = prog.applications().find(|a| a.name == head.name || a.name.ends_with(&format!("::{}", head.name)) || a.name.ends_with(&format!(".{}", head.name)));
    let Some(app) = app else { return };
    // the state as the head writes it, and what its type holds: the type of `self` in a route or job that is a method of
    // the state (the typed IR's own resolution, whatever module or alias names it), read from that declaration's card
    let state_type = app
        .routes
        .iter()
        .filter(|r| r.on_state)
        .map(|r| &r.function)
        .chain(app.jobs.iter().filter(|j| j.on_state).map(|j| &j.function))
        .find_map(|name| prog.function(name).and_then(|func| func.params.first().map(|p| func.local(p.local).ty.clone())));
    f.state = head.state.as_ref().map(|s| {
        let card = state_type.as_ref().and_then(|t| match strip(t) {
            Type::Named(n) => prog.types.iter().find(|d| d.name == n.name).and_then(|d| cards.card(&d.module, &own_name(&d.name), &["class", "enum"])),
            _ => None,
        });
        let held = card.map(|c| c.authority.iter().map(|a| Held { name: a.name.clone(), via: a.via.clone() }).collect()).unwrap_or_default();
        (s.text(), held)
    });
    f.caller = head.caller.as_ref().map(|c| c.text());
    // the schemes `fortis openapi` describes, from the same reading of what `main` builds
    f.schemes = fortis_openapi::security::found(prog)
        .schemes()
        .into_iter()
        .map(|s| match s {
            fortis_openapi::security::Scheme::Bearer { jwt } => Scheme::Bearer { jwt },
            fortis_openapi::security::Scheme::ApiKey(h) => Scheme::ApiKey(h),
            fortis_openapi::security::Scheme::Session => Scheme::Session,
        })
        .collect();
    let modules: Vec<String> = model.modules.iter().flat_map(|m| [m.module.clone(), m.qualified.clone()]).collect();
    let (routes, boundaries) = routes(prog, app, &modules, texts);
    f.boundaries = boundaries;
    f.form = Form::Service { application: head.name.clone(), module: ir_module, page: routes.iter().any(|r| r.page) };
    for r in &app.routes {
        if matches!(r.kind.as_str(), "health" | "ready" | "metrics") {
            f.operations.push(r.template.clone());
        }
    }
    f.routes = routes;
    let (jobs, job_boundaries) = jobs(prog, app, cards);
    f.jobs = jobs;
    f.boundaries.extend(job_boundaries);
    let served = f.operations.iter().any(|o| o == "/metrics");
    // the schemas this head's `metrics:` counts (the typed IR gathers every head's)
    let listed: Vec<String> = head.metrics.iter().filter_map(|m| m.parts.last().cloned()).collect();
    if served || !listed.is_empty() {
        let mut counted = Vec::new();
        for schema in &prog.metrics {
            let short = schema.rsplit(['.', ':']).next().unwrap_or(schema);
            if !listed.iter().any(|l| l == short) {
                continue;
            }
            let def = prog.types.iter().filter(|t| t.name == *schema || t.name == short).find(|t| matches!(t.kind, TypeKind::Observation { .. }));
            if let Some(TypeKind::Observation { fields, version }) = def.map(|d| &d.kind) {
                counted.push(Counted {
                    schema: short.to_string(),
                    version: *version,
                    family: format!("{}_total", snake(short)),
                    labels: fields.iter().map(|(n, t, _)| (n.clone(), t.show())).collect(),
                });
            }
        }
        counted.sort_by(|a, b| a.family.cmp(&b.family));
        f.metrics = Some(counted);
    }
}

/// `OrderPlaced` is `order_placed`, `customerTier` `customer_tier` (LR 13; interpreter/metrics.py's `snake`).
pub fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit()) {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// A type's own name, without its module: `Note` for `shop.main::Note`, `shop.main.Note`, or `Note@shop.main` (the
/// typed IR's name for one of two types of that name, X-136).
fn own_name(t: &str) -> String {
    let t = t.split('@').next().unwrap_or(t);
    t.rsplit("::").next().unwrap_or(t).rsplit('.').next().unwrap_or(t).to_string()
}

fn shown_type(t: &Type) -> String {
    strip(t).show()
}

/// A duration in nanoseconds as a literal writes it: `5s`, `1min`, `500ms`.
fn duration(ns: u64) -> String {
    const UNITS: [(u64, &str); 5] = [(3_600_000_000_000, "h"), (60_000_000_000, "min"), (1_000_000_000, "s"), (1_000_000, "ms"), (1_000, "us")];
    for (size, unit) in UNITS {
        if ns >= size && ns % size == 0 {
            return format!("{}{unit}", ns / size);
        }
    }
    format!("{ns}ns")
}

fn is_void(t: &Type) -> bool {
    matches!(strip(t), Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Void" | "Never"))
}

/// What a route's handler answers on success, as `fortis openapi` describes it: the envelope's variants at their
/// statuses, a page (and its 303 when it returns `Page`, which may redirect), no body, or the returned type.
fn answers(prog: &Program, route: &HttpRoute) -> String {
    let ret = prog.function(&route.function).map(|f| f.ret.clone()).unwrap_or_else(|| fortis_types::types::named("Void"));
    let ret = match strip(&ret) {
        Type::Named(n) if n.package.is_empty() && n.name == "Future" && n.args.len() == 1 => n.args[0].clone(),
        t => t.clone(),
    };
    let bodiless = route.status < 200 || route.status == 204 || route.status == 304;
    if !route.responses.is_empty() {
        let variants = match strip(&ret) {
            Type::Named(n) => prog.types.iter().find(|t| t.name == n.name).and_then(|d| match &d.kind {
                TypeKind::Enum { variants } => Some(variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>()),
                _ => None,
            }),
            _ => None,
        };
        let parts: Vec<String> = variants
            .unwrap_or_default()
            .into_iter()
            .map(|v| format!("{} `{v}`", route.responses.iter().find(|(n, _)| *n == v).map_or(route.status, |(_, s)| *s)))
            .collect();
        return parts.join(", ");
    }
    if route.page {
        let page = matches!(strip(&ret), Type::Named(n) if n.name == "Page" && prog.type_def("Page").is_none_or(|d| !fortis_mir::model::is_user_module(&d.module)));
        return if page { format!("{} page, or 303", route.status) } else { format!("{} page", route.status) };
    }
    if is_void(&ret) || bodiless {
        return route.status.to_string();
    }
    format!("{} `{}`", route.status, shown_type(&ret))
}

/// The error a failure code names, the program's own declaration first: `NoSuchNote`, `Busy`; the code when none does.
fn error_name(prog: &Program, code: &str) -> String {
    let mut found: Vec<_> = prog.types.iter().filter(|t| matches!(&t.kind, TypeKind::Error { code: c, .. } if c == code)).collect();
    found.sort_by_key(|t| !fortis_mir::model::is_user_module(&t.module));
    found.first().map_or_else(|| code.to_string(), |t| own_name(&t.name))
}

/// The HTTP kit's `HttpLimits.bodyBytes` default (reference/library/kits/fortis.http.server.ft).
const DEFAULT_BODY_BYTES: usize = 8_388_608;

/// The jobs kit's `retry:` defaults (Platform 5.5: `backoff: Duration = 1s`, `maxBackoff: Duration = 10min`).
const DEFAULT_BACKOFF_NS: u64 = 1_000_000_000;
const DEFAULT_MAX_BACKOFF_NS: u64 = 600_000_000_000;

/// A job's `retry:` as the Jobs table writes it: `1 attempt` (no `retry:`, or one attempt), else the record in its
/// shortest form, the kit's defaults left out, and what it means: `` `{ attempts: 3 }`: 3 attempts, the wait doubling
/// from 1s ``.
fn retry(attempts: u32, backoff_ns: u64, max_backoff_ns: u64) -> String {
    if attempts <= 1 {
        return "1 attempt".into();
    }
    let mut written = vec![format!("attempts: {attempts}")];
    if backoff_ns != DEFAULT_BACKOFF_NS {
        written.push(format!("backoff: {}", duration(backoff_ns)));
    }
    if max_backoff_ns != DEFAULT_MAX_BACKOFF_NS {
        written.push(format!("maxBackoff: {}", duration(max_backoff_ns)));
    }
    let means = if backoff_ns >= max_backoff_ns {
        format!("{attempts} attempts, {} apart", duration(max_backoff_ns))
    } else if max_backoff_ns != DEFAULT_MAX_BACKOFF_NS {
        format!("{attempts} attempts, the wait doubling from {} to at most {}", duration(backoff_ns), duration(max_backoff_ns))
    } else {
        format!("{attempts} attempts, the wait doubling from {}", duration(backoff_ns))
    };
    format!("`{{ {} }}`: {means}", written.join(", "))
}

/// A job's function as the IR names it (`shop.orders::method OrderBook.send`): its module, and its name as a reader
/// writes it (`OrderBook.send`), as `fortis openapi` names a handler.
fn job_name(function: &str) -> (String, String) {
    let (module, label) = function.rsplit_once("::").unwrap_or(("", function));
    let label = label.strip_prefix("method ").or_else(|| label.strip_prefix("function ")).unwrap_or(label);
    (module.to_string(), label.to_string())
}

/// The head's `jobs:`, in their order (Platform 5.5; X-1410): each job and schedule named as a handler is (two of one
/// name both with their module), when it runs (a schedule: its `every:` or `cron:`; a job: the routes and jobs whose
/// `Queue[T]` enqueues its payload, in the head's order), its payload, its `retry:`, and the failure set its card
/// states.
fn jobs(prog: &Program, app: &HttpApp, cards: &Cards) -> (Vec<Job>, Vec<Boundary>) {
    let names: Vec<(String, String)> = app.jobs.iter().map(|j| job_name(&j.function)).collect();
    let shown: Vec<String> = names
        .iter()
        .map(|(module, label)| if names.iter().filter(|(_, l)| l == label).count() > 1 && !module.is_empty() { format!("{module}.{label}") } else { label.clone() })
        .collect();
    // the type a `Queue[U]` enqueues
    let queued = |p: &HttpParam| match strip(&p.ty) {
        Type::Named(n) if p.place == "queue" => n.args.first().map(shown_type),
        _ => None,
    };
    // a parameter enqueues the job at `i`: the IR's index, or, where the IR set none, the job whose payload is `U`
    let enqueues = |params: &[HttpParam], i: usize| {
        let payload = app.jobs[i].payload.as_ref().map(shown_type);
        params.iter().any(|p| p.place == "queue" && (p.job == Some(i) || (p.job.is_none() && payload.is_some() && queued(p) == payload)))
    };
    let ops = fortis_openapi::operations(prog, app, &std::collections::HashMap::new());
    let mut boundaries = Vec::new();
    let jobs = app
        .jobs
        .iter()
        .enumerate()
        .map(|(i, j)| {
            let runs = match (j.kind.as_str(), j.every_ns, &j.cron) {
                ("schedule", Some(ns), _) => format!("every {}, UTC", duration(ns)),
                ("schedule", None, Some(c)) => format!("cron `{c}`, UTC"),
                _ => {
                    let mut by: Vec<String> = app
                        .routes
                        .iter()
                        .zip(&ops)
                        .filter(|(r, o)| !matches!(o.route.kind.as_str(), "health" | "ready" | "metrics") && (enqueues(&r.params, i) || enqueues(&o.route.params, i)))
                        .map(|(_, o)| format!("`{} {}`", o.route.method, o.route.template))
                        .collect();
                    by.extend(app.jobs.iter().enumerate().filter(|(_, k)| enqueues(&k.params, i)).map(|(k, _)| format!("`{}`", shown[k])));
                    if by.is_empty() { "when enqueued".to_string() } else { format!("when enqueued: {}", by.join(", ")) }
                }
            };
            // the job's own card, in its own module (a dependency's from the dependency's model), never another's
            let (module, label) = &names[i];
            let card = cards.card(module, label, &["func", "method"]);
            let (fails, open) = failure_set(card.as_ref());
            // each parameter the run coerces, as the declaration writes it (`msg: CleanMsg coerced by cleanMsg`): the
            // typed IR's job keeps the accepted type, the payload the queue carries (LR 8.5; Platform 5.5)
            for (parameter, written) in card.as_ref().map(|c| head_params(&c.head)).unwrap_or_default() {
                let Some((gets, coercion)) = written.split_once(" coerced by ") else { continue };
                let coercion = coercion.trim().to_string();
                let arrives = j.params.iter().find(|p| p.name == parameter).map_or_else(String::new, |p| format!("{} `{}`", p.place, shown_type(&p.ty)));
                // its failures from its card; one this reading cannot find is an open set, never `none`
                let (fails, open) = match cards.card(module, &coercion, &["func"]).or_else(|| cards.card_of_root(&coercion, &["func"])) {
                    Some(c) => failure_set(Some(&c)),
                    None => (Vec::new(), true),
                };
                boundaries.push(Boundary { at: shown[i].clone(), parameter, arrives, gets: gets.trim().to_string(), coercion, fails, open, job: true });
            }
            Job { name: shown[i].clone(), runs, payload: j.payload.as_ref().map(shown_type), retry: retry(j.attempts, j.backoff_ns, j.max_backoff_ns), fails, open, on_state: j.on_state }
        })
        .collect();
    (jobs, boundaries)
}

/// The named kinds of a card's failure set, and whether it is open; none for a declaration that cannot fail.
fn failure_set(card: Option<&fortis_types::card::Card>) -> (Vec<String>, bool) {
    card.and_then(|c| c.fails.as_ref()).filter(|f| f.can_fail).map_or((Vec::new(), false), |f| (f.identities.clone(), f.open))
}

/// A coercion's declaration as the reader writes it: `orderRequest` for `orders.orderRequest`, `Text.lower` for
/// `shop.main.Text.lower` (the longest module name of the package that begins it is left out).
fn declaration_of(name: &str, modules: &[String]) -> String {
    modules
        .iter()
        .filter(|m| name.starts_with(&format!("{m}.")))
        .max_by_key(|m| m.len())
        .map_or_else(|| name.to_string(), |m| name[m.len() + 1..].to_string())
}

/// The routes of the head, in the order of its `routes:`, without the kit's, each named as `fortis openapi` names its
/// operation; and the parameters their coercions turn into other types (LR 8.5; Platform 4.1).
fn routes(prog: &Program, app: &HttpApp, modules: &[String], texts: &Texts) -> (Vec<Route>, Vec<Boundary>) {
    let mut boundaries = Vec::new();
    let ops = fortis_openapi::operations(prog, app, &std::collections::HashMap::new());
    let routes = app
        .routes
        .iter()
        .zip(&ops)
        .filter(|(_, o)| !matches!(o.route.kind.as_str(), "health" | "ready" | "metrics"))
        .map(|(entry, o)| {
            let r = o.route;
            let at = format!("{} {}", r.method, r.template);
            let caller = r.params.iter().find(|p| p.place == "who").map(|p| shown_type(&p.ty));
            let mut limits = Vec::new();
            // a limit at the kit's default (`HttpLimits.bodyBytes`) is no limit the route sets
            if let Some(b) = r.body_bytes.filter(|b| *b != DEFAULT_BODY_BYTES) {
                limits.push(format!("body {b} bytes"));
            }
            if let Some(b) = r.file_bytes {
                limits.push(format!("files {b} bytes"));
            }
            if let Some(t) = r.timeout_ns {
                limits.push(duration(t));
            }
            if let Some((n, per)) = r.rate {
                limits.push(format!("{n} per {}", duration(per)));
            }
            let mut takes: Vec<String> = Vec::new();
            let mut body: Vec<String> = Vec::new();
            let mut body_at = None;
            let mut form = false;
            for p in &r.params {
                // a coerced parameter arrives as its accepted type, and the handler gets its coercion's
                let ty = match &p.coercion {
                    Some(c) => {
                        boundaries.push(Boundary {
                            at: at.clone(),
                            parameter: p.name.clone(),
                            arrives: format!("{} `{}`", p.place, shown_type(&p.ty)),
                            gets: shown_type(&c.body),
                            coercion: declaration_of(&c.name, modules),
                            fails: c.codes.iter().map(|code| error_name(prog, code)).collect(),
                            open: c.open,
                            job: false,
                        });
                        format!("{} → {}", shown_type(&p.ty), shown_type(&c.body))
                    }
                    None => shown_type(&p.ty),
                };
                match p.place.as_str() {
                    "who" => {}
                    "context" => takes.push(format!("`{}`", p.name)),
                    "path" => takes.push(format!("path `{}: {ty}`", p.name)),
                    "query" => takes.push(format!("query `{}: {ty}`", p.name)),
                    "body" => {
                        if let Some(t) = fortis_openapi::form_of(prog, &p.ty) {
                            form = true;
                            // a coerced form shows both types, as a coerced body does
                            takes.push(match &p.coercion {
                                Some(c) => format!("form `{} → {}`", shown_type(&t), shown_type(&c.body)),
                                None => format!("form `{}`", shown_type(&t)),
                            });
                        } else if p.whole {
                            takes.push(format!("body `{ty}`"));
                        } else {
                            body_at.get_or_insert(takes.len());
                            body.push(format!("{}: {ty}", p.name));
                        }
                    }
                    _ => takes.push(format!("`{}: {ty}`", p.name)),
                }
            }
            if let Some(at) = body_at {
                takes.insert(at, format!("body `{}`", body.join(", ")));
            }
            Route {
                method: r.method.clone(),
                template: r.template.clone(),
                handler: o.id.clone(),
                // the rule as written, as `fortis openapi` writes `x-fortis-auth`; the typed IR's reading without it
                auth: r.auth.as_ref().map(|_| {
                    let written = if r.kind == "handler" { texts.arguments(&o.module, &o.owner, &o.name) } else { Vec::new() };
                    written.iter().find(|(k, _)| k == "auth").map(|(_, v)| v.join("")).unwrap_or_else(|| fortis_openapi::answers::rule_text(r))
                }),
                scopes: r.scopes.clone(),
                on_state: entry.on_state,
                caller,
                limits,
                takes,
                answers: answers(prog, r),
                failures: r.failures.iter().map(|(code, status)| (error_name(prog, code), *status)).collect(),
                page: r.page,
                form,
            }
        })
        .collect();
    (routes, boundaries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_gives_its_parameters() {
        assert_eq!(
            head_params("try func main(network: Network, clock: Clock, args: List[String])"),
            vec![("network".into(), "Network".into()), ("clock".into(), "Clock".into()), ("args".into(), "List[String]".into())]
        );
        assert_eq!(head_params("func f(read m: Map[Int, String], n: Int<1..> = 3) Int"), vec![("m".into(), "Map[Int, String]".into()), ("n".into(), "Int<1..>".into())]);
        assert!(head_params("func f()").is_empty());
    }

    #[test]
    fn durations_are_written_as_literals() {
        assert_eq!(duration(5_000_000_000), "5s");
        assert_eq!(duration(60_000_000_000), "1min");
        assert_eq!(duration(500_000_000), "500ms");
        assert_eq!(duration(7_200_000_000_000), "2h");
        assert_eq!(duration(1_500), "1500ns");
    }

    #[test]
    fn a_retry_is_written_in_its_shortest_form_and_said() {
        assert_eq!(retry(1, 1_000_000_000, 600_000_000_000), "1 attempt");
        assert_eq!(retry(1, 5_000_000_000, 600_000_000_000), "1 attempt");
        assert_eq!(retry(3, 1_000_000_000, 600_000_000_000), "`{ attempts: 3 }`: 3 attempts, the wait doubling from 1s");
        assert_eq!(retry(3, 2_000_000_000, 600_000_000_000), "`{ attempts: 3, backoff: 2s }`: 3 attempts, the wait doubling from 2s");
        assert_eq!(retry(5, 1_000_000_000, 60_000_000_000), "`{ attempts: 5, maxBackoff: 1min }`: 5 attempts, the wait doubling from 1s to at most 1min");
        assert_eq!(retry(2, 3_600_000_000_000, 3_600_000_000_000), "`{ attempts: 2, backoff: 1h, maxBackoff: 1h }`: 2 attempts, 1h apart");
    }

    #[test]
    fn a_job_is_named_as_a_handler_is() {
        assert_eq!(job_name("shop.orders::method OrderBook.send"), ("shop.orders".to_string(), "OrderBook.send".to_string()));
        assert_eq!(job_name("shop.orders::function hourly"), ("shop.orders".to_string(), "hourly".to_string()));
    }

    #[test]
    fn families_are_snake_case() {
        assert_eq!(snake("SignInAttempt"), "sign_in_attempt");
        assert_eq!(snake("OrderV2Placed"), "order_v2_placed");
        assert_eq!(snake("HTTPCall"), "httpcall");
    }
}
