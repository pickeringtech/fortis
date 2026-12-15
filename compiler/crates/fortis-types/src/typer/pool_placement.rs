//! Pool work that native code runs on the scheduler's thread, named when the program is checked (LR 4.1, 12.5; X-1451;
//! D-3045, D-3046): the warning `E-INT-004`, which the native build also writes, so that an agent reading `fortisc
//! check` learns of it without a build. Never a silent fallback. The port of checker/pool_placement.py, which says
//! which shapes it judges, as the native lowering judges them (fortis-lower pool.rs `parallel` and `blocking`), and
//! what only the build can know.
use super::*;

type Param = (String, Type, String);

pub const CODE: &str = "E-INT-004";
const RULE: &str = "LANG-12-05";
/// the standard `async` operations: each suspends on the scheduler's own executor (fortis-native task.rs)
const SCHEDULER: [&str; 3] = ["Clock.sleep", "Mutex.lock", "join"];
/// the standard types whose native values may cross to a worker thread (fortis-lower pool.rs `named`)
const PLAIN: &[&str] = &[
    "Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte", "Bool", "Float",
    "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView", "Scalar", "Bytes", "BytesView", "Void",
    "Never", "Failure", "Report", "AtomicInt", "AtomicBool", "Builder",
    "Console", "Clock", "Network", "Process", "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem",
    "Path", "File", "Client", "Response", "Header", "Session", "CsrfToken", "Database", "Mailer", "Outbox",
];
/// the standard types that may cross when what they hold may
const HOLDERS: &[&str] = &["List", "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "Outcome", "Secret", "VariantMap"];
/// `Arc` natively, so they could cross; but pooled tasks run at once and ahead of their turns, so a shared value one of
/// them changes, or a lock one of them holds, would not be met in the interpreter's order: work holding one stays on
/// the scheduler's thread (review findings of 11 December; D-3048)
const HANDLES: &[&str] = &["Shared", "Weak", "Mutex"];
const HANDLE: &str = "holds a `Shared`, `Weak` or `Mutex` handle, whose shared value pooled tasks running at once would not meet in the interpreter's order";
/// the standard host authorities whose operations act outside the program: `launchParallel` work holding one stays on
/// the scheduler's thread (fortis-lower pool.rs `WORLD`; review findings of 11 December; D-3048)
const WORLD: &[&str] = &["FileSystem", "File", "Network", "Client", "Database", "Mailer", "Outbox", "Process", "RawSql", "Clock", "Environment", "Supervisor", "SecretAccess", "Session"];
/// the standard types the runtime represents (fortis-lower lib.rs `BUILTIN_TYPES` and the kits' `rt::` types in
/// types.rs): judged by name; the library's other classes and enums are lowered from their declarations, and judged by
/// their fields (deep review of 11 December, P1-6.1; D-3163)
const RUNTIME: &[&str] = &[
    "Void", "Never", "Bool", "Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64", "Byte",
    "Float", "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView", "Scalar", "Bytes", "BytesView", "List",
    "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "Outcome", "Failure", "Report", "Shared",
    "Weak", "Mutex", "AtomicInt", "AtomicBool", "Builder", "ListCursor", "Capabilities", "Console", "Clock", "Random",
    "Network", "Process", "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem", "Must", "Text", "Host",
    "Path", "Failures", "Future", "Task", "Scope", "Guard", "Secret", "File", "Session", "CsrfToken", "Logger",
    "RequestContext", "RunningServer", "Client", "Response", "Header", "Tls", "Mailer", "Outbox", "TestIssuer", "Queue",
    "TaskContext", "Database", "Db", "Tx", "Connection", "PublicProblem", "MutexGuard", "VariantMap",
];

/// Whether a type names a type parameter anywhere (fortis-lower gen.rs `mentions_type_param`).
fn mentions_param(t: &Type) -> bool {
    match t {
        Type::TypeParam(_) => true,
        Type::Named(n) | Type::Dynamic(n) => n.args.iter().any(mentions_param),
        Type::Refined { base, .. } => base.args.iter().any(mentions_param),
        Type::Optional(i) | Type::Loan { inner: i, .. } => mentions_param(i),
        Type::Tuple(ts) => ts.iter().any(mentions_param),
        Type::Record(fs) => fs.iter().any(|(_, t)| mentions_param(t)),
        Type::Fn { params, ret, .. } => params.iter().any(mentions_param) || mentions_param(ret),
        Type::Unknown(_) => false,
    }
}
const AUTHORITY: &str = "holds a host authority other than a `Console` (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an `Outbox` and the like), whose effects tasks running at once would make out of the interpreter's order";
const BOUND: &str = "natively holds a value bound to the program's thread (a function value, a `dynamic` value, a type parameter's value, a `Random`, or a kit's per-request or transaction handle)";
const UNFOLLOWED: &str = "awaits a future the build does not follow to a declared `async` function, which may suspend on the scheduler's executor";

/// A call's callee, at its name token: what a pool launch's judgement reads.
#[derive(Clone)]
pub struct PoolCall<'a> {
    pub decl: Option<DeclRef<'a>>,
    pub name: String,
    pub modifiers: Vec<String>,
    pub generic: bool,
    /// the parameters, the receiver (`self`) first, and the result, the type parameters given their arguments
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub args: Vec<(String, Type)>,
}

