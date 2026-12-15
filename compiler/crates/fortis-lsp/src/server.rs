//! The server: the documents an editor has open, one workspace per package they are modules of, and what each
//! check last published.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

use fortis_diag::paths::{canonical, shown};
use fortis_diag::{Json, Record};
use fortis_query_db::workspace::Workspace;
use fortis_syntax::lexer::Token;

use crate::outline;
use crate::rpc::{self, ReadError};
use crate::text::{self, end_of, lsp_pos, path_of_uri, record_range, uri_of_path, Encoding, Range};

/// What the server asks of the batch toolchain (fortisc, which runs the server): the two answers for which the
/// workspace has no call.
pub trait Host {
    /// `fortisc check FILE`'s records for a module outside any package, with `text` as its source (R2: a file
    /// outside a package is checked by the batch path on its buffer's text).
    fn check_file(&mut self, path: &Path, text: &str) -> Vec<Record>;
    /// What `fortisc fmt FILE` prints for `path` with `text` as its source; Err with the reason when `fmt` refuses
    /// (a text that does not parse, or a result that would not be the same program). `ws` is the workspace of the
    /// module's package, checked for the texts the editor has, which can answer what formatting reads of the package's
    /// check without checking it again (`Workspace::formatting`; D-2422).
    fn format(&mut self, path: &Path, text: &str, ws: Option<&Workspace>) -> Result<String, String>;
    /// The coerced parameter at (line, column), both 1-based, of the module at `path` whose text is `text`: what the
    /// hover shows and where its coercion is declared (Language Reference 8.5, X-1413); None where there is none.
    fn coercion_at(&mut self, _path: &Path, _text: &str, _line: usize, _column: usize) -> Option<CoercionAt> {
        None
    }
    /// The documentation model of the package that holds the module at `path`, or of the file when it is in no
    /// package, with `text` read as the module's source and every declaration an entry, and the module's name in it
    /// (`fortisc doc --model --private`; X-1411): what hover shows. None when the host has none, or the package does
    /// not check.
    fn doc_model(&mut self, _path: &Path, _text: &str) -> Option<(fortis_view::model::Model, String)> {
        None
    }
}

/// A coerced parameter under the cursor (8.5): the hover's Markdown, what it covers, and the coercion's declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoercionAt {
    pub hover: String,
    /// (line, first column, the column after the last), 1-based
    pub span: (usize, usize, usize),
    /// (file, line, column), 1-based; the file as the checker names it
    pub definition: Option<(String, usize, usize)>,
}

/// What a check covers: a package's workspace, or one standalone module (by the URI it is open as).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Package(PathBuf),
    File(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Uninitialised,
    Running,
    ShutDown,
}

struct Doc {
    path: Option<PathBuf>,
    text: String,
    version: Option<i64>,
    source: Option<Source>,
    /// the package workspaces that hold this document's text over their file
    held: BTreeSet<PathBuf>,
    /// why its own package's workspace does not take its text: the document is then not checked, and says so
    refused: Option<String>,
}

#[derive(Clone)]
struct Diag {
    record: Record,
    range: Range,
}

impl Diag {
    fn json(&self) -> Json {
        Json::obj([
            ("range", self.range.json()),
            ("severity", Json::Int(if self.record.severity == "warning" { 2 } else { 1 })),
            ("code", Json::str(&self.record.code)),
            ("source", Json::str("fortis")),
            ("message", Json::str(&self.record.message)),
            // the record itself, exactly as `fortisc check --format json` prints it
            ("data", self.record.to_json()),
        ])
    }
}

/// A path made absolute against the current directory, `.` and `..` collapsed lexically (as the workspace keys
/// its files).
fn normal(p: &Path) -> PathBuf {
    let absolute = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// What is checked for a document: its text, after the byte-order mark that its file on disk begins with. An editor keeps
/// the mark to itself: it sends the text without it and writes it again when it saves, so `fortisc check` refuses the file
/// (LR 3.1) while the text alone has no fault (D-2421).
fn as_saved<'t>(path: &Path, text: &'t str) -> Cow<'t, str> {
    let mut start = [0; 3];
    let marked = !text.starts_with('\u{feff}') && std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == *"\u{feff}".as_bytes();
    if marked {
        Cow::Owned(format!("\u{feff}{text}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// One file's identity, however it is named: its real path when it exists, else its normal path.
fn identity(p: &Path) -> PathBuf {
    canonical(&p).unwrap_or_else(|_| normal(p))
}

/// The file a record names: relative to the toolchain checkout (as `fortisc check` names a package's files inside
/// it), or absolute.
fn record_path(file: &str) -> PathBuf {
    let p = Path::new(file);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        normal(&fortis_names::library::repo_root().join(p))
    }
}

fn panic_text(p: Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "a panic".into())
}

type Failure = (i64, String);

pub struct Server<'h, W: Write> {
    host: &'h mut dyn Host,
    out: W,
    enc: Encoding,
    phase: Phase,
    docs: BTreeMap<String, Doc>,
    packages: BTreeMap<PathBuf, Workspace>,
    /// what each source's last check published, by URI, in record order
    published: BTreeMap<Source, BTreeMap<String, Vec<Diag>>>,
    /// the sources whose inputs changed since their last check
    dirty: BTreeSet<Source>,
    /// the document's version that each URI's diagnostics were last sent with
    sent: BTreeMap<String, Option<i64>>,
    /// the documentation model hover last read for a document, with the text it was read for; any change to a
    /// document or a file on disk drops them all
    models: BTreeMap<PathBuf, (String, Option<(fortis_view::model::Model, String)>)>,
}

