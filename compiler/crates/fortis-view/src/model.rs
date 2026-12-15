//! The documentation model (P16; LR 3.7; X-1411): what `fortisc doc --model` prints and `fortis doc` renders, in the
//! shape of reference/schemas/doc.schema.json. `fortisc view --card` and the language server's hover read their cards
//! from it too.
//!
//! A package is read twice, both from one check: its text, by this crate's walk of each module's declarations and
//! `doc`'s reading of their runs; and its checked state, by `fortis_types::card::package_modules`, which hands every
//! module's typer and guarantee facts to `resolve`. A reference is resolved in its declaration's scope, as the checker
//! resolves a name written there: the function's parameters, `self` and type parameters, the members of its type, the
//! module's declarations and imports (the checker's table, which holds the prelude), then a module path written out;
//! each further name in the one before it, a parameter's, field's or `self`'s through its declared type. A span equal
//! to the `code` of an error of the package names the error, before anything else.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fortis_diag::{Json, Record};
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;
use fortis_types::card::{self, Card};
use fortis_types::decls::DeclRef;
use fortis_types::types::Type;
use fortis_types::typer::Typer;

use crate::doc::{self, Markdown, Run};

/// The rule every `E-DOC` record cites (the Delivery Programme's API reference documentation).
pub const RULE: &str = "PROG-PRD-24";

/// How a run documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--private`: every declaration and module is an entry
    pub private: bool,
    /// `--lint-level strict`: `E-DOC-004` too
    pub strict: bool,
}

/// An attached example (LR 14).
#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    pub title: String,
    pub line: usize,
    pub end_line: usize,
    pub text: String,
}

/// What a reference names.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Declaration { id: String, module: String, entry: bool },
    Parameter(String),
    TypeParameter(String),
    SelfValue,
    Module(String),
    Library(String),
}

/// A code span read as a reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub span: usize,
    pub text: String,
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub claim: bool,
    pub target: Option<Target>,
}

/// A documentation text and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct DocText {
    pub run: Run,
    pub md: Markdown,
    pub summary: String,
    pub stated: Option<String>,
    pub references: Vec<Reference>,
}

impl DocText {
    fn of(run: Run) -> DocText {
        let md = doc::markdown(&run.text);
        DocText { summary: doc::summary(&run.text), stated: doc::stated(&md), md, run, references: Vec::new() }
    }
}

/// One declaration of a module, as its text gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// the declaration as `fortis diff` names it (`orders.Line.pence`)
    pub id: String,
    pub module: String,
    pub name: String,
    pub member_of: Option<String>,
    pub kind: &'static str,
    pub line: usize,
    pub column: usize,
    pub start_line: usize,
    pub head_line: usize,
    pub end_line: usize,
    pub written_export: bool,
    pub exported: bool,
    pub public: bool,
    pub head: String,
    pub aspects: Vec<String>,
    pub examples: Vec<Example>,
    /// an error's code
    pub code: Option<String>,
    /// the parameter names a method head writes (an `implement` block's member, which no signature table holds)
    pub params: Vec<String>,
    pub doc: Option<DocText>,
    pub card: Option<Card>,
}

impl Entry {
    fn function(&self) -> bool {
        matches!(self.kind, "func" | "method")
    }
    fn type_like(&self) -> bool {
        matches!(self.kind, "class" | "enum" | "error" | "interface" | "mixin" | "observation" | "type")
    }
    /// The spec item IDs its tracing link lines name.
    pub fn implements(&self) -> Vec<String> {
        self.doc.as_ref().map(|d| d.run.links.iter().filter(|(_, l)| l.verb == "implements").flat_map(|(_, l)| l.words.iter().map(|w| w.0.clone())).collect()).unwrap_or_default()
    }
}

/// One module's documentation.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDoc {
    pub module: String,
    pub qualified: String,
    pub file: String,
    pub exported: bool,
    pub layer: Option<String>,
    pub documented: bool,
    pub doc: Option<DocText>,
    pub entries: Vec<Entry>,
}

/// A package's documentation model.
#[derive(Clone, Debug)]
pub struct Model {
    pub name: String,
    pub version: Option<String>,
    pub edition: Option<u32>,
    pub form: &'static str,
    pub path: String,
    pub readme: Option<String>,
    pub options: Options,
    pub modules: Vec<ModuleDoc>,
    pub records: Vec<Record>,
}

// ---------------------------------------------------------------------------------------------------------------
// The walk of a module's declarations

const DECLS: &[(&str, &str)] = &[
    ("funcDecl", "func"), ("classDecl", "class"), ("enumDecl", "enum"), ("errorDecl", "error"), ("interfaceDecl", "interface"),
    ("typeDecl", "type"), ("constDecl", "const"), ("aspectDecl", "aspect"), ("observationDecl", "observation"),
    ("contractDecl", "contract"), ("mixinDecl", "mixin"), ("implementDecl", "implement"),
];

fn significant(t: &&Token) -> bool {
    !matches!(t.kind, Kind::Nl | Kind::Newline | Kind::Eof)
}

fn span_of(n: N) -> (usize, usize) {
    let toks: Vec<&Token> = n.tokens().into_iter().filter(significant).collect();
    let first = toks.first().map_or(1, |t| t.line);
    let last = toks.last().map_or(first, |t| t.line + t.text.matches('\n').count());
    (first, last)
}

fn rendered(toks: &[&Token]) -> String {
    let kept: Vec<&Token> = toks.iter().copied().filter(significant).collect();
    fortis_fmt::render(&kept)
}

/// The first line of a member or declaration after its aspects.
fn head_line(n: N) -> usize {
    n.kids().into_iter().filter(|c| c.name() != Some("aspectUse")).flat_map(|c| c.tokens()).find(significant).map_or(1, |t| t.line)
}

fn aspects_of(n: N) -> Vec<String> {
    n.child_nodes("aspectUse").iter().map(|a| rendered(&a.tokens())).collect()
}

fn exported_here(n: N) -> bool {
    n.kids().into_iter().any(|c| c.text_is("export"))
}

fn examples_of(n: N, lines: &[&str]) -> Vec<Example> {
    let Some(block) = n.child_node("examplesBlock") else { return Vec::new() };
    block.kids().into_iter().filter_map(|c| c.node()).filter(|k| matches!(k.name(), "testDecl" | "propertyDecl")).map(|t| {
        let title = t.direct_tokens().into_iter().find(|x| x.kind == Kind::Str).map(|x| x.text.trim_matches('"').to_string()).unwrap_or_default();
        let (line, end_line) = span_of(t);
        let body: Vec<&str> = lines.iter().skip(line - 1).take(end_line + 1 - line).copied().collect();
        let indent = body.first().map_or(0, |l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count());
        let text = body.iter().map(|l| {
            let lead = l.chars().take_while(|c| *c == ' ' || *c == '\t').count().min(indent);
            l.chars().skip(lead).collect::<String>()
        }).collect::<Vec<_>>().join("\n");
        Example { title, line, end_line, text }
    }).collect()
}

/// The name token of a function or method head: the token after `func`.
fn func_name<'a>(head: N<'a>) -> Option<&'a Token> {
    let kids = head.kids();
    let at = kids.iter().position(|c| c.text_is("func"))?;
    kids.get(at + 1).and_then(|c| c.tokens().into_iter().find(significant))
}