/// A body's awaits and scopes.
#[derive(Clone, Default)]
pub struct PoolFacts {
    pub events: Vec<((usize, usize), String)>,
    pub scope: bool,
    pub awaits: Vec<String>,
}

/// A pool launch: its method, its name token, the operand and, for a lambda written there, its captures as (name,
/// marker, type).
pub type PoolLaunch<'a> = (String, Token, Option<N<'a>>, Vec<(String, String, Option<Type>)>);

fn key(module: &str, label: &str) -> String {
    format!("{module}|{label}")
}

fn callee_label(decl: Option<&DeclRef<'_>>, name: &str) -> String {
    match decl {
        Some(d) if d.kind != "func" => format!("method {}.{name}", d.name),
        _ => format!("function {name}"),
    }
}

fn operation(decl: Option<&DeclRef<'_>>, name: &str) -> String {
    match decl {
        Some(d) if d.kind != "func" => format!("{}.{name}", d.name),
        _ => name.to_string(),
    }
}

/// The function a body label names, as the build's record names it (fortis-lower gen.rs `source_name`).
fn source_name(label: &str) -> String {
    if let Some(f) = label.strip_prefix("function ") {
        return f.to_string();
    }
    if let Some(m) = label.strip_prefix("method ") {
        return m.rsplit('.').next().unwrap_or(m).to_string();
    }
    label.to_string()
}

/// Whether a declaration is the standard library's, by its identity rather than its spelling (D-3020).
fn standard(d: &DeclRef<'_>) -> bool {
    crate::decls::library_decl(d)
}

impl<'a> Typer<'a> {
    fn pool_active(&self) -> bool {
        // a mixin's body is typed only in each class's view, under the class's label, which is where the build follows
        // it and finds its launches (review findings of 11 December; D-3099, D-3164); a mixin of another module is
        // another file's, which the build alone follows
        self.final_pass && !self.pool_foreign_view
    }

    /// Whether what is typed now is the body's own code: a lambda's body is a function of its own, which the build
    /// follows only where the body calls or awaits it (fortis-lower pool.rs).
    fn pool_in_body(&self) -> bool {
        self.pool_active() && self.pool_lambda_depth == 0
    }

    fn pool_facts_here(&mut self) -> &mut PoolFacts {
        let k = key(&self.module, &self.current_label);
        self.pool_facts.entry(k).or_default()
    }