impl<'h, W: Write> Server<'h, W> {
    pub fn new(host: &'h mut dyn Host, out: W) -> Server<'h, W> {
        Server { host, out, enc: Encoding::Utf16, phase: Phase::Uninitialised, docs: BTreeMap::new(), packages: BTreeMap::new(), published: BTreeMap::new(), dirty: BTreeSet::new(), sent: BTreeMap::new(), models: BTreeMap::new() }
    }

    fn send(&mut self, message: Json) {
        // a client that has gone away reads nothing; the input's end then ends the session
        let _ = rpc::write_message(&mut self.out, &message);
    }

    fn log(&mut self, message: String) {
        self.send(rpc::notification("window/logMessage", Json::obj([("type", Json::Int(1)), ("message", Json::str(message))])));
    }

    /// Handle one message read; Some(exit status) when the session ends (`exit`).
    pub fn handle(&mut self, message: Result<Json, ReadError>) -> Option<i32> {
        let m = match message {
            Ok(m) => m,
            Err(ReadError::Json(e)) | Err(ReadError::Framing(e)) => {
                self.send(rpc::error_response(Json::Null, rpc::PARSE_ERROR, &e));
                return None;
            }
        };
        let method = m.get("method").and_then(Json::as_str).map(str::to_string);
        let params = m.get("params").cloned().unwrap_or(Json::Null);
        match (method, m.get("id").cloned()) {
            (Some(method), Some(id)) => {
                self.request(id, &method, &params);
                None
            }
            (Some(method), None) => self.notification(&method, &params),
            // a response: the server sends no requests, so there is nothing it answers
            (None, Some(_)) if m.get("result").is_some() || m.get("error").is_some() => None,
            _ => {
                self.send(rpc::error_response(m.get("id").cloned().unwrap_or(Json::Null), rpc::INVALID_REQUEST, "not a JSON-RPC request or notification"));
                None
            }
        }
    }

    fn request(&mut self, id: Json, method: &str, params: &Json) {
        let refused = match self.phase {
            Phase::Uninitialised if method != "initialize" => Some((rpc::SERVER_NOT_INITIALIZED, "the server is not initialised".to_string())),
            Phase::Running if method == "initialize" => Some((rpc::INVALID_REQUEST, "the server is already initialised".to_string())),
            Phase::ShutDown => Some((rpc::INVALID_REQUEST, "the server is shut down".to_string())),
            _ => None,
        };
        if let Some((code, message)) = refused {
            self.send(rpc::error_response(id, code, &message));
            return;
        }
        // a request sees every change sent before it, checked and published
        self.flush();
        let answer = catch_unwind(AssertUnwindSafe(|| self.answer(method, params)));
        let message = match answer {
            Ok(Ok(result)) => rpc::response(id, result),
            Ok(Err((code, message))) => rpc::error_response(id, code, &message),
            Err(p) => rpc::error_response(id, rpc::INTERNAL_ERROR, &format!("internal defect: {}", panic_text(p))),
        };
        self.send(message);
    }

    fn answer(&mut self, method: &str, params: &Json) -> Result<Json, Failure> {
        match method {
            "initialize" => Ok(self.initialize(params)),
            "shutdown" => {
                self.phase = Phase::ShutDown;
                Ok(Json::Null)
            }
            "textDocument/codeAction" => self.code_actions(params),
            "textDocument/formatting" => self.formatting(params),
            "textDocument/documentSymbol" => {
                let doc = self.doc_of(params)?;
                Ok(outline::symbols(&doc.text, self.enc))
            }
            "textDocument/hover" => self.hover(params),
            "textDocument/definition" => self.definition(params),
            _ => Err((rpc::METHOD_NOT_FOUND, format!("{method} is not served (diagnostics, quick fixes, formatting, the outline, hover, and the definition of a coerced parameter)"))),
        }
    }

    fn initialize(&mut self, params: &Json) -> Json {
        let offered: Vec<&str> = params
            .get("capabilities")
            .and_then(|c| c.get("general"))
            .and_then(|g| g.get("positionEncodings"))
            .and_then(Json::as_arr)
            .map(|a| a.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();
        self.enc = Encoding::choose(&offered);
        self.phase = Phase::Running;
        let capabilities = Json::obj([
            ("positionEncoding", Json::str(self.enc.name())),
            ("textDocumentSync", Json::obj([("openClose", Json::Bool(true)), ("change", Json::Int(1)), ("save", Json::obj([("includeText", Json::Bool(false))]))])),
            ("codeActionProvider", Json::obj([("codeActionKinds", Json::strs(["quickfix"]))])),
            ("documentFormattingProvider", Json::Bool(true)),
            ("documentSymbolProvider", Json::Bool(true)),
            ("hoverProvider", Json::Bool(true)),
            ("definitionProvider", Json::Bool(true)),
        ]);
        Json::obj([
            ("capabilities", capabilities),
            ("serverInfo", Json::obj([("name", Json::str("fortis")), ("version", Json::str(env!("CARGO_PKG_VERSION")))])),
        ])
    }

    fn notification(&mut self, method: &str, params: &Json) -> Option<i32> {
        if method == "exit" {
            return Some(if self.phase == Phase::ShutDown { 0 } else { 1 });
        }
        // before `initialize`, notifications are dropped (LSP 3.17)
        if self.phase == Phase::Uninitialised {
            return None;
        }
        // a document's text or a file changed: hover reads the package again
        if matches!(method, "textDocument/didOpen" | "textDocument/didChange" | "textDocument/didClose" | "textDocument/didSave" | "workspace/didChangeWatchedFiles") {
            self.models.clear();
        }
        let done = catch_unwind(AssertUnwindSafe(|| match method {
            "textDocument/didOpen" => self.did_open(params),
            "textDocument/didChange" => self.did_change(params),
            "textDocument/didClose" => self.did_close(params),
            // a file written on disk, by the editor or anything else: every package's workspace re-reads its inputs
            "textDocument/didSave" | "workspace/didChangeWatchedFiles" => {
                let all: Vec<Source> = self.packages.keys().cloned().map(Source::Package).collect();
                self.dirty.extend(all);
                // and an open document's file may have gained or lost its byte-order mark (`as_saved`)
                self.dirty.extend(self.docs.values().filter_map(|d| d.source.clone()));
                for uri in self.docs.keys().cloned().collect::<Vec<_>>() {
                    self.hold(&uri);
                }
            }
            _ => {}
        }));
        if let Err(p) = done {
            self.log(format!("fortis lsp: {method}: internal defect: {}", panic_text(p)));
        }
        None
    }

    fn doc_of(&self, params: &Json) -> Result<&Doc, Failure> {
        let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).ok_or((rpc::INVALID_PARAMS, "no textDocument.uri".to_string()))?;
        self.docs.get(uri).ok_or((rpc::INVALID_PARAMS, format!("{uri} is not open")))
    }

    /// The check a document belongs to: its package's workspace when it lies under the `src/` or `tests/` of the
    /// nearest directory above it holding a `project.yaml` (LR 4.2; the workspace's `module_path`, which is the
    /// package walk's mapping), even when that package's manifest does not load; else a standalone module (a `.ft`
    /// file); None for anything else.
    fn attach(&mut self, uri: &str, path: &Path) -> Option<Source> {
        let ft = path.extension().is_some_and(|e| e == "ft");
        // the package walk's own mapping (X-1293): a module of the package the workspace would make it one of
        if let Some((dir, _)) = fortis_query_db::workspace::module_path(path) {
            if !self.packages.contains_key(&dir) {
                if let Ok(ws) = Workspace::open(&dir) {
                    self.packages.insert(dir.clone(), ws);
                }
            }
            if self.packages.contains_key(&dir) {
                return Some(Source::Package(dir));
            }
        }
        ft.then(|| Source::File(uri.to_string()))
    }

    /// A workspace just opened holds the text of every open document that is a module of its package set (a
    /// dependency's module open in the editor is checked as the editor has it).
    fn adopt(&mut self, dir: &Path) {
        let Some(ws) = self.packages.get_mut(dir) else { return };
        let own = Some(Source::Package(dir.to_path_buf()));
        let mut changed = Vec::new();
        for (uri, doc) in self.docs.iter_mut() {
            if let Some(p) = &doc.path {
                let taken = ws.set_text(p, &as_saved(p, &doc.text));
                if taken.is_ok() {
                    doc.held.insert(dir.to_path_buf());
                }
                // held, but not checked while the manifest does not load (D-1922)
                let refused = taken.err().or_else(|| ws.unchecked(p));
                if doc.source == own && doc.refused != refused {
                    doc.refused = refused;
                    changed.push(uri.clone());
                }
            }
        }
        for uri in changed {
            self.refusal_changed(&uri);
        }
    }

    /// A document's refusal began or ended: show it, and say why when it begins.
    fn refusal_changed(&mut self, uri: &str) {
        if let Some(why) = self.docs.get(uri).and_then(|d| d.refused.clone()) {
            self.send(rpc::notification("window/showMessage", Json::obj([("type", Json::Int(1)), ("message", Json::str(format!("fortis lsp: {why}")))])));
        }
        self.publish(uri);
    }

    /// Hold a document's text in every workspace whose package set has it as a module: its own package's, and any
    /// package's that depends on that package. Each is checked again; one that held it before and no longer takes
    /// it lets the file on disk show through.
    fn hold(&mut self, uri: &str) {
        let Some(doc) = self.docs.get(uri) else { return };
        let Some(path) = doc.path.clone() else { return };
        let text = as_saved(&path, &doc.text).into_owned();
        let own = doc.source.clone();
        let mut held = BTreeSet::new();
        let mut refused = None;
        for (dir, ws) in self.packages.iter_mut() {
            match ws.set_text(&path, &text) {
                Ok(()) => {
                    held.insert(dir.clone());
                    self.dirty.insert(Source::Package(dir.clone()));
                    // held, but not checked while its package's manifest does not load (D-1922)
                    if own == Some(Source::Package(dir.clone())) {
                        refused = ws.unchecked(&path);
                    }
                }
                // its own package's refusal is the document's (D-1743); another package's is no concern of it
                Err(why) if own == Some(Source::Package(dir.clone())) => refused = Some(why),
                Err(_) => {}
            }
        }
        let Some(doc) = self.docs.get_mut(uri) else { return };
        let refusal = doc.refused != refused;
        doc.refused = refused;
        let before = std::mem::replace(&mut doc.held, held.clone());
        for dir in before.difference(&held) {
            if let Some(ws) = self.packages.get_mut(dir) {
                ws.clear_text(&path);
                self.dirty.insert(Source::Package(dir.clone()));
            }
        }
        if refusal {
            self.refusal_changed(uri);
        }
    }

    /// Drop a package's workspace when no open document is a module of it, with what it published.
    fn release(&mut self, dir: &Path) {
        let source = Source::Package(dir.to_path_buf());
        if self.docs.values().any(|d| d.source.as_ref() == Some(&source)) {
            return;
        }
        self.packages.remove(dir);
        for doc in self.docs.values_mut() {
            doc.held.remove(dir);
        }
        self.dirty.remove(&source);
        self.replace(source, BTreeMap::new());
    }

    fn did_open(&mut self, params: &Json) {
        let Some(td) = params.get("textDocument") else { return };
        let (Some(uri), Some(text)) = (td.get("uri").and_then(Json::as_str), td.get("text").and_then(Json::as_str)) else { return };
        // a document opened again replaces the first
        if self.docs.contains_key(uri) {
            self.did_close(&Json::obj([("textDocument", Json::obj([("uri", Json::str(uri))]))]));
        }
        let path = path_of_uri(uri);
        self.docs.insert(uri.to_string(), Doc { path: path.clone(), text: text.to_string(), version: td.get("version").and_then(Json::as_i64), source: None, held: BTreeSet::new(), refused: None });
        let before = self.packages.len();
        let source = path.as_ref().and_then(|p| self.attach(uri, p));
        if let Some(s) = &source {
            self.dirty.insert(s.clone());
        }
        if let Some(d) = self.docs.get_mut(uri) {
            d.source = source.clone();
        }
        match source {
            // a new workspace holds every open document that is a module of its package set, this one included
            Some(Source::Package(dir)) if self.packages.len() > before => {
                self.adopt(&dir);
                self.hold(uri);
            }
            _ => self.hold(uri),
        }
    }

    fn did_change(&mut self, params: &Json) {
        let Some(uri) = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str) else { return };
        let changes = params.get("contentChanges").and_then(Json::as_arr).cloned().unwrap_or_default();
        let enc = self.enc;
        let Some(doc) = self.docs.get_mut(uri) else { return };
        let Some(text) = text::apply_changes(&doc.text, &changes, enc) else { return };
        doc.text = text;
        doc.version = params.get("textDocument").and_then(|t| t.get("version")).and_then(Json::as_i64).or(doc.version);
        self.hold(uri);
        if let Some(source) = self.docs.get(uri).and_then(|d| d.source.clone()) {
            self.dirty.insert(source);
        }
    }

