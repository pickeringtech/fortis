//! The typed IR builder: lowers a module the checker accepted, using the checker's own tables (declarations, the
//! type of every expression node of its final pass, closure environments, effect summaries), into `crate::model`.
//!
//! The builder walks the syntax tree in the definitional interpreter's evaluation order (interpreter/eval.py) and
//! makes every implicit step explicit: name resolution, method dispatch, call modes, argument binding with
//! defaults, optional coercions, closure environments and outcome handling. It never re-decides a static
//! question: anything it cannot resolve from the checker's tables is an error naming the construct.

mod aspect;
mod coerce;
mod expr;
pub use expr::{may_own_opaque, never_bottom, optional_depth, success_layers};
mod fb;
pub mod http;
mod pat;
mod stmt;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{declarations, N};
use fortis_types::decls::{named_of_decl, DeclRef, Sig};
use fortis_types::effects::Summary;
use fortis_types::typer::Typer;
use fortis_types::types::*;

use crate::model::*;
pub use fb::Fb;

/// Which core-library members have Fortis bodies (library/fortis/*.ft, DEL-26..28); the rest are intrinsics.
#[derive(Clone, Debug, Default)]
pub struct LibIndex {
    /// labels with a body, each with its module: ("method List.map", "fortis.prelude")
    pub bodies: HashMap<String, String>,
    pub core_types: std::collections::BTreeSet<String>,
    /// how this program's colliding modules and types are named (X-136); empty for most programs
    pub qualify: crate::names::Qualify,
}

pub const LIBRARY_MODULES: &[&str] = &["prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex"];

/// A module of a kit package (fortis.data, fortis.http, ...) rather than the core library.
pub fn is_kit_module(m: &str) -> bool {
    m.starts_with("fortis.") && !LIBRARY_MODULES.iter().any(|x| m == format!("fortis.{x}"))
}