fn param_names(head: N) -> Vec<String> {
    head.find("paramList").map(|l| l.child_nodes("param").into_iter().filter(|p| p.child_node("selfParam").is_none()).filter_map(|p| p.direct_tokens().first().map(|t| t.text.clone())).collect()).unwrap_or_default()
}

/// Every declaration of a module that documentation can describe, in source order, a type's members and variants
/// after it: `module` names the module as `fortis diff` does. Tests and properties are not declarations here.
pub fn entries(text: &str, src: &crate::Source, module: &str) -> Vec<Entry> {
    let root = N::new(&src.parsed.root, &src.parsed.toks);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for d in root.child_nodes("declaration") {
        let Some(body) = d.kids().into_iter().filter_map(|c| c.node()).find(|n| DECLS.iter().any(|(r, _)| *r == n.name())) else { continue };
        let kind = DECLS.iter().find(|(r, _)| *r == body.name()).map(|(_, k)| *k).unwrap_or("declaration");
        let (start_line, end_line) = span_of(d);
        let written = exported_here(d);
        let export = if written { "export " } else { "" };
        let (name_tok, head) = match body.child_node("funcHead") {
            Some(h) => (func_name(h), format!("{export}{}", rendered(&h.tokens()))),
            None => {
                let toks: Vec<&Token> = body.tokens().into_iter().filter(significant).take_while(|t| t.text != "{").collect();
                let name = if kind == "implement" {
                    let kids = body.kids();
                    kids.iter().position(|k| k.text_is("for")).and_then(|i| kids.get(i + 1)).and_then(|k| k.tokens().into_iter().find(|t| t.kind == Kind::Upper))
                } else {
                    let dt = body.direct_tokens();
                    dt.iter().position(|t| t.text == kind).and_then(|i| dt.get(i + 1).copied())
                };
                (name, format!("{export}{}", rendered(&toks)))
            }
        };
        let Some(name_tok) = name_tok else { continue };
        let owner = name_tok.text.clone();
        let code = (kind == "error").then(|| {
            let dt = body.direct_tokens();
            dt.iter().position(|t| t.text == "code").and_then(|i| dt.get(i + 2)).map(|t| t.text.trim_matches('"').to_string())
        }).flatten();
        let base = Entry {
            id: format!("{module}.{owner}"), module: module.into(), name: owner.clone(), member_of: None, kind,
            line: name_tok.line, column: name_tok.col, start_line, head_line: head_line(d), end_line,
            written_export: written, exported: written, public: false, head, aspects: aspects_of(d),
            examples: examples_of(d, &lines), code, params: Vec::new(), doc: None, card: None,
        };
        if kind != "implement" {
            out.push(base);
        }
        out.extend(members(body, kind, &owner, written, module, &lines));
    }
    out.sort_by_key(|e| (e.start_line, e.line, e.column));
    out
}