    fn did_close(&mut self, params: &Json) {
        let Some(uri) = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str) else { return };
        let Some(doc) = self.docs.remove(uri) else { return };
        // the file on disk shows through again, wherever the document's text was held
        if let Some(p) = &doc.path {
            for dir in &doc.held {
                if let Some(ws) = self.packages.get_mut(dir) {
                    ws.clear_text(p);
                    self.dirty.insert(Source::Package(dir.clone()));
                }
            }
        }
        // another open document of the same file (a second URI for it, such as `%61pp.ft` for `app.ft`) holds its
        // text again: the workspaces key texts by file, and closing one URI never drops another's text (D-1953)
        if let Some(p) = &doc.path {
            let same: Vec<String> = self.docs.iter().filter(|(_, d)| d.path.as_ref().is_some_and(|q| normal(q) == normal(p))).map(|(u, _)| u.clone()).collect();
            for other in same {
                self.hold(&other);
            }
        }
        // a document that said it was not checked says nothing once closed
        if doc.refused.is_some() {
            self.publish(uri);
        }
        match doc.source {
            Some(Source::Package(dir)) => self.release(&dir),
            Some(source @ Source::File(_)) => {
                self.dirty.remove(&source);
                self.replace(source, BTreeMap::new());
            }
            None => {}
        }
    }

    /// Check every source whose inputs changed, and publish what changed. A package whose modules changed can move
    /// a document to another check, which is then checked too.
    pub fn flush(&mut self) {
        for _ in 0..4 {
            if self.dirty.is_empty() {
                break;
            }
            self.check_dirty();
        }
        // an editor (Helix) drops diagnostics that came for an older version than it has by then: a document changed since its
        // own were sent has them sent again, though they are the same (D-2420)
        let late: Vec<String> = self.docs.iter().filter(|(uri, d)| self.sent.get(*uri).is_some_and(|v| *v != d.version)).map(|(uri, _)| uri.clone()).collect();
        for uri in late {
            self.publish(&uri);
        }
    }

    fn check_dirty(&mut self) {
        let dirty = std::mem::take(&mut self.dirty);
        for source in dirty {
            let records = match &source {
                Source::Package(dir) => {
                    let Some(ws) = self.packages.get_mut(dir) else { continue };
                    let changed = catch_unwind(AssertUnwindSafe(|| ws.sync())).unwrap_or(false);
                    // a module the package set gained may be open
                    if changed {
                        self.adopt(dir);
                    }
                    // each open module of the package: `fortisc check FILE`'s records (D-1742)
                    let open: Vec<(String, PathBuf)> = self.docs.iter().filter(|(_, d)| d.source.as_ref() == Some(&source) && d.refused.is_none()).filter_map(|(u, d)| d.path.clone().map(|p| (u.clone(), p))).collect();
                    let Some(ws) = self.packages.get(dir) else { continue };
                    let package = catch_unwind(AssertUnwindSafe(|| ws.records()));
                    let mut modules = Vec::new();
                    let mut defects = Vec::new();
                    // each read from the package's records where the database can give it, with no check of its own (D-2422)
                    let held = package.as_ref().ok().map(Vec::as_slice);
                    for (uri, path) in open {
                        match catch_unwind(AssertUnwindSafe(|| ws.module_records_with(held, &path, &shown(&path)))) {
                            Ok(Ok(records)) => modules.push((uri, records)),
                            Ok(Err(_)) => {}
                            Err(p) => defects.push(format!("fortis lsp: the check of {} stopped on an internal defect: {}", shown(&path), panic_text(p))),
                        }
                    }
                    for d in defects {
                        self.log(d);
                    }
                    match package {
                        Ok(package) => {
                            let mut grouped = self.group_package(package, modules);
                            self.documentation(&source, &mut grouped);
                            self.replace(source, grouped);
                        }
                        Err(p) => self.log(format!("fortis lsp: the check of {source:?} stopped on an internal defect: {}", panic_text(p))),
                    }
                    continue;
                }
                Source::File(uri) => {
                    let Some(doc) = self.docs.get(uri) else { continue };
                    let Some(path) = doc.path.clone() else { continue };
                    let text = as_saved(&path, &doc.text).into_owned();
                    let host = &mut *self.host;
                    catch_unwind(AssertUnwindSafe(|| host.check_file(&path, &text)))
                }
            };
            match records {
                Ok(records) => {
                    let mut grouped = self.group(records);
                    self.documentation(&source, &mut grouped);
                    self.replace(source, grouped);
                }
                Err(p) => self.log(format!("fortis lsp: the check of {source:?} stopped on an internal defect: {}", panic_text(p))),
            }
        }
    }

    /// The `E-DOC` records of the open documents of `source`, beside its check's (LR 3.7, the owner's decision of 9
    /// December): each document's from the documentation model of its package with the editor's text, every
    /// declaration documented (`fortisc doc --model --private`), those that name the document's own file. A document
    /// whose check has an error has none, as `fortis doc` documents only a package that checks.
    fn documentation(&mut self, source: &Source, grouped: &mut BTreeMap<String, Vec<Diag>>) {
        let open: Vec<(String, PathBuf, String)> = self.docs.iter().filter(|(_, d)| d.source.as_ref() == Some(source) && d.refused.is_none())
            .filter_map(|(u, d)| d.path.clone().map(|p| (u.clone(), p, d.text.clone()))).collect();
        if grouped.values().flatten().any(|d| d.record.severity == "error") {
            return;
        }
        for (uri, path, text) in open {
            if !self.models.get(&path).is_some_and(|(t, _)| *t == text) {
                let host = &mut *self.host;
                let model = catch_unwind(AssertUnwindSafe(|| host.doc_model(&path, &text))).ok().flatten();
                self.models.insert(path.clone(), (text.clone(), model));
            }
            let Some((model, module)) = self.models.get(&path).and_then(|(_, m)| m.as_ref()) else { continue };
            let Some(file) = model.modules.iter().find(|m| m.module == *module).map(|m| m.file.clone()) else { continue };
            let tokens = fortis_syntax::lexer::lex(&text).ok();
            let diags: Vec<Diag> = model.records.iter().filter(|r| r.file == file).cloned()
                .map(|record| Diag { range: record_range(&text, tokens.as_deref(), record.line, record.column, self.enc), record }).collect();
            if !diags.is_empty() {
                grouped.entry(uri).or_default().extend(diags);
            }
        }
    }

    /// The text of a file: an open document's, else the file's on disk.
    fn text_of(&self, path: &Path, keys: &HashMap<PathBuf, String>) -> Option<String> {
        match keys.get(&identity(path)).and_then(|u| self.docs.get(u)) {
            Some(d) => Some(d.text.clone()),
            None => std::fs::read_to_string(path).ok(),
        }
    }

    /// The open documents by file identity.
    fn open_keys(&self) -> HashMap<PathBuf, String> {
        self.docs.iter().filter_map(|(u, d)| d.path.as_ref().map(|p| (identity(p), u.clone()))).collect()
    }

    /// The URI a file is published under: the one an open document of it has, else its own.
    fn uri_for(path: &Path, keys: &HashMap<PathBuf, String>) -> String {
        keys.get(&identity(path)).cloned().unwrap_or_else(|| uri_of_path(path))
    }

    /// Records by the URI of the file each names, each ranged over its token.
    fn group(&self, records: Vec<Record>) -> BTreeMap<String, Vec<Diag>> {
        let keys = self.open_keys();
        let mut texts: HashMap<PathBuf, (String, Option<Vec<Token>>)> = HashMap::new();
        let mut out: BTreeMap<String, Vec<Diag>> = BTreeMap::new();
        for record in records {
            let path = record_path(&record.file);
            let uri = Self::uri_for(&path, &keys);
            let (text, tokens) = texts.entry(path.clone()).or_insert_with(|| {
                let text = self.text_of(&path, &keys).unwrap_or_default();
                let tokens = if path.extension().is_some_and(|e| e == "ft") { fortis_syntax::lexer::lex(&text).ok() } else { None };
                (text, tokens)
            });
            let range = record_range(text, tokens.as_deref(), record.line, record.column, self.enc);
            out.entry(uri).or_default().push(Diag { record, range });
        }
        out
    }

    /// A package's diagnostics by URI: the package check's records for each file, except that each open module shows
    /// its own check's records (`modules`, by its URI). A module check's record that names another file is shown on
    /// that file, once; one that the package check does not give (a fallback's, such as "not name-checked", which names
    /// the manifest) is about the module and is shown on it.
    fn group_package(&self, package: Vec<Record>, modules: Vec<(String, Vec<Record>)>) -> BTreeMap<String, Vec<Diag>> {
        let given: BTreeSet<String> = package.iter().map(Record::to_json_line).collect();
        let mut out = self.group(package);
        let keys = self.open_keys();
        for (uri, records) in &modules {
            out.remove(uri);
            let (mine, elsewhere): (Vec<Record>, Vec<Record>) = records.iter().cloned().partition(|r| {
                let named = Self::uri_for(&record_path(&r.file), &keys);
                named == *uri || !given.contains(&r.to_json_line())
            });
            let text = self.docs.get(uri).map(|d| d.text.clone()).unwrap_or_default();
            let tokens = fortis_syntax::lexer::lex(&text).ok();
            let diags: Vec<Diag> = mine.into_iter().map(|record| Diag { range: record_range(&text, tokens.as_deref(), record.line, record.column, self.enc), record }).collect();
            if !diags.is_empty() {
                out.insert(uri.clone(), diags);
            }
            for (other, diags) in self.group(elsewhere) {
                let entry = out.entry(other).or_default();
                for d in diags {
                    if !entry.iter().any(|e| e.record.to_json_line() == d.record.to_json_line()) {
                        entry.push(d);
                    }
                }
            }
        }
        out
    }

    /// Replace what a source published, and publish each URI whose diagnostics that changes.
    fn replace(&mut self, source: Source, now: BTreeMap<String, Vec<Diag>>) {
        let before = if now.is_empty() { self.published.remove(&source) } else { self.published.insert(source.clone(), now.clone()) }.unwrap_or_default();
        let touched: BTreeSet<String> = before.keys().chain(now.keys()).cloned().collect();
        for uri in touched {
            let old: Vec<String> = before.get(&uri).map_or(vec![], |d| d.iter().map(|d| d.json().to_line()).collect());
            let new: Vec<String> = now.get(&uri).map_or(vec![], |d| d.iter().map(|d| d.json().to_line()).collect());
            if old != new {
                self.publish(&uri);
            }
        }
    }

    /// What a URI shows: every check's diagnostics for it, in check order, less any record an earlier check already
    /// gave (a dependency's module open beside its dependent is checked by both packages).
    fn shown(&self, uri: &str) -> Vec<&Diag> {
        let mut given: BTreeSet<String> = BTreeSet::new();
        let mut out = Vec::new();
        for diags in self.published.values().filter_map(|m| m.get(uri)) {
            let lines: Vec<String> = diags.iter().map(|d| d.record.to_json_line()).collect();
            out.extend(diags.iter().zip(&lines).filter(|(_, l)| !given.contains(*l)).map(|(d, _)| d));
            given.extend(lines);
        }
        out
    }

    /// Send a URI's diagnostics.
    fn publish(&mut self, uri: &str) {
        let mut diagnostics: Vec<Json> = Vec::new();
        // a document its package does not take is not checked: it says so (D-1743), never shows nothing
        if let Some(why) = self.docs.get(uri).and_then(|d| d.refused.clone()) {
            let whole = Range { start: text::Pos { line: 0, character: 0 }, end: text::Pos { line: 0, character: 0 } };
            diagnostics.push(Json::obj([("range", whole.json()), ("severity", Json::Int(1)), ("source", Json::str("fortis")), ("message", Json::str(why))]));
        }
        diagnostics.extend(self.shown(uri).into_iter().map(Diag::json));
        let mut params = vec![("uri", Json::str(uri)), ("diagnostics", Json::Arr(diagnostics))];
        let version = self.docs.get(uri).and_then(|d| d.version);
        if let Some(v) = version {
            params.push(("version", Json::Int(v)));
        }
        self.sent.insert(uri.to_string(), version);
        self.send(rpc::notification("textDocument/publishDiagnostics", Json::obj(params)));
    }

    /// The quick fixes over a range: each record shown there that carries a correction, as one action applying its
    /// edits. None is marked preferred: a record does not say whether its edit keeps behaviour or weakens a claim
    /// (records.md), so an editor never applies one unasked.
    fn code_actions(&mut self, params: &Json) -> Result<Json, Failure> {
        self.doc_of(params)?;
        let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or_default().to_string();
        let range = params.get("range").and_then(Range::from_json).ok_or((rpc::INVALID_PARAMS, "no range".to_string()))?;
        if let Some(only) = params.get("context").and_then(|c| c.get("only")).and_then(Json::as_arr) {
            let wanted = only.iter().filter_map(Json::as_str).any(|k| k.is_empty() || k == "quickfix" || "quickfix".starts_with(&format!("{k}.")));
            if !wanted {
                return Ok(Json::Arr(vec![]));
            }
        }
        let keys = self.open_keys();
        let mut actions = Vec::new();
        let diags: Vec<Diag> = self.shown(&uri).into_iter().filter(|d| d.range.touches(range)).cloned().collect();
        for d in diags {
            let Some(correction) = &d.record.correction else { continue };
            let Some(edits) = correction.get("edits").and_then(Json::as_arr) else { continue };
            let mut changes: BTreeMap<String, Vec<Json>> = BTreeMap::new();
            for e in edits {
                let n = |k: &str| e.get(k).and_then(Json::as_i64).map(|n| n.max(0) as usize).unwrap_or(1);
                let file = e.get("file").and_then(Json::as_str).unwrap_or(&d.record.file);
                let path = record_path(file);
                let text = self.text_of(&path, &keys).unwrap_or_default();
                let r = Range { start: lsp_pos(&text, n("line"), n("column"), self.enc), end: lsp_pos(&text, n("end_line"), n("end_column"), self.enc) };
                let replacement = e.get("replacement").and_then(Json::as_str).unwrap_or("");
                changes.entry(Self::uri_for(&path, &keys)).or_default().push(Json::obj([("range", r.json()), ("newText", Json::str(replacement))]));
            }
            let kind = correction.get("kind").and_then(Json::as_str).unwrap_or("apply the correction");
            actions.push(Json::obj([
                ("title", Json::str(format!("{kind} ({})", d.record.code))),
                ("kind", Json::str("quickfix")),
                ("diagnostics", Json::Arr(vec![d.json()])),
                ("edit", Json::obj([("changes", Json::Obj(changes.into_iter().map(|(u, e)| (u, Json::Arr(e))).collect()))])),
            ]));
        }
        Ok(Json::Arr(actions))
    }

    /// The coerced parameter at a request's position, in its document's text (8.5, X-1413).
    fn coercion_of(&mut self, params: &Json) -> Result<Option<(CoercionAt, String)>, Failure> {
        let doc = self.doc_of(params)?;
        let Some(path) = doc.path.clone() else { return Ok(None) };
        let text = doc.text.clone();
        let pos = params.get("position").and_then(text::Pos::from_json).ok_or((rpc::INVALID_PARAMS, "no position".to_string()))?;
        // the 1-based line and column of the position: the characters before it on its line
        let at = text::offset(&text, pos, self.enc);
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Ok(self.host.coercion_at(&path, &text, line, column).map(|c| (c, text)))
    }

    /// "Go to definition" on a coerced parameter or its coercion's name: the coercion's declaration (8.5, X-1413).
    fn definition(&mut self, params: &Json) -> Result<Json, Failure> {
        let Some((c, _)) = self.coercion_of(params)? else { return Ok(Json::Null) };
        let Some((file, line, column)) = c.definition else { return Ok(Json::Null) };
        let path = record_path(&file);
        let keys = self.open_keys();
        let target = self.text_of(&path, &keys).unwrap_or_default();
        let at = lsp_pos(&target, line, column, self.enc);
        Ok(Json::obj([("uri", Json::str(Self::uri_for(&path, &keys))), ("range", Range { start: at, end: at }.json())]))
    }

    /// Hover. On a coerced parameter: the type its body sees, its coercion's head, what callers pass and how the
    /// coercion fails (8.5, X-1413). Elsewhere (X-1411): over a declaration's name, a type name, a name in call
    /// position or a qualified path, the declaration's head, its summary card and its documentation's first paragraph,
    /// as Markdown; null anywhere else. The card is read from one check of the document's package with the editor's
    /// text (`Host::doc_model`), kept until a document or a file changes.
    fn hover(&mut self, params: &Json) -> Result<Json, Failure> {
        if let Some((c, text)) = self.coercion_of(params)? {
            let (line, first, after) = c.span;
            let range = Range { start: lsp_pos(&text, line, first, self.enc), end: lsp_pos(&text, line, after, self.enc) };
            return Ok(Json::obj([("contents", Json::obj([("kind", Json::str("markdown")), ("value", Json::str(c.hover))])), ("range", range.json())]));
        }
        let (path, text) = {
            let doc = self.doc_of(params)?;
            (doc.path.clone(), doc.text.clone())
        };
        let pos = params.get("position").and_then(text::Pos::from_json).ok_or((rpc::INVALID_PARAMS, "no position".to_string()))?;
        let Some(path) = path else { return Ok(Json::Null) };
        let at = text::offset(&text, pos, self.enc);
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        if !self.models.get(&path).is_some_and(|(t, _)| *t == text) {
            let model = self.host.doc_model(&path, &text);
            self.models.insert(path.clone(), (text.clone(), model));
        }
        let Some((model, module)) = self.models.get(&path).and_then(|(_, m)| m.as_ref()) else { return Ok(Json::Null) };
        let Some(entry) = fortis_view::model::hover(model, module, &text, line, column) else { return Ok(Json::Null) };
        Ok(Json::obj([("contents", Json::obj([("kind", Json::str("markdown")), ("value", Json::str(fortis_view::model::hover_markdown(entry)))]))]))
    }

    /// Whole-document formatting: what `fortis fmt` prints for the document's text, as one edit, or none when the
    /// text is already laid out; refused as `fmt` refuses.
    fn formatting(&mut self, params: &Json) -> Result<Json, Failure> {
        let doc = self.doc_of(params)?;
        let Some(path) = doc.path.clone() else { return Err((rpc::REQUEST_FAILED, "only a file is formatted".into())) };
        let text = doc.text.clone();
        // the workspace of its own package, which every change before this request has been checked in (`request`)
        let ws = match (&doc.source, &doc.refused) {
            (Some(Source::Package(dir)), None) => self.packages.get(dir),
            _ => None,
        };
        let formatted = self.host.format(&path, &text, ws).map_err(|e| (rpc::REQUEST_FAILED, e))?;
        if formatted == text {
            return Ok(Json::Arr(vec![]));
        }
        let whole = Range { start: text::Pos { line: 0, character: 0 }, end: end_of(&text, self.enc) };
        Ok(Json::Arr(vec![Json::obj([("range", whole.json()), ("newText", Json::str(formatted))])]))
    }
}