    /// Every call's callee and argument types, at its name token.
    pub fn pool_note_call(&mut self, call_decl: Option<&DeclRef<'a>>, sig: &Sig<'a>, arg_types: &[(Param, Type, Option<N<'a>>)], tok: &Token, mapping: &BTreeMap<String, Type>) {
        if !self.pool_active() {
            return;
        }
        // a type parameter anywhere in a parameter's declared type, its receiver's included, or a `where` bound of the
        // function or its class, makes it generic, as the build judges it (P1-1, M1; D-3162)
        let held_params = call_decl.is_some_and(|d| (d.kind == "class" || d.kind == "enum") && !d.type_params.is_empty()) && sig.receiver.is_some();
        let generic = !sig.where_.is_empty() || call_decl.is_some_and(|d| !d.where_.is_empty()) || held_params || sig.params.iter().any(|p| mentions_param(&p.1));
        let subst = |t: &Type| if mapping.is_empty() { t.clone() } else { self.subst(t, mapping) };
        let receiver: Vec<(String, Type)> = match (self.pool_receivers.get(&(tok.line, tok.col)), &sig.receiver) {
            (Some(r), Some(_)) => vec![("self".to_string(), r.clone())],
            _ => Vec::new(),
        };
        let call = PoolCall {
            decl: call_decl.cloned(),
            name: sig.name.clone(),
            modifiers: sig.modifiers.clone(),
            generic,
            params: receiver.iter().cloned().chain(sig.params.iter().map(|p| (p.0.clone(), subst(&p.1)))).collect(),
            ret: subst(&sig.ret),
            args: receiver.iter().cloned().chain(arg_types.iter().map(|(p, t, _)| (p.0.clone(), t.clone()))).collect(),
        };
        self.pool_calls.insert((tok.line, tok.col), call);
        if !self.pool_in_body() {
            return;
        }
        if let Some(d) = call_decl {
            let op = operation(Some(d), &sig.name);
            if standard(d) && SCHEDULER.contains(&op.as_str()) {
                let who = source_name(&self.current_label);
                self.pool_facts_here().events.push(((tok.line, tok.col), format!("`{who}` reaches `{op}`, which suspends on the scheduler's executor")));
            }
        }
    }

    /// An `await` in the body being typed: the declared `async` function it follows, or why it suspends on the
    /// scheduler's executor.
    pub fn pool_note_await(&mut self, at: &Token, operand: Option<N<'a>>) {
        if !self.pool_in_body() {
            return;
        }
        let who = source_name(&self.current_label);
        let target = operand.and_then(fortis_names::reading::call_name_token).and_then(|t| self.pool_calls.get(&(t.line, t.col)).cloned());
        let module = self.module.clone();
        let facts = self.pool_facts_here();
        let at = (at.line, at.col);
        let Some(target) = target else {
            facts.events.push((at, format!("`{who}` {UNFOLLOWED}")));
            return;
        };
        let has = |m: &str| target.modifiers.iter().any(|x| x == m);
        match &target.decl {
            Some(d) if standard(d) => {
                let op = operation(Some(d), &target.name);
                if SCHEDULER.contains(&op.as_str()) {
                    facts.events.push((at, format!("`{who}` awaits `{op}`, which suspends on the scheduler's executor")));
                } else {
                    facts.events.push((at, format!("`{who}` {UNFOLLOWED}")));
                }
            }
            d if has("async") && d.as_ref().is_none_or(|d| d.kind != "interface") && !has("trusted") => {
                let m = d.as_ref().map_or(module, |d| d.module.clone());
                facts.awaits.push(key(&m, &callee_label(d.as_ref(), &target.name)));
            }
            _ => facts.events.push((at, format!("`{who}` {UNFOLLOWED}"))),
        }
    }

    pub fn pool_note_scope(&mut self) {
        if self.pool_in_body() {
            self.pool_facts_here().scope = true;
        }
    }

    pub fn pool_note_launch(&mut self, method: &str, tok: &Token, operand: Option<N<'a>>, captures: Vec<(String, String, Option<Type>)>) {
        if self.pool_active() {
            self.pool_launches.push((method.to_string(), tok.clone(), operand, captures));
        }
    }

    /// The written captures of a lambda at a pool launch, as (name, marker, type): a bare name, a trivial value
    /// copied, has neither.
    pub fn pool_captures(&self, lam: N<'a>, env: &Env) -> Vec<(String, String, Option<Type>)> {
        let mut out = Vec::new();
        if let Some(cl) = lam.child_node("captureList") {
            for cap in cl.child_nodes("capture") {
                let ck = cap.kids();
                if let C::T(_) = ck[0] {
                    continue;
                }
                // a field path (`copy h.n`) captures the field's value, judged by its own type (review findings of 11 December)
                let path: Vec<String> = ck[1].tokens().iter().map(|t| t.text.clone()).filter(|t| t != ".").collect();
                let root = env_lookup(env, &path[0]).map(|b| strip(&b.ty).clone());
                let mut ty = root.clone();
                for field in &path[1..] {
                    let next = ty.as_ref().and_then(|t| {
                        let Type::Named(n) = t else { return None };
                        let d = self.decl_of(t).filter(|d| d.kind == "class")?;
                        let f = d.fields.get(field)?;
                        let subst: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
                        Some(strip(&if subst.is_empty() { f.0.clone() } else { self.subst(&f.0, &subst) }).clone())
                    });
                    if next.is_none() {
                        // through a record, a tuple or a `Shared` handle the build captures the whole root: judged so (M3)
                        ty = root.clone();
                        break;
                    }
                    ty = next;
                }
                out.push((path.join("."), ck[0].tokens()[0].text.clone(), ty));
            }
        }
        out
    }

    fn pool_reason_of(facts: &PoolFacts, label: &str) -> Option<String> {
        if facts.scope {
            return Some(format!("`{}` opens a `scope`, whose tasks run on the scheduler's executor", source_name(label)));
        }
        facts.events.iter().min_by_key(|e| e.0).map(|e| e.1.clone())
    }

    /// The first reason the `async` function `root`, or one of this module's it awaits, suspends on the scheduler's
    /// executor, in the build's order (fortis-lower pool.rs `scheduler_bound`).
    fn pool_scheduler_bound(&self, root: String) -> Option<String> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(k) = pending.pop() {
            if !seen.insert(k.clone()) {
                continue;
            }
            let Some(facts) = self.pool_facts.get(&k) else { continue };
            if let Some(why) = Self::pool_reason_of(facts, k.split_once('|').map_or("", |x| x.1)) {
                return Some(why);
            }
            pending.extend(facts.awaits.iter().cloned());
        }
        None
    }

    /// Why a value of `t` does not cross to a worker thread natively (fortis-lower pool.rs `crossing`), or `None`; for a
    /// `launchParallel` argument (`parallel`), a host authority too (`reaches_the_world`).
    fn pool_crossing(&self, t: &Type, parallel: bool) -> Option<&'static str> {
        let t = strip(t);
        if self.pool_bound(t, &mut BTreeSet::new(), true, false) {
            return Some(BOUND);
        }
        if self.pool_bound(t, &mut BTreeSet::new(), false, false) {
            return Some(HANDLE);
        }
        (parallel && self.pool_bound(t, &mut BTreeSet::new(), false, true)).then_some(AUTHORITY)
    }