/// The members of a type's body (or an `implement` block's, which belong to the type it is for).
fn members(body: N, kind: &str, owner: &str, owner_exported: bool, module: &str, lines: &[&str]) -> Vec<Entry> {
    let mut out = Vec::new();
    let member = |m: N, mkind: &'static str, name_tok: &Token, name: String, head: String, written: bool, params: Vec<String>| {
        let (start_line, end_line) = span_of(m);
        // an `implement` block's member is exported as it is written (its type's own export is the type's entry's)
        let exported = if kind == "implement" { written } else { owner_exported && (written || kind == "interface" || mkind == "variant") };
        Entry {
            id: format!("{module}.{owner}.{name}"), module: module.into(), name, member_of: Some(owner.to_string()), kind: mkind,
            line: name_tok.line, column: name_tok.col, start_line, head_line: head_line(m), end_line, written_export: written, exported,
            public: false, head, aspects: aspects_of(m), examples: examples_of(m, lines), code: None, params, doc: None, card: None,
        }
    };
    if kind == "error" {
        if let Some(fields) = body.child_node("fieldList") {
            let dt = fields.kids();
            for (i, c) in dt.iter().enumerate() {
                let Some(t) = c.tok().filter(|t| t.kind == Kind::Lower) else { continue };
                if !dt.get(i + 1).is_some_and(|n| n.text_is(":")) { continue; }
                let ty = dt.get(i + 2).map(|n| rendered(&n.tokens())).unwrap_or_default();
                let mut e = member(body, "field", t, t.text.clone(), format!("{}: {ty}", t.text), false, vec![]);
                e.exported = owner_exported;
                (e.start_line, e.head_line, e.end_line) = (t.line, t.line, t.line);
                e.aspects.clear();
                e.examples.clear();
                out.push(e);
            }
        }
        return out;
    }
    for k in body.kids().into_iter().filter_map(|c| c.node()) {
        let (m, inner) = match k.name() {
            "enumMember" => match k.child_node("variant") {
                Some(v) => {
                    let Some(t) = v.direct_tokens().into_iter().find(|t| t.kind == Kind::Upper) else { continue };
                    let mut e = member(v, "variant", t, t.text.clone(), rendered(&v.tokens()), false, vec![]);
                    // a variant's run is read above its own line
                    (e.start_line, e.head_line) = (span_of(k).0, span_of(k).0);
                    out.push(e);
                    continue;
                }
                None => match k.child_node("classMember") {
                    Some(c) => (c, c),
                    None => continue,
                },
            },
            "classMember" | "interfaceMember" | "implementMember" | "mixinMember" => (k, k),
            _ => continue,
        };
        let written = exported_here(m);
        let export = if written { "export " } else { "" };
        if let Some(h) = inner.child_node("methodHead") {
            let Some(t) = func_name(h) else { continue };
            let requires = if inner.kids().iter().any(|c| c.text_is("requires")) { "requires " } else { "" };
            out.push(member(m, "method", t, t.text.clone(), format!("{export}{requires}{}", rendered(&h.tokens())), written, param_names(h)));
        } else if let Some(f) = inner.child_node("fieldDecl") {
            let Some(t) = f.direct_tokens().first().copied() else { continue };
            out.push(member(m, "field", t, t.text.clone(), format!("{export}{}", rendered(&f.tokens())), written, vec![]));
        } else if let Some(f) = inner.child_node("injectDecl") {
            let Some(t) = f.direct_tokens().into_iter().find(|t| t.kind == Kind::Lower) else { continue };
            out.push(member(m, "field", t, t.text.clone(), format!("{export}{}", rendered(&f.tokens())), written, vec![]));
        } else if let Some(c) = inner.child_node("constDecl") {
            let dt = c.direct_tokens();
            let Some(t) = dt.iter().position(|t| t.text == "const").and_then(|i| dt.get(i + 1).copied()) else { continue };
            out.push(member(m, "const", t, t.text.clone(), format!("{export}{}", rendered(&c.tokens())), written, vec![]));
        } else if let Some(c) = inner.child_node("convertDecl") {
            let toks: Vec<&Token> = c.tokens().into_iter().filter(significant).take_while(|t| t.text != "{" && t.text != "=>").collect();
            let Some(t) = toks.iter().copied().find(|t| t.text == "convert") else { continue };
            let head = rendered(&toks);
            let name = head.trim_start_matches("try ").trim_end_matches("(self)").trim_end_matches("(owned self)").to_string();
            let name = name.split('(').next().unwrap_or(&name).trim().to_string();
            out.push(member(m, "conversion", t, name, format!("{export}{head}"), written, vec![]));
        } else if let Some(c) = inner.child_node("cleanupDecl") {
            let Some(t) = c.tokens().into_iter().find(significant) else { continue };
            out.push(member(m, "cleanup", t, "cleanup".into(), "cleanup(editable self)".into(), false, vec![]));
        } else if kind == "interface" || kind == "implement" {
            // an interface's or an implement block's constant: `const name: Type` / `const name = …`
            let dt = inner.direct_tokens();
            let Some(t) = dt.iter().position(|t| t.text == "const").and_then(|i| dt.get(i + 1).copied()) else { continue };
            out.push(member(m, "const", t, t.text.clone(), rendered(&inner.tokens()), written, vec![]));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Resolution

/// The package-wide facts resolution reads: which declarations are entries of this run, and each error's code.
#[derive(Default)]
pub struct Index {
    /// the root package's name, and its modules' paths
    pub root: String,
    pub modules: BTreeSet<String>,
    /// the declarations of each module, by their names (`Name`, `Type.member`)
    pub declared: BTreeMap<String, BTreeSet<String>>,
    pub entry_ids: BTreeSet<String>,
    /// code -> (the error's declaration, its module)
    pub codes: BTreeMap<String, (String, String)>,
    /// a single file's checker key, and its module's name
    pub single: Option<(String, String)>,
}

impl Index {
    /// The module of the package a checker key names (`shop.orders` -> `orders`).
    fn module_of(&self, key: &str) -> Option<String> {
        if let Some((k, m)) = &self.single {
            return (k == key).then(|| m.clone());
        }
        key.strip_prefix(&format!("{}.", self.root)).filter(|p| self.modules.contains(*p)).map(str::to_string)
    }

    fn declaration(&self, module: String, rest: &str) -> Target {
        let id = format!("{module}.{rest}");
        Target::Declaration { entry: self.entry_ids.contains(&id), id, module }
    }
}

/// Where a path stands after a name: further names are a type's members, a value's members through its type, a
/// module alias's declarations, or nothing.
#[derive(Clone)]
enum Here<'a> {
    Type(DeclRef<'a>),
    Value(Option<DeclRef<'a>>),
    Alias(String),
    /// a type of another module of the package that this module does not import: (module, its name)
    Package(String, String),
    Other,
}

/// A path's resolution: its target, or why it failed.
enum Resolved {
    Found(Target),
    /// the first name names nothing in scope
    Nothing,
    /// a later name names no member of what the path reached (`through`), which the first name made a judged path
    NoMember { through: String, members: Vec<String>, prefix: Vec<String> },
    /// not resolved, and never judged (a module alias's path, a value of unknown type)
    Unjudged,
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

/// The names of `pool` close to `name` by `E-NAM-001`'s distance (at most two edits), nearest first.
fn close(name: &str, pool: &[String]) -> Vec<String> {
    let mut best: Vec<(usize, String)> = pool.iter().filter(|k| *k != name).map(|k| (levenshtein(name, k), k.clone())).filter(|(d, _)| *d <= 2).collect();
    best.sort();
    best.dedup();
    best.into_iter().map(|(_, k)| k).collect()
}

fn type_kind(kind: &str) -> bool {
    matches!(kind, "class" | "enum" | "error" | "interface" | "mixin" | "observation" | "type")
}

/// The declaration a value of type `t` has members from.
fn type_decl<'a>(ty: &Typer<'a>, t: &Type) -> Option<DeclRef<'a>> {
    match fortis_types::types::strip(t) {
        Type::Optional(inner) => type_decl(ty, inner),
        s => ty.decl_of(Typer::unshared(s)),
    }
}

/// A type's members in order (fields and a payload's, methods, constants, variants, its mixins' methods and an
/// `implement` block's), each with the type of a field.
fn members_of<'a>(ty: &Typer<'a>, d: &DeclRef<'a>) -> Vec<(String, Option<Type>)> {
    let mut out: Vec<(String, Option<Type>)> = Vec::new();
    let mut push = |n: &str, t: Option<Type>| {
        if !n.contains(':') && !out.iter().any(|(k, _)| k == n) {
            out.push((n.to_string(), t));
        }
    };
    for (k, (t, _, _)) in d.fields.keys().zip(d.fields.values()) {
        push(k, Some(t.clone()));
    }
    for (k, t) in d.payload.keys().zip(d.payload.values()) {
        push(k, Some(t.clone()));
    }
    for k in d.methods.keys() {
        push(k, None);
    }
    for k in d.constants.keys() {
        push(k, None);
    }
    for k in d.variants.keys() {
        push(k, None);
    }
    for mx in &d.mixins {
        if let Some(m) = ty.dc.resolve_named(mx, None) {
            for k in m.methods.keys() {
                push(k, None);
            }
        }
    }
    for (_, target, _, node) in ty.dc.table.implement_blocks.iter() {
        if target.name != d.name { continue; }
        for m in node.child_nodes("implementMember") {
            if let Some(t) = m.find("methodHead").and_then(func_name) {
                push(&t.text, None);
            }
        }
    }
    out.into_iter().filter(|(k, _)| !k.starts_with("fortis")).collect()
}

/// One documented declaration's scope.
struct Scope<'a> {
    /// (name, its declared type) of each parameter
    params: Vec<(String, Option<Type>)>,
    receiver: bool,
    type_params: Vec<String>,
    /// the type whose members are in scope: a member's type, or a type itself
    owner: Option<DeclRef<'a>>,
}

struct Resolver<'r, 'a> {
    ty: &'r Typer<'a>,
    index: &'r Index,
    module: &'r str,
    /// the top-level names the standard library's modules declare, each with its module (built on first use)
    standard: std::cell::OnceCell<BTreeMap<String, String>>,
}

/// The failure codes the standard library's documentation claims (`fails `fs.not_found``): its built-in codes, which no
/// error declares (LR 3.7). A span equal to one is a code, never a name path, and is never judged.
fn standard_codes(lib: &fortis_names::Library) -> &'static BTreeSet<String> {
    static CODES: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    CODES.get_or_init(|| {
        let mut out = BTreeSet::new();
        for (_, m) in lib.modules.iter().filter(|(p, m)| p.starts_with("fortis.") && m.package == "fortis") {
            let Ok(text) = std::fs::read_to_string(&m.path) else { continue };
            let mut run: Vec<String> = Vec::new();
            for line in text.split('\n').chain(std::iter::once("")) {
                if let Some((t, _)) = doc::comment_text(line) {
                    run.push(t);
                    continue;
                }
                if !run.is_empty() {
                    let md = doc::markdown(&run.join("\n"));
                    for k in doc::claims(&md.spans) {
                        let code = md.spans[k].text.trim();
                        if code.contains('.') && code.starts_with(|c: char| c.is_ascii_lowercase()) {
                            out.insert(code.to_string());
                        }
                    }
                    run.clear();
                }
            }
        }
        out
    })
}

impl<'r, 'a> Resolver<'r, 'a> {
    /// A declaration's target: one of the package's by its id, else the library's by `written`.
    fn target_of(&self, d: &DeclRef<'a>, member: Option<&str>, written: &str) -> Target {
        let module = if d.module == self.ty.module { Some(self.module.to_string()) } else { self.index.module_of(&d.module) };
        match module {
            Some(m) => self.index.declaration(m, &match member { Some(x) => format!("{}.{x}", d.name), None => d.name.clone() }),
            None => Target::Library(written.to_string()),
        }
    }