/// Serve one session: read messages from `input` on a thread of their own, so that changes queued while a check
/// runs are applied together before the next check (coalescing), and answer on `output`. A message that cannot be
/// read is answered with a parse error, and reading goes on at the next message (D-1744). Returns the exit status: 0
/// after `shutdown` then `exit`, 1 when the session ends without `shutdown` (LSP 3.17).
pub fn serve<R: BufRead + Send + 'static>(input: R, output: impl Write, host: &mut dyn Host) -> i32 {
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut input = rpc::Reader::new(input);
        loop {
            match input.read() {
                Ok(Some(m)) => {
                    if tx.send(Ok(m)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if tx.send(Err(e)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut server = Server::new(host, output);
    let mut status = None;
    'session: while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        while let Some(m) = next {
            if let Some(code) = server.handle(m) {
                status = Some(code);
                break 'session;
            }
            next = rx.try_recv().ok();
        }
        server.flush();
    }
    drop(rx);
    // the reader ends at the input's end; after `exit` the process ends without waiting for it
    if status.is_none() {
        let _ = reader.join();
    }
    status.unwrap_or(if server.phase == Phase::ShutDown { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A host that answers from fixed tables and counts its calls.
    #[derive(Default)]
    struct Fake {
        checks: Vec<(PathBuf, String)>,
        records: Vec<Record>,
        formatted: Option<Result<String, String>>,
        /// the coerced parameter at (line, column): what `coercion_at` answers there
        coercion: Option<((usize, usize), CoercionAt)>,
        /// whether it reads documentation models (a file in no package, as `fortisc doc --model --private` does)
        models: Vec<PathBuf>,
        documented: bool,
    }

    impl Host for Fake {
        fn check_file(&mut self, path: &Path, text: &str) -> Vec<Record> {
            self.checks.push((path.to_path_buf(), text.to_string()));
            self.records.clone()
        }
        fn format(&mut self, _: &Path, text: &str, _: Option<&Workspace>) -> Result<String, String> {
            self.formatted.clone().unwrap_or_else(|| Ok(text.to_string()))
        }
        fn coercion_at(&mut self, _: &Path, _: &str, line: usize, column: usize) -> Option<CoercionAt> {
            self.coercion.clone().filter(|((l, c), _)| *l == line && *c == column).map(|(_, at)| at)
        }
        fn doc_model(&mut self, path: &Path, text: &str) -> Option<(fortis_view::model::Model, String)> {
            if !self.documented { return None; }
            self.models.push(path.to_path_buf());
            let options = fortis_view::model::Options { private: true, strict: false };
            let model = fortis_view::model::file(path, "t.ft", text, fortis_types::check::Unit::Alone("t.ft"), options).ok()?;
            let module = model.modules.first()?.module.clone();
            Some((model, module))
        }
    }

    /// A scratch directory under the system's temporary directory, removed when dropped.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str, files: &[(&str, &str)]) -> Scratch {
            let dir = normal(&std::env::temp_dir().join(format!("fortis-lsp-{tag}-{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            Scratch(dir)
        }
        fn uri(&self, file: &str) -> String {
            uri_of_path(&self.0.join(file))
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const MANIFEST: &str = "name: shop\nversion: 1.0.0\nentry: main\n";
    const MAIN: &str = "import shop.prices { price }\n\nfunc main() {\n  let total = price(2)\n}\n";
    const PRICES: &str = "export pure func price(n: Int) Int => n\n";

    fn shop(tag: &str) -> Scratch {
        Scratch::new(tag, &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/prices.ft", PRICES)])
    }

    fn request(id: i64, method: &str, params: Json) -> Json {
        Json::obj([("jsonrpc", Json::str("2.0")), ("id", Json::Int(id)), ("method", Json::str(method)), ("params", params)])
    }

    fn note(method: &str, params: Json) -> Json {
        Json::obj([("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)])
    }

    fn open(uri: &str, text: &str) -> Json {
        note("textDocument/didOpen", Json::obj([("textDocument", Json::obj([("uri", Json::str(uri)), ("languageId", Json::str("fortis")), ("version", Json::Int(1)), ("text", Json::str(text))]))]))
    }

    fn change(uri: &str, version: i64, text: &str) -> Json {
        note("textDocument/didChange", Json::obj([
            ("textDocument", Json::obj([("uri", Json::str(uri)), ("version", Json::Int(version))])),
            ("contentChanges", Json::Arr(vec![Json::obj([("text", Json::str(text))])])),
        ]))
    }

    fn doc(uri: &str) -> Json {
        Json::obj([("textDocument", Json::obj([("uri", Json::str(uri))]))])
    }

    fn initialize() -> Json {
        request(0, "initialize", Json::obj([("capabilities", Json::obj(Vec::<(String, Json)>::new()))]))
    }

    /// Run a whole session over `messages`; the messages the server wrote, and its exit status.
    fn session(messages: &[Json], host: &mut Fake) -> (Vec<Json>, i32) {
        let mut input = Vec::new();
        for m in messages {
            rpc::write_message(&mut input, m).unwrap();
        }
        let mut out = Vec::new();
        let status = serve(Cursor::new(input), &mut out, host);
        let mut r = Cursor::new(out);
        let mut got = Vec::new();
        while let Some(m) = rpc::read_message(&mut r).unwrap() {
            got.push(m);
        }
        (got, status)
    }

    fn answer(out: &[Json], id: i64) -> &Json {
        out.iter().find(|m| m.get("id") == Some(&Json::Int(id))).unwrap_or_else(|| panic!("no answer to {id}: {out:?}"))
    }

    /// The last diagnostics published for each URI.
    fn shown(out: &[Json]) -> BTreeMap<String, Vec<Json>> {
        let mut m = BTreeMap::new();
        for n in out.iter().filter(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics")) {
            let p = n.get("params").unwrap();
            m.insert(p.get("uri").and_then(Json::as_str).unwrap().to_string(), p.get("diagnostics").and_then(Json::as_arr).cloned().unwrap());
        }
        m
    }

    fn lines(records: &[Record]) -> Vec<String> {
        records.iter().map(Record::to_json_line).collect()
    }

    fn data(diags: &[Json]) -> Vec<String> {
        diags.iter().map(|d| d.get("data").unwrap().to_record_line()).collect()
    }

    #[test]
    fn the_lifecycle_and_its_refusals() {
        let mut host = Fake::default();
        let early = request(1, "textDocument/documentSymbol", doc("file:///x.ft"));
        let (out, status) = session(&[early, initialize(), request(2, "initialize", Json::Null), request(3, "textDocument/references", Json::Null), request(4, "shutdown", Json::Null), request(5, "shutdown", Json::Null), note("exit", Json::Null)], &mut host);
        assert_eq!(status, 0);
        let code = |id| answer(&out, id).get("error").and_then(|e| e.get("code")).and_then(Json::as_i64);
        assert_eq!(code(1), Some(rpc::SERVER_NOT_INITIALIZED));
        let caps = answer(&out, 0).get("result").and_then(|r| r.get("capabilities")).unwrap();
        assert_eq!(caps.get("positionEncoding").and_then(Json::as_str), Some("utf-16"));
        assert_eq!(caps.get("textDocumentSync").and_then(|s| s.get("change")), Some(&Json::Int(1)));
        // the hover and definition of a coerced parameter (8.5, X-1413); nothing else of either is served
        for served in ["hoverProvider", "definitionProvider"] {
            assert_eq!(caps.get(served), Some(&Json::Bool(true)), "{served}");
        }
        assert_eq!(code(2), Some(rpc::INVALID_REQUEST));
        assert_eq!(code(3), Some(rpc::METHOD_NOT_FOUND));
        assert_eq!(answer(&out, 4).get("result"), Some(&Json::Null));
        assert_eq!(code(5), Some(rpc::INVALID_REQUEST));
        // without `shutdown`, `exit` and the input's end are both status 1
        assert_eq!(session(&[initialize(), note("exit", Json::Null)], &mut host).1, 1);
        assert_eq!(session(&[initialize()], &mut host).1, 1);
    }

    /// LR 8.5 (X-1413): the hover on a coerced parameter shows what the host says of it, over the span it names, and
    /// "go to definition" opens the coercion's declaration; anywhere else, both answer null.
    #[test]
    fn a_coerced_parameter_has_a_hover_and_a_definition() {
        let text = "coercion func half(n: Int) Int => n / 2\npure func f(n: Int coerced by half) Int => n\n";
        let s = Scratch::new("coerced", &[("t.ft", text)]);
        let uri = s.uri("t.ft");
        let file = s.0.join("t.ft").to_string_lossy().to_string();
        let at = CoercionAt { hover: "```fortis\nn: Int\n```".into(), span: (2, 13, 35), definition: Some((file, 1, 1)) };
        let mut host = Fake { coercion: Some(((2, 13), at)), ..Fake::default() };
        let pos = |line: i64, character: i64| Json::obj([("textDocument", Json::obj([("uri", Json::str(&uri))])), ("position", Json::obj([("line", Json::Int(line)), ("character", Json::Int(character))]))]);
        let (out, _) = session(&[initialize(), open(&uri, text), request(1, "textDocument/hover", pos(1, 12)), request(2, "textDocument/definition", pos(1, 12)), request(3, "textDocument/hover", pos(0, 0)), request(4, "textDocument/definition", pos(0, 0)), request(5, "shutdown", Json::Null), note("exit", Json::Null)], &mut host);
        let hover = answer(&out, 1).get("result").unwrap();
        assert_eq!(hover.get("contents").and_then(|c| c.get("value")).and_then(Json::as_str), Some("```fortis\nn: Int\n```"));
        assert_eq!(hover.get("range"), Some(&Range { start: text::Pos { line: 1, character: 12 }, end: text::Pos { line: 1, character: 34 } }.json()));
        let def = answer(&out, 2).get("result").unwrap();
        assert_eq!(def.get("uri").and_then(Json::as_str), Some(uri.as_str()));
        assert_eq!(def.get("range"), Some(&Range { start: text::Pos { line: 0, character: 0 }, end: text::Pos { line: 0, character: 0 } }.json()));
        assert_eq!(answer(&out, 3).get("result"), Some(&Json::Null));
        assert_eq!(answer(&out, 4).get("result"), Some(&Json::Null));
    }

    /// X-1411: hover shows a declaration's head, card and first paragraph over its name, a type name, a call and a
    /// qualified path, and nothing over a local binding; the model is read once until the document changes.
    #[test]
    fn hover_shows_the_card_of_a_name() {
        const T: &str = "import fortis.host { Console }\n\n// A shop's till; see `Till.open`.\nclass Till {\n  // Rings `pence` up.\n  func ring(self, pence: Int) Int => pence\n\n  // A new till.\n  func make() Till => Till()\n\n  // A till by name.\n  func from(name: String) Till => Till()\n}\n\n// Greets on the `console`.\n//\n// Second paragraph.\nfunc greet(console: Console) {\n  let till = Till.make()\n  discard till.ring(2)\n  console.print(\"hi\")\n}\n\nfunc main(console: Console) {\n  greet(console)\n}\n";
        let s = Scratch::new("hover", &[("t.ft", T)]);
        let uri = s.uri("t.ft");
        let at = |id, line: i64, character: i64| request(id, "textDocument/hover", Json::obj([("textDocument", Json::obj([("uri", Json::str(&uri))])), ("position", Json::obj([("line", Json::Int(line)), ("character", Json::Int(character))]))]));
        let mut host = Fake { documented: true, ..Fake::default() };
        let (out, _) = session(&[initialize(), open(&uri, T), at(1, 17, 6), at(2, 24, 3), at(3, 3, 7), at(4, 18, 7), at(5, 18, 18), at(6, 19, 16), change(&uri, 2, T), at(7, 24, 3), at(8, 11, 7)], &mut host);
        let value = |id| answer(&out, id).get("result").and_then(|r| r.get("contents")).and_then(|c| c.get("value")).and_then(Json::as_str).map(str::to_string);
        let greet = value(1).unwrap_or_default();
        assert!(greet.starts_with("```fortis\nfunc greet(console: Console)"), "{greet}");
        assert!(greet.contains("**authority** Console (console)") && greet.contains("Greets on the `console`.") && !greet.contains("Second"), "{greet}");
        assert_eq!(value(2), value(1), "a call names the function");
        assert!(value(3).unwrap_or_default().contains("class Till"), "a type's own name");
        assert_eq!(answer(&out, 4).get("result"), Some(&Json::Null), "a local binding");
        assert!(value(5).unwrap_or_default().contains("func make() Till"), "a qualified path: {:?}", value(5));
        assert_eq!(answer(&out, 6).get("result"), Some(&Json::Null), "a method called on a value");
        assert!(value(7).is_some());
        assert!(value(8).unwrap_or_default().contains("func from(name: String) Till"), "a member named by a keyword: {:?}", value(8));
        // the documentation's records are published beside the check's
        let published = shown(&out);
        let codes: Vec<&str> = published.get(&uri).map(|ds| ds.iter().filter_map(|d| d.get("code").and_then(Json::as_str)).collect()).unwrap_or_default();
        assert_eq!(codes, vec!["E-DOC-001"], "{published:?}");
        assert_eq!(host.models.len(), 2, "one model for each text the document had: hover reads the check's");
    }

    #[test]
    fn a_message_that_is_not_json_is_answered_and_the_session_goes_on() {
        let mut input = b"Content-Length: 5\r\n\r\n{oops".to_vec();
        rpc::write_message(&mut input, &initialize()).unwrap();
        let mut out = Vec::new();
        assert_eq!(serve(Cursor::new(input), &mut out, &mut Fake::default()), 1);
        let mut r = Cursor::new(out);
        let first = rpc::read_message(&mut r).unwrap().unwrap();
        assert_eq!(first.get("id"), Some(&Json::Null));
        assert_eq!(first.get("error").and_then(|e| e.get("code")), Some(&Json::Int(rpc::PARSE_ERROR)));
        assert!(rpc::read_message(&mut r).unwrap().unwrap().get("result").is_some());
    }

    /// D-1744: a broken frame (a header that is not UTF-8, a length that is not one) and a body that is not UTF-8 are
    /// each answered with a parse error, and the session goes on to `shutdown` and `exit`.
    #[test]
    fn a_broken_frame_is_answered_and_the_session_goes_on() {
        let mut input = Vec::new();
        rpc::write_message(&mut input, &initialize()).unwrap();
        input.extend(b"Content-Length: 5\xff\r\n\r\n{oops");
        input.extend(b"Content-Length: many\r\n\r\n{}");
        let body = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"textDocument/documentSymbol\",\"params\":{\"textDocument\":{\"uri\":\"file:///x\xff.ft\"}}}";
        input.extend(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        input.extend(body);
        rpc::write_message(&mut input, &request(3, "shutdown", Json::Null)).unwrap();
        rpc::write_message(&mut input, &note("exit", Json::Null)).unwrap();
        let mut out = Vec::new();
        assert_eq!(serve(Cursor::new(input), &mut out, &mut Fake::default()), 0);
        let got = rpc_messages(&out);
        let errors: Vec<i64> = got.iter().filter_map(|m| m.get("error").and_then(|e| e.get("code")).and_then(Json::as_i64)).collect();
        assert_eq!(errors, [rpc::PARSE_ERROR, rpc::PARSE_ERROR, rpc::PARSE_ERROR]);
        assert_eq!(answer(&got, 3).get("result"), Some(&Json::Null));
    }

    #[test]
    fn utf32_is_taken_when_offered() {
        let init = request(0, "initialize", Json::obj([("capabilities", Json::obj([("general", Json::obj([("positionEncodings", Json::strs(["utf-8", "utf-32", "utf-16"]))]))]))]));
        let (out, _) = session(&[init], &mut Fake::default());
        assert_eq!(answer(&out, 0).get("result").and_then(|r| r.get("capabilities")).and_then(|c| c.get("positionEncoding")).and_then(Json::as_str), Some("utf-32"));
    }

    #[test]
    fn a_package_module_shows_the_package_check_on_its_buffer() {
        let s = shop("package");
        let main = s.uri("src/main.ft");
        let broken = "import shop.prices { price }\n\nfunc main() {\n  let total = missing(2)\n}\n";
        let mut host = Fake::default();
        // the broken buffer shows the workspace's records for it, unsaved
        let mut ws = Workspace::open(&s.0).unwrap();
        ws.set_text(&s.0.join("src/main.ft"), broken).unwrap();
        let expected: Vec<Record> = ws.records().into_iter().filter(|r| record_path(&r.file) == s.0.join("src/main.ft")).collect();
        assert!(!expected.is_empty());
        let (out, _) = session(&[initialize(), open(&main, MAIN), change(&main, 2, broken), request(1, "textDocument/documentSymbol", doc(&main))], &mut host);
        let got = shown(&out);
        assert_eq!(data(&got[&main]), lines(&expected));
        assert_eq!(std::fs::read_to_string(s.0.join("src/main.ft")).unwrap(), MAIN, "the buffer is never written");
        // the diagnostic is ranged over the undeclared name, and carries the version it describes
        let d = &got[&main][0];
        assert_eq!(Range::from_json(d.get("range").unwrap()), Some(Range { start: text::Pos { line: 3, character: 14 }, end: text::Pos { line: 3, character: 21 } }));
        assert_eq!(d.get("severity"), Some(&Json::Int(1)));
        assert_eq!(d.get("code").and_then(Json::as_str), Some("E-NAM-001"));
        let last = out.iter().filter(|m| m.get("method").is_some()).last().unwrap();
        assert_eq!(last.get("params").and_then(|p| p.get("version")), Some(&Json::Int(2)));
        // no standalone check ran for a package module
        assert!(host.checks.is_empty());
    }

    /// D-1742: an open module shows `fortisc check FILE`'s records, fallbacks included: "not name-checked" when a
    /// sibling does not parse (shown on the module, though the record names the manifest), and its type records when
    /// a sibling has a name error.
    #[test]
    fn an_open_module_shows_its_own_check_with_the_fallbacks() {
        let main_text = "import shop.lib { double }\n\nfunc main() {\n  let total = double(\"two\")\n}\n";
        let s = Scratch::new("fallbacks", &[("project.yaml", MANIFEST), ("src/main.ft", main_text), ("src/lib.ft", "export func double(x: Int) Int => x * 2\nexport func oops() Int => \n")]);
        let (main, lib) = (s.uri("src/main.ft"), s.uri("src/lib.ft"));
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, main_text)));
        server.flush();
        let mine: Vec<&Record> = server.shown(&main).into_iter().map(|d| &d.record).collect();
        assert_eq!(mine.len(), 1, "{mine:?}");
        assert!(mine[0].code == "E-NAM-001" && mine[0].file.ends_with("project.yaml") && mine[0].message == fortis_names::resolve::NOT_NAME_CHECKED);
        assert!(server.shown(&lib).iter().any(|d| d.record.code.starts_with("E-SYN")));
        // the sibling opened and given a name error instead: the module is type-checked
        server.handle(Ok(open(&lib, "import shop.nothere { zed }\nexport func double(x: Int) Int => x * 2\n")));
        server.flush();
        let mine: Vec<&Record> = server.shown(&main).into_iter().map(|d| &d.record).collect();
        assert!(!mine.is_empty() && mine.iter().all(|r| r.file.ends_with("src/main.ft")), "{mine:?}");
        let ws = Workspace::open(&s.0).unwrap();
        let mut ws = ws;
        ws.set_text(&s.0.join("src/lib.ft"), "import shop.nothere { zed }\nexport func double(x: Int) Int => x * 2\n").unwrap();
        let expected = ws.module_records(&s.0.join("src/main.ft"), &fortis_diag::paths::shown(s.0.join("src/main.ft"))).unwrap();
        assert_eq!(mine.iter().map(|r| r.to_json_line()).collect::<Vec<_>>(), lines(&expected));
    }

    /// D-1743: an unsaved new module is an added module of its package: it is checked, and a module importing it
    /// finds it. A buffer whose file is deleted on disk stays checked.
    #[test]
    fn an_unsaved_module_and_a_deleted_file_are_checked() {
        let s = shop("added");
        let (main, fresh, prices) = (s.uri("src/main.ft"), s.uri("src/fresh.ft"), s.uri("src/prices.ft"));
        let fresh_text = "export func triple(x: Int) Int => x * 3\nfunc bad() Int => missing(1)\n";
        let main_text = "import shop.prices { price }\nimport shop.fresh { triple }\n\nfunc main() {\n  let total = price(triple(2))\n}\n";
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, MAIN)));
        server.handle(Ok(open(&fresh, fresh_text)));
        server.flush();
        assert!(server.shown(&fresh).iter().any(|d| d.record.code == "E-NAM-001" && d.record.line == 2), "the new module is checked");
        server.handle(Ok(change(&main, 2, main_text)));
        server.flush();
        assert!(!server.shown(&main).iter().any(|d| d.record.message.contains("has no module")), "{:?}", server.shown(&main).iter().map(|d| &d.record.message).collect::<Vec<_>>());
        assert!(server.docs.values().all(|d| d.refused.is_none()));
        // a buffer over a module whose file is then deleted on disk stays checked
        let broken = "export pure func price(n: Int) Int => missing\n";
        server.handle(Ok(open(&prices, broken)));
        server.flush();
        std::fs::remove_file(s.0.join("src/prices.ft")).unwrap();
        server.handle(Ok(note("workspace/didChangeWatchedFiles", Json::obj([("changes", Json::Arr(vec![Json::obj([("uri", Json::str(&prices)), ("type", Json::Int(3))])]))]))));
        server.flush();
        assert!(server.shown(&prices).iter().any(|d| d.record.code == "E-NAM-001"), "the deleted file's buffer is still checked");
        assert!(!server.shown(&main).iter().any(|d| d.record.message.contains("has no module")));
    }

    /// D-1743: a document its package cannot take (the package's manifest does not load) is never left blank: it shows
    /// why it is not checked, and the editor is told; fixed, the reason goes.
    #[test]
    fn a_document_its_package_refuses_says_so() {
        let s = Scratch::new("refused", &[("project.yaml", "name: shop\n"), ("src/main.ft", "func main() {}\n")]);
        let main = s.uri("src/main.ft");
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, "func main() {}\n")));
        server.flush();
        std::fs::write(s.0.join("project.yaml"), MANIFEST).unwrap();
        server.handle(Ok(note("workspace/didChangeWatchedFiles", Json::Null)));
        server.flush();
        drop(server);
        let got = rpc_messages(&out);
        let shown = shown(&got);
        let first = got.iter().find(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics") && m.get("params").and_then(|p| p.get("uri")).and_then(Json::as_str) == Some(main.as_str())).unwrap();
        let diags = first.get("params").and_then(|p| p.get("diagnostics")).and_then(Json::as_arr).unwrap();
        assert!(diags[0].get("message").and_then(Json::as_str).unwrap().contains("not checked"), "{diags:?}");
        assert!(diags[0].get("data").is_none());
        assert!(got.iter().any(|m| m.get("method").and_then(Json::as_str) == Some("window/showMessage")));
        // the manifest fixed: the module is checked, and clean
        assert_eq!(shown.get(&main).map(Vec::len), Some(0));
        // a refused document closed shows nothing
        let s = Scratch::new("refused-close", &[("project.yaml", "name: shop\n"), ("src/main.ft", "func main() {}\n")]);
        let main = s.uri("src/main.ft");
        let (got, _) = session(&[initialize(), open(&main, "func main() {}\n"), request(1, "textDocument/documentSymbol", doc(&main)), note("textDocument/didClose", doc(&main)), request(2, "shutdown", Json::Null)], &mut Fake::default());
        assert_eq!(super::tests::shown(&got).get(&main).map(Vec::len), Some(0));
    }

    #[test]
    fn fixing_the_buffer_clears_and_closing_the_last_document_releases_the_package() {
        let s = shop("fix");
        let main = s.uri("src/main.ft");
        let broken = "import shop.prices { price }\n\nfunc main() {\n  let total = missing(2)\n}\n";
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, broken)));
        server.flush();
        assert_eq!(server.packages.len(), 1);
        server.handle(Ok(change(&main, 2, MAIN)));
        server.flush();
        server.handle(Ok(change(&main, 3, broken)));
        server.handle(Ok(note("textDocument/didClose", doc(&main))));
        server.flush();
        assert!(server.packages.is_empty() && server.published.is_empty());
        drop(server);
        let publishes: Vec<usize> = rpc_messages(&out).iter().filter_map(|m| m.get("params").and_then(|p| p.get("diagnostics")).and_then(Json::as_arr).map(Vec::len)).collect();
        // shown, cleared by the fix; closing with the break in the buffer only shows the clean file on disk
        assert_eq!(publishes, [1, 0]);
    }

    /// D-1953: two URIs that name one file (`%61pp`-style percent escapes) are two documents over one held text:
    /// closing one gives the file the other's text again, never the file on disk while the other is open.
    #[test]
    fn closing_one_uri_of_a_file_keeps_the_other_documents_text() {
        let s = shop("alias");
        let (main, alias) = (s.uri("src/main.ft"), s.uri("src/main.ft").replace("/main.ft", "/%6dain.ft"));
        assert_ne!(main, alias);
        let broken = "import shop.prices { price }\n\nfunc main() {\n  let total = missing(2)\n}\n";
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, broken)));
        server.flush();
        let held = |server: &Server<&mut Vec<u8>>| server.packages.values().next().map(|ws| ws.records().len()).unwrap_or(0);
        assert_eq!(held(&server), 1);
        // the alias opens with the file's clean text, and is closed: the broken text of the first is held again
        server.handle(Ok(open(&alias, MAIN)));
        server.flush();
        assert_eq!(held(&server), 0);
        server.handle(Ok(note("textDocument/didClose", doc(&alias))));
        server.flush();
        assert_eq!(server.packages.len(), 1);
        assert_eq!(held(&server), 1);
        // closed in the other order, the file on disk shows through once neither is open
        server.handle(Ok(note("textDocument/didClose", doc(&main))));
        server.flush();
        assert!(server.packages.is_empty());
    }

    fn rpc_messages(out: &[u8]) -> Vec<Json> {
        let mut r = Cursor::new(out.to_vec());
        let mut got = Vec::new();
        while let Some(m) = rpc::read_message(&mut r).unwrap() {
            got.push(m);
        }
        got
    }

    #[test]
    fn a_dependency_open_in_the_editor_is_checked_as_the_editor_has_it() {
        let lib = "schema: fortis.project/v1\nname: shop.lib\nversion: 1.0.0\nexports: [prices]\ndependencies:\n  fortis: \"1.0\"\n";
        let app = "schema: fortis.project/v1\nname: shop.app\nversion: 1.0.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n  shop.lib: \"1.0.0\"\n";
        let main = "import shop.lib.prices { price }\n\nfunc main() {\n  let total = price(2)\n}\n";
        let s = Scratch::new("dependency", &[("shop.lib/project.yaml", lib), ("shop.lib/src/prices.ft", PRICES), ("shop.app/project.yaml", app), ("shop.app/src/main.ft", main)]);
        let (app_uri, lib_uri) = (s.uri("shop.app/src/main.ft"), s.uri("shop.lib/src/prices.ft"));
        // the batch check of the dependent package with the dependency's text saved
        let renamed = "export pure func cost(n: Int) Int => n\n\nfunc broken() Int => missing\n";
        let mut ws = Workspace::open(&s.0.join("shop.app")).unwrap();
        assert!(ws.records().is_empty(), "{:?}", lines(&ws.records()));
        ws.set_text(&s.0.join("shop.lib/src/prices.ft"), renamed).unwrap();
        let expected = lines(&ws.records());
        assert!(!expected.is_empty());
        for order in [[open(&app_uri, main), open(&lib_uri, PRICES)], [open(&lib_uri, PRICES), open(&app_uri, main)]] {
            let mut host = Fake::default();
            let mut out = Vec::new();
            let mut server = Server::new(&mut host, &mut out);
            server.handle(Ok(initialize()));
            for m in order.iter().cloned() {
                server.handle(Ok(m));
            }
            server.flush();
            server.handle(Ok(change(&lib_uri, 2, renamed)));
            server.flush();
            let shown: Vec<String> = server.published.values().flat_map(|m| m.values()).flatten().map(|d| d.record.to_json_line()).filter(|l| l.contains("shop.app")).collect();
            assert_eq!(shown, expected);
            assert!(!server.shown(&lib_uri).is_empty());
            // closing the dependency lets its file show through again
            server.handle(Ok(note("textDocument/didClose", doc(&lib_uri))));
            server.flush();
            assert!(server.published.is_empty(), "{:?}", server.published.keys().collect::<Vec<_>>());
            assert_eq!(server.packages.len(), 1);
        }
    }

    #[test]
    fn a_record_two_checks_give_for_one_file_is_shown_once() {
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        let at = |line| Record::new("E-NAM-001", "`x` is not declared", "LANG-04-05", "/a/dep/src/m.ft", line, 1, Json::obj(Vec::<(String, Json)>::new()));
        let diag = |r: Record| Diag { record: r, range: Range { start: text::Pos { line: 0, character: 0 }, end: text::Pos { line: 0, character: 1 } } };
        let uri = "file:///a/dep/src/m.ft".to_string();
        // one check gives a record twice (both are shown); a second check gives one of them again, and one of its own
        server.replace(Source::Package(PathBuf::from("/a/app")), BTreeMap::from([(uri.clone(), vec![diag(at(1)), diag(at(1)), diag(at(2))])]));
        server.replace(Source::Package(PathBuf::from("/a/dep")), BTreeMap::from([(uri.clone(), vec![diag(at(2)), diag(at(3))])]));
        let lines: Vec<usize> = server.shown(&uri).iter().map(|d| d.record.line).collect();
        assert_eq!(lines, [1, 1, 2, 3]);
        drop(server);
        let last = rpc_messages(&out).pop().unwrap();
        assert_eq!(last.get("params").and_then(|p| p.get("diagnostics")).and_then(Json::as_arr).map(Vec::len), Some(4));
    }

    #[test]
    fn queued_changes_are_checked_once() {
        let s = Scratch::new("coalesce", &[("alone.ft", "func main() {}\n")]);
        let uri = s.uri("alone.ft");
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&uri, "func main() {}\n")));
        for v in 2..6 {
            server.handle(Ok(change(&uri, v, &format!("func main() {{}}\n// {v}\n"))));
        }
        server.flush();
        drop(server);
        assert_eq!(host.checks, vec![(s.0.join("alone.ft"), "func main() {}\n// 5\n".to_string())]);
    }

    /// D-2420: Helix drops diagnostics that name an older version than the document has by then, so each version that
    /// is checked has its diagnostics sent, the same or not. A document that never had any is not sent an empty list.
    #[test]
    fn a_changed_document_has_its_diagnostics_sent_with_its_version() {
        let s = shop("versions");
        let (main, prices) = (s.uri("src/main.ft"), s.uri("src/prices.ft"));
        let broken = "import shop.prices { price }\n\nfunc main() {\n  let total = missing(2)\n}\n";
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        for m in [open(&main, broken), open(&prices, PRICES), change(&main, 2, &format!("{broken}// a\n")), change(&prices, 2, &format!("{PRICES}// a\n")), change(&main, 3, MAIN), change(&main, 4, &format!("{MAIN}// b\n"))] {
            server.handle(Ok(m));
            server.flush();
        }
        // a request with nothing changed sends nothing more
        server.handle(Ok(request(1, "textDocument/documentSymbol", doc(&main))));
        drop(server);
        let sent: Vec<(String, Option<i64>, usize)> = rpc_messages(&out)
            .iter()
            .filter(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics"))
            .filter_map(|m| m.get("params"))
            .map(|p| (p.get("uri").and_then(Json::as_str).unwrap().to_string(), p.get("version").and_then(Json::as_i64), p.get("diagnostics").and_then(Json::as_arr).unwrap().len()))
            .collect();
        assert_eq!(sent, [(main.clone(), Some(1), 1), (main.clone(), Some(2), 1), (main.clone(), Some(3), 0), (main, Some(4), 0)]);
    }

    /// D-2421: an editor sends a file's text without its byte-order mark, and saves it with the mark: the document is checked
    /// as `fortisc check` reads the file, in a package and alone, until it is saved without one.
    #[test]
    fn a_file_with_a_byte_order_mark_is_checked_with_it() {
        let s = shop("mark");
        let (main, alone) = (s.uri("src/main.ft"), s.uri("alone.ft"));
        let marked = |name: &str, text: &str| std::fs::write(s.0.join(name), format!("\u{feff}{text}")).unwrap();
        marked("src/main.ft", MAIN);
        marked("alone.ft", "func main() {}\n");
        let mut host = Fake::default();
        let mut out = Vec::new();
        let mut server = Server::new(&mut host, &mut out);
        server.handle(Ok(initialize()));
        server.handle(Ok(open(&main, MAIN)));
        server.handle(Ok(open(&alone, "func main() {}\n")));
        server.flush();
        let shown: Vec<(String, usize, usize, String)> = server.shown(&main).iter().map(|d| (d.record.code.clone(), d.record.line, d.record.column, d.record.message.clone())).collect();
        assert_eq!(shown, [("E-SYN-000".to_string(), 1, 1, "byte-order mark".to_string())]);
        // an edit keeps it, and the first token is where it is shown
        server.handle(Ok(change(&main, 2, &format!("{MAIN}// a\n"))));
        server.flush();
        assert_eq!(server.shown(&main).iter().map(|d| d.range.end.character).collect::<Vec<_>>(), ["import".len()]);
        // saved without the mark, by the editor that has it open and by another program
        std::fs::write(s.0.join("src/main.ft"), format!("{MAIN}// a\n")).unwrap();
        server.handle(Ok(note("textDocument/didSave", doc(&main))));
        server.flush();
        assert!(server.shown(&main).is_empty());
        std::fs::write(s.0.join("alone.ft"), "func main() {}\n").unwrap();
        server.handle(Ok(note("workspace/didChangeWatchedFiles", Json::Null)));
        server.flush();
        drop(server);
        let texts: Vec<String> = host.checks.into_iter().map(|(_, t)| t).collect();
        assert_eq!((texts.first().map(String::as_str), texts.last().map(String::as_str)), (Some("\u{feff}func main() {}\n"), Some("func main() {}\n")));
    }

    #[test]
    fn a_request_is_answered_after_the_changes_before_it_are_checked() {
        let s = Scratch::new("order", &[("alone.ft", "func main() {}\n")]);
        let uri = s.uri("alone.ft");
        let mut host = Fake { records: vec![Record::new("E-NAM-001", "`x` is not declared", "LANG-04-05", &s.0.join("alone.ft").display().to_string(), 1, 1, Json::obj([("name", Json::str("x")), ("candidates", Json::strs(Vec::<String>::new()))]))], ..Fake::default() };
        let (out, _) = session(&[initialize(), open(&uri, "func main() {}\n"), request(1, "textDocument/documentSymbol", doc(&uri))], &mut host);
        let published = out.iter().position(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics")).unwrap();
        let answered = out.iter().position(|m| m.get("id") == Some(&Json::Int(1))).unwrap();
        assert!(published < answered);
        assert_eq!(host.checks.len(), 1);
    }

    #[test]
    fn a_quick_fix_applies_the_record_correction() {
        let s = Scratch::new("quickfix", &[("alone.ft", "")]);
        let file = s.0.join("alone.ft").display().to_string();
        let text = "class Note {\n  export text: String\n}\n\ntest \"note\" {\n  let a = Note(text: \"\u{e9}\")\n  let b = \"\u{1F600}\" + a\n}\n";
        let mut record = Record::new("E-OWN-001", "write `copy a`", "LANG-07-01", &file, 7, 17, Json::obj(Vec::<(String, Json)>::new()));
        record.correction = Some(Json::obj([
            ("kind", Json::str("add the marker")),
            ("edits", Json::Arr(vec![Json::obj([("file", Json::str(&file)), ("line", Json::Int(7)), ("column", Json::Int(17)), ("end_line", Json::Int(7)), ("end_column", Json::Int(17)), ("replacement", Json::str("copy "))])])),
        ]));
        let plain = Record::new("E-NAM-001", "no", "LANG-04-05", &file, 6, 3, Json::obj(Vec::<(String, Json)>::new()));
        let mut host = Fake { records: vec![plain, record], ..Fake::default() };
        let uri = s.uri("alone.ft");
        let at = |line: i64, character: i64| Json::obj([("line", Json::Int(line)), ("character", Json::Int(character))]);
        let ask = |id: i64, line: i64, ch: i64, only: Option<&str>| {
            let mut context = vec![("diagnostics", Json::Arr(vec![]))];
            if let Some(o) = only {
                context.push(("only", Json::strs([o])));
            }
            request(id, "textDocument/codeAction", Json::obj([("textDocument", Json::obj([("uri", Json::str(&uri))])), ("range", Json::obj([("start", at(line, ch)), ("end", at(line, ch))])), ("context", Json::obj(context))]))
        };
        // the `+`'s operand `a`, column 17, is at UTF-16 offset 17 on line 6 (the emoji is two units)
        let (out, _) = session(&[initialize(), open(&uri, text), ask(1, 6, 17, None), ask(2, 5, 2, None), ask(3, 6, 17, Some("refactor")), ask(4, 6, 17, Some("quickfix"))], &mut host);
        let actions = answer(&out, 1).get("result").and_then(Json::as_arr).unwrap();
        assert_eq!(actions.len(), 1);
        let a = &actions[0];
        assert_eq!(a.get("title").and_then(Json::as_str), Some("add the marker (E-OWN-001)"));
        assert_eq!(a.get("kind").and_then(Json::as_str), Some("quickfix"));
        assert!(a.get("isPreferred").is_none());
        let edits = a.get("edit").and_then(|e| e.get("changes")).and_then(|c| c.get(&uri)).and_then(Json::as_arr).unwrap();
        assert_eq!(Range::from_json(edits[0].get("range").unwrap()), Some(Range { start: text::Pos { line: 6, character: 17 }, end: text::Pos { line: 6, character: 17 } }));
        assert_eq!(edits[0].get("newText").and_then(Json::as_str), Some("copy "));
        // a record without a correction has no action; `only` that excludes quick fixes has none
        assert_eq!(answer(&out, 2).get("result"), Some(&Json::Arr(vec![])));
        assert_eq!(answer(&out, 3).get("result"), Some(&Json::Arr(vec![])));
        assert_eq!(answer(&out, 4).get("result").and_then(Json::as_arr).map(Vec::len), Some(1));
    }

    #[test]
    fn formatting_is_one_edit_or_none_or_the_refusal() {
        let s = Scratch::new("format", &[("alone.ft", "")]);
        let uri = s.uri("alone.ft");
        let text = "func main() {\n    let x = 1\n}\n";
        let fmt = |id| request(id, "textDocument/formatting", Json::obj([("textDocument", Json::obj([("uri", Json::str(&uri))])), ("options", Json::obj([("tabSize", Json::Int(2)), ("insertSpaces", Json::Bool(true))]))]));
        let mut host = Fake { formatted: Some(Ok("func main() {\n  let x = 1\n}\n".into())), ..Fake::default() };
        let (out, _) = session(&[initialize(), open(&uri, text), fmt(1)], &mut host);
        let edits = answer(&out, 1).get("result").and_then(Json::as_arr).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(Range::from_json(edits[0].get("range").unwrap()), Some(Range { start: text::Pos { line: 0, character: 0 }, end: text::Pos { line: 3, character: 0 } }));
        assert_eq!(edits[0].get("newText").and_then(Json::as_str), Some("func main() {\n  let x = 1\n}\n"));
        let mut host = Fake::default();
        let (out, _) = session(&[initialize(), open(&uri, text), fmt(1)], &mut host);
        assert_eq!(answer(&out, 1).get("result"), Some(&Json::Arr(vec![])));
        let mut host = Fake { formatted: Some(Err("not formatted: E-SYN-000".into())), ..Fake::default() };
        let (out, _) = session(&[initialize(), open(&uri, text), fmt(1)], &mut host);
        let e = answer(&out, 1).get("error").unwrap();
        assert_eq!(e.get("code"), Some(&Json::Int(rpc::REQUEST_FAILED)));
        assert_eq!(e.get("message").and_then(Json::as_str), Some("not formatted: E-SYN-000"));
    }

    #[test]
    fn the_outline_of_an_open_document() {
        let s = Scratch::new("outline", &[("alone.ft", "")]);
        let uri = s.uri("alone.ft");
        let (out, _) = session(&[initialize(), open(&uri, "pure func one() Int => 1\n\npure func two() Int => 2\n"), request(1, "textDocument/documentSymbol", doc(&uri)), request(2, "textDocument/documentSymbol", doc("file:///not/open.ft"))], &mut Fake::default());
        let names: Vec<&str> = answer(&out, 1).get("result").and_then(Json::as_arr).unwrap().iter().filter_map(|s| s.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, ["one", "two"]);
        assert_eq!(answer(&out, 2).get("error").and_then(|e| e.get("code")), Some(&Json::Int(rpc::INVALID_PARAMS)));
    }

    #[test]
    fn a_file_outside_any_package_is_checked_alone_and_other_documents_are_not_checked() {
        let s = Scratch::new("alone", &[("alone.ft", "func main() {}\n"), ("notes.txt", "")]);
        let mut host = Fake::default();
        let (_, _) = session(&[initialize(), open(&s.uri("alone.ft"), "func main() {}\n"), open(&s.uri("notes.txt"), "x"), open("untitled:Untitled-1", "func f() {}\n"), request(1, "shutdown", Json::Null)], &mut host);
        assert_eq!(host.checks, vec![(s.0.join("alone.ft"), "func main() {}\n".to_string())]);
    }
}