    /// Whether a value of `t` is one native code keeps on the program's thread (fortis-lower pool.rs `sendable`), its
    /// `Shared`, `Weak` and `Mutex` handles of such values counted as crossing when `handles`.
    pub fn pool_bound(&self, t: &Type, seen: &mut BTreeSet<String>, handles: bool, authorities: bool) -> bool {
        match t {
            Type::Loan { .. } | Type::Fn { .. } | Type::Dynamic(_) | Type::TypeParam(_) | Type::Unknown(_) => true,
            Type::Optional(inner) => self.pool_bound(inner, seen, handles, authorities),
            Type::Tuple(items) => items.iter().any(|x| self.pool_bound(x, seen, handles, authorities)),
            Type::Record(fields) => fields.iter().any(|(_, x)| self.pool_bound(x, seen, handles, authorities)),
            Type::Refined { base, .. } => self.pool_bound(&Type::Named(base.clone()), seen, handles, authorities),
            Type::Named(n) => {
                if n.name.starts_with('$') {
                    return false; // a literal's or an interpolation's text is a String
                }
                let decl = self.decl_of(t);
                if let Some(d) = decl.as_ref().filter(|d| !crate::decls::library_decl(d)) {
                    if d.kind == "type" {
                        if let Some(alias) = &d.alias {
                            // a generic newtype's representation, its type parameters given the arguments (M4; D-3164)
                            let subst: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
                            return self.pool_bound(&if subst.is_empty() { alias.clone() } else { self.subst(alias, &subst) }, seen, handles, authorities);
                        }
                    }
                    if d.kind == "error" {
                        return false;
                    }
                    if d.kind == "class" || d.kind == "enum" {
                        return self.pool_fields_bound(d, n, seen, handles, authorities);
                    }
                    return true;
                }
                if PLAIN.contains(&n.name.as_str()) {
                    return authorities && WORLD.contains(&n.name.as_str());
                }
                if HOLDERS.contains(&n.name.as_str()) || (handles && HANDLES.contains(&n.name.as_str())) {
                    return n.args.iter().any(|a| self.pool_bound(a, seen, handles, authorities));
                }
                // a handle to the runtime's state (a `handle` field of a type other than `Void`: an OpenID provider's,
                // an issuer's) is judged by its name (fortis-lower pool.rs `library_data`)
                let runtime_handle = |d: &DeclRef<'a>| d.kind == "class" && d.fields.get("handle").is_some_and(|f| !matches!(&f.0, Type::Named(h) if h.name == "Void"));
                if let Some(d) = decl.as_ref().filter(|d| (d.kind == "class" || d.kind == "enum") && !RUNTIME.contains(&n.name.as_str()) && !runtime_handle(d)) {
                    return self.pool_fields_bound(d, n, seen, handles, authorities);
                }
                true
            }
        }
    }

    /// `pool_bound` of a class or enum by its type arguments and its fields (or its variants' fields).
    fn pool_fields_bound(&self, d: &DeclRef<'a>, n: &NamedT, seen: &mut BTreeSet<String>, handles: bool, authorities: bool) -> bool {
        if n.args.iter().any(|a| self.pool_bound(a, seen, handles, authorities)) {
            return true;
        }
        let ident = format!("{}.{}", d.module, d.name);
        if !seen.insert(ident.clone()) {
            return false;
        }
        let subst: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
        let parts: Vec<Type> = if d.kind == "class" {
            d.fields.values().map(|f| f.0.clone()).collect()
        } else {
            d.variants.values().flat_map(|fs| fs.iter().map(|(_, t)| t.clone())).collect()
        };
        let out = parts.iter().any(|p| self.pool_bound(&if subst.is_empty() { p.clone() } else { self.subst(p, &subst) }, seen, handles, authorities));
        seen.remove(&ident);
        out
    }