    fn scope(&self, e: &Entry) -> Scope<'a> {
        let table = &self.ty.dc.table;
        let here = |n: &str| table.decls.iter().map(|(_, d)| d).find(|d| d.module == self.ty.module && d.name == n).cloned();
        let owner_name = e.member_of.clone().or_else(|| e.type_like().then(|| e.name.clone()));
        let owner = owner_name.as_deref().and_then(|n| here(n).or_else(|| table.get(n).cloned()));
        let mut scope = Scope { params: Vec::new(), receiver: e.type_like(), type_params: Vec::new(), owner };
        if e.function() {
            let sig = match &e.member_of {
                None => here(&e.name).and_then(|d| d.sig.clone()),
                Some(_) => scope.owner.as_ref().and_then(|o| o.methods.get(&e.name).cloned()),
            };
            match sig {
                Some(s) => {
                    scope.params = s.params.iter().map(|(n, t, _)| (n.clone(), Some(t.clone()))).collect();
                    scope.receiver = s.receiver.is_some();
                    scope.type_params = s.type_params.clone();
                }
                None => scope.params = e.params.iter().map(|n| (n.clone(), None)).collect(),
            }
        }
        if e.kind == "field" || e.kind == "const" || e.kind == "variant" || e.kind == "conversion" || e.kind == "cleanup" {
            scope.receiver = true;
        }
        scope
    }

    /// Every name the first name of a path may be in `scope`, for candidates.
    fn names_in(&self, scope: &Scope<'a>) -> Vec<String> {
        let mut out: Vec<String> = scope.params.iter().map(|(n, _)| n.clone()).collect();
        if scope.receiver { out.push("self".into()); }
        out.extend(scope.type_params.iter().cloned());
        if let Some(o) = &scope.owner {
            out.extend(members_of(self.ty, o).into_iter().map(|(n, _)| n));
        }
        out.extend(self.ty.dc.table.decls.keys().filter(|k| !k.contains('.')).cloned());
        out
    }

    /// The first name of a path: where it stands, its target, and whether a later name that fails is judged.
    fn first(&self, scope: &Scope<'a>, name: &str) -> Option<(Here<'a>, Target, bool)> {
        if let Some((_, t)) = scope.params.iter().find(|(n, _)| n == name) {
            return Some((Here::Value(t.as_ref().and_then(|t| type_decl(self.ty, t))), Target::Parameter(name.into()), t.is_some()));
        }
        if name == "self" && scope.receiver {
            return Some((Here::Value(scope.owner.clone()), Target::SelfValue, scope.owner.is_some()));
        }
        if scope.type_params.iter().any(|p| p == name) {
            return Some((Here::Other, Target::TypeParameter(name.into()), false));
        }
        if let Some(o) = &scope.owner {
            if let Some((_, t)) = members_of(self.ty, o).into_iter().find(|(n, _)| n == name) {
                let here = match &t { Some(t) => Here::Value(type_decl(self.ty, t)), None => Here::Other };
                let judged = t.is_some();
                return Some((here, self.target_of(o, Some(name), name), judged));
            }
        }
        if let Some(d) = self.ty.dc.table.get(name).cloned().filter(|d| d.kind != "unknown") {
            let target = self.target_of(&d, None, name);
            return Some(if type_kind(&d.kind) { (Here::Type(d), target, true) } else { (Here::Other, target, false) });
        }
        let prefix = format!("{name}.");
        if self.ty.dc.table.decls.keys().any(|k| k.starts_with(&prefix)) {
            return Some((Here::Alias(name.into()), Target::Library(name.into()), false));
        }
        // a name the module does not import, that one other module of the package declares at its top level, or the
        // standard library does: a comment may name what the code here does not use (X-1411, for review)
        let mut owners = self.index.declared.iter().filter(|(m, names)| m.as_str() != self.module && names.contains(name));
        if let (Some((m, _)), None) = (owners.next(), owners.next()) {
            return Some((Here::Package(m.clone(), name.into()), self.index.declaration(m.clone(), name), true));
        }
        if let Some(m) = self.standard().get(name) {
            return Some((Here::Other, Target::Library(format!("{m}.{name}")), false));
        }
        None
    }

    fn standard(&self) -> &BTreeMap<String, String> {
        self.standard.get_or_init(|| {
            let mut out = BTreeMap::new();
            for (path, m) in self.ty.dc.library().modules.iter().filter(|(p, _)| p.starts_with("fortis.")) {
                for d in fortis_syntax::view::declarations(m.tree()) {
                    if let Some(n) = d.name {
                        out.entry(n).or_insert_with(|| path.clone());
                    }
                }
            }
            out
        })
    }

    /// The members step: `name` in what `here` stands for.
    fn member(&self, here: &Here<'a>, name: &str, written: &str) -> Result<(Here<'a>, Target), Option<(String, Vec<String>)>> {
        let d = match here {
            Here::Type(d) | Here::Value(Some(d)) => d.clone(),
            Here::Alias(a) => {
                return match self.ty.dc.table.get(&format!("{a}.{name}")).cloned() {
                    Some(d) => {
                        let target = self.target_of(&d, None, written);
                        Ok((if type_kind(&d.kind) { Here::Type(d) } else { Here::Other }, target))
                    }
                    None => Err(None),
                };
            }
            Here::Value(None) => return Err(None),
            Here::Other => return Err(Some((String::new(), Vec::new()))),
            Here::Package(m, owner) => {
                let names = self.index.declared.get(m).cloned().unwrap_or_default();
                let prefix = format!("{owner}.");
                return if names.contains(&format!("{owner}.{name}")) {
                    Ok((Here::Other, self.index.declaration(m.clone(), &format!("{owner}.{name}"))))
                } else {
                    Err(Some((owner.clone(), names.iter().filter_map(|n| n.strip_prefix(&prefix)).filter(|n| !n.contains('.')).map(str::to_string).collect())))
                };
            }
        };
        let members = members_of(self.ty, &d);
        match members.iter().find(|(n, _)| n == name) {
            Some((_, t)) => {
                let next = match t { Some(t) => Here::Value(type_decl(self.ty, t)), None => Here::Other };
                Ok((next, self.target_of(&d, Some(name), written)))
            }
            None => Err(Some((d.name.clone(), members.into_iter().map(|(n, _)| n).collect()))),
        }
    }

    /// A name path resolved in `scope`.
    fn resolve(&self, scope: &Scope<'a>, names: &[String], text: &str) -> Resolved {
        let written = names.join(".");
        if let Some((id, module)) = self.index.codes.get(text.trim()) {
            return Resolved::Found(Target::Declaration { entry: self.index.entry_ids.contains(id), id: id.clone(), module: module.clone() });
        }
        if standard_codes(self.ty.dc.library()).contains(text.trim()) {
            return Resolved::Unjudged;
        }
        let Some((mut here, mut target, judged)) = self.first(scope, &names[0]).or_else(|| self.written_out(names)) else {
            return Resolved::Nothing;
        };
        if matches!(target, Target::Library(_)) && names.len() > 1 && matches!(here, Here::Other) {
            return Resolved::Found(Target::Library(written));
        }
        for (k, name) in names.iter().enumerate().skip(1) {
            match self.member(&here, name, &written) {
                Ok((h, t)) => {
                    here = h;
                    target = t;
                }
                Err(Some((through, members))) if judged && !through.is_empty() => {
                    return Resolved::NoMember { through, members, prefix: names[..k].to_vec() };
                }
                Err(Some((_, _))) if judged => {
                    return Resolved::NoMember { through: names[k - 1].clone(), members: Vec::new(), prefix: names[..k].to_vec() };
                }
                Err(_) => return Resolved::Unjudged,
            }
        }
        Resolved::Found(target)
    }

    /// A path whose first names are a module written out: a module of the package (`shop.orders.total`), or of the
    /// standard library or a dependency (`fortis.collections.sorted`), shown as written.
    fn written_out(&self, names: &[String]) -> Option<(Here<'a>, Target, bool)> {
        let lib = self.ty.dc.library();
        for k in (1..=names.len()).rev() {
            let path = names[..k].join(".");
            if !lib.modules.contains_key(&path) {
                continue;
            }
            if let Some(m) = self.index.module_of(&path) {
                let rest = &names[k..];
                if rest.is_empty() {
                    return Some((Here::Other, Target::Module(m), false));
                }
                let id = rest.join(".");
                if self.index.declared.get(&m).is_some_and(|d| d.contains(&id)) {
                    return Some((Here::Other, self.index.declaration(m, &id), false));
                }
                return None;
            }
            return Some((Here::Other, Target::Library(names.join(".")), false));
        }
        None
    }
}