impl LibIndex {
    pub fn load(root: &Path) -> LibIndex {
        let mut bodies = HashMap::new();
        let mut core_types = std::collections::BTreeSet::new();
        for m in LIBRARY_MODULES {
            let path = root.join("library").join("fortis").join(format!("{m}.ft"));
            let src = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let parsed = match fortis_syntax::parse_module(&src) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let root_n = N::new(&parsed.root, &parsed.toks);
            let module = format!("fortis.{m}");
            for d in declarations(root_n) {
                let name = d.name.clone().unwrap_or_default();
                if matches!(d.kind, "class" | "enum" | "error" | "interface" | "mixin" | "observation" | "type") { core_types.insert(name.clone()); }
                match d.kind {
                    "func" => {
                        if d.node.find("funcBody").is_some() {
                            bodies.insert(format!("function {name}"), module.clone());
                        }
                    }
                    "class" | "enum" => {
                        for mem in d.node.kids().into_iter().filter_map(|c| c.node()) {
                            if mem.name() != "classMember" && mem.name() != "enumMember" {
                                continue;
                            }
                            if let (Some(h), Some(_)) = (mem.find("methodHead"), mem.find("funcBody")) {
                                let mn = h.find("memberName").map(|x| x.tokens()[0].text.clone()).unwrap_or_default();
                                bodies.insert(format!("method {name}.{mn}"), module.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        LibIndex { bodies, core_types, qualify: Default::default() }
    }
}

/// A builder error: the construct the typed IR does not (yet) represent, with its line.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildError {
    pub line: u32,
    pub message: String,
}

pub type BResult<T> = Result<T, BuildError>;

pub fn err<T>(line: u32, message: impl Into<String>) -> BResult<T> {
    Err(BuildError { line, message: message.into() })
}

pub struct Builder<'t, 'a> {
    pub ty: &'t mut Typer<'a>,
    pub types: HashMap<usize, Type>,
    pub module: String,
    /// the module's name in the IR: `module`, or `module@version` when its package is linked at two versions
    pub ir_module: String,
    source_modules: std::collections::HashMap<usize, std::sync::Arc<str>>,
    pub lib: &'t LibIndex,
    pub prog: Program,
    /// the function builders being filled: the last is current; a lambda pushes one
    pub fbs: Vec<Fb>,
    /// module-level names: constants, by name, to their qualified name
    pub consts: HashSet<String>,
    pub errors: Vec<BuildError>,
    /// the value under construction is moved into its consumer, so it is not itself a statement temporary (7.9)
    pub consuming: bool,
    /// The applying method distinguishes generated functions when a mixin's syntax is built more than once.
    pub mixin_scope: Option<String>,
    /// the classes and newtypes whose derived defaults are being built, as ((module, name), name): one met again is a
    /// cycle, which the checkers reject (E-TYP-090; D-335, D-336), so the build stops with an error, not a stack overflow
    pub defaulting: Vec<((String, String), String)>,
    /// the declarations other modules see, by module key: a default written in another module is built in its scope
    /// (D-859), by module and package: two versions of a package have modules of one name
    homes: HashMap<(String, String), fortis_types::decls::DeclChecker<'a>>,
    /// a declaration's constant expression is being built: a name in it is never a local (`default_value`)
    pub no_locals: bool,
    /// Compiler-private kit constructors reached only from checked HTML elaboration/category widening.
    html_constructors: std::cell::RefCell<BTreeMap<String, Type>>,
    /// the generated constructors of `sqlite` blocks' values: name -> (class, fields (name, type, boxed as), type)
    data_constructors: std::cell::RefCell<BTreeMap<String, (String, Vec<(String, Type, Option<(Type, String, bool)>)>, Type)>>,
}

pub fn line_of(n: N) -> u32 {
    n.tokens().first().map_or(0, |t| t.line as u32)
}

pub fn tok_line(t: &Token) -> u32 {
    t.line as u32
}

impl<'t, 'a> Builder<'t, 'a> {
    pub fn new(ty: &'t mut Typer<'a>, module: &str, lib: &'t LibIndex) -> Builder<'t, 'a> {
        let types = ty.node_types.take().unwrap_or_default();
        let ir_module = lib.qualify.module(module, &ty.dc.package);
        let source_modules = ty.dc.sess.libs.libs.iter().flat_map(|l| l.modules.iter()).map(|(key,m)| {
            (m.parsed.toks.as_ptr() as usize, std::sync::Arc::from(lib.qualify.module(key, &m.package)))
        }).collect();
        Builder { source_modules, ty, types, module: module.to_string(), ir_module, lib, prog: Program::default(), fbs: vec![], consts: HashSet::new(), errors: vec![], consuming: false, mixin_scope: None, defaulting: vec![], homes: HashMap::new(), no_locals: false, html_constructors: Default::default(), data_constructors: Default::default() }
    }

    pub fn source_point(&self, n: N<'_>) -> SourcePoint {
        let t = n.first_token().unwrap();
        SourcePoint {
            module: self.source_modules.get(&(n.toks.as_ptr() as usize)).cloned()
                .unwrap_or_else(|| std::sync::Arc::from(self.lib.qualify.module(&self.ty.dc.module_name, &self.ty.dc.package))),
            line: t.line as u32, column: t.col as u32,
        }
    }

    /// The module that wrote `n`, by its key and package, when that is another module the library holds.
    fn home_module(&self, n: N<'_>) -> Option<(String, String)> {
        let ptr = n.toks.as_ptr() as usize;
        let (key, m) = self.ty.dc.sess.libs.libs.iter().flat_map(|l| l.modules.iter()).find(|(_, m)| m.parsed.toks.as_ptr() as usize == ptr)?;
        (key != &self.ty.dc.module_name && self.ty.dc.library().modules.contains_key(key)).then(|| (key.clone(), m.package.clone()))
    }

    /// Run `f` with the declarations and the module aliases of the module that wrote `n` in scope. A parameter's default,
    /// a field's initialiser and an aspect's arguments of its own are written in the declaring module and name its
    /// declarations, wherever the call, construction or application that takes them is built (D-859, D-2359).
    pub fn in_home<T>(&mut self, n: N<'_>, f: impl FnOnce(&mut Self) -> T) -> T {
        let Some((module, package)) = self.home_module(n) else { return f(self) };
        let key = (module, package);
        let home = match self.homes.remove(&key) {
            Some(h) => h,
            None => self.ty.dc.module_context(&key.0, &key.1),
        };
        let aliases = std::mem::replace(&mut self.ty.aliases, Typer::body_aliases(&home));
        let saved = std::mem::replace(&mut self.ty.dc, home);
        let out = f(self);
        let home = std::mem::replace(&mut self.ty.dc, saved);
        self.ty.aliases = aliases;
        self.homes.insert(key, home);
        out
    }

    /// A declaration's constant expression (a constant's value, or the default of a parameter, a field or an aspect's
    /// parameter) of the declared type `want`, built as its module wrote it. It names no local: where a call takes a default,
    /// a local of the caller may have the name of the constant it reads (D-2359). The checker typed it with its own module,
    /// and again at each constant that reads it, so a bare variant (`door: Door = Closed`) may have no type here to say which
    /// enum it is: it is then typed against the declared type (9.7; D-2366).
    pub fn default_value(&mut self, ce: N<'a>, want: &Type, owned: bool) -> BResult<Expr> {
        self.in_home(ce, |b| {
            if known(want) && !b.types.get(&ce.id()).is_some_and(known) && b.names_variant(ce) {
                let kept = b.ty.dc.records.len();
                let outer = b.ty.node_types.replace(HashMap::new());
                b.ty.infer(Some(ce), &fortis_types::typer::env_new(None), Some(want));
                let found = std::mem::replace(&mut b.ty.node_types, outer).unwrap_or_default();
                b.ty.dc.records.truncate(kept);
                b.types.extend(found);
            }
            let outer = std::mem::replace(&mut b.no_locals, true);
            let v = if owned { b.expr_moved(ce) } else { b.const_expr(ce) };
            b.no_locals = outer;
            v
        })
    }

    /// Whether an upper-case name of `ce` is a variant of an enum its module sees.
    fn names_variant(&self, ce: N<'a>) -> bool {
        ce.tokens().iter().any(|t| t.kind == Kind::Upper && self.ty.dc.table.decls.values().any(|d| d.kind == "enum" && d.variants.contains(&t.text)))
    }

    /// The type the checker gave a node in its final pass.
    pub fn node_ty(&self, n: N) -> Type {
        self.types.get(&n.id()).cloned().unwrap_or_else(|| unknown("untyped"))
    }

    pub fn qualified(&self, module: &str, label: &str) -> String {
        format!("{module}::{label}")
    }

    /// Synthetic functions normally have unique source positions. Applied mixin bodies share those positions,
    /// but their captures and dispatch can differ, so each application needs its own generated function.
    pub fn synthetic_label(&self, label: String) -> String {
        match &self.mixin_scope {
            Some(scope) => format!("{label}#{scope}"),
            None => label,
        }
    }

    /// The IR name of the module a declaration belongs to (X-136).
    pub fn ir_mod(&self, d: &fortis_types::decls::Decl<'a>) -> String {
        self.lib.qualify.module(&d.module, &d.package)
    }

    /// The IR name of a type declared by the package with this identity (X-136).
    pub fn tname(&self, name: &str, package: &str) -> String {
        self.lib.qualify.type_name(name, package)
    }

    /// The IR name of the schema a head's `metrics:` entry names (`OrderPlaced`, or `events.OrderPlaced` through a
    /// module alias), as a `record` statement names it, so a schema that shares a core type's name, `Duration@main`,
    /// is counted (X-930; D-2370).
    pub fn metric_schema(&self, parts: &[String]) -> String {
        let last = parts[parts.len() - 1].clone();
        let table = &self.ty.dc.table;
        let d = table.get(&parts.join(".")).or_else(|| table.get(&last)).filter(|d| d.kind == "observation");
        d.map(|d| self.tname(&d.name, &d.type_identity())).unwrap_or(last)
    }

    /// Core enums keep their core name; a shadowing program declaration has its own qualified name.
    pub fn enum_ir_name(&self, d: &DeclRef<'a>) -> String {
        self.tname(&d.name, &d.type_identity())
    }

    /// The declaration a type renamed by `rename_shadow` names: `RoundingMode@main` is this module's `RoundingMode`
    /// when the standard library declares one too, so a variant path's value finds its methods (D-142, D-990).
    pub fn shadowed_decl(&self, t: &Type) -> Option<DeclRef<'a>> {
        let Type::Named(n) = t else { return None };
        let (bare, _) = n.name.split_once('@')?;
        let d = self.ty.dc.table.get(bare)?;
        (self.enum_ir_name(d) == n.name).then(|| d.clone())
    }

    /// The root nominal of `t` spelled as `ir_name`, when that name disambiguates a shadowed standard enum.
    /// Type arguments stay as written.
    pub fn rename_shadow(&self, t: &Type, ir_name: &str) -> Type {
        let Some((bare, _)) = ir_name.split_once('@') else { return t.clone() };
        match t {
            Type::Named(n) if n.name == bare => {
                let mut n = n.clone();
                n.name = ir_name.to_string();
                Type::Named(n)
            }
            Type::Refined { base, lo, hi, kind } if base.name == bare => {
                let mut base = base.clone();
                base.name = ir_name.to_string();
                Type::Refined { base, lo: *lo, hi: *hi, kind: kind.clone() }
            }
            other => other.clone(),
        }
    }

    /// `fn(...) T` whose result is a shadowed standard enum, with that result disambiguated.
    pub fn rename_fn_ret(&self, t: &Type, ir_name: &str) -> Type {
        match t {
            Type::Fn { deferred, failures, capture_origins, param_modes, params, ret, kind, modifiers, origin, dynamic, identity } => Type::Fn { deferred: deferred.clone(), failures: failures.clone(),
                capture_origins: capture_origins.clone(),
                param_modes: param_modes.clone(),
                params: params.clone(),
                ret: Box::new(self.rename_shadow(ret, ir_name)),
                kind: kind.clone(),
                modifiers: modifiers.clone(),
                origin: origin.clone(),
                dynamic: *dynamic,
                identity: identity.clone(),
            },
            other => other.clone(),
        }
    }

    /// The declaration a named type resolves to, by its identity: the table holds a module alias's `m.C` under that
    /// spelling, and a name alone could select an unrelated declaration of the same name.
    pub fn decl_of_named(&self, n: &NamedT) -> Option<DeclRef<'a>> {
        self.ty.dc.resolve_named(n, None)
    }

    /// The IR form of `where` bounds that name an interface: (type parameter, the interface's IR name, its arguments).
    pub fn ir_bounds(&self, wh: &[(String, NamedT)]) -> Vec<(String, String, Vec<Type>)> {
        let mut out: Vec<(String, String, Vec<Type>)> = Vec::new();
        for (tp, iface) in wh {
            if let Some(d) = self.decl_of_named(iface) {
                if d.kind == "interface" {
                    let b = (tp.clone(), self.tname(&d.name, &d.type_identity()), iface.args.clone());
                    if !out.contains(&b) {
                        out.push(b);
                    }
                }
            }
        }
        out
    }

    /// The qualified function a declaration's member resolves to, or None when it is an intrinsic.
    pub fn member_function(&self, d: &DeclRef<'a>, member: &str, sig: &Sig<'a>) -> Option<String> {
        let label = format!("method {}.{member}", d.name);
        if member.starts_with("derive:from:") {
            return Some(self.qualified(&self.ir_mod(d), &label));
        }
        if member == "from" && !d.methods.contains(member) {
            for (iface, target, module, _) in &self.ty.dc.table.implement_blocks {
                if iface.interface_key() == "From" && self.ty.dc.named_decl(&target.as_type()).map_or(false, |t| t.type_identity() == d.type_identity() && t.name == d.name) {
                    return Some(self.qualified(module, &label));
                }
            }
        }
        if d.module == self.module {
            return if sig.body.is_some() { Some(self.qualified(&self.ir_module, &label)) } else { None };
        }
        // a core-library member's body lives where the library index says; another package's where it is declared
        let lib = if d.module.starts_with("fortis.") { self.lib.bodies.get(&label).map(|m| self.qualified(m, &label)) } else { None };
        lib.or_else(|| if sig.body.is_some() { Some(self.qualified(&self.ir_mod(d), &label)) } else { None })
    }

    /// The qualified free function a declaration names, or None for an intrinsic.
    pub fn free_function(&self, d: &DeclRef<'a>) -> Option<String> {
        let label = format!("function {}", d.name.rsplit('.').next().unwrap_or(&d.name));
        if d.module == self.module {
            return d.sig.as_ref().and_then(|s| s.body).map(|_| self.qualified(&self.ir_module, &label));
        }
        let lib = if d.module.starts_with("fortis.") { self.lib.bodies.get(&label).map(|m| self.qualified(m, &label)) } else { None };
        lib.or_else(|| d.sig.as_ref().and_then(|s| s.body).map(|_| self.qualified(&self.ir_mod(d), &label)))
    }

    /// The function an extension method lowers to (9.9; X-1403): a function of its module, under a label no source can
    /// write, whose first parameter is the receiver.
    pub fn extension_label(block: usize, name: &str) -> String {
        format!("extension {block} {name}")
    }

    pub fn effects_of(&self, label: &str) -> Effects {
        // a part of a woven or coerced function (`#body`, `#coerced`) has its function's summary
        let label = label.split('#').next().unwrap_or(label);
        // an extension method's summary is published under its target's label (`method Int<0..>.times`)
        let label = match label.strip_prefix("extension ").and_then(|r| r.split_once(' ')) {
            Some((block, name)) => self.ty.dc.table.extensions.iter()
                .find(|e| e.module == self.module && e.via.is_none() && e.block.to_string() == block && e.sig.name == name)
                .map_or_else(|| label.to_string(), |e| e.label()),
            None => label.to_string(),
        };
        let label = label.as_str();
        let s: Option<&Summary> = self.ty.summaries.get(label);
        s.map(|s| Effects { effects: s.effects.clone(), footprint: s.footprint.iter().cloned().collect(), authorities: s.authorities.iter().cloned().collect() }).unwrap_or_default()
    }

    // ---- the module --------------------------------------------------------------------------------------------

    pub fn module(&mut self, root: N<'a>) {
        let decls: Vec<DeclRef<'a>> = self.ty.dc.table.decls.values().filter(|d| d.module == self.module).cloned().collect();
        for d in &decls {
            if d.kind == "const" {
                self.consts.insert(d.name.clone());
            }
        }
        for d in &decls {
            if let Err(e) = self.declaration(d) {
                self.errors.push(e);
            }
        }
        // tests and properties are declarations of the tree, not of the table
        for d in declarations(root) {
            if d.kind == "test" || d.kind == "property" {
                // a test the builder cannot lower is recorded, not fatal: the rest of the program still runs
                let depth = self.fbs.len();
                if let Err(e) = self.test_decl(d.node, d.kind, d.token) {
                    self.fbs.truncate(depth);
                    let title = d.token.map(|t| t.text.trim_matches('"').to_string()).unwrap_or_default();
                    self.prog.unbuilt_tests.push((title, format!("line {}: {}", e.line, e.message)));
                }
            }
        }
        if let Some(f) = self.prog.functions.iter().find(|f| f.label == "function main" && f.module == self.ir_module) {
            self.prog.entry = Some(f.name.clone());
        }
        // `implement` blocks of this module (9.5): methods of their target, as if it listed the interface (X-180)
        let blocks: Vec<_> = self.ty.dc.table.implement_blocks.iter().filter(|b| b.2 == self.module).cloned().collect();
        for (iface, target, _, node) in blocks {
            if let Err(e) = self.implement_block(&iface, &target, node) {
                self.errors.push(e);
            }
        }
        // the module's extension methods (9.9; X-1403): each a function of the module whose first parameter is the
        // receiver, which a call the checker resolved to it calls directly
        let extensions: Vec<_> = self.ty.dc.table.extensions.iter().filter(|e| e.module == self.module && e.via.is_none()).cloned().collect();
        for e in extensions {
            let label = Self::extension_label(e.block, &e.sig.name);
            if let Err(err) = self.function(&e.sig, &label, Some(e.target.clone()), vec![]) {
                self.errors.push(err);
            }
        }
        crate::model::fold_impls(&mut self.prog);
    }

    /// The methods of an `implement I for T` block, built as methods of `T` under the labels the checker typed them
    /// with (`method T.m`), and the block recorded for folding into `T` (X-180: `T` is a class or enum the program
    /// declares; the checkers reject any other target).
    fn implement_block(&mut self, iface: &NamedT, target: &NamedT, node: N<'a>) -> BResult<()> {
        let d = match self.decl_of_named(target) {
            Some(d) if d.kind == "class" || d.kind == "enum" => d,
            _ => return err(line_of(node), format!("an `implement` block for `{}`, which is not a class or enum", target.name)),
        };
        let self_t = named_pkg(&d.name, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect(), &d.type_identity());
        let mut methods = Vec::new();
        for m in node.child_nodes("implementMember") {
            if let Some(head) = m.find("methodHead") {
                let sig = self.ty.dc.signature(head, true, m.find("funcBody"));
                if sig.body.is_none() {
                    continue;
                }
                let label = format!("method {}.{}", d.name, sig.name);
                self.function(&sig, &label, Some(self_t.clone()), sig.aspects.clone())?;
                methods.push((sig.name.clone(), self.qualified(&self.ir_module, &label)));
            }
        }
        let iface_name = match self.decl_of_named(iface) {
            Some(i) => self.tname(&i.name, &i.type_identity()),
            None => iface.name.clone(),
        };
        self.prog.impls.push(ImplDef { iface: iface_name, args: iface.args.clone(), target: self.tname(&d.name, &d.type_identity()), methods });
        Ok(())
    }

    fn declaration(&mut self, d: &DeclRef<'a>) -> BResult<()> {
        match d.kind.as_str() {
            "func" => {
                let sig = d.sig.clone().ok_or_else(|| BuildError { line: 0, message: format!("function {} has no signature", d.name) })?;
                let label = format!("function {}", d.name);
                self.function(&sig, &label, None, d.aspects.clone())?;
            }
            "class" | "enum" => {
                self.type_def(d)?;
                let self_t = named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect());
                for (mname, sig) in d.methods.iter() {
                    if sig.body.is_none() {
                        continue;
                    }
                    let label = format!("method {}.{mname}", d.name);
                    self.function(sig, &label, Some(self_t.clone()), sig.aspects.clone())?;
                }
                // a `convert` member's body becomes a function too (6.13, X-551): `x as T` lowers to its call. The
                // `from` member has no receiver; its source is its one parameter
                let mut conversion_bodies = std::collections::BTreeSet::new();
                for cv in self.ty.dc.all_conversions(d) {
                    // Both text pairs select one declared member (D-421), hence one body.
                    if !conversion_bodies.insert(cv.sig.name.clone()) { continue; }
                    if cv.derived {
                        if d.kind == "enum" { continue; } // text parsing is one typed intrinsic, with the caller's failure origin
                        self.derived_conversion(d, &cv)?;
                        continue;
                    }
                    if cv.legacy || cv.sig.body.is_none() {
                        continue;
                    }
                    let label = format!("method {}.{}", d.name, cv.sig.name);
                    let cv_self = if cv.direction == "to" { Some(self_t.clone()) } else { None };
                    self.function(&cv.sig, &label, cv_self, vec![])?;
                }
                if d.has_cleanup {
                    self.cleanup_fn(d, &self_t)?;
                }
                // mixin methods become methods of the class (Appendix C.1: generated inherent methods)
                for mx in d.mixins.clone() {
                    if let Some(md) = self.decl_of_named(&mx) {
                        for (mname, sig) in md.methods.iter() {
                            if sig.body.is_none() || d.methods.get(mname).map_or(false, |s| s.body.is_some()) {
                                continue;
                            }
                            let label = format!("method {}.{mname}", d.name);
                            self.mixin_function(d, &md, mname, sig, &label, self_t.clone())?;
                        }
                    }
                }
            }
            "type" | "error" | "interface" | "observation" | "mixin" => self.type_def(d)?,
            "const" => self.const_def(d)?,
            _ => {}
        }
        Ok(())
    }

    /// A contributed method keeps the applying class's IR symbol and receiver, but its body resolves names in
    /// the module that wrote it. Each application has its own expression types, even though its syntax nodes
    /// are shared with every other application (9.6, X-476; D-485, D-486).
    fn mixin_function(&mut self, class: &DeclRef<'a>, mixin: &DeclRef<'a>, member: &str, sig: &Sig<'a>, label: &str, self_t: Type) -> BResult<()> {
        let key = (class.type_identity(), class.name.clone(), member.to_string());
        let facts = self.ty.mixin_body_facts.get(&key).cloned().ok_or_else(|| BuildError {
            line: sig.node.map(line_of).unwrap_or(0),
            message: format!("mixin method {}.{member} has no checked application for {}", mixin.name, class.name),
        })?;
        let home = self.ty.dc.body_context(mixin);
        let aliases = if mixin.module == self.ty.dc.module_name { self.ty.aliases.clone() } else { Typer::body_aliases(&home) };
        let old_dc = std::mem::replace(&mut self.ty.dc, home);
        let old_aliases = std::mem::replace(&mut self.ty.aliases, aliases);
        let old_legacy = std::mem::replace(&mut self.ty.legacy_conversions, facts.legacy_conversions);
        let old_sources = std::mem::replace(&mut self.ty.legacy_conversion_sources, facts.legacy_conversion_sources);
        let old_types = std::mem::replace(&mut self.types, facts.node_types);
        let old_moves = std::mem::replace(&mut self.ty.implicit_moves, facts.implicit_moves);
        let old_ops = std::mem::replace(&mut self.ty.checked_ops, facts.checked_ops);
        let old_region_types = std::mem::replace(&mut self.ty.region_types, facts.region_types);
        let old_refine_ops = std::mem::replace(&mut self.ty.refine_ops, facts.refine_ops);
        let old_fails = std::mem::replace(&mut self.ty.implied_fails, facts.implied_fails);
        let old_regions = std::mem::replace(&mut self.ty.implied_regions, facts.implied_regions);
        let old_closures = std::mem::replace(&mut self.ty.closure_info, facts.closure_info);
        let old_scope = self.mixin_scope.replace(label.to_string());
        let first_function = self.prog.functions.len();
        let built = self.function(sig, label, Some(self_t), vec![]);
        let body_module = self.ir_mod(mixin);
        // This includes lambdas and other generated functions inside the contributed method: they share its
        // lexical visibility, even though their symbols belong to the applying class's module.
        if body_module != self.ir_module {
            for function in &mut self.prog.functions[first_function..] {
                function.body_module = Some(body_module.clone());
            }
        }
        self.ty.dc = old_dc;
        self.ty.aliases = old_aliases;
        self.ty.legacy_conversions = old_legacy;
        self.ty.legacy_conversion_sources = old_sources;
        self.types = old_types;
        self.ty.implicit_moves = old_moves;
        self.ty.checked_ops = old_ops;
        self.ty.region_types = old_region_types;
        self.ty.refine_ops = old_refine_ops;
        self.ty.implied_fails = old_fails;
        self.ty.implied_regions = old_regions;
        self.ty.closure_info = old_closures;
        self.mixin_scope = old_scope;
        built
    }

    fn const_def(&mut self, d: &DeclRef<'a>) -> BResult<()> {
        let node = match d.node {
            Some(n) => n,
            None => return Ok(()),
        };
        let ce = match node.child_node("constExpr") {
            Some(c) => c,
            None => return Ok(()),
        };
        let declared = self.ty.inferred_const(&d.module, &d.name).filter(known).or_else(|| d.alias.clone().filter(known)).or_else(|| Some(self.node_ty(ce)).filter(known));
        self.fbs.push(Fb::new(&format!("const {}", d.name), &self.ir_module, void(), false));
        let value = match &declared {
            Some(t) => self.default_value(ce, t, false),
            None => self.const_expr(ce),
        };
        self.fbs.pop();
        let value = value?;
        let ty = declared.unwrap_or_else(|| fortis_types::literals::concrete(&value.ty));
        // a written type converts the value where it is made, as a binding's does: `const c: dynamic I = C(...)` (9.5)
        let value = if matches!(strip(&ty), Type::Dynamic(_)) { self.coerce(value, &ty) } else { value };
        self.prog.consts.push(ConstDef { name: d.name.clone(), module: self.ir_module.clone(), ty, value });
        Ok(())
    }

    /// A class's or an enum's associated constants, each a program constant named `Type.name` (9.3). An enum's member
    /// is the class member `enumMember` wraps, so the constant is found inside it (D-2029).
    fn associated_constants(&mut self, d: &DeclRef<'a>) -> BResult<()> {
        let Some(node) = d.node else { return Ok(()) };
        for m in node.kids().into_iter().filter_map(|c| c.node()) {
            if let Some(cd) = m.find("constDecl") {
                let cname = cd.direct_tokens().iter().find(|t| t.kind == Kind::Lower).map(|t| t.text.clone()).unwrap_or_default();
                if let Some(ce) = cd.child_node("constExpr") {
                    let declared = d.constants.get(&cname).cloned().filter(known);
                    self.fbs.push(Fb::new(&format!("const {}.{cname}", d.name), &self.ir_module, declared.clone().unwrap_or_else(|| unknown("")), false));
                    let v = match &declared {
                        Some(t) => self.default_value(ce, t, false),
                        None => self.const_expr(ce),
                    };
                    self.fbs.pop();
                    let v = v?;
                    let cty = declared.unwrap_or_else(|| fortis_types::literals::concrete(&v.ty));
                    // a written `dynamic` type converts the value where it is made (9.5, DQ3)
                    let v = if matches!(strip(&cty), Type::Dynamic(_)) { self.coerce(v, &cty) } else { v };
                    self.prog.consts.push(ConstDef { name: format!("{}.{cname}", d.name), module: self.ir_module.clone(), ty: cty, value: v });
                }
            }
        }
        Ok(())
    }

    /// A constant expression (a default, a constant's value, a refinement bound): evaluated without locals.
    pub fn const_expr(&mut self, ce: N<'a>) -> BResult<Expr> {
        self.expr(ce)
    }

    fn type_def(&mut self, d: &DeclRef<'a>) -> BResult<()> {
        let mut methods: Vec<(String, String)> = Vec::new();
        for (mname, sig) in d.methods.iter() {
            if let Some(f) = self.member_function(d, mname, sig) {
                methods.push((mname.clone(), f));
            }
        }
        for mx in &d.mixins {
            if let Some(md) = self.decl_of_named(mx) {
                for (mname, sig) in md.methods.iter() {
                    if sig.body.is_some() && !methods.iter().any(|(m, _)| m == mname) {
                        methods.push((mname.clone(), self.qualified(&self.ir_module, &format!("method {}.{mname}", d.name))));
                    }
                }
            }
        }
        let self_t = named_of_decl(d, vec![]);
        if d.kind == "class" || d.kind == "enum" {
            // associated constants (`const step = 1` in a class's or an enum's body) are constants named `Type.step`,
            // which every backend reads by that name (9.3; an enum's, D-2029)
            self.associated_constants(d)?;
        }
        let kind = match d.kind.as_str() {
            "class" => {
                let mut fields = Vec::new();
                for (fname, (ft, exported, _)) in d.fields.iter() {
                    let default = match self.field_default(d, fname) {
                        Some(ce) => {
                            self.fbs.push(Fb::new(&format!("default {}.{fname}", d.name), &self.ir_module, ft.clone(), false));
                            let v = self.default_value(ce, ft, false);
                            self.fbs.pop();
                            Some(self.coerce(v?, ft))
                        }
                        None => None,
                    };
                    fields.push(FieldDef { name: fname.clone(), ty: ft.clone(), exported: *exported, default });
                }
                TypeKind::Class { fields }
            }
            "enum" => TypeKind::Enum { variants: d.variants.iter().map(|(v, fs)| VariantDef { name: v.clone(), fields: fs.clone() }).collect() },
            "type" => TypeKind::Newtype { repr: d.alias.clone().unwrap_or_else(|| unknown("newtype")) },
            "error" => TypeKind::Error {
                code: d.code.clone(),
                payload: d.payload.iter().map(|(n, t)| FieldDef { name: n.clone(), ty: t.clone(), exported: true, default: None }).collect(),
                message: self.error_message(d),
            },
            "interface" => TypeKind::Interface { methods: d.methods.iter().map(|(m, s)| (m.clone(), s.modifiers.clone())).collect() },
            "mixin" => TypeKind::Mixin {
                provides: d.methods.iter().filter(|(_, s)| s.body.is_some()).map(|(m, _)| m.clone()).collect(),
                requires: d.methods.iter().filter(|(_, s)| s.body.is_none()).map(|(m, _)| m.trim_start_matches("requires:").to_string()).collect(),
            },
            "observation" => TypeKind::Observation {
                fields: d.obs_fields.iter().map(|(n, (t, req))| (n.clone(), t.clone(), req.clone())).collect(),
                version: d.obs_items.get("version").and_then(|v| v.parse().ok()).unwrap_or(1),
            },
            _ => return Ok(()),
        };
        let cleanup = if d.has_cleanup { Some(self.qualified(&self.ir_module, &format!("cleanup {}", d.name))) } else { None };
        let iface_of = |b: &Self, i: &NamedT| -> String {
            match b.decl_of_named(i) {
                Some(x) => b.tname(&x.name, &x.type_identity()),
                None => b.tname(&i.name, &i.package),
            }
        };
        let listed: Vec<&NamedT> = d.implements.iter().chain(d.requires.iter()).collect();
        let iface_args: Vec<(String, Vec<Type>)> = listed.iter().filter(|i| !i.args.is_empty()).map(|i| (iface_of(self, i), i.args.clone())).collect();
        let (requires, sigs) = if d.kind == "interface" {
            // `Self` and the interface's own parameters become type parameters, so a backend can write the
            // interface's signatures whatever type implements it (D-82)
            let mut canon: BTreeMap<String, Type> = BTreeMap::new();
            canon.insert("Self".into(), Type::TypeParam("Self".into()));
            for p in &d.type_params {
                canon.insert(p.clone(), Type::TypeParam(p.clone()));
            }
            let mode_of = |m: &str| match m.trim_start_matches("...") {
                "editable" | "editable self" => Mode::Editable,
                "owned" | "owned self" => Mode::Owned,
                _ => Mode::Read,
            };
            let sigs = d
                .methods
                .iter()
                .map(|(m, s)| MethodSig {
                    name: m.clone(),
                    receiver: s.receiver.as_deref().map(mode_of),
                    params: s.params.iter().map(|(n, t, pm)| (n.clone(), mode_of(pm), self.ty.subst(t, &canon))).collect(),
                    ret: self.ty.subst(&s.ret, &canon),
                    modifiers: s.modifiers.clone(),
                    type_params: s.type_params.clone(),
                    bounds: self.ir_bounds(&s.where_),
                })
                .collect();
            (d.requires.iter().chain(d.implements.iter()).map(|i| iface_of(self, i)).collect(), sigs)
        } else {
            (vec![], vec![])
        };
        self.prog.types.push(TypeDef {
            name: self.tname(&d.name, &d.type_identity()),
            // An on-demand kit declaration retains its defining module (and core failure identity).
            module: if is_kit_module(&d.module) { d.module.clone() } else { self.ir_module.clone() },
            type_params: d.type_params.clone(),
            bounds: self.ir_bounds(&d.where_),
            kind,
            trivial: d.trivial,
            copyable: self.ty.dc.is_copyable_as_declared(&self_t),
            // judged at a trivial argument for each type parameter: copyability only grows with its arguments' (6.11)
            copyable_at_arguments: self.ty.dc.is_copyable(&named_of_decl(d, d.type_params.iter().map(|_| named("Int")).collect())),
            implements: d.implements.iter().map(|i| self.tname(&i.name, &i.package)).collect(),
            derives: d.derives.iter().map(|(n, _)| n.clone()).collect(),
            mixins: d.mixins.iter().map(|m| self.tname(&m.name, &m.package)).collect(),
            lifetimes: d.lifetime.iter().cloned().collect(),
            cleanup,
            methods,
            iface_args,
            requires,
            sigs,
        });
        Ok(())
    }

    fn error_message(&self, d: &DeclRef<'a>) -> String {
        d.node
            .and_then(|n| n.direct_tokens().into_iter().skip_while(|t| t.text != "message").nth(2).map(|t| t.text.clone()))
            .map(|t| if t.len() >= 2 { t[1..t.len() - 1].to_string() } else { t })
            .unwrap_or_default()
    }

    fn field_default(&self, d: &DeclRef<'a>, fname: &str) -> Option<N<'a>> {
        let node = d.node?;
        for m in node.kids().into_iter().filter_map(|c| c.node()) {
            if let Some(fd) = m.find("fieldDecl") {
                if fd.direct_tokens().first().map_or(false, |t| t.text == fname) {
                    return fd.child_node("constExpr");
                }
            }
        }
        None
    }

    fn cleanup_fn(&mut self, d: &DeclRef<'a>, self_t: &Type) -> BResult<()> {
        let node = d.node.unwrap();
        let cl = node.kids().into_iter().filter_map(|c| c.node()).filter(|m| m.name() == "classMember").find_map(|m| m.find("cleanupDecl"));
        let cl = match cl {
            Some(c) => c,
            None => return Ok(()),
        };
        let label = format!("cleanup {}", d.name);
        let mut fb = Fb::new(&label, &self.ir_module, void(), false);
        let sl = fb.add_local("self", self_t.clone(), true, LocalKind::SelfParam);
        fb.self_local = Some(sl);
        fb.params.push(Param { local: sl, name: "self".into(), mode: Mode::Editable, default: None });
        self.fbs.push(fb);
        let body = self.block(cl.find("block").unwrap());
        let fb = self.fbs.pop().unwrap();
        let body = body?;
        let effects = self.effects_of(&label);
        self.prog.functions.push(fb.finish(line_of(cl), Some(body), vec![], effects, None, None));
        Ok(())
    }

    fn derived_conversion(&mut self, d: &DeclRef<'a>, cv: &fortis_types::decls::Convert<'a>) -> BResult<()> {
        let line = line_of(cv.node);
        let label = format!("method {}.{}", d.name, cv.sig.name);
        let target = cv.sig.ret.clone();
        let mut fb = Fb::new(&label, &self.ir_module, target.clone(), false);
        let local = fb.add_local("source", cv.other.clone(), false, LocalKind::Param);
        fb.bind("source", local);
        fb.params.push(Param { local, name: "source".into(), mode: Mode::Read, default: None });
        fb.stmt_temps.push(vec![]);
        self.fbs.push(fb);
        let Some(source) = self.ty.decl_of(&cv.other) else { return err(line, "derived conversion source missing") };
        let mut fields = Vec::new();
        for (name, (ft, _, _)) in d.fields.iter() {
            let Some((st, _, _)) = source.fields.get(name) else { return err(line, "derived conversion field missing") };
            let st = &self.ty.dc.subst(st, &self.ty.dc.type_substitution(&source, &cv.other));
            let value = Expr::new(ExprKind::Place(Place::local(local).field(name), if self.ty.dc.is_trivial(st) { Use::Read } else { Use::Copy }), st.clone(), line);
            let value = if st == ft { value } else { let value = self.hold(value); self.conversion(value, ft, st, line)? };
            fields.push((name.clone(), value));
        }
        let value = Expr::new(ExprKind::Construct { ty: self.tname(&d.name, &d.type_identity()), fields }, target, line);
        let mut statement = Stmt::new(line, StmtKind::Return(Some(value)));
        statement.temps = self.fb().stmt_temps.pop().unwrap();
        let body = Block { stmts: vec![statement], locals: vec![], line, defers: vec![] };
        let fb = self.fbs.pop().unwrap();
        let summary = self.ty.callee_summary(Some(d), &cv.sig, &label);
        let effects = Effects { effects: summary.effects, authorities: summary.authorities.into_iter().collect(), ..Effects::default() };
        self.prog.functions.push(fb.finish(line, Some(body), vec![], effects, None, None));
        Ok(())
    }

    fn test_decl(&mut self, node: N<'a>, kind: &str, tok: Option<&Token>) -> BResult<()> {
        let tname = tok.map(|t| t.text.clone()).unwrap_or_default();
        let label = format!("test {tname}");
        let mut fb = Fb::new(&label, &self.ir_module, void(), true);
        fb.push_scope();
        {
            if let Some(pl) = node.child_node("paramList") {
                for p in pl.child_nodes("param") {
                    let pts = p.direct_tokens();
                    if let (Some(pn), Some(pt)) = (pts.first(), p.find("paramType")) {
                        let t = self.ty.dc.type_of(pt.find("type"));
                        let l = fb.add_local(&pn.text, t, false, LocalKind::Param);
                        fb.params.push(Param { local: l, name: pn.text.clone(), mode: if kind == "test" { Mode::Read } else { Mode::Owned }, default: None });
                        fb.bind(&pn.text, l);
                    }
                }
            }
        }
        let words: Vec<&Token> = node.direct_tokens();
        let row = words.iter().position(|t| t.text == "as").map(|i| words[i + 1].text.clone());
        let generators: Vec<(String, fortis_types::types::Type)> = fb.params.iter().map(|p| (p.name.clone(), fb.locals[p.local as usize].ty.clone())).collect();
        let capabilities = if kind == "test" { generators.iter().map(|(n, t)| {
            fortis_types::testing::test_capability(&self.ty.dc, t).map(|k| (n.clone(), k))
                .ok_or_else(|| BuildError { line: line_of(node), message: format!("unsupported test capability {}", t.show()) })
        }).collect::<Result<Vec<_>, _>>()? } else { vec![] };
        let generators = if kind == "property" { generators } else { vec![] };
        if let Some(r) = &row {
            let l = fb.add_local(r, unknown("test row"), false, LocalKind::Param);
            fb.params.push(Param { local: l, name: r.clone(), mode: Mode::Owned, default: None });
            fb.bind(r, l);
        }
        self.fbs.push(fb);
        // the rows of a table test: constant record literals, evaluated when the test runs
        let mut cases = Vec::new();
        for cr in node.child_nodes("caseRow") {
            let cname = cr.tokens()[0].text.trim_matches('"').to_string();
            match cr.child_node("recordLit") {
                Some(rl) => match self.expr(rl) {
                    Ok(v) => cases.push((cname, v)),
                    Err(e) => {
                        self.fbs.pop();
                        return Err(e);
                    }
                },
                None => {}
            }
        }
        // a table test's row parameter has the type of its rows
        if let (Some(r), Some((_, first))) = (&row, cases.first()) {
            let fb = self.fbs.last_mut().unwrap();
            if let Some(p) = fb.params.iter().find(|p| &p.name == r) {
                let l = p.local as usize;
                fb.locals[l].ty = first.ty.clone();
            }
        }
        let blk = *node.child_nodes("block").last().unwrap();
        let body = self.block(blk);
        let fb = self.fbs.pop().unwrap();
        let body = body?;
        let effects = self.effects_of(&label);
        let name = fb.name.clone();
        self.prog.functions.push(fb.finish(line_of(node), Some(body), vec!["try".into()], effects, None, None));
        let title = tname.trim_matches('"').to_string();
        let domain = fortis_diag::Json::obj([("kind", fortis_diag::Json::str("record")), ("fields", fortis_diag::Json::Arr(generators.iter().map(|(n, t)| {
            fortis_types::testing::checked_domain(&self.ty.dc, t).map(|d| fortis_diag::Json::Arr(vec![fortis_diag::Json::str(n), d]))
        }).collect::<Result<Vec<_>, _>>().map_err(|message| BuildError { line: line_of(node), message })?))]);
        self.prog.tests.push(TestDef { name: tname, title, kind: kind.into(), function: name, cases, domain, capabilities, generators });
        Ok(())
    }

    /// A function, method or associated function with a body; with applied aspects (other than `@observe`), the
    /// woven function and its parts (aspect.rs).
    pub fn function(&mut self, sig: &Sig<'a>, label: &str, self_t: Option<Type>, aspects: Vec<N<'a>>) -> BResult<()> {
        // coerced parameters are bound before the hooks and the body run (8.5, X-1413; coerce.rs)
        if sig.body.is_some() && Self::has_coercions(sig) {
            return self.coerced_function(sig, label, self_t, aspects);
        }
        // the core aspects `@observe` and `@ignorable` have no hooks (11.8): `ignorable` is the checker's alone (5.5)
        let woven = aspects.iter().any(|a| a.direct_tokens().get(1).map_or(false, |t| !self.core_aspect(&t.text)));
        if woven && sig.body.is_some() {
            return self.woven_function(sig, label, self_t, aspects);
        }
        self.function_plain(sig, label, self_t, aspects)
    }

    pub fn function_plain(&mut self, sig: &Sig<'a>, label: &str, self_t: Option<Type>, aspects: Vec<N<'a>>) -> BResult<()> {
        let body = match sig.body {
            Some(b) => b,
            None => return Ok(()),
        };
        let is_try = sig.has_mod("try");
        let mut fb = Fb::new(label, &self.ir_module, sig.ret.clone(), is_try);
        fb.bounds = self.where_in_force(sig, self_t.as_ref());
        if let (Some(st), Some(recv)) = (&self_t, &sig.receiver) {
            let mode = match recv.as_str() {
                "editable self" => Mode::Editable,
                "owned self" => Mode::Owned,
                _ => Mode::Read,
            };
            let sl = fb.add_local("self", st.clone(), mode != Mode::Read, LocalKind::SelfParam);
            fb.self_local = Some(sl);
            fb.params.push(Param { local: sl, name: "self".into(), mode, default: None });
        }
        // a coerced function's body takes its arguments from the coercing function, whose defaults they are (coerce.rs)
        let defaults = if label.contains("#coerced") { vec![] } else { self.param_defaults(sig) };
        for (pn, pt, pm) in &sig.params {
            let mode = match pm.trim_start_matches("...") {
                "editable" => Mode::Editable,
                "owned" => Mode::Owned,
                _ => Mode::Read,
            };
            let l = fb.add_local(pn, pt.clone(), mode == Mode::Editable, LocalKind::Param);
            fb.bind(pn, l);
            fb.params.push(Param { local: l, name: pn.clone(), mode, default: None });
        }
        self.fbs.push(fb);
        let mut defs = Vec::new();
        for (pn, ce) in defaults {
            let pt = sig.params.iter().find(|p| p.0 == pn).map(|p| p.1.clone()).unwrap_or_else(|| unknown(""));
            let v = self.default_value(ce, &pt, false);
            match v {
                Ok(v) => defs.push((pn, self.coerce(v, &pt))),
                Err(e) => {
                    self.fbs.pop();
                    return Err(e);
                }
            }
        }
        for (pn, v) in defs {
            if let Some(p) = self.fbs.last_mut().unwrap().params.iter_mut().find(|p| p.name == pn) {
                p.default = Some(v);
            }
        }
        let built = self.func_body(body);
        let fb = self.fbs.pop().unwrap();
        let built = built?;
        // a woven body's summary is its target's (the checker summarises the elaborated function)
        let effects = self.effects_of(label.split('#').next().unwrap_or(label));
        let observe = self.observe_schema(&aspects);
        let line = sig.node.map(line_of).unwrap_or(0);
        let mut f = fb.finish(line, Some(built), sig.modifiers.clone(), effects, observe, None);
        if !label.contains('#') { f.source = sig.node.map(|n|self.source_point(n)).into_iter().collect(); }
        f.bounds = self.bounds_of(sig, self_t.as_ref());
        self.prog.functions.push(f);
        Ok(())
    }

    /// The `where` bounds in force in a body: its class's (for a method) and its signature's, as the checker names them.
    pub fn where_in_force(&self, sig: &Sig<'a>, self_t: Option<&Type>) -> Vec<(String, NamedT)> {
        let mut out: Vec<(String, NamedT)> = Vec::new();
        if let Some(Type::Named(n)) = self_t {
            if let Some(d) = self.decl_of_named(n) {
                out.extend(d.where_.iter().cloned());
            }
        }
        out.extend(sig.where_.iter().cloned());
        out
    }

    /// The `where` bounds in force in a body that name an interface: (type parameter, the interface's IR name, its
    /// type arguments). A backend that resolves a call through a type parameter statically needs them (D-82).
    pub fn bounds_of(&self, sig: &Sig<'a>, self_t: Option<&Type>) -> Vec<(String, String, Vec<Type>)> {
        self.ir_bounds(&self.where_in_force(sig, self_t))
    }

    fn param_defaults(&self, sig: &Sig<'a>) -> Vec<(String, N<'a>)> {
        let mut out = Vec::new();
        if let Some(head) = sig.node {
            if let Some(pl) = head.find("paramList") {
                for p in pl.child_nodes("param") {
                    if let (Some(pn), Some(ce)) = (p.direct_tokens().first(), p.child_node("constExpr")) {
                        out.push((pn.text.clone(), ce));
                    }
                }
            }
        }
        out
    }

    /// `@observe` and `@ignorable` name the prelude's metadata aspects, which have no hooks, unless the module's table
    /// resolves the name to another aspect (one it declares or imports), which is woven like any other: an aspect is
    /// resolved by identity, not by its spelling (11.8; D-314).
    pub fn core_aspect(&self, aname: &str) -> bool {
        (aname == "observe" || aname == "ignorable") && self.ty.dc.table.get(aname).map_or(true, |d| d.module == "fortis.prelude")
            || self.http_aspect(aname)
            || self.job_aspect(aname)
    }

    /// The job kit's `job` and `schedule`, and an aspect that specialises one, are metadata as the HTTP kit's are: the
    /// host reads them into the route table's jobs (`http_app`), so a job is built as a plain function (Platform 5.5;
    /// X-1410).
    pub fn job_aspect(&self, aname: &str) -> bool {
        let mut d = self.ty.dc.table.get(aname).cloned();
        let mut seen: Vec<String> = Vec::new();
        while let Some(cur) = d.clone() {
            if cur.kind != "aspect" || seen.contains(&cur.name) {
                return false;
            }
            if cur.module == fortis_types::typer::jobs::KIT {
                return true;
            }
            seen.push(cur.name.clone());
            let Some((bname, _, _)) = cur.aspect.as_ref().and_then(|a| a.base.clone()) else { return false };
            d = cur.aspect.as_ref().and_then(|a| a.base_decl.borrow().clone()).or_else(|| self.ty.dc.table.get(&bname).cloned());
        }
        false
    }

    /// The HTTP kit's `http` and its specialisations (`@get`, `@post`, ...) are metadata: they have no hooks, and the
    /// host reads them into the route table (`http_app`), so an endpoint is built as a plain function (v0.3 R5;
    /// X-923), as the interpreter calls it.
    pub fn http_aspect(&self, aname: &str) -> bool {
        self.ty.dc.table.get(aname).map_or(false, |d| d.kind == "aspect" && d.module == http::KIT)
    }

    /// `@observe(Schema)` among a function's aspects names its observation schema (13).
    fn observe_schema(&self, aspects: &[N<'a>]) -> Option<String> {
        for a in aspects {
            let ts = a.direct_tokens();
            if ts.get(1).and_then(|t| self.ty.dc.table.get(&t.text)).is_some_and(|d| d.module == "fortis.http.server" && matches!(d.name.as_str(), "http" | "get" | "post" | "put" | "patch" | "delete")) {
                if let Some(al) = a.find("argList") {
                    for arg in al.child_nodes("arg") {
                        if arg.direct_tokens().first().is_some_and(|t| t.text == "observe") {
                            let schema = arg.find("expr")?.tokens().into_iter().find(|t| t.kind == Kind::Upper)?.text.clone();
                            return Some(self.ty.dc.table.get(&schema).map(|d| self.tname(&d.name, &d.type_identity())).unwrap_or(schema));
                        }
                    }
                }
            }
            if ts.get(1).map_or(false, |t| t.text == "observe" && self.core_aspect("observe")) {
                if let Some(al) = a.find("argList") {
                    let schema = al.tokens().into_iter().find(|t| t.kind == Kind::Upper).map(|t| t.text.clone())?;
                    return Some(self.ty.dc.table.get(&schema).map(|d| self.tname(&d.name, &d.type_identity())).unwrap_or(schema));
                }
            }
        }
        None
    }

    /// A function body: a block, or `=> expr`, which is `{ return expr }`: the returned value moves to the caller,
    /// and the expression's statement temporaries are destroyed when the function returns, before the caller goes
    /// on, as the `return` statement's are (5.7, 7.9; D-940).
    pub fn func_body(&mut self, body: N<'a>) -> BResult<Block> {
        if let Some(b) = body.child_node("block") {
            return self.block(b);
        }
        let e = body.child_node("expr").ok_or_else(|| BuildError { line: line_of(body), message: "a function body without a block or expression".into() })?;
        let line = line_of(e);
        let ret = self.fbs.last().unwrap().ret.clone();
        self.fb().stmt_temps.push(vec![]);
        let v = self.expr_moved(e);
        let temps = self.fb().stmt_temps.pop().unwrap_or_default();
        let mut v = v?;
        // `=> x` of a local moves it, as `return x` does (X-345)
        if self.ty.implicit_moves.contains(&e.id()) {
            if let ExprKind::Place(p, Use::Read) = v.kind {
                v.kind = ExprKind::Place(p, Use::Move);
            }
        }
        let v = self.coerce(v, &ret);
        Ok(Block { stmts: vec![Stmt { source: vec![], line, temps, kind: StmtKind::Return(Some(v)) }], locals: vec![], line, defers: vec![] })
    }
}

/// Runtime declarations of a kit whose executable operations remain intrinsics.
pub fn build_error_module<'a>(ty: &mut Typer<'a>, module: &str, lib: &LibIndex) -> Result<Program, Vec<BuildError>> {
    let decls: Vec<_> = ty.dc.table.decls.values().filter(|d| d.module == module && d.kind == "error").cloned().collect();
    // the values of `sqlite` blocks and their Fortis bodies (LR 16.3; X-1406): the kit's only executable code
    let blocks: Vec<_> = ty.dc.table.decls.values()
        .filter(|d| d.module == module && (d.kind == "class" && BLOCK_CLASSES.contains(&d.name.as_str()) || d.kind == "func" && BLOCK_FUNCTIONS.contains(&d.name.as_str())))
        .cloned().collect();
    let mut b = Builder::new(ty, module, lib);
    for d in decls {
        if let Err(e) = b.type_def(&d) { b.errors.push(e); }
    }
    for d in blocks {
        if let Err(e) = b.declaration(&d) { b.errors.push(e); }
    }
    if b.errors.is_empty() { Ok(b.prog) } else { Err(b.errors) }
}

/// The data kit's block classes and the private functions their bodies call (fortis.data, LR 16.3).
pub const BLOCK_CLASSES: &[&str] = &["Query", "Change", "ChangeReturning", "RawQuery", "RawChange"];
pub const BLOCK_FUNCTIONS: &[&str] = &["decodeRows", "decodeFirst", "counted"];

/// Build the typed IR of one checked module. The typer must have run with `record_types` set.
pub fn build_module<'a>(ty: &mut Typer<'a>, root: N<'a>, module: &str, lib: &LibIndex) -> Result<Program, Vec<BuildError>> {
    build_module_in(ty, root, module, lib, false)
}

/// `build_module` for a module of a package, which also builds its own endpoints' routes when it has no `application`
/// head, for the head of another module of the package to route to (D-1056).
pub fn build_member_module<'a>(ty: &mut Typer<'a>, root: N<'a>, module: &str, lib: &LibIndex) -> Result<Program, Vec<BuildError>> {
    build_module_in(ty, root, module, lib, true)
}

fn build_module_in<'a>(ty: &mut Typer<'a>, root: N<'a>, module: &str, lib: &LibIndex, package: bool) -> Result<Program, Vec<BuildError>> {
    let mut lib = lib.clone();
    lib.core_types.extend(ty.dc.prelude_decls.decls.values().map(|d| d.name.clone()));
    let core = lib.core_types.clone();
    lib.core_types.extend(ty.dc.table.decls.values().filter(|d| fortis_types::decls::is_standard(&d.module)).map(|d| d.name.clone()));
    for d in ty.dc.table.decls.values() {
        // an observation's name is its schema's and its metric's, and no kit's type is one, so it gives way only to a core
        // type, as `build_package` and the interpreter's linker have it (D-2345, D-2290)
        let library = if d.kind == "observation" { &core } else { &lib.core_types };
        if !d.type_identity().is_empty() && library.contains(&d.name) {
            lib.qualify.types.insert(d.name.clone());
        }
    }
    let mut b = Builder::new(ty, module, &lib);
    b.module(root);
    // the lines of an elaborated module's source, for its runtime records (D-1735)
    let origins = fortis_di::origins(std::path::Path::new(&b.ty.dc.file));
    if !origins.is_empty() {
        b.prog.origins.insert(b.ir_module.clone(), origins.iter().map(|&o| o as u32).collect());
    }
    let heads = fortis_di::application::heads_of_tree(root);
    // a module of a package builds its own endpoints' routes, for a head in another module to route to (D-1056), a
    // module with a head of its own too, since a program may have several (D-2401)
    if package && b.errors.is_empty() {
        b.prog.http_endpoints = b.http_endpoints();
        b.prog.http_jobs = b.http_jobs();
    }
    // the schemas the module's `application` head lists in `metrics:` (X-930): the elaborated text keeps the head
    for (h, _) in heads {
        let listed: Vec<String> = h.metrics.iter().map(|r| b.metric_schema(&r.parts)).collect();
        b.prog.metrics.extend(listed);
        // the route table the VM and native code serve (X-923); the module declares at most one head
        if b.prog.http.is_none() && b.errors.is_empty() {
            match b.http_app(&h) {
                Ok(app) => b.prog.http = Some(app),
                Err(e) => b.errors.push(e),
            }
        }
    }
    b.finish_html_constructors();
    b.finish_data_constructors();
    // The v0.4 seed's refused calls still carry ordinary declared result/parameter types. Materialise only
    // the signature types this program reaches, so native refusal never becomes an undeclared Rust type.
    let mut seen = HashSet::new();
    loop {
        let mut pending = Vec::new();
        crate::names::map_types(&mut b.prog, &mut |t| seed_type_names(t, &mut pending));
        let before = b.prog.types.len();
        for n in pending {
            if !seen.insert((n.package.clone(), n.name.clone())) { continue; }
            let Some(d) = b.decl_of_named(&n) else { continue };
            let seed = d.module == "fortis.web.forms"
                || d.module == "fortis.web.ssr" && d.name != "SafeHtml"
                || d.module == "fortis.http.server" && matches!(d.name.as_str(), "LocalPath" | "Session" | "CsrfToken" | "HttpLimits" | "Rate")
                // the jobs kit's values a test reads and builds (Platform 5.5; X-1410)
                || d.module == "fortis.jobs" && matches!(d.name.as_str(), "JobRun" | "JobOutcome" | "Retry")
                || d.module == "fortis.http.client" && d.name == "FormPart"
                || d.module == "fortis.http.server" && d.name == "Download"
                || d.module == "fortis.mail" && !matches!(d.name.as_str(), "Mailer" | "Outbox")
                // an issuer's handle and a test issuer's claims, which native code builds as the kit declares them (X-1417)
                || d.module == "fortis.security.issuers" && d.name == "Issuer"
                || d.module == "fortis.security.testing" && d.name == "TestClaims"
                // a sign-in's provider handle and its result, which native code builds as the kit declares them (X-1418)
                || d.module == "fortis.security.openid" && matches!(d.name.as_str(), "OpenIdProvider" | "SignIn");
            if seed && !b.prog.types.iter().any(|t| t.name == b.tname(&d.name, &d.type_identity())) {
                if let Err(e) = b.type_def(&d) { b.errors.push(e); }
            }
        }
        if b.prog.types.len() == before { break; }
    }
    if b.errors.is_empty() {
        crate::names::map_types(&mut b.prog, &mut |t| lib.qualify.apply(t));
        Ok(b.prog)
    } else {
        Err(b.errors)
    }
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<String, String>) {}

// Collect nominal types through wrappers, generic arguments and callable signatures.
fn seed_type_names(t: &Type, out: &mut Vec<NamedT>) {
    match t {
        Type::Named(n) | Type::Dynamic(n) | Type::Refined { base: n, .. } => {
            out.push(n.clone());
            for a in &n.args { seed_type_names(a, out); }
        }
        Type::Optional(t) | Type::Loan { inner: t, .. } => seed_type_names(t, out),
        Type::Tuple(ts) => for t in ts { seed_type_names(t, out); },
        Type::Record(fs) => for (_, t) in fs { seed_type_names(t, out); },
        Type::Fn { params, ret, .. } => {
            for t in params { seed_type_names(t, out); }
            seed_type_names(ret, out);
        }
        _ => {}
    }
}