    fn pool_is_lambda(&self, operand: Option<N<'a>>) -> bool {
        operand.is_some_and(|e| self.core_expr(e).name() == "lambda")
    }

    /// Why native code runs this `launchParallel` future on the scheduler's thread (fortis-lower pool.rs `parallel`).
    fn pool_parallel_reason(&self, operand: Option<N<'a>>) -> Option<String> {
        let not_a_call = || Some("its future is not a call of an `async` function written at the launch".to_string());
        let Some(target) = operand.and_then(fortis_names::reading::call_name_token).and_then(|t| self.pool_calls.get(&(t.line, t.col))) else {
            return not_a_call();
        };
        let has = |m: &str| target.modifiers.iter().any(|x| x == m);
        if target.decl.as_ref().is_some_and(|d| standard(d) || d.kind == "interface") || !has("async") || has("trusted") {
            return not_a_call();
        }
        if target.generic {
            return Some(format!("`{}` is generic", target.name));
        }
        for (name, declared) in &target.params {
            let t = target.args.iter().find(|a| &a.0 == name).map_or(declared, |a| &a.1);
            if let Some(why) = self.pool_crossing(t, true) {
                return Some(format!("its argument `{name}` {why}"));
            }
        }
        if let Some(why) = self.pool_crossing(&target.ret, false) {
            return Some(format!("its result {why}"));
        }
        let module = target.decl.as_ref().map_or(self.module.clone(), |d| d.module.clone());
        self.pool_scheduler_bound(key(&module, &callee_label(target.decl.as_ref(), &target.name)))
    }

    /// Why native code runs this `launchBlocking` work on the scheduler's thread (fortis-lower pool.rs `blocking`).
    fn pool_blocking_reason(&self, tok: &Token, operand: Option<N<'a>>, captures: &[(String, String, Option<Type>)]) -> Option<String> {
        if !self.pool_is_lambda(operand) {
            return Some("its work is not a lambda written at the launch".to_string());
        }
        for (name, marker, t) in captures {
            if marker == "alias" || marker == "editable" {
                return Some(format!("it captures `{name}` as a loan, which never leaves its owner's thread"));
            }
            if let Some(why) = t.as_ref().and_then(|t| self.pool_crossing(t, false)) {
                return Some(format!("its capture `{name}` {why}"));
            }
        }
        let work = self.pool_calls.get(&(tok.line, tok.col)).and_then(|c| c.args.iter().find(|a| a.0 == "work")).map(|a| strip(&a.1).clone());
        if let Some(Type::Fn { ret, .. }) = work {
            if let Some(why) = self.pool_crossing(&ret, false) {
                return Some(format!("its result {why}"));
            }
        }
        None
    }

    /// Write the warnings for the launches of this module's bodies, in source order.
    pub fn pool_report(&mut self) {
        let errors: BTreeSet<usize> = self.dc.records.iter().filter(|r| r.code == "E-ASY-003").map(|r| r.line).collect();
        let mut launches = std::mem::take(&mut self.pool_launches);
        launches.sort_by_key(|l| (l.1.line, l.1.col));
        let mut named = BTreeSet::new();
        for (method, tok, operand, captures) in &launches {
            // a mixin's launch is noted in each class's view: named once
            if errors.contains(&tok.line) || !named.insert((tok.line, tok.col)) {
                continue;
            }
            let (why, what, pool, place) = if method == "launchParallel" && !self.pool_is_lambda(*operand) {
                (self.pool_parallel_reason(*operand), "this future", "parallel", "the CPU worker pool")
            } else {
                (self.pool_blocking_reason(tok, *operand, captures), "this work", "blocking", "the blocking pool")
            };
            let Some(why) = why else { continue };
            let reason = format!("`{method}` runs {what} on the scheduler's thread natively, not on {place}: {why}");
            let i = self.dc.rec_standing(
                CODE,
                format!("{reason}; it runs correctly, one task at a time with the scheduler's other tasks"),
                RULE,
                Some(tok),
                Json::obj([("pool", Json::str(pool)), ("reproduction", Json::str(&reason))]),
                "violated",
                None,
                false,
            );
            self.dc.records[i].severity = "warning";
        }
        self.pool_launches = launches;
    }
}