fn record(code: &str, message: String, file: &str, line: usize, column: usize, reference: &str, subject: &str, candidates: Vec<String>) -> Record {
    let fields = Json::obj([("candidates", Json::strs(candidates)), ("reference", Json::str(reference)), ("subject", Json::str(subject))]);
    let mut r = Record::new(code, message, RULE, file, line, column, fields);
    r.severity = "warning";
    r
}

fn listed(names: &[String]) -> String {
    let q: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match q.len() {
        0 => String::new(),
        1 => q[0].clone(),
        n => format!("{} and {}", q[..n - 1].join(", "), q[n - 1]),
    }
}

/// The references, claims and fenced blocks of one documentation text, resolved in `scope`, and their records.
/// `subject` names the declaration (or module) whose text it is; `function` is the entry when it is a function or
/// method, whose failures a claim is judged against.
fn read_text<'r, 'a>(r: &Resolver<'r, 'a>, scope: &Scope<'a>, doc: &mut DocText, subject: &str, function: Option<&Entry>, card: Option<&Card>, file: &str, options: Options, out: &mut Vec<Record>) {
    let claimed: BTreeSet<usize> = if function.is_some() { doc::claims(&doc.md.spans).into_iter().collect() } else { BTreeSet::new() };
    let fails = card.and_then(|c| c.fails.clone());
    for span in doc.md.spans.clone() {
        // a span equal to an error's code names the error, whatever it looks like (`checkout.empty-cart`)
        let names = match doc::name_path(&span.text) {
            Some(n) => n,
            None if r.index.codes.contains_key(span.text.trim()) => vec![span.text.trim().to_string()],
            None => continue,
        };
        let (line, column) = doc.run.place(span.line, span.column);
        let claim = claimed.contains(&span.index);
        let one_line = span.single_line;
        let end = column + span.text.chars().count();
        let resolved = r.resolve(scope, &names, &span.text);
        let mut reference = Reference { span: span.index, text: span.text.clone(), name: names.join("."), line, column, claim, target: None };
        let mut reported = false;
        match resolved {
            Resolved::Found(t) => reference.target = Some(t),
            Resolved::Nothing => {
                let first = &names[0];
                let upper = first.starts_with(|c: char| c.is_ascii_uppercase());
                if upper {
                    let near = close(first, &r.names_in(scope));
                    let (candidates, tail) = if claim {
                        let ids = fails.as_ref().map(|f| f.identities.clone()).unwrap_or_default();
                        let tail = if ids.is_empty() { String::new() } else { format!("; it fails {}", listed(&ids)) };
                        (ids, tail)
                    } else if !near.is_empty() {
                        (near.clone(), format!("; did you mean {}?", listed(&near)))
                    } else {
                        (scope.params.iter().map(|(n, _)| n.clone()).take(8).collect(), String::new())
                    };
                    let mut rec = record("E-DOC-001", format!("`{}` in the documentation of `{subject}` names nothing{tail}", span.text.trim()), file, line, column, span.text.trim(), subject, candidates);
                    if !claim && near.len() == 1 && names.len() == 1 && one_line {
                        rec.correction = Some(fortis_types::decls::correction("rename the reference", vec![fortis_types::decls::edit(file, line, column, end, &near[0])]));
                    }
                    out.push(rec);
                    reported = true;
                } else if options.strict && names.len() == 1 && function.is_some() && first.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') {
                    let params: Vec<String> = scope.params.iter().map(|(n, _)| n.clone()).collect();
                    let tail = if params.is_empty() { "; it has no parameters".to_string() } else { format!("; its parameters are {}", listed(&params)) };
                    let near = close(first, &params);
                    let mut rec = record("E-DOC-004", format!("`{first}` in the documentation of `{subject}` names nothing in its scope{tail}"), file, line, column, first, subject, params);
                    if near.len() == 1 && one_line {
                        rec.correction = Some(fortis_types::decls::correction("rename the reference", vec![fortis_types::decls::edit(file, line, column, end, &near[0])]));
                    }
                    out.push(rec);
                    reported = true;
                }
            }
            Resolved::NoMember { through, members, prefix } => {
                let last = &names[prefix.len()];
                let near = close(last, &members);
                let (candidates, tail) = if !near.is_empty() {
                    (near.clone(), format!("; did you mean {}?", listed(&near.iter().map(|n| format!("{}.{n}", prefix.join("."))).collect::<Vec<_>>())))
                } else if members.is_empty() {
                    (Vec::new(), String::new())
                } else {
                    let shown: Vec<String> = members.iter().take(8).cloned().collect();
                    let more = if members.len() > 8 { ", among others" } else { "" };
                    (shown.clone(), format!("; its members are {}{more}", listed(&shown)))
                };
                let what = if members.is_empty() && through == prefix[prefix.len() - 1] { format!("names nothing after `{}`", prefix.join(".")) } else { format!("names no member of `{through}`") };
                let mut rec = record("E-DOC-001", format!("`{}` in the documentation of `{subject}` {what}{tail}", span.text.trim()), file, line, column, span.text.trim(), subject, candidates);
                if near.len() == 1 && one_line && !span.text.contains('(') {
                    let fixed = format!("{}.{}", prefix.join("."), near[0]);
                    let mut whole = fixed;
                    for n in &names[prefix.len() + 1..] { whole.push('.'); whole.push_str(n); }
                    rec.correction = Some(fortis_types::decls::correction("rename the reference", vec![fortis_types::decls::edit(file, line, column, end, &whole)]));
                }
                out.push(rec);
                reported = true;
            }
            Resolved::Unjudged => {}
        }
        if claim && !reported {
            if let (Some(f), Some(e)) = (&fails, function) {
                let error = match &reference.target {
                    Some(Target::Declaration { id, .. }) if r.index.codes.values().any(|(i, _)| i == id) => Some(id.rsplit('.').next().unwrap_or(id).to_string()),
                    _ => None,
                };
                let named = |n: &str| f.identities.iter().any(|i| i == n || i.split('@').next() == Some(n));
                let wrong = if !f.can_fail {
                    Some(format!("`{}` cannot fail, but its documentation says it fails `{}`", e.id, span.text.trim()))
                } else if let Some(n) = error.filter(|n| !f.open && !named(n)) {
                    let set = if f.identities.is_empty() { "lets no failure escape".to_string() } else { format!("fails only {}", listed(&f.identities)) };
                    Some(format!("`{}` {set}, but its documentation says it fails `{n}`", e.id))
                } else {
                    None
                };
                if let Some(m) = wrong {
                    out.push(record("E-DOC-002", m, file, line, column, span.text.trim(), subject, f.identities.clone()));
                }
            }
        }
        doc.references.push(reference);
    }
    for fence in doc.md.fences.iter().filter(|f| f.tag == "fortis") {
        if crate::parse(&fence.body).is_some() {
            continue;
        }
        let why = match fortis_syntax::parse_written(&fence.body) {
            Err(fortis_syntax::SyntaxError::Parse(e)) => format!("line {}, column {}", e.line, e.col),
            Err(e) => e.to_string(),
            Ok(_) => "as a module or as statements".into(),
        };
        // placed at the opening line's first backtick; the correction retags it
        let lead = doc.run.text.split('\n').nth(fence.line).map_or(0, |l| l.chars().take_while(|c| c.is_whitespace()).count());
        let (line, column) = doc.run.place(fence.line, lead);
        let (_, tag_col) = doc.run.place(fence.line, fence.tag_column);
        let first_line = doc.run.text.split('\n').nth(fence.line).unwrap_or("").trim().to_string();
        let mut rec = record("E-DOC-003", format!("the `fortis` block in the documentation of `{subject}` does not parse ({why}); tag it `text`, or write the example as an `examples` test"), file, line, column, &first_line, subject, Vec::new());
        rec.correction = Some(fortis_types::decls::correction("tag the block `text`", vec![fortis_types::decls::edit(file, line, tag_col, tag_col + 6, "text")]));
        out.push(rec);
    }
}

/// Every entry of one module resolved and carded with the module's typer: `entries` are the module's text-level
/// entries (their `doc` read), `module_doc` its own run. Returns the records.
#[allow(clippy::too_many_arguments)]
pub fn resolve(ty: &Typer<'_>, items: &[fortis_types::diff::Item], module: &str, file: &str, index: &Index, entries: &mut [Entry], module_doc: Option<&mut DocText>, options: Options) -> Vec<Record> {
    let sets = card::failure_sets(ty);
    let cards: BTreeMap<String, Card> = items.iter().filter_map(|i| card::card(ty, i, module, &sets)).map(|c| (c.declaration.clone(), c)).collect();
    let r = Resolver { ty, index, module, standard: std::cell::OnceCell::new() };
    let mut out = Vec::new();
    if let Some(doc) = module_doc {
        let scope = Scope { params: Vec::new(), receiver: false, type_params: Vec::new(), owner: None };
        read_text(&r, &scope, doc, module, None, None, file, options, &mut out);
    }
    for e in entries.iter_mut() {
        let mut c = cards.get(&e.id).cloned();
        if let Some(c) = c.as_mut() {
            // the head as written, which the diff compares in a form of its own
            c.head = e.head.clone();
            c.examples = e.examples.iter().map(|x| x.title.clone()).collect();
            c.implements = e.implements();
            if let (Some(cost), Some(doc)) = (c.cost.as_mut(), e.doc.as_ref()) {
                cost.stated = doc.stated.clone();
            }
        }
        if let Some(mut doc) = e.doc.take() {
            let scope = r.scope(e);
            let function = e.function().then_some(&*e);
            read_text(&r, &scope, &mut doc, &e.id, function, c.as_ref(), file, options, &mut out);
            e.doc = Some(doc);
        }
        e.card = c;
    }
    out
}

/// Read the runs of a module's entries and its own run (`doc` objects without references yet).
pub fn read_runs(text: &str, entries: &mut [Entry]) -> Option<DocText> {
    let raw: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    for e in entries.iter_mut() {
        e.doc = doc::run_at(&raw, e.start_line, e.head_line).filter(|r| !r.lines.is_empty() || !r.links.is_empty()).map(DocText::of);
    }
    doc::module_run(&raw).map(DocText::of)
}

// ---------------------------------------------------------------------------------------------------------------
// Building a package's model

/// The model of the package at `dir`, shown as `shown` (the command's argument), from one check. Err holds the
/// records of a package that does not check.
pub fn package(dir: &Path, shown: &str, options: Options) -> Result<Model, Vec<Record>> {
    package_with(dir, shown, options, None)
}

/// `package`, with an editor's text in place of one module's file (the language server's hover).
pub fn package_with(dir: &Path, shown: &str, options: Options, overlay: Option<(&Path, &str)>) -> Result<Model, Vec<Record>> {
    let search = &fortis_names::project::search_dir(&dir);
    let ps = fortis_names::resolve::PackageSet::load(dir, search)
        .map_err(|e| vec![fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&dir.join("project.yaml")))])?;
    let root = ps.root();
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let base = canonical(dir);
    let show = |file: &Path| fortis_diag::paths::shown(Path::new(shown).join(file.strip_prefix(&base).unwrap_or(file)));
    let library = !root.exports.is_empty();
    let exports: BTreeSet<String> = root.exports.iter().cloned().collect();
    let layers = fortis_types::diff::layers(&ps);
    let mut index = Index { root: root.name.clone(), ..Default::default() };
    let mut modules: Vec<ModuleDoc> = Vec::new();
    for (path, m) in &root.modules {
        if root.is_test_path(path) {
            continue;
        }
        index.modules.insert(path.clone());
        let text = match overlay {
            Some((file, text)) if canonical(file) == canonical(&m.file) => text.to_string(),
            _ => std::fs::read_to_string(&m.file).unwrap_or_default(),
        };
        let documented = !library || exports.contains(path) || options.private;
        let mut es = crate::parse(&text).map(|src| entries(&text, &src, path)).unwrap_or_default();
        let own = read_runs(&text, &mut es);
        declared(&mut index, path, &es);
        public(&mut es, documented && (!library || exports.contains(path)), false, options);
        modules.push(ModuleDoc {
            module: path.clone(), qualified: format!("{}.{path}", root.name), file: show(&canonical(&m.file)), exported: exports.contains(path),
            layer: layers.as_ref().and_then(|l| l.get(&format!("{}.{path}", root.name)).cloned()), documented, doc: own, entries: es,
        });
    }
    index.entry_ids = modules.iter().filter(|m| m.documented).flat_map(|m| m.entries.iter().map(|e| e.id.clone())).collect();
    let readme = dir.join("README.md");
    let model = Model {
        name: root.name.clone(), version: Some(root.version.clone()).filter(|v| !v.is_empty()), edition: (root.edition > 0).then_some(root.edition),
        form: if library { "library" } else { "application" }, path: shown.to_string(),
        readme: readme.is_file().then(|| fortis_diag::paths::shown(Path::new(shown).join("README.md"))), options, modules, records: Vec::new(),
    };
    let mut model = model;
    let by_path: BTreeMap<String, usize> = model.modules.iter().enumerate().map(|(i, m)| (m.module.clone(), i)).collect();
    let mut taken: BTreeMap<String, (Vec<Entry>, Option<DocText>)> = model.modules.iter_mut().map(|m| (m.module.clone(), (std::mem::take(&mut m.entries), m.doc.take()))).collect();
    let checked = card::package_modules(dir, &show, overlay, |ty, _, facts| {
        let (mut es, mut own) = taken.remove(facts.module).unwrap_or_default();
        let records = resolve(ty, &facts.items, facts.module, facts.file, &index, &mut es, own.as_mut(), options);
        (es, own, records)
    })?;
    for (path, (es, own, records)) in checked.modules {
        if let Some(&i) = by_path.get(&path) {
            model.modules[i].entries = es;
            model.modules[i].doc = own;
        }
        model.records.extend(records);
    }
    finish(&mut model);
    Ok(model)
}

/// The model of one file in no package, documented as a one-module package named by the file; `unit` checks it as
/// `fortisc check` would.
pub fn file(path: &Path, shown: &str, text: &str, unit: fortis_types::check::Unit, options: Options) -> Result<Model, Vec<Record>> {
    let module = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    // a file that does not parse does not check: the caller prints `check`'s records
    let parsed = fortis_syntax::parse_module(text).map_err(|_| Vec::new())?;
    let mut es = crate::parse(text).map(|src| entries(text, &src, &module)).unwrap_or_default();
    let mut own = read_runs(text, &mut es);
    let mut index = Index { root: module.clone(), ..Default::default() };
    index.modules.insert(module.clone());
    declared(&mut index, &module, &es);
    // a file in no package has no API to keep: every declaration is documented
    public(&mut es, true, true, options);
    index.entry_ids = es.iter().map(|e| e.id.clone()).collect();
    let mut m = ModuleDoc { module: module.clone(), qualified: module.clone(), file: shown.to_string(), exported: false, layer: None, documented: true, doc: None, entries: Vec::new() };
    let records = card::file_module(&parsed, text, unit, &module, shown, |ty, _, facts| {
        let mut index = index;
        index.single = Some((ty.module.clone(), module.clone()));
        resolve(ty, &facts.items, &module, shown, &index, &mut es, own.as_mut(), options)
    })?;
    m.entries = es;
    m.doc = own;
    let mut model = Model { name: module, version: None, edition: None, form: "file", path: shown.to_string(), readme: None, options, modules: vec![m], records };
    finish(&mut model);
    Ok(model)
}

/// Which entries are the documented API (`public`), and which this run keeps: generated members for the toolchain's
/// own use (named `fortis…`) never. `everything` documents every declaration (a file in no package).
fn public(es: &mut Vec<Entry>, api: bool, everything: bool, options: Options) {
    let exported_types: BTreeSet<String> = es.iter().filter(|e| e.member_of.is_none() && e.exported).map(|e| e.name.clone()).collect();
    for e in es.iter_mut() {
        e.public = everything || (api && e.exported && e.member_of.as_ref().is_none_or(|o| exported_types.contains(o)));
    }
    es.retain(|e| !e.name.starts_with("fortis") && !e.name.starts_with("Fortis") && (e.public || options.private));
}

/// Every declaration of a module (kept as an entry or not) in the index, and each error's code.
fn declared(index: &mut Index, module: &str, es: &[Entry]) {
    for e in es {
        let rest = e.id.strip_prefix(&format!("{module}.")).unwrap_or(&e.id).to_string();
        index.declared.entry(module.to_string()).or_default().insert(rest);
        if let Some(code) = &e.code {
            index.codes.insert(code.clone(), (e.id.clone(), module.to_string()));
        }
    }
}

fn finish(model: &mut Model) {
    model.modules.retain(|m| m.documented);
    model.records.sort_by(|a, b| (&a.file, a.line, a.column, &a.code).cmp(&(&b.file, b.line, b.column, &b.code)));
    model.records.dedup_by(|a, b| a.to_json_line() == b.to_json_line());
}

// ---------------------------------------------------------------------------------------------------------------
// The records

fn target_json(t: &Target) -> Json {
    let s = |x: &str| Json::str(x);
    match t {
        Target::Declaration { id, module, entry } => Json::obj([("kind", s("declaration")), ("declaration", s(id)), ("entry", Json::Bool(*entry)), ("module", s(module))]),
        Target::Parameter(n) => Json::obj([("kind", s("parameter")), ("name", s(n))]),
        Target::TypeParameter(n) => Json::obj([("kind", s("type-parameter")), ("name", s(n))]),
        Target::SelfValue => Json::obj([("kind", s("self")), ("name", s("self"))]),
        Target::Module(m) => Json::obj([("kind", s("module")), ("module", s(m))]),
        Target::Library(n) => Json::obj([("kind", s("library")), ("name", s(n))]),
    }
}

fn doc_json(d: &DocText) -> Json {
    let refs = d.references.iter().map(|r| Json::obj([
        ("text", Json::str(&r.text)), ("span", Json::Int(r.span as i64)), ("line", Json::Int(r.line as i64)), ("column", Json::Int(r.column as i64)),
        ("name", Json::str(&r.name)), ("claim", Json::Bool(r.claim)), ("target", r.target.as_ref().map_or(Json::Null, target_json)),
    ]));
    Json::obj([
        ("text", Json::str(&d.run.text)), ("lines", Json::Arr(d.run.lines.iter().map(|l| Json::Int(*l as i64)).collect())),
        ("summary", Json::str(&d.summary)), ("references", Json::Arr(refs.collect())), ("stated", d.stated.as_deref().map_or(Json::Null, Json::str)),
    ])
}

impl Model {
    /// The model's JSON lines, as `fortisc doc --model` prints them: the package, each module and its entries, then
    /// the `E-DOC` records.
    pub fn lines(&self) -> Vec<String> {
        let s = |x: &str| Json::str(x);
        let mut out = Vec::new();
        out.push(Json::obj([
            ("kind", s("doc-package")), ("name", s(&self.name)), ("version", self.version.as_deref().map_or(Json::Null, s)),
            ("edition", self.edition.map_or(Json::Null, |e| Json::Int(e as i64))), ("form", s(self.form)), ("path", s(&self.path)),
            ("readme", self.readme.as_deref().map_or(Json::Null, s)), ("modules", Json::strs(self.modules.iter().map(|m| m.module.clone()))),
            ("private", Json::Bool(self.options.private)), ("lint_level", s(if self.options.strict { "strict" } else { "baseline" })),
        ]).to_record_line());
        for m in &self.modules {
            out.push(Json::obj([
                ("kind", s("doc-module")), ("module", s(&m.module)), ("qualified", s(&m.qualified)), ("file", s(&m.file)),
                ("exported", Json::Bool(m.exported)), ("layer", m.layer.as_deref().map_or(Json::Null, s)), ("doc", m.doc.as_ref().map_or(Json::Null, doc_json)),
            ]).to_record_line());
            for e in &m.entries {
                let examples = e.examples.iter().map(|x| Json::obj([("title", s(&x.title)), ("line", Json::Int(x.line as i64)), ("end_line", Json::Int(x.end_line as i64)), ("text", s(&x.text))]));
                out.push(Json::obj([
                    ("kind", s("doc-entry")), ("declaration", s(&e.id)), ("module", s(&e.module)), ("name", s(&e.name)),
                    ("member_of", e.member_of.as_deref().map_or(Json::Null, s)), ("declaration_kind", s(e.kind)), ("file", s(&m.file)),
                    ("line", Json::Int(e.line as i64)), ("column", Json::Int(e.column as i64)), ("start_line", Json::Int(e.start_line as i64)),
                    ("end_line", Json::Int(e.end_line as i64)), ("exported", Json::Bool(e.exported)), ("public", Json::Bool(e.public)),
                    ("generated", Json::Bool(false)), ("head", s(&e.head)), ("aspects", Json::strs(e.aspects.clone())),
                    ("doc", e.doc.as_ref().map_or(Json::Null, doc_json)), ("examples", Json::Arr(examples.collect())),
                    ("implements", Json::strs(e.implements())), ("card", e.card.as_ref().map_or(Json::Null, |c| c.json(false, false))),
                ]).to_record_line());
            }
        }
        out.extend(self.records.iter().map(Record::to_json_line));
        out
    }

    /// The cards a name selects, as `fortis view --symbol` selects declarations: the declaration's own name, `Type.member`,
    /// or the whole name the diff gives it.
    pub fn cards(&self, name: &str) -> Vec<&Card> {
        let mut out = Vec::new();
        for m in &self.modules {
            for e in &m.entries {
                let qualified = match &e.member_of { Some(o) => format!("{o}.{}", e.name), None => e.name.clone() };
                if (name == e.name || name == qualified || name == e.id) && e.card.is_some() {
                    out.extend(e.card.as_ref());
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Hover

/// The entry the name at `line` and `column` of a module's text names, for the language server's hover (LR 11.3; the
/// integrator's reading 15, for review): a declaration's own name, a type name, a name in call position (`name(`), or
/// a qualified path the module writes (`Type.member`, `alias.name`, `self.member`), each resolved by its names in the
/// module and the package. None over a bare lower-case name that is not called, which may be a local binding, and over
/// a member of any other value (`order.total()`): the hover works on names, not on the types of expressions.
pub fn hover<'m>(model: &'m Model, module: &str, text: &str, line: usize, column: usize) -> Option<&'m Entry> {
    let all = fortis_syntax::lexer::lex(text).ok()?;
    let toks: Vec<&Token> = all.iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline | Kind::Eof)).collect();
    // a name, or a keyword a member may be named (LR 3.4: `func from(...)`)
    let name_like = |t: &Token| t.text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && t.text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let at = toks.iter().position(|t| t.line == line && t.col <= column && column < t.col + t.text.chars().count() && name_like(t))?;
    let here = model.modules.iter().find(|m| m.module == module)?;
    let t = toks[at];
    if let Some(e) = here.entries.iter().find(|e| e.line == t.line && e.column == t.col) {
        return Some(e);
    }
    let mut first = at;
    while first >= 2 && toks[first - 1].text == "." && name_like(toks[first - 2]) {
        first -= 2;
    }
    let names: Vec<&str> = (first..=at).step_by(2).map(|i| toks[i].text.as_str()).collect();
    let called = toks.get(at + 1).is_some_and(|n| n.text == "(");
    let upper = |n: &str| n.starts_with(|c: char| c.is_ascii_uppercase());
    let everywhere = || std::iter::once(here).chain(model.modules.iter().filter(move |m| m.module != module)).flat_map(|m| m.entries.iter());
    let top = |name: &str, functions: bool| everywhere().find(|e| e.member_of.is_none() && e.name == name && (!functions || e.kind == "func"));
    let member = |owner: &str, name: &str, within: Option<&'m ModuleDoc>| {
        let pool: Vec<&'m Entry> = match within { Some(m) => m.entries.iter().collect(), None => everywhere().collect() };
        pool.into_iter().find(|e| e.member_of.as_deref() == Some(owner) && e.name == name)
    };
    match names.as_slice() {
        [name] if upper(name) => top(name, false),
        [name] if called => top(name, true),
        [_] => None,
        [owner, name] if upper(owner) => member(owner, name, None),
        ["self", name] => {
            let owner = here.entries.iter().filter(|e| e.member_of.is_none() && e.type_like() && e.start_line <= line && line <= e.end_line).last()?;
            member(&owner.name, name, Some(here))
        }
        [alias, rest @ ..] => {
            let target = import_alias(&toks, alias)?;
            let path = target.strip_prefix(&format!("{}.", model.name)).unwrap_or(&target);
            let m = model.modules.iter().find(|m| m.module == path)?;
            match rest {
                [name] => m.entries.iter().find(|e| e.member_of.is_none() && e.name == *name),
                [owner, name] => member(owner, name, Some(m)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The module a whole-module import binds to `alias` (`import shop.orders` binds `orders`; `import shop.orders as o`
/// binds `o`), by its path.
fn import_alias(toks: &[&Token], alias: &str) -> Option<String> {
    for (i, t) in toks.iter().enumerate() {
        if t.text != "import" || t.kind != Kind::Kw {
            continue;
        }
        let mut path = Vec::new();
        let mut j = i + 1;
        while let Some(n) = toks.get(j) {
            if n.line != t.line || n.text == "{" {
                break;
            }
            if n.text == "as" {
                if toks.get(j + 1).is_some_and(|a| a.text == alias) {
                    return Some(path.join("."));
                }
                path.clear();
                break;
            }
            if n.text != "." {
                path.push(n.text.clone());
            }
            j += 1;
        }
        if toks.get(j).is_some_and(|n| n.text == "{") {
            continue;
        }
        if path.last().is_some_and(|l| l == alias) {
            return Some(path.join("."));
        }
    }
    None
}

/// The hover's Markdown for an entry: its head in a `fortis` block, its card's rows, then its documentation's first
/// paragraph.
pub fn hover_markdown(e: &Entry) -> String {
    let mut out = format!("```fortis\n{}\n```\n", e.head);
    if let Some(c) = &e.card {
        out.push('\n');
        out.push_str(&c.markdown());
    }
    if let Some(d) = &e.doc {
        let para: Vec<&str> = d.run.text.split('\n').take_while(|l| !l.trim().is_empty() && !l.trim_start().starts_with("```")).collect();
        if !para.is_empty() {
            out.push('\n');
            out.push_str(&para.join("\n"));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walked(src: &str) -> Vec<(String, &'static str, usize, usize, bool)> {
        let s = crate::parse(src).unwrap();
        entries(src, &s, "m").into_iter().map(|e| (e.id, e.kind, e.start_line, e.head_line, e.exported)).collect()
    }

    #[test]
    fn the_walk_gives_members_variants_and_payload_fields() {
        let src = "@mark\nexport class Box {\n  // its size\n  export size: Int\n  func n(self) Int => 1\n}\n\nexport enum Shape {\n  // round\n  Round\n  Square\n}\n\nexport error Bad {\n  code: \"m.bad\"\n  payload { at: Int }\n}\n";
        let got = walked(src);
        assert_eq!(got, vec![
            ("m.Box".into(), "class", 1, 2, true),
            ("m.Box.size".into(), "field", 4, 4, true),
            ("m.Box.n".into(), "method", 5, 5, false),
            ("m.Shape".into(), "enum", 8, 8, true),
            ("m.Shape.Round".into(), "variant", 10, 10, true),
            ("m.Shape.Square".into(), "variant", 11, 11, true),
            ("m.Bad".into(), "error", 14, 14, true),
            ("m.Bad.at".into(), "field", 16, 16, true),
        ]);
        let s = crate::parse(src).unwrap();
        let mut es = entries(src, &s, "m");
        read_runs(src, &mut es);
        assert_eq!(es[1].doc.as_ref().map(|d| d.run.text.as_str()), Some("its size"));
        assert_eq!(es[4].doc.as_ref().map(|d| d.run.text.as_str()), Some("round"));
        assert_eq!(es.iter().find(|e| e.kind == "error").and_then(|e| e.code.clone()), Some("m.bad".into()));
    }
}

