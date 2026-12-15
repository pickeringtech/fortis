//! Function bodies: statements and expressions of the typed IR as Rust. Every local has a Rust form (an owned
//! binding, a shared reference or an exclusive reference), and every operand is converted to the form its use
//! needs: `&`, `&mut`, a copy of a trivial value, a move, or an explicit `.clone()` for a source `copy` (the only
//! clones the lowering emits, each attributed in the audit).

use std::collections::{HashMap, HashSet};

use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::intrinsics;
use crate::types::*;
use crate::{Audit, LowerError};

/// A `&{ ... }`, `&(|...|)` or `&(...)` borrows a temporary. Binding that borrow in a `let` drops the temporary at
/// the end of the statement (E0716). The owned value has to be bound, and the reference taken where it is used.
/// A place is `&name` (or a projection); that borrow outlives the call, so it is left as it is.
fn borrowed_temporary(code: &str) -> Option<&str> {
    let rest = code.strip_prefix('&')?.trim_start();
    match rest.chars().next() {
        Some('{' | '(' | '|') => Some(rest),
        _ => None,
    }
}

/// Whether a pattern can fail to match (a boxed class's contents then need a test, D-3).
fn refutable(p: &Pattern) -> bool {
    match p {
        Pattern::Wildcard | Pattern::Bind(_) | Pattern::Otherwise(_) => false,
        Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().any(|(_, sp)| refutable(sp)),
        Pattern::Tuple(ps) => ps.iter().any(refutable),
        _ => true,
    }
}

/// A pattern that binds nothing: every part is discarded. `..` with no name discards the rest.
fn pure_discard(p: &Pattern) -> bool {
    match p {
        Pattern::Wildcard | Pattern::Otherwise(None) => true,
        Pattern::Range { .. } => true, // a range pattern binds no name (9.8)
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => pure_discard(i),
        Pattern::Tuple(ps) => ps.iter().all(pure_discard),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().all(|(_, sp)| pure_discard(sp)),
        _ => false,
    }
}

/// Whether a by-value pattern takes ownership of some part of the scrutinee. `One { h: _ }` does not:
/// Rust leaves the scrutinee in place. A `Bind` does.
fn pattern_binds_owned(p: &Pattern) -> bool {
    match p {
        Pattern::Bind(_) | Pattern::Otherwise(Some(_)) => true,
        Pattern::Is { bind: Some(_), .. } => true,
        Pattern::Is { fields, bind: None, .. } => fields.iter().any(|(_, sp)| pattern_binds_owned(sp)),
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => pattern_binds_owned(i),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().any(|(_, sp)| pattern_binds_owned(sp)),
        Pattern::Tuple(ps) => ps.iter().any(pattern_binds_owned),
        _ => false,
    }
}

fn arms_bind_owned(arms: &[Arm]) -> bool {
    arms.iter().any(|a| pattern_binds_owned(&a.pattern))
}

/// A pattern that opens the scrutinee into fields or elements. A whole-value `_` does not.
/// `match move` of an opened pattern moves the value, so a field matched by `_` drops with the arm
/// (7.9, 9.8, D-315). A whole-value `_` leaves the local in place (D-300).
fn pattern_opens(p: &Pattern) -> bool {
    match p {
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => pattern_opens(i),
        Pattern::Is { fields, .. } => !fields.is_empty(),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => !fields.is_empty(),
        Pattern::Tuple(ps) => !ps.is_empty(),
        _ => false,
    }
}

/// The locals a pattern binds.
fn collect_binds(p: &Pattern, out: &mut Vec<LocalId>) {
    match p {
        Pattern::Bind(l) => out.push(*l),
        Pattern::Otherwise(Some(l)) => out.push(*l),
        Pattern::Is { fields, bind, .. } => {
            if let Some(l) = bind {
                out.push(*l);
            }
            fields.iter().for_each(|(_, sp)| collect_binds(sp, out));
        }
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => collect_binds(i, out),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().for_each(|(_, sp)| collect_binds(sp, out)),
        Pattern::Tuple(ps) => ps.iter().for_each(|sp| collect_binds(sp, out)),
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Owned,
    Ref,
    RefMut,
    /// a read parameter of a non-trivial optional type: `Option<&T>` (D-2)
    OptRef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// an owned value (moved, copied, or a trivial value read)
    Value,
    Ref,
    RefMut,
    /// text as `&str`
    Str,
    /// any form: a receiver, an operand of display or comparison
    Any,
}

/// A statement being lowered (5.7, 7.9): the block depth it sits in, the temporaries it owns, and what it has made
/// and not handed on so far, in creation order. An exit from inside it destroys `live` newest first, then the
/// locals of its block, as the interpreter and the VM do (D-918..D-920).
struct OpenStmt {
    depth: usize,
    temps: Vec<LocalId>,
    /// temporaries a `for` moved into its iterator: Rust owns them there, and the statement does not drop them
    skip: Vec<LocalId>,
    /// temporaries a field was moved out of: their other fields wait in hold slots, dropped with them
    split: HashSet<LocalId>,
    live: Vec<Live>,
}

/// One value a statement made and has not handed on: a temporary in its slot, or an operand evaluated into a
/// binding of its own (`__inflightN`), with the Rust that destroys it.
enum Live {
    Temp(LocalId),
    Flight(String, String),
    /// the current item of a `for` that owns its items (the binding's local, if it has one): destroyed untraced,
    /// unless the body moved it, as the interpreter destroys a loop binding (7.9; D-948)
    Item(String, Option<LocalId>),
}

pub struct FnGen<'p> {
    pub prog: &'p Program,
    pub f: &'p Function,
    pub names: Vec<String>,
    pub forms: Vec<Form>,
    pub is_try: bool,
    /// an `async` function: its result is `rt::task::Async<…>`, whose `Err` is the cancellation exit
    pub is_async: bool,
    /// the scope variable each open block declares (aligned with `defers`): its exit finishes the scope
    scopes: Vec<Option<String>>,
    /// aligned with `defers`. A quiet frame traces its live cleanups and does not emit `loans-end`: a match
    /// arm's bindings are not a block (7.9, 9.8).
    quiet: Vec<bool>,
    /// a `scope` statement's local, for the block about to be lowered
    pending_scope: Option<String>,
    /// locals of a scope's block declared before its task set (their `let` becomes an assignment), and those
    /// declarations: a task may borrow them, so they must outlive the set in Rust's drop order (D-10)
    deferred_lets: Vec<LocalId>,
    /// the locals a scope block declares before its task set and initialises with a pattern (D-10)
    deferred_binds: Vec<LocalId>,
    /// a local bound to an unawaited call of an async function, and that function: a launch of the local names its
    /// task, and finds its observation schema, by it (D-27)
    pub future_fns: HashMap<LocalId, String>,
    deferred_decls: Vec<String>,
    /// task locals that are later detached: launched with a future that owns what it holds
    detachable: std::collections::HashSet<LocalId>,
    /// set while lowering the initialiser of a detachable task's `let`
    pub launch_detachable: bool,
    /// set while lowering the closure handed to `launchBlocking`: it becomes an `async move` block (its body may
    /// reach `checkpoint()`, a cancellation point)
    pub closure_as_future: bool,
    /// set with `closure_as_future` for work on the blocking pool's threads: the block is made by a `move ||`
    /// closure that owns the captures, so the future is made on the pool thread and never crosses threads (D-1526)
    pub closure_as_constructor: bool,
    /// a closure whose result is a function type: Rust closures cannot return `impl Fn…`, so its result type is
    /// `Box<dyn Fn…>` and every value it returns is boxed (D-34: a lambda that returns a lambda)
    pub box_result: bool,
    /// Numbered alternatives of a callable result, represented inline (X-791).
    callable_choice: Option<usize>,
    /// A future returned by several `return`s: the next one's position and how many there are (D-1617).
    future_choice: Option<(usize, usize)>,
    /// the next block is a loop's body: each pass spends a step of a test case's budget (X-870)
    step_block: bool,
    pub test: bool,
    labels: usize,
    /// lets an awaited call borrows. The `await` places them around the poll: a block whose value was the
    /// future would drop them before the await (E0597).
    await_lets: Vec<String>,
    /// set while lowering an `await`, so a call's temporaries are recorded in `await_lets` instead of a block
    await_depth: u32,
    /// the label of the innermost value block (`give`) and catch handler (`recover`)
    give: Vec<String>,
    recover: Vec<String>,
    /// bindings a pattern needs as statements (payload fields of an `is` pattern), emitted at the arm's start
    arm_prelude: Vec<String>,
    /// conditions a pattern needs as the arm's guard (the refutable contents of a boxed class, D-3)
    arm_guards: Vec<String>,
    /// the bindings boxed class patterns make in the arm's prelude, and the outermost box (its name, the pattern of
    /// its contents, the guards of the boxes inside it, whether its own test was pushed): an arm's guard that reads
    /// those bindings runs inside that box's test, where they are references (D-3)
    boxed_locals: Vec<LocalId>,
    last_box: Option<(String, String, Vec<String>, bool)>,
    /// the borrow-only part of the arm prelude: a guard reads a boxed enum binding through the same dereference
    guard_prelude: Vec<String>,
    /// a nested pattern over a boxed field selects through a guard fragment: the dereferenced box and the
    /// pattern to match it with, outermost first (Rust patterns do not look inside a box). The guard fold
    /// applies that list in reverse, so the first fragment is the innermost `if let`: an inner binding is
    /// tested only after the outer fragment has bound it.
    pat_guards: Vec<(String, String)>,
    /// the pattern being generated matches by reference (the arm's bindings are `Form::Ref`)
    pat_ref: bool,
    /// the pattern currently being generated is the scrutinee of a guard fragment (`box.as_ref()`), so its
    /// bindings are references even when the arm itself consumes the enum
    in_guard: bool,
    /// locals the guard must read as `&T` (a boxed payload, or a binding introduced inside a guard fragment)
    guard_as_ref: Vec<LocalId>,
    /// the next closure literal takes these parameters by reference (a generic function type `fn(T) U`)
    closure_refs: Option<Vec<bool>>,
    /// for each closure parameter, whether the callee declares it with a type parameter (`fn(T) U`): such a
    /// parameter is exactly `&T` (a `String` element is `&String`, not `&str`)
    closure_generic: Option<Vec<bool>>,
    /// the value type of each open value block
    give_ty: Vec<Type>,
    /// the value type of each open `catch` (what its `recover` gives)
    recover_ty: Vec<Type>,
    recover_held: Vec<bool>,
    /// the Abandonable locals of each open block (abandoned when a failure leaves the function, 12.4)
    abandonable: Vec<Vec<LocalId>>,
    /// for each open block (aligned with `abandonable`): owned locals that own a cleanup, directly or through a
    /// field, payload or container. They are dropped with the block. The trace names only a class that itself
    /// declares `cleanup` (7.9, D-181).
    cleanups: Vec<Vec<LocalId>>,
    /// for each open block (aligned with `cleanups`): drops of fields a consuming pattern matched with `_`.
    /// They run after that frame's named bindings, in declaration order, and they emit no `drop` trace (7.9, 9.8).
    discards: Vec<Vec<String>>,
    /// `(field path, drop)` for the pattern currently being lowered. The path is the declaration index of
    /// each enclosing field, so a nested `_` sorts before a later sibling (7.9, 9.8).
    arm_discards: Vec<(Vec<u32>, String)>,
    /// declaration-index path of the pattern currently being lowered
    discard_ord: Vec<u32>,
    /// for each open block (aligned with `abandonable`): its deferred blocks' registration flags, with each body
    /// once the `defer` statement has been lowered (a defer textually after an exit cannot have run there)
    defers: Vec<Vec<(String, Option<String>)>>,
    /// the open loops: the Fortis label, the number of open blocks when the loop began, and the Rust label every
    /// loop gets (a `break` or `continue` inside a labeled value block or catch handler must name its loop: E0695)
    loops: Vec<(Option<String>, usize, String)>,
    /// the number of open blocks when each value block and each catch handler began
    give_depth: Vec<usize>,
    recover_depth: Vec<usize>,
    moved: HashSet<LocalId>,
    /// a local with a field moved or dropped. The parent is not dropped whole afterwards: that is a use of a
    /// partially moved value. The field drop already traced the destroyed field, and Rust drops a field that remains.
    partial: HashSet<LocalId>,
    /// a cleanup or function local that is moved on one path and left live on another. It is an `Option`, so the
    /// live path still drops it before an outer `defer` and a move on the other path leaves `None` (7.9, D-181).
    /// The `moved` set is flow-insensitive and would suppress that drop on every path. `Option` rather than
    /// `ManuallyDrop`: `take` on `ManuallyDrop` is unsafe, and the generated crate forbids unsafe code.
    manual: HashSet<LocalId>,
    /// the `manual` locals a closure edits, each with a Boolean beside it that says whether it holds a value: an exit
    /// asks before it destroys the closure, which still borrows the local itself (D-2304; `flagged_locals`)
    flagged: HashSet<LocalId>,
    /// the locals a closure edits. An exit cannot ask an optional one whether it holds a value before it destroys the
    /// closure, which may empty it: its `loans-end` is owed, and the value's drop pays it (D-2304)
    edited: HashSet<LocalId>,
    /// `let mut` bindings of a plain function given another function later, each with the function pointer type it
    /// is declared with (see `reassigned_fns`; D-965)
    reassigned: HashMap<LocalId, String>,
    /// `let mut` bindings of a function given a closure that captures (D-1101): each holds an inline choice of the
    /// functions it is given (`chosen_fns`), and the statement that gives each its variant
    chosen: HashMap<LocalId, usize>,
    chosen_at: HashMap<usize, usize>,
    /// bindings of an element of a list of functions (`let f = fs[i]`), each a loan of the element (see `lent_fns`)
    lent_fns: HashSet<LocalId>,
    /// `let mut` bindings of a text view that a later statement gives another view, each a `&str` (see `lent_views`)
    lent_views: HashSet<LocalId>,
    /// the collections this function fills with functions of different Rust types, and the functions given to them, by
    /// the expression's address (see `fn_lists`; D-1887)
    fn_lists: FnLists,
    /// the futures an `if` or `match` expression chooses between, by the expression's address: each one's place and how
    /// many there are (`future_items`; D-1852)
    future_items: HashMap<usize, (usize, usize)>,
    /// the type a call whose own type the IR leaves unknown (a `try` call bound to a typed `Outcome`) is used as,
    /// by the call expression's address: its callable result is adapted to it (X-1254)
    call_target: Option<(usize, Type)>,
    /// the depth of deferred blocks being lowered: a call inside one is not guarded (`unwind_guard`)
    in_defer: usize,
    /// bindings of an optional loan that may own the value they hold, decided as the program runs: an `if` that gives
    /// a loan on one branch and a value of its own on another, or a `let mut` given a value of its own later. Each is
    /// an `Option<rt::MaybeOwned<T>>`, read as the `Option<&T>` it lends and destroying only a value it owns
    /// (see `held_optionals`; D-361)
    held_opt: HashSet<LocalId>,
    /// the depth of `give` labels whose gives are held (`held_value` of an `if`)
    held_give_depth: Vec<usize>,
    /// initialisers of statement temporaries emitted while lowering the current statement, creation order (5.7).
    /// `hoist_owners` is the temporary each line declares. A nested statement leaves a temporary it does not own
    /// on this vec, so the statement that drops it declares it in that scope (7.9).
    hoist: Vec<String>,
    hoist_owners: Vec<LocalId>,
    /// statement temporaries already bound by a hoist: a second lowering of the same temporary (an intrinsic that
    /// renders an argument twice) names the local and does not evaluate it again (5.7)
    emitted_temps: Vec<LocalId>,
    /// the Rust of each statement temporary's value. The slot is `Option`, initialised where the operand is
    /// evaluated, so a skipped `&&`/`||` operand is never created and a second lowering initialises once (5.7)
    temp_inits: HashMap<LocalId, String>,
    /// statement temporaries that hold the `MaybeOwned` of an `or recover` whose try side succeeds with a loan
    /// (D-446): the slot owns the replacement its fallback made, and announces only that one when it drops
    mo_temps: HashSet<LocalId>,
    /// a `let` bound to a lent `??` that can give a value of its own (its fallback moved or made): the name of the
    /// `MaybeOwned` that holds that value beside the binding, so a move of the binding into a tuple moves what it
    /// owns with it (7.9; D-367)
    held: HashMap<LocalId, String>,
    /// statement temporaries whose non-copyable field move has already hoisted a hold slot per field (7.9).
    /// A tuple-element move uses the same set for its element slots (D-301).
    split_hoisted: HashSet<LocalId>,
    /// destruction of each statement being lowered, innermost last; a control transfer runs it before the jump
    transfer_drops: Vec<String>,
    in_transfer: bool,
    /// the statements being lowered, innermost last, each with what it has made and not handed on so far, in
    /// creation order: its statement temporaries and the operands in flight (a constructor's fields, a call's
    /// owned arguments, an aggregate's items). An exit destroys them newest first, before the locals of the block
    /// the statement sits in (5.7, 7.9, 11.3; D-916, D-918..D-920)
    open: Vec<OpenStmt>,
    /// operands already evaluated into a binding of their own, by expression identity (D-916)
    preset: HashMap<usize, String>,
    /// aggregates whose operands are being bound, so their own lowering is the ordinary one (D-916)
    binding_operands: HashSet<usize>,
    /// the operand bindings the aggregate's lowering used (D-916)
    preset_hits: HashSet<String>,
    pub audit: &'p mut Audit,
    pub fn_names: &'p HashMap<String, String>,
    pub errors: Vec<LowerError>,
}

/// A loan's inner type; any other type itself.
fn loan_inner(t: &Type) -> &Type {
    match t {
        Type::Loan { inner, .. } => inner.as_ref(),
        t => t,
    }
}

pub fn indent(s: &str, n: usize) -> String {
    let pad = "    ".repeat(n);
    s.lines().map(|l| if l.is_empty() { String::new() } else { format!("{pad}{l}") }).collect::<Vec<_>>().join("\n")
}

impl<'p> FnGen<'p> {
    pub fn new(prog: &'p Program, f: &'p Function, audit: &'p mut Audit, fn_names: &'p HashMap<String, String>) -> FnGen<'p> {
        let mut names = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        // `self` is the receiver only of a method generated in an impl block; elsewhere it is an ordinary parameter
        let receiver = fn_names.get(&f.name).map_or(false, |r| r.contains("::"));
        for (i, l) in f.locals.iter().enumerate() {
            let base = if l.kind == LocalKind::SelfParam && receiver { "self".to_string() } else { ident(&l.name) };
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            names.push(if *n == 1 || (l.kind == LocalKind::SelfParam && receiver) { base } else { format!("{base}_{i}") });
        }
        let mut forms = vec![Form::Owned; f.locals.len()];
        for p in &f.params {
            let t = &f.locals[p.local as usize].ty;
            forms[p.local as usize] = match p.mode {
                Mode::Owned => Form::Owned,
                Mode::Editable => Form::RefMut,
                Mode::Read => {
                    if matches!(strip(t), Type::Fn { kind, .. } if kind == "fn mut") {
                        Form::RefMut
                    } else if opt_read_inner(t, prog).is_some() {
                        Form::OptRef
                    } else if trivial(t, prog) || matches!(strip(t), Type::Fn { kind, .. } if kind != "fn") {
                        // `fn once` is passed by value. A plain `fn` is `&impl Fn` (see `fn_read_borrowed`).
                        Form::Owned
                    } else {
                        Form::Ref
                    }
                }
            };
            let loan_of_value = matches!(t, Type::Loan { inner, .. } if trivial(inner, prog));
            if matches!(t, Type::Loan { mode, .. } if mode == "editable") && !loan_of_value {
                forms[p.local as usize] = Form::RefMut;
            } else if matches!(t, Type::Loan { .. }) && !loan_of_value {
                forms[p.local as usize] = Form::Ref;
            }
        }
        let edited = f.body.as_ref().map(edited_by_closures).unwrap_or_default();
        let flagged = flagged_locals(prog, f, &edited);
        let manual = manual_locals(prog, f, &edited, &flagged);
        let reassigned = reassigned_fns(prog, f);
        let (chosen, chosen_at) = chosen_fns(prog, f, &reassigned);
        let held_opt = held_optionals(prog, f);
        let future_items = f.body.as_ref().map(crate::future_items).unwrap_or_default();
        let fn_lists = fn_lists(prog, f, &reassigned);
        let lent_fns = lent_fns(prog, f, &fn_lists);
        let lent_views = lent_views(prog, f);
        FnGen { prog, f, names, forms, is_try: f.is_try(), is_async: crate::cancellation::function(f), scopes: vec![None], quiet: vec![false], pending_scope: None, deferred_lets: vec![], deferred_binds: vec![], future_fns: HashMap::new(), deferred_decls: vec![], detachable: detached_tasks(f), launch_detachable: false, closure_as_future: false, box_result: false, callable_choice: None, step_block: false, test: f.label.starts_with("test "), labels: 0, await_lets: vec![], await_depth: 0, give: vec![], recover: vec![], arm_prelude: vec![], arm_guards: vec![], boxed_locals: vec![], last_box: None, guard_prelude: vec![], pat_guards: vec![], pat_ref: false, in_guard: false, guard_as_ref: vec![], closure_refs: None, closure_generic: None, give_ty: vec![], recover_ty: vec![], recover_held: vec![], abandonable: vec![vec![]], cleanups: vec![owned_cleanup_params(prog, f)], discards: vec![vec![]], arm_discards: vec![], discard_ord: vec![], defers: vec![vec![]], loops: vec![], give_depth: vec![], recover_depth: vec![], moved: Default::default(), partial: HashSet::new(), manual, flagged, edited, reassigned, chosen, chosen_at, lent_fns, lent_views, fn_lists, future_items, call_target: None, in_defer: 0, held_opt, held_give_depth: vec![], hoist: vec![], hoist_owners: vec![], emitted_temps: vec![], temp_inits: HashMap::new(), mo_temps: HashSet::new(), held: HashMap::new(), split_hoisted: HashSet::new(), transfer_drops: vec![], in_transfer: false, open: vec![], preset: HashMap::new(), binding_operands: HashSet::new(), preset_hits: HashSet::new(), audit, fn_names, errors: vec![], closure_as_constructor: false, future_choice: None }
    }

    pub fn err_pub(&mut self, line: u32, m: impl Into<String>) -> String {
        self.err(line, m)
    }

    fn err(&mut self, line: u32, m: impl Into<String>) -> String {
        self.errors.push(LowerError { function: self.f.name.clone(), line, message: m.into() });
        "todo!()".into()
    }

    fn label(&mut self) -> String {
        self.labels += 1;
        format!("'v{}", self.labels)
    }

    /// A loop's Rust label: its Fortis label, or a fresh one.
    fn loop_label(&mut self, label: &Option<String>) -> String {
        match label {
            Some(l) => format!("'{}", ident(l)),
            None => {
                self.labels += 1;
                format!("'l{}", self.labels)
            }
        }
    }

    fn ty(&self, t: &Type) -> String {
        rust_ty(t, self.prog)
    }

    fn local_ty(&self, l: LocalId) -> &Type {
        &self.f.locals[l as usize].ty
    }

    // ---- places -----------------------------------------------------------------------------------------------

    /// The type of a member of a value of type `t`.
    fn member_ty(&self, t: &Type, f: &str) -> Type {
        let s = strip(t);
        if let Type::Tuple(ts) = s {
            return f.parse::<usize>().ok().and_then(|i| ts.get(i).cloned()).unwrap_or_else(|| fortis_types::types::unknown(""));
        }
        if let Type::Record(fs) = s {
            return fs.iter().find(|(n, _)| n == f).map(|(_, ty)| ty.clone()).unwrap_or_else(|| fortis_types::types::unknown(""));
        }
        let n = name_of(s).unwrap_or("");
        if n == "Shared" {
            return args_of(s).first().map(|inner| self.member_ty(inner, f)).unwrap_or_else(|| fortis_types::types::unknown(""));
        }
        match self.prog.type_def(n).map(|d| &d.kind) {
            Some(TypeKind::Class { fields }) => fields.iter().find(|x| x.name == f).map(|x| x.ty.clone()).unwrap_or_else(|| fortis_types::types::unknown("")),
            // a newtype of a class has its representation's fields, and is that class in Rust (D-1141)
            Some(TypeKind::Newtype { repr }) => self.member_ty(repr, f),
            _ => fortis_types::types::unknown(""),
        }
    }

    /// Runtime failure metadata is stored as static str, unlike a Fortis owned text value.
    fn failure_static_text(&self, ty: &Type, field: &str) -> bool {
        matches!(field, "code" | "identity" | "origin") && rust_ty(strip(ty), self.prog) == "rt::Failure"
    }

    fn seed_context_field(&self, _ty: &Type, _field: &str) -> Option<String> { None }

    /// The Rust path of a place (auto-deref reaches through references; a Shared value is read through).
    pub fn place(&self, p: &Place) -> String {
        self.place_rw(p, false)
    }

    fn place_rw(&self, p: &Place, write: bool) -> String {
        let mut s = if self.held_opt.contains(&p.local) && !write {
            // a binding that may own its value lends it as the optional loan its type says (D-361)
            format!("{}.as_deref()", self.names[p.local as usize])
        } else if self.manual.contains(&p.local) {
            let n = &self.names[p.local as usize];
            if write { format!("{n}.as_mut().unwrap()") } else { format!("{n}.as_ref().unwrap()") }
        } else {
            self.names[p.local as usize].clone()
        };
        let mut t = self.f.locals[p.local as usize].ty.clone();
        for pr in &p.proj {
            match pr {
                Proj::Field(f) => {
                    // a field of an optional: only reachable where the checker narrowed it to present
                    if let Type::Optional(inner) = strip(&t).clone() {
                        s = format!("{s}.{}().unwrap()", if write { "as_mut" } else { "as_ref" });
                        t = *inner;
                    }
                    if name_of(&t) == Some("Shared") {
                        // read only: a `Shared[T]` lends `&T` (7.8); the checkers allow no write through one
                        s = format!("{s}.read()");
                    }
                    if let Some(refusal) = self.seed_context_field(&t, f) {
                        s = refusal;
                    } else {
                        s.push('.');
                        s.push_str(&ident(f));
                        if name_of(&t).is_some_and(|n| crate::completed_fields(self.prog, n)) { s = format!("(*{s})"); }
                    }
                    t = self.member_ty(&t, f);
                }
                Proj::Tuple(i) => {
                    s.push_str(&format!(".{i}"));
                    t = self.member_ty(&t, &i.to_string());
                }
                // checked, as on the interpreter and the VM (D-1880)
                Proj::Index(i) => s.push_str(&format!("[rt::collections::Slot({i})]")),
                // a marked place's variable index: the value its local holds where the place is read (7.2; D-2545)
                Proj::IndexLocal(l) => {
                    let ix = self.place_rw(&Place { local: *l, proj: vec![] }, false);
                    s.push_str(&format!("[rt::collections::Slot(i64::from(({ix}).clone()))]"));
                    t = self.member_ty(&t, "0");
                    continue;
                }
            }
        }
        s
    }

    /// An assignable place: a whole exclusive reference is written through.
    fn lvalue(&self, p: &Place) -> String {
        if p.proj.is_empty() && self.forms[p.local as usize] == Form::RefMut {
            return format!("*{}", self.names[p.local as usize]);
        }
        self.place_rw(p, true)
    }

    /// The declared type of a place (its local's type through its projections). A field of an optional is
    /// reached only where that optional was narrowed, so the projection sees the inner type, as `place` does.
    fn place_ty(&self, p: &Place) -> Type {
        let mut t = self.f.locals[p.local as usize].ty.clone();
        for pr in &p.proj {
            if let Proj::Field(_) = pr {
                if let Type::Optional(inner) = strip(&t).clone() {
                    t = *inner;
                }
            }
            t = match pr {
                Proj::Field(f) => self.member_ty(&t, f),
                Proj::Tuple(i) | Proj::Index(i) => self.member_ty(&t, &i.to_string()),
                Proj::IndexLocal(_) => self.member_ty(&t, "0"),
            };
        }
        t
    }

    /// A lent `??` of a non-trivial value as the value the statement holds (D-246): a `Cow<str>` for text, a
    /// `MaybeOwned` otherwise, holding the present value as the left side gives it (a loan, or the copy `m.get(k)`
    /// makes) or the fallback (a place lent, a new value owned). The fallback runs only in the `None` arm (5.7). A
    /// fallback that is itself a lent `??` is that `??`'s own `Cow` or `MaybeOwned`, held in the arm as it is: a
    /// borrow of it there would end with the arm (rustc E0716; D-339).
    /// A lent `??` whose sides are both borrowed, a loan on the left (`xs.get(0)`, an `Option<&T>`) and a place or
    /// another such `??` on the right, is a reference into what they borrow, with no value of the statement's own: it
    /// can outlive the statement, as the value an `if` expression gives (`give xs.get(0) ?? alias d`; D-345). None
    /// when either side may make a value.
    fn lent_coalesce_ref(&mut self, a: &Expr, b: &Expr, ty: &Type) -> Option<String> {
        if !matches!(strip(&a.ty), Type::Optional(i) if i.is_loan()) {
            return None;
        }
        let text = matches!(ty, Type::Loan { inner, .. } if is_string(inner, self.prog));
        let fb = match &b.kind {
            _ if name_of(&b.ty) == Some("Never") => self.expr(b, Want::Value),
            ExprKind::Const(Const::Str(s)) if text => format!("{s:?}"),
            ExprKind::Place(_, Use::Read | Use::Alias) if text => format!("AsRef::<str>::as_ref({})", self.expr(b, Want::Str)),
            ExprKind::Place(_, Use::Read | Use::Alias) => self.expr(b, Want::Ref),
            ExprKind::Coalesce(ba, bb) if lent_coalesce_ty(&b.ty, self.prog) => {
                // a nested `??` qualifies only when it is itself wholly borrowed; nothing is lowered before that is known
                if !matches!(strip(&ba.ty), Type::Optional(i) if i.is_loan()) || !wholly_borrowed(bb, self.prog) {
                    return None;
                }
                self.lent_coalesce_ref(ba, bb, &b.ty)?
            }
            _ => return None,
        };
        let l = self.expr(a, Want::Value);
        Some(if text {
            format!("(match {l} {{ Some(__v) => AsRef::<str>::as_ref(__v), None => {fb} }})")
        } else {
            format!("(match {l} {{ Some(__v) => __v, None => {fb} }})")
        })
    }

    /// Whether an expression of text gives a loan natively (`&str`): a read of a binding or parameter held as a
    /// reference, or a value whose type is a loan (D-3053).
    fn lends_text(&self, x: &Expr) -> bool {
        match &x.kind {
            ExprKind::Place(p, Use::Read | Use::Alias) if p.proj.is_empty() => matches!(self.forms[p.local as usize], Form::Ref | Form::RefMut),
            ExprKind::Const(_) => false,
            _ => x.ty.is_loan() && is_string(&x.ty, self.prog),
        }
    }

    /// Whether the left side of a lent `??` reads an optional that native code holds as its own `Option<T>` in a place
    /// (a field or an element reached through a loan, or a local the statement does not move): matched as it is, its
    /// present value would be moved out of the place, which the program only lends (D-2740). Not a place whose
    /// optional is already a loan (`Option<&T>`: an optional read parameter, an optional loan), nor a held local.
    fn lent_optional_place(&self, a: &Expr) -> bool {
        let ExprKind::Place(p, Use::Read | Use::Alias) = &a.kind else { return false };
        let owned_optional = |t: &Type| matches!(strip(t), Type::Optional(i) if !i.is_loan() && !trivial(i, self.prog));
        if !owned_optional(&a.ty) || !owned_optional(&self.place_ty(p)) {
            return false;
        }
        if p.proj.is_empty() {
            let l = &p.local;
            return self.forms[*l as usize] == Form::Owned && !self.manual.contains(l) && !self.held_opt.contains(l) && !self.held.contains_key(l);
        }
        true
    }

    /// Whether a lent `??` (of a value that is not text) can give a value of its own: its fallback is moved or made,
    /// so its result is a `MaybeOwned` that owns the fallback when it is taken. Not when both sides are borrowed (a
    /// reference into them) or the left side is an optional read parameter (lowered on its own).
    fn holds_fallback(&self, a: &Expr, b: &Expr, ty: &Type) -> bool {
        lent_coalesce_ty(ty, self.prog)
            && !matches!(ty, Type::Loan { inner, .. } if is_string(inner, self.prog))
            && !matches!(&a.kind, ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef)
            && !(matches!(strip(&a.ty), Type::Optional(i) if i.is_loan()) && wholly_borrowed(b, self.prog))
    }

    /// A part of a tuple literal. A lent `??` that can give a value of its own is held in the tuple as its
    /// `MaybeOwned`, and a `let` bound to one moves its holder in, so the tuple owns that value and destroys it with
    /// its other parts, in element order, as the interpreter and the VM do; a loan stays a reference (7.9; D-367).
    fn tuple_part(&mut self, x: &Expr) -> String {
        match &x.kind {
            ExprKind::Coalesce(a, b) if self.holds_fallback(a, b, &x.ty) => self.lent_coalesce(a, b, &x.ty),
            ExprKind::Place(p, Use::Move) if p.proj.is_empty() && self.held.contains_key(&p.local) => {
                // the holder goes with the binding: its block no longer destroys it (D-380)
                self.moved.insert(p.local);
                self.held[&p.local].clone()
            }
            // `present(…)` of either: the optional holds it
            ExprKind::Present(i) if matches!(&i.kind, ExprKind::Coalesce(a, b) if self.holds_fallback(a, b, &i.ty))
                || matches!(&i.kind, ExprKind::Place(p, Use::Move) if p.proj.is_empty() && self.held.contains_key(&p.local)) =>
            {
                format!("Some({})", self.tuple_part(i))
            }
            _ => self.expr(x, Want::Value),
        }
    }

    fn lent_coalesce(&mut self, a: &Expr, b: &Expr, ty: &Type) -> String {
        let l = self.expr(a, Want::Value);
        // an optional the left side reads in place (`r.code ?? "-"`, `r` a loop's element or a read parameter) is lent
        // as it is matched: its present value is a loan of the place, never moved out of it (rustc E0507; D-2740)
        let l = if self.lent_optional_place(a) { format!("{l}.as_ref()") } else { l };
        let place = matches!(b.kind, ExprKind::Place(_, Use::Read | Use::Alias));
        let nested = match &b.kind {
            ExprKind::Coalesce(ba, bb) if lent_coalesce_ty(&b.ty, self.prog) => Some(self.lent_coalesce(ba, bb, &b.ty)),
            _ => None,
        };
        if matches!(ty, Type::Loan { inner, .. } if is_string(inner, self.prog)) {
            let fb = match (&b.kind, nested) {
                (_, Some(n)) => n,
                (ExprKind::Const(Const::Str(s)), None) => format!("std::borrow::Cow::Borrowed({s:?})"),
                _ if place => format!("std::borrow::Cow::Borrowed(AsRef::<str>::as_ref({}))", self.expr(b, Want::Str)),
                _ => format!("std::borrow::Cow::<str>::from({})", self.expr(b, Want::Value)),
            };
            return format!("(match {l} {{ Some(__v) => std::borrow::Cow::<str>::from(__v), None => {fb} }})");
        }
        let fb = match nested {
            Some(n) => n,
            None if place || matches!(b.kind, ExprKind::Temp { .. }) => format!("rt::MaybeOwned::Borrowed({})", self.expr(b, Want::Ref)),
            None => format!("rt::MaybeOwned::Owned({})", self.expr(b, Want::Value)),
        };
        format!("(match {l} {{ Some(__v) => rt::IntoMaybeOwned::into_maybe_owned(__v), None => {fb} }})")
    }

    /// Keep ownership at each recovery join, including nested replacements. No branch borrows
    /// a holder created inside that branch: the holder itself reaches the enclosing owner.
    fn holder_value(&mut self, e: &Expr, inner: &Type) -> String {
        if recovery_holder_inner(e, self.prog).is_some() {
            return self.recovery_holder(e);
        }
        if let ExprKind::Coalesce(a, b) = &e.kind {
            if lent_coalesce_ty(&e.ty, self.prog) { return self.lent_coalesce(a, b, &e.ty); }
        }
        if let ExprKind::Place(p, Use::Move) = &e.kind {
            if p.proj.is_empty() && self.held.contains_key(&p.local) { return self.tuple_part(e); }
        }
        let borrowed = matches!(e.kind, ExprKind::Place(_, Use::Read | Use::Alias)) || e.ty.is_loan();
        let value = self.expr(e, if borrowed { Want::Ref } else { Want::Value });
        let holder = if is_string(inner, self.prog) { "std::borrow::Cow" } else { "rt::MaybeOwned" };
        let variant = if borrowed { "Borrowed" } else { "Owned" };
        format!("{holder}::{variant}({value})")
    }

    fn recovery_holder(&mut self, e: &Expr) -> String {
        let inner = recovery_holder_inner(e, self.prog).unwrap();
        let holder = if is_string(&inner, self.prog) { "std::borrow::Cow" } else { "rt::MaybeOwned" };
        match &e.kind {
            ExprKind::OrRecover(a, b) => {
                let value = self.expr(a, Want::Value);
                let fallback = self.holder_value(b, &inner);
                format!("(match {value} {{ Ok(__v) => {holder}::Borrowed(__v), Err(_) => {fallback} }})")
            }
            ExprKind::Catch { value, bind, handler } => {
                let value = self.expr(value, Want::Value);
                let label = self.label();
                self.recover.push(label.clone());
                self.recover_ty.push(e.ty.clone());
                self.recover_held.push(true);
                self.recover_depth.push(self.defers.len());
                let body = self.block_stmts(handler);
                self.recover_depth.pop();
                self.recover_held.pop();
                self.recover_ty.pop();
                self.recover.pop();
                format!("(match {value} {{ Ok(__v) => {holder}::Borrowed(__v), Err({}) => {label}: {{\n{}\n}} }})", self.binding(*bind), indent(&body, 1))
            }
            _ => unreachable!(),
        }
    }

    fn place_expr(&mut self, p: &Place, u: Use, ty: &Type, want: Want, line: u32) -> String {
        if want == Want::Value {
            if let Some(Proj::Field(field)) = p.proj.last() {
                let mut receiver = p.clone();
                receiver.proj.pop();
                if self.failure_static_text(&self.place_ty(&receiver), field) {
                    return format!("{}.to_string()", self.place(p));
                }
            }
        }
        // a read of an optional the checker narrowed to present (`if v != null`): its value
        let declared = self.place_ty(p);
        if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef {
            return self.opt_ref_read(p, u, ty, want, line);
        }
        // `copy v` of a local holding an optional loan (`let v = xs.get(0)`, an `Option<&T>`) copies the value it
        // lends, narrowed to present or not, as for an optional read parameter (7.5; D-341)
        if p.proj.is_empty() && u == Use::Copy && want == Want::Value && self.forms[p.local as usize] == Form::Owned {
            if let Type::Optional(i) = strip(&declared) {
                if matches!(&**i, Type::Loan { inner, .. } if !trivial(inner, self.prog)) {
                    return self.opt_ref_read(p, u, ty, want, line);
                }
            }
        }
        // a branch-moved cleanup is `Option<T>`: a move takes the inner value, and a read borrows it.
        // `Want::Any` must not move it except on `Use::Move` (a launch records no move of its own).
        if p.proj.is_empty() && self.manual.contains(&p.local) {
            // the local is an optional the checker narrowed to present: its value is inside the one `manual` holds
            let layers = fortis_mir::build::optional_depth(&declared).saturating_sub(fortis_mir::build::optional_depth(ty));
            if layers > 0 && fortis_types::types::known(ty) && name_of(ty) != Some("Never") {
                return self.manual_narrowed(p.local, u, ty, want, layers, line);
            }
            return self.manual_use(p.local, u, ty, want, line);
        }
        // A field or tuple element of a statement temporary is an `Option` slot filled by the discard that
        // precedes this use (7.9). A read or a copy borrows the parent, so cleanup still sees that part. A move
        // stashes every part and the statement drops what remains, after the consumer. Moving `.0` out of the
        // slot's shared borrow is rejected by rustc (E0507); the stash takes the owned tuple once.
        if self.temp_inits.contains_key(&p.local) {
            // the whole temporary read through a loan (`make()?.get(k)` matches on it, D-2055): it stays in its slot,
            // and the statement drops it after the consumer (7.9)
            if p.proj.is_empty() && matches!(u, Use::Read | Use::Alias) && !self.mo_temps.contains(&p.local) {
                let n = self.names[p.local as usize].clone();
                return match want {
                    Want::Value if trivial(ty, self.prog) => format!("(*{n}.as_ref().unwrap())"),
                    Want::RefMut => format!("{n}.as_mut().unwrap()"),
                    _ => format!("{n}.as_ref().unwrap()"),
                };
            }
            if p.proj.len() == 1 {
                if let Proj::Field(f) = &p.proj[0] {
                    return self.temp_field_use(p.local, f, u, ty, want, line);
                }
            }
            if !p.proj.is_empty() && p.proj.iter().all(|pr| matches!(pr, Proj::Tuple(_))) {
                return self.temp_tuple_use(p, u, ty, want, line);
            }
        }
        let layers = fortis_mir::build::optional_depth(&declared).saturating_sub(fortis_mir::build::optional_depth(ty));
        if layers > 0 && fortis_types::types::known(ty) && name_of(ty) != Some("Never") {
            let code = self.place(p);
            let form = self.forms[p.local as usize];
            let mut base = if p.proj.is_empty() && form != Form::Owned { format!("(*{code})") } else { code };
            for _ in 1..layers {
                base = if matches!(u, Use::Move) || trivial(ty, self.prog) { format!("{base}.unwrap()") }
                    else { format!("{base}.as_ref().unwrap()") };
            }
            if u == Use::Move && matches!(want, Want::Value | Want::Any) {
                self.note_narrowed_move(p);
                return format!("{base}.unwrap()");
            }
            if u == Use::Copy && want == Want::Value && !trivial(ty, self.prog) {
                self.audit.clone_at(&self.f.name, line, "copy");
                return format!("{base}.as_ref().unwrap().clone() /* copy */");
            }
            return match want {
                Want::Ref | Want::Str => format!("{base}.as_ref().unwrap()"),
                Want::RefMut => format!("{base}.as_mut().unwrap()"),
                _ if trivial(ty, self.prog) => format!("{base}.unwrap()"),
                _ => format!("{base}.as_ref().unwrap()"),
            };
        }
        let form = self.forms[p.local as usize];
        let whole = p.proj.is_empty();
        let code = self.place(p);
        let triv = trivial(ty, self.prog);
        // a tuple's element whose type is a loan is a reference, or the `MaybeOwned` of a lent `??` the tuple holds
        // (D-367): read through `&*`, it is the reference either way, and an optional one through `as_deref()`
        let element_loan = |t: &Type| matches!(t, Type::Loan { inner, .. } if !is_string(inner, self.prog) && !trivial(inner, self.prog)) && !loan_is_value(t, self.prog);
        let element = !whole && matches!(want, Want::Value | Want::Any) && matches!(p.proj.last(), Some(Proj::Tuple(_)));
        let code = if element && matches!(u, Use::Read | Use::Copy) && element_loan(strip(&declared)) {
            format!("(&*{code})")
        } else if element && u == Use::Read && matches!(strip(&declared), Type::Optional(i) if element_loan(i)) {
            format!("{code}.as_deref()")
        } else {
            code
        };
        match want {
            Want::Value => match u {
                Use::Copy => {
                    if triv {
                        return if whole && form != Form::Owned { format!("(*{code})") } else { code };
                    }
                    self.audit.clone_at(&self.f.name, line, "copy");
                    if is_string(ty, self.prog) {
                        format!("{code}.to_string() /* copy */")
                    } else {
                        format!("{code}.clone() /* copy */")
                    }
                }
                Use::Alias => {
                    if whole && form != Form::Owned {
                        code
                    } else if matches!(want, Want::Value) && (trivial(ty, self.prog) || loan_is_value(ty, self.prog)) {
                        // a loan of a value-like place (a capability handle, a trivial value) is the value itself
                        code
                    } else {
                        format!("&{code}")
                    }
                }
                Use::Editable => {
                    if whole && form == Form::RefMut {
                        code
                    } else {
                        format!("&mut {code}")
                    }
                }
                Use::Move | Use::Read => {
                    // a by-value read of an owned function (`owned fn`, `fn once`, `fn mut`) moves it in Rust.
                    // A read-mode plain `fn` is borrowed instead (`fn_read_borrowed`), so that pass is not recorded
                    // and the caller's block still destroys the closure (7.9, D-181). A manual local is taken by
                    // `manual_use` instead.
                    let fn_by_value = u == Use::Read && whole && form == Form::Owned && matches!(strip(ty), Type::Fn { .. });
                    if (u == Use::Move || fn_by_value) && whole && !self.manual.contains(&p.local) {
                        self.moved.insert(p.local);
                    }
                    // a field move (a move-spread's untaken field, or a field the target keeps) leaves the parent
                    // partially moved. The block exit must not drop the parent after that (E0382).
                    if u == Use::Move && !whole {
                        self.partial.insert(p.local);
                    }
                    if triv && whole && form != Form::Owned {
                        format!("(*{code})")
                    } else if u == Use::Read && whole && name_of(strip(ty)) == Some("MutexGuard") && !crate::types::user_type("MutexGuard", self.prog) {
                        // a guard read as a value (`recover g`) is another loan of the locked value: the guard that
                        // took the lock keeps it, and the program goes on using it (12.7; D-1067)
                        format!("{code}.alias()")
                    } else if u == Use::Read && (!whole || form != Form::Owned) && matches!(strip(ty), Type::TypeParam(_)) && !self.f.has("noalloc") {
                        // a generic value read through a loan where a value is wanted (`return b` for `b: T`, which
                        // the checker admits since `T` may be any type): its clone, the value a read loan shows (D-82)
                        self.audit.clone_at(&self.f.name, line, "generic value");
                        format!("{code}.clone()")
                    } else {
                        code
                    }
                }
            },
            Want::Ref | Want::Str => {
                if whole && form != Form::Owned {
                    if form == Form::RefMut {
                        format!("&*{code}")
                    } else {
                        code
                    }
                } else {
                    format!("&{code}")
                }
            }
            Want::RefMut => {
                if whole && form == Form::RefMut {
                    format!("&mut *{code}")
                } else {
                    format!("&mut {code}")
                }
            }
            Want::Any => {
                if triv && whole && form != Form::Owned {
                    format!("(*{code})")
                } else {
                    code
                }
            }
        }
    }

    /// The async function whose future a local now holds: a direct call of it, or the future of another local moved
    /// or read into it (D-27).
    fn note_future(&mut self, local: LocalId, init: &Expr) {
        let maker = match &init.kind {
            ExprKind::Call { callee: Callee::Func(g), .. } if self.prog.function(g).map_or(false, |fd| fd.has("async")) => Some(g.clone()),
            ExprKind::Place(p, _) if p.proj.is_empty() => self.future_fns.get(&p.local).cloned(),
            _ => None,
        };
        match maker {
            Some(g) => {
                self.future_fns.insert(local, g);
            }
            None => {
                self.future_fns.remove(&local);
            }
        }
    }

    /// The statement that records whether a `flagged` local holds a value, and nothing for any other local.
    fn note_held(&self, local: LocalId, held: bool) -> String {
        if self.manual.contains(&local) && self.flagged.contains(&local) { format!("{} = {held}; ", held_flag(local)) } else { String::new() }
    }

    /// What the drop of an optional that a closure edits runs first: it pays the `loans-end` its block's exit owes. None for
    /// a local of any other kind, or one that holds nothing now.
    fn pays_loans_end(&self, local: LocalId) -> Option<String> {
        let gone = self.moved.contains(&local) && !self.manual.contains(&local) || self.partial.contains(&local);
        let optional = matches!(strip(&self.f.locals[local as usize].ty), Type::Optional(i) if !i.is_loan() && crate::declares_cleanup(self.prog, i));
        (optional && !gone && self.edited.contains(&local) && self.forms[local as usize] == Form::Owned).then(|| "rt::trace::pay_loans_end(); ".to_string())
    }

    /// Read or move a local stored as `Option<T>` (see `manual`).
    fn manual_use(&mut self, local: LocalId, u: Use, ty: &Type, want: Want, line: u32) -> String {
        let name = self.names[local as usize].clone();
        let take = format!("{name}.take().unwrap()");
        let take = match self.note_held(local, false) { gone if gone.is_empty() => take, gone => format!("{{ {gone}{take} }}") };
        match (want, u) {
            (_, Use::Move) => take,
            (Want::Value, Use::Copy) => {
                self.audit.clone_at(&self.f.name, line, "copy");
                if is_string(ty, self.prog) {
                    format!("{name}.as_ref().unwrap().to_string() /* copy */")
                } else {
                    format!("{name}.as_ref().unwrap().clone() /* copy */")
                }
            }
            (Want::Value, Use::Read) if !trivial(ty, self.prog) => take,
            (Want::Value, Use::Read) => format!("*{name}.as_ref().unwrap()"),
            // an editable use reborrows mutably whatever form is wanted: a receiver of a mutating method (`push`)
            // asks for any form (D-949: a `List[T]` local moved on one path is `Option` too)
            (Want::Value | Want::Any, Use::Editable) | (Want::RefMut, _) => format!("{name}.as_mut().unwrap()"),
            (Want::Value, Use::Alias) | (Want::Ref, _) | (Want::Str, _) | (Want::Any, _) => format!("{name}.as_ref().unwrap()"),
        }
    }

    /// A whole optional moved out by a narrowed use, on a straight line (a move on one path only is `manual`): a later exit
    /// destroys nothing here, as after any other move (D-2302). One that a branch gives another value may hold it or not
    /// at that exit: its move is not recorded, and rustc refuses it.
    fn note_narrowed_move(&mut self, p: &Place) {
        let gives = |s: &Stmt| matches!(&s.kind, StmtKind::Assign { place, .. } if place.proj.is_empty() && place.local == p.local);
        let (mut anywhere, mut straight) = (0, 0);
        if let Some(b) = &self.f.body {
            crate::visit_block_with(b, &mut |_| {}, &mut |s| anywhere += gives(s) as usize);
            straight = b.stmts.iter().filter(|s| gives(s)).count();
        }
        if p.proj.is_empty() && self.forms[p.local as usize] == Form::Owned && anywhere == straight {
            self.moved.insert(p.local);
        }
    }

    /// A local moved on a straight line and given another value on one holds a value again: an exit from here on destroys
    /// it in its turn, in reverse order of initialisation, and not at Rust's own scope end, after the block's other locals
    /// (7.9; D-2303). Only the function's own block is a straight line: a value a branch gives may be there or not.
    fn note_given_again(&mut self, local: LocalId) {
        if self.defers.len() == 2 {
            self.moved.remove(&local);
        }
    }

    /// `manual_use` of an optional narrowed to present through `layers` of it (`if last != null { let c = move last }`): the
    /// value inside, moved out, copied or lent (D-2302).
    fn manual_narrowed(&mut self, local: LocalId, u: Use, ty: &Type, want: Want, layers: usize, line: u32) -> String {
        let name = self.names[local as usize].clone();
        let through = |by: &str| format!("{name}.{by}().unwrap(){}", format!(".{by}().unwrap()").repeat(layers));
        match (want, u) {
            (_, Use::Move) => format!("{name}.take().unwrap(){}", ".unwrap()".repeat(layers)),
            _ if trivial(ty, self.prog) && !matches!(want, Want::Ref | Want::RefMut) => format!("*{}", through("as_ref")),
            (Want::Value, Use::Copy) => {
                self.audit.clone_at(&self.f.name, line, "copy");
                format!("{}.clone() /* copy */", through("as_ref"))
            }
            (Want::Value, Use::Read) => format!("{name}.take().unwrap(){}", ".unwrap()".repeat(layers)),
            (Want::Value | Want::Any, Use::Editable) | (Want::RefMut, _) => through("as_mut"),
            _ => through("as_ref"),
        }
    }

    /// A read of an optional read parameter, which is `Option<&T>` (D-2). Narrowed to present (`if v != null`), it is
    /// the `&T`; otherwise the `Option<&T>` itself, whatever form is wanted (it is `Copy`, and matching, testing for
    /// null and lending it on take it as it is); a `copy` builds an owned `T` or `T?`.
    fn opt_ref_read(&mut self, p: &Place, u: Use, ty: &Type, want: Want, line: u32) -> String {
        let code = self.place(p);
        let layers = fortis_mir::build::optional_depth(&self.place_ty(p))
            .saturating_sub(fortis_mir::build::optional_depth(ty));
        let copy = u == Use::Copy && want == Want::Value;
        if copy {
            self.audit.clone_at(&self.f.name, line, "copy");
        }
        if layers > 0 && fortis_types::types::known(ty) && name_of(ty) != Some("Never") {
            let mut value = format!("{code}.unwrap()");
            for _ in 1..layers { value = format!("{value}.as_ref().unwrap()"); }
            return if copy && is_string(ty, self.prog) { format!("{value}.to_string() /* copy */") }
                else if copy { format!("{value}.clone() /* copy */") }
                else { value };
        }
        match copy {
            true if matches!(strip(ty), Type::Optional(i) if is_string(i, self.prog)) => format!("{code}.map(|v| v.to_string()) /* copy */"),
            true => format!("{code}.cloned() /* copy */"),
            false => code,
        }
    }

    /// An argument for an optional read parameter, which is `Option<&T>` (D-2): a present value is lent (`Some(&x)`),
    /// `null` is `None`, such a parameter passes itself on, and any other optional is lent with `as_ref`.
    fn opt_read_arg(&mut self, e: &Expr, inner: &Type) -> String {
        let text = is_string(inner, self.prog);
        match &e.kind {
            ExprKind::Present(x) => {
                if matches!(strip(inner), Type::Dynamic(_)) {
                    let arg = Arg { param: "value".into(), mode: Mode::Read, value: (**x).clone() };
                    return format!("Some({})", self.arg(&arg, Some(inner)));
                }
                if text {
                    let v = self.expr(x, Want::Str);
                    format!("Some(AsRef::<str>::as_ref({v}))")
                } else {
                    format!("Some({})", self.expr(x, Want::Ref))
                }
            }
            ExprKind::Const(Const::Null) => "None".into(),
            ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef
                && fortis_mir::build::optional_depth(&self.place_ty(p)) == fortis_mir::build::optional_depth(&e.ty) => self.place(p),
            // an optional loan of a value that is not trivial (`xs.get(0)`, `m.get(k)`, a binding of one) is already
            // `Option<&T>`: it passes on as it is (D-338). A guard declared `from` its mutex is owned by its binding
            // (7.7), so it is lent below with `as_ref` (D-891)
            _ if !text && matches!(&e.ty, Type::Optional(i) if matches!(&**i, Type::Loan { inner: li, .. } if !trivial(li, self.prog) && !is_string(li, self.prog) && name_of(li) != Some("MutexGuard"))) => {
                self.expr(e, Want::Any)
            }
            // an optional loan of text lent to a parameter whose present type is a type parameter (`Optional.map`,
            // X-479) is `Option<&String>` already
            _ if !text && crate::types::opt_loan_text(&e.ty, self.prog) => self.expr(e, Want::Any),
            // a present value the call did not wrap (a closure call's arguments are not coerced)
            _ if fortis_types::types::known(&e.ty) && !matches!(strip(&e.ty), Type::Optional(_)) => {
                if text {
                    let v = self.expr(e, Want::Str);
                    format!("Some(AsRef::<str>::as_ref({v}))")
                } else {
                    format!("Some({})", self.expr(e, Want::Ref))
                }
            }
            _ => {
                let v = self.expr(e, Want::Any);
                if text || matches!(strip(inner), Type::Dynamic(_)) {
                    format!("({v}).as_deref()")
                } else {
                    format!("({v}).as_ref()")
                }
            }
        }
    }

    // ---- expressions ------------------------------------------------------------------------------------------

    /// An expression where a value of type `ty` is expected: a variant-keyed record literal is a `VariantMap`.
    pub fn expr_as(&mut self, e: &Expr, ty: &Type) -> String {
        if let Some(code) = self.in_flight_operands(e, &mut |g| g.expr_as(e, ty)) {
            return code;
        }
        if matches!(e.kind, ExprKind::Call { callee: Callee::Func(_), .. }) && !fortis_types::types::known(&e.ty) {
            self.call_target = Some((e as *const Expr as usize, ty.clone()));
        }
        if let Some(adapted) = self.callable_conversion(e, ty, Want::Value) { return adapted; }
        // a `VariantMap` literal where an optional one is expected is the map, present (D-1882)
        if let Type::Optional(inner) = strip(ty) {
            let literal = match &e.kind {
                ExprKind::Present(payload) if matches!(payload.kind, ExprKind::Record(_)) => Some(&**payload),
                ExprKind::Record(_) => Some(e),
                _ => None,
            };
            if let (Some(literal), Some("VariantMap")) = (literal, name_of(inner)) {
                return format!("Some({})", self.expr_as(literal, inner));
            }
        }
        if optional_bottom_conversion(&e.ty, ty, "__value", self.prog).is_some() {
            if matches!(e.kind, ExprKind::Const(Const::Null)) {
                return "None".into();
            }
            if let (ExprKind::Present(payload), Type::Optional(inner)) = (&e.kind, strip(ty)) {
                return format!("Some({})", self.expr_as(payload, inner));
            }
            let value = self.expr(e, Want::Value);
            return optional_bottom_conversion(&e.ty, ty, &value, self.prog).unwrap();
        }
        if let Type::Optional(inner) = strip(ty) {
            if !matches!(strip(&e.ty), Type::Optional(_)) && !matches!(e.kind, ExprKind::Const(Const::Null)) && name_of(&e.ty) != Some("Never") {
                return format!("Some({})", self.expr_as(e, inner));
            }
        }
        if let (ExprKind::Record(fs), Type::Record(shape)) = (&e.kind, strip(ty)) {
            self.audit.records.push(shape.clone());
            let parts: Vec<_> = fs.iter().map(|(n, v)| {
                let ty = shape.iter().find(|(f, _)| f == n).map(|(_, t)| t).unwrap_or(&v.ty);
                format!("{}: {}", ident(n), self.expr_as(v, ty))
            }).collect();
            return format!("({} {{ {} }})", record_name(shape), parts.join(", "));
        }
        if let (ExprKind::Record(fs), Some("VariantMap")) = (&e.kind, name_of(ty)) {
            // each entry keyed by its variant's name, in the order written (6.9; X-1173)
            let vt = args_of(ty).get(1).cloned();
            // function values are boxed to the map's one `Box<dyn Fn…>` type (D-1882)
            let boxed = vt.as_ref().filter(|t| matches!(strip(t), Type::Fn { dynamic: false, .. })).map(|t| crate::types::boxed_callable_ty(t, self.prog));
            let items: Vec<String> = fs.iter().map(|(n, v)| {
                let value = match &vt { Some(t) => self.expr_as(v, t), None => self.expr(v, Want::Value) };
                let value = match &boxed { Some(b) => format!("(::std::boxed::Box::new({value}) as {b})"), None => value };
                format!("({n:?}, {value})")
            }).collect();
            return format!("vec![{}]", items.join(", "));
        }
        self.expr(e, Want::Value)
    }

    /// N4 (D-1607): a generic function whose result is `fn(…) T` gives T's own value when it is called. Where T is a
    /// function type, every other `fn(…) fn(…)` value gives its result boxed (D-34, Appendix C.1), so the result
    /// is adapted to give it boxed too; the boxing is a boxed closure result, as for a closure that returns one.
    fn boxed_generic_result(&mut self, n: &str, ty: &Type, call: String, line: u32) -> String {
        let Some(g) = self.prog.function(n) else { return call };
        let Type::Fn { ret: declared, .. } = strip(&g.ret) else { return call };
        if !crate::types::mentions_tparam(declared) || matches!(strip(declared), Type::Fn { .. }) { return call; }
        let Type::Fn { params, param_modes, ret, kind, modifiers, dynamic: false, .. } = strip(ty) else { return call };
        if !matches!(strip(ret), Type::Fn { .. }) || modifiers.iter().any(|m| m == "async" || m == "try" || m == crate::cancellation::MARKER) {
            return call;
        }
        if modifiers.iter().any(|m| m == "noalloc") {
            return self.err(line, format!("a `noalloc` function value whose result is a closure, made by the generic `{}`, would box that result (D-1607)", g.label));
        }
        let ps = params.iter().enumerate().map(|(i, t)| format!("__a{i}: {}", param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog))).collect::<Vec<_>>();
        let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
        let result = callable_result(ret, modifiers, self.prog);
        let held = if kind == "fn" { "" } else { "mut " };
        self.audit.boxed_results += 1;
        format!("{{ let {held}__g = {call}; move |{}| -> {result} {{ ::std::boxed::Box::new(__g({args})) }} }}", ps.join(", "))
    }

    /// Widening a non-failing callable to `try fn` wraps its result exactly once.
    /// The adapter retains a concrete environment and evaluates the source only at creation.
    fn callable_conversion(&mut self, e: &Expr, target: &Type, want: Want) -> Option<String> {
        let Type::Fn { modifiers: have, .. } = strip(&e.ty) else { return None };
        let Type::Fn { params, param_modes, ret, modifiers, .. } = strip(target) else { return None };
        if crate::cancellation::callable(target) && !crate::cancellation::value(self.prog, self.f, e) {
            let ps = params.iter().enumerate().map(|(i, t)| format!("__a{i}: {}", param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog))).collect::<Vec<_>>();
            let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
            let source = self.expr(e, Want::Value);
            let result = callable_result(ret, modifiers, self.prog);
            let call = if modifiers.iter().any(|m| m == "try") && !have.iter().any(|m| m == "try") { format!("Ok(__f({args}))") } else { format!("__f({args})") };
            let adapted = format!("{{ let mut __f = {source}; async move |{}| -> rt::task::Async<{result}> {{ Ok({call}) }} }}", ps.join(", "));
            return Some(if want == Want::Ref { format!("&{adapted}") } else { adapted });
        }
        if have.iter().any(|m| m == "try") || !modifiers.iter().any(|m| m == "try") { return None; }
        let asynchronous = modifiers.iter().any(|m| m == "async");
        let ps = params.iter().enumerate().map(|(i, t)| format!("__a{i}: {}", param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog))).collect::<Vec<_>>();
        let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
        let value = self.expr(e, want);
        let result = callable_result(ret, modifiers, self.prog);
        let body = if asynchronous { format!("Ok(Ok(__f({args}).await?))") } else { format!("Ok(__f({args}))") };
        let result = if asynchronous { format!("rt::task::Async<{result}>") } else { result };
        Some(format!("{{ let mut __f = {value}; {}move |{}| -> {result} {{ {body} }} }}", if asynchronous { "async " } else { "" }, ps.join(", ")))
    }

    /// `present(v)` / `success(v)`. A statement temporary is forwarded by reference: the statement still
    /// owns it and drops it (7.9). An owned operand is wrapped by value.
    fn wrap_owned(&mut self, ctor: &str, a: &Expr) -> String {
        if matches!(a.kind, ExprKind::Temp { .. }) {
            format!("{ctor}({})", self.expr(a, Want::Ref))
        } else {
            format!("{ctor}({})", self.expr(a, Want::Value))
        }
    }

    /// Operands (a call's callee value and arguments, a constructor's, a variant's or an error's fields) one of which
    /// diverges: its type is `Never` (an expression-position `fail`, a `return`). The call or construction is never
    /// made: the operands before that one are evaluated in source order, then that one, which leaves the function, as
    /// on the interpreter and the VM (LR 10.1; D-1919, a variant of D-1761). Lowering the call around a `!` operand does
    /// not build where the callee's parameter is generic (`print(&T)` with `T: AsRef<str>`, `Show::show(&T)`) or
    /// unsized (`&str`), so the whole expression is this block, of the expression's own type. `None` when no operand
    /// diverges, or when that type is not one Rust can name here (an opaque future's, one inferred from the diverging
    /// operand such as `List[Never]`, an unknown one): the expression is then lowered as before, each argument
    /// converted to its parameter's type (`arg`).
    fn diverging_operands(&mut self, operands: &[&Expr], ty: &Type) -> Option<String> {
        let prog = self.prog;
        let never = |t: &Type| name_of(t) == Some("Never") && !user_type("Never", prog);
        let at = operands.iter().position(|o| never(&o.ty))?;
        let mentions_never = ty.show().split(|c: char| !c.is_alphanumeric()).any(|w| w == "Never");
        let rust = rust_ty(ty, prog);
        if mentions_never || matches!(strip(ty), Type::Unknown(_)) || rust.contains("impl ") || name_of(ty) == Some("Future") {
            return None;
        }
        let mut parts: Vec<String> = Vec::with_capacity(at + 2);
        for (i, o) in operands[..at].iter().enumerate() {
            // evaluated for what it does, and held by reference: the call that would have taken it never happens
            let code = self.expr(o, Want::Any);
            parts.push(format!("let __operand{i} = &({code});"));
        }
        let diverges = self.expr(operands[at], Want::Value);
        parts.push(format!("let _ = {diverges};"));
        parts.push(format!("let __never: {rust} = unreachable!(\"Never has no value\"); __never"));
        Some(format!("{{ {} }}", parts.join(" ")))
    }

    pub fn expr(&mut self, e: &Expr, want: Want) -> String {
        // a function given to a collection of functions of different Rust types is made an element of it (`fn_lists`)
        let key = e as *const Expr as usize;
        if !self.preset.contains_key(&key) {
            if let Some((list, variant, ty)) = self.fn_lists.items.remove(&key) {
                let code = self.expr_as(e, &ty);
                self.fn_lists.items.insert(key, (list, variant, ty));
                return format!("__element__Choice{list}(__Choice{list}::V{variant}({code}))");
            }
            if let Some((index, count)) = self.future_items.remove(&key) {
                let code = self.expr(e, want);
                self.future_items.insert(key, (index, count));
                return future_place(code, index, count);
            }
        }
        let code = self.expr_raw(e, want);
        let code = self.placed_failure(e, code);
        // a temporary where a reference is wanted is borrowed. A statement temporary and a field of one
        // already have the form `want` asked for: adding `&` would make the block's expected type the
        // owned value (`see(&{ &handle })` wants the block to be `Handle`).
        let is_place = matches!(e.kind, ExprKind::Place(..));
        // an `or fail` of a statement temporary is the reference to its slot's success already (the `OrFail` arm),
        // so it is formed too (D-1884)
        let formed = matches!(e.kind, ExprKind::Temp { .. }) || matches!(&e.kind, ExprKind::OrFail(a) if matches!(a.kind, ExprKind::Temp { .. }) && !matches!(want, Want::Value));
        let field_ref = matches!(&e.kind, ExprKind::Field(a, _) if matches!(a.kind, ExprKind::Temp { .. }) && !trivial(&e.ty, self.prog));
        match want {
            Want::Ref | Want::Str if !is_place && !formed && !field_ref && !lent_element(e, want, self.prog) => match &e.kind {
                ExprKind::Const(Const::Str(_)) => code,
                // a loan-typed code is the reference already, except a field read: that is the place of the
                // field behind its receiver's reference, and a reference wanted of it is the borrow of that
                // place (D-449). A field of a statement temporary is borrowed by the field arm itself
                // (`field_ref` above), and a text field read for an interpolation keeps its place form
                _ if matches!(e.ty, Type::Loan { .. }) && !loan_is_value(&e.ty, self.prog)
                    && !(matches!(want, Want::Ref) && matches!(&e.kind, ExprKind::Field(..))) => code,
                _ => format!("&{code}"),
            },
            Want::RefMut if !is_place && !formed => {
                // a call whose result is an exclusive loan is the `&mut` itself: reborrow it (`&mut *r`), as the
                // alias arm above passes the reference on, instead of wrapping a second reference around it (D-185)
                if matches!(&e.ty, Type::Loan { mode, .. } if mode == "editable") && !loan_is_value(&e.ty, self.prog) {
                    format!("&mut *{code}")
                } else {
                    format!("&mut {code}")
                }
            }
            _ => code,
        }
    }

    /// D-57.3 (failure origins, X-1218): a failure takes its origin where it first appears as the value of an
    /// expression written in the program, as the interpreter and the VM place it: that expression's line, and the
    /// module and function whose body holds it. The expressions that can yield a failure not yet placed are the ones
    /// that make one or receive it from the runtime or a library body: an error's constructor, an intrinsic or
    /// library call, an operator, a codec, a validation and an `await`. Their code is wrapped; `placed` leaves a
    /// failure already placed where it is.
    fn placed_failure(&self, e: &Expr, code: String) -> String {
        // the host kit's generated `run` and `start` are not the program's: their caller's call places the failure
        if e.line == 0 || !self.f.written_in_program() || self.prog.is_lifecycle_wrapper(&self.f.name) {
            return code;
        }
        let module = self.f.lexical_module();
        // the source's line, not the elaborated text's, and the label names it too (D-1735, D-3015)
        let function = self.prog.source_label(module, &source_name(self.f));
        let line = self.prog.source_line(module, e.line);
        // an owned outcome (not a loan of one): its code is a `Result` value
        let is_outcome = |t: &Type| matches!(t, Type::Named(n) if n.name == "Outcome" && n.package.is_empty());
        // an owned failure value (`Failures.aggregate(…)`, `annotate(…)`)
        let is_failure = |t: &Type| matches!(t, Type::Named(n) if n.name == "Failure" && n.package.is_empty());
        let from_library = |callee: &Callee| match callee {
            Callee::Func(name) => !self.prog.function(name).map_or(false, |f| f.written_in_program()) || self.prog.is_lifecycle_wrapper(name),
            _ => true,
        };
        match &e.kind {
            ExprKind::MakeFailure { .. } => format!("({code}).placed({function:?}, {module:?}, {line})"),
            ExprKind::Call { callee, .. } if is_failure(&e.ty) && from_library(callee) => {
                format!("({code}).placed({function:?}, {module:?}, {line})")
            }
            ExprKind::Call { callee, .. } if is_outcome(&e.ty) && from_library(callee) => {
                format!("rt::failure::placed({code}, {function:?}, {module:?}, {line})")
            }
            ExprKind::Binary(..) | ExprKind::Unary(..) | ExprKind::Codec { .. } | ExprKind::Validate { .. } | ExprKind::Await(_)
                if is_outcome(&e.ty) =>
            {
                format!("rt::failure::placed({code}, {function:?}, {module:?}, {line})")
            }
            _ => code,
        }
    }

    fn expr_raw(&mut self, e: &Expr, want: Want) -> String {
        let line = e.line;
        if let Some(name) = self.preset.get(&(e as *const Expr as usize)).cloned() {
            self.preset_hits.insert(name.clone());
            return name;
        }
        if let Some(code) = self.in_flight_operands(e, &mut |g| g.expr_raw(e, want)) {
            return code;
        }
        match &e.kind {
            ExprKind::Const(c) => self.konst(c, &e.ty, want),
            ExprKind::Place(p, u) => {
                if let Some(code) = self.generic_field_read(p, *u, &e.ty, want, line) {
                    return code;
                }
                if let Some(code) = self.chosen_read(p, *u, &e.ty, want, line) {
                    return code;
                }
                self.place_expr(p, *u, &e.ty, want, line)
            }
            ExprKind::Global(g) => {
                let (m, n) = g.split_once("::").unwrap_or(("", g));
                format!("{}()", global_fn(m, n))
            }
            ExprKind::FuncRef(name) => match self.fn_names.get(name) {
                Some(n) => n.clone(),
                None => self.err(line, format!("function value `{name}`")),
            },
            ExprKind::Binary(op, a, b) => self.binary(*op, a, b),
            ExprKind::Unary(UnOp::Not, a) => format!("(!{})", self.expr(a, Want::Value)),
            ExprKind::Unary(UnOp::Neg, a) => {
                if let ExprKind::Const(Const::Int(n)) = &a.kind {
                    return format!("({}{})", -n, int_suffix(&e.ty));
                }
                if name_of(&e.ty) == Some("Decimal") {
                    return format!("{}.negate()", self.expr(a, Want::Value));
                }
                format!("(-{})", self.expr(a, Want::Value))
            }
            ExprKind::And(a, b) => format!("({} && {})", self.expr(a, Want::Value), self.expr(b, Want::Value)),
            ExprKind::Or(a, b) => format!("({} || {})", self.expr(a, Want::Value), self.expr(b, Want::Value)),
            ExprKind::Call { callee, args } => {
                // an argument that diverges: the call is never made (D-1919); a function value is evaluated first. A
                // call that makes a future keeps its form, its arguments converted to its parameters' types (`arg`)
                let makes_future = self.future_name(callee, &e.ty).is_some() || crate::cancellation::call(self.prog, self.f, callee);
                let callee_value = match callee { Callee::Value(v) => Some(&**v), _ => None };
                let operands: Vec<&Expr> = callee_value.into_iter().chain(args.iter().map(|a| &a.value)).collect();
                if !makes_future {
                    if let Some(code) = self.diverging_operands(&operands, &e.ty) {
                        return code;
                    }
                }
                let mut native_callee = callee.clone();
                if let Callee::Value(v) = &mut native_callee {
                    if let ExprKind::Place(p, _) = &v.kind {
                        if p.proj.is_empty() && crate::cancellation::callable(&self.f.locals[p.local as usize].ty) {
                            v.ty = self.f.locals[p.local as usize].ty.clone();
                        }
                    }
                }
                let target = match self.call_target.take() {
                    Some((at, t)) if at == e as *const Expr as usize => Some(t),
                    other => {
                        self.call_target = other;
                        None
                    }
                };
                let call = self.call_with_target(&native_callee, args, &e.ty, line, &e.owner_args, target.as_ref());
                let cancelling = crate::cancellation::call(self.prog, self.f, callee);
                let call = match callee {
                    Callee::Func(n) if !cancelling => self.boxed_generic_result(n, &e.ty, call, line),
                    _ => call,
                };
                if cancelling {
                    let boxed = match callee {
                        Callee::Func(n) => self.prog.function(n).is_some_and(|f| f.has(crate::cancellation::BOXED)),
                        // Function values can carry a recursive frame too; boxing the call retains its concrete type.
                        Callee::Value(_) => self.f.has(crate::cancellation::BOXED),
                        _ => false,
                    };
                    let call = if boxed {
                        if self.f.has("noalloc") {
                            return self.err(line, format!("noalloc function `{}` requires boxing a recursive cancellable call", self.f.name));
                        }
                        format!("Box::pin({call})")
                    } else { call };
                    if self.test && !self.is_async {
                        return format!("rt::task::block_on({call}).unwrap_or_else(|_| rt::dynamic(\"test task cancelled\"))");
                    }
                    let unwind = self.exit_code(0, true);
                    return format!("(match {call}.await {{ Ok(__value) => __value, Err(__cancelled) => {{ {unwind} return Err(__cancelled); }} }})");
                }
                // an async call from one member of a cycle of async calls to another boxes its future, which would
                // otherwise hold itself (LR 10.8; D-1977)
                let cyclic = match callee {
                    Callee::Func(n) => self.prog.function(n).and_then(crate::async_cycle).is_some_and(|c| crate::async_cycle(self.f) == Some(c)),
                    _ => false,
                };
                if cyclic && self.f.has("noalloc") {
                    return self.err(line, format!("noalloc function `{}` requires boxing a recursive async call", self.f.name));
                }
                let call = if cyclic { format!("::std::boxed::Box::pin({call})") } else { call };
                let call = match self.future_name(callee, &e.ty) {
                    Some(fname) => format!("rt::task::FutureValue::new({fname:?}, {call})"),
                    None => call,
                };
                // The generated head wrapper is transparent to a startup failure's origin.
                let lifecycle = match callee {
                    Callee::Func(name) => self.prog.is_lifecycle_wrapper(name),
                    _ => false,
                };
                let call = if lifecycle {
                    format!("{call}.map_err(|mut failure| {{ failure.origin = {:?}; failure }})", source_name(self.f))
                } else { call };
                let call = if matches!(callee, Callee::Value(_)) {
                    format!("{{ let __call_site = rt::records::CallSite::enter({:?}, {line}); {call} }}", format!("{}::{}", self.f.lexical_module(), self.f.label))
                } else { call };
                if self.async_program_call(callee, &e.ty) {
                    // an async call written in the program takes its step where the future is made, as on the
                    // interpreter and the VM, so a future dropped unpolled has taken it too (14.3, X-870; D-989)
                    format!("{{ #[cfg(feature = \"fortis_testing\")] rt::testing::step(); {call} }}")
                } else {
                    call
                }
            }
            ExprKind::Construct { ty, fields } => {
                if let Some(code) = self.diverging_operands(&fields.iter().map(|(_, v)| v).collect::<Vec<_>>(), &e.ty) {
                    return code;
                }
                let mut fs: Vec<String> = fields.iter().map(|(n, v)| {
                    let ft = self.member_ty(&e.ty, n);
                    // a callable field over the class's type parameters takes the form the class declares it in
                    // (`f: fn(T) T` is `Fn(&T) -> T`), whatever the value's own (X-1254; D-1100)
                    if let Some(adapted) = self.field_callable_in(ty, &e.ty, n, v) {
                        return format!("{}: {adapted}", ident(n));
                    }
                    let value = self.expr_as(v, &ft);
                    let value = if crate::completed_fields(self.prog, ty) { format!("rt::task::CompletedField::new({value})") } else { value };
                    format!("{}: {value}", ident(n))
                }).collect();
                if crate::completed_fields(self.prog, ty) { fs.push("__cleanup_done: false".into()); }
                if self.prog.type_def(ty).map_or(false, |d| crate::phantom_ty(self.prog, d).is_some()) {
                    fs.push("__phantom: std::marker::PhantomData".into());
                }
                if crate::recursive_class(self.prog, ty) {
                    return format!("{}(::std::boxed::Box::new({}_ {{ {} }}))", ident(ty), ident(ty), fs.join(", "));
                }
                // A struct literal is not an operand of `match` or `if`. The parentheses keep a field
                // projection of a constructed temporary legal inside `or recover` (Rust grammar).
                format!("({} {{ {} }})", ident(ty), fs.join(", "))
            }
            ExprKind::Variant { ty, variant, fields } => {
                if let Some(code) = self.diverging_operands(&fields.iter().map(|(_, v)| v).collect::<Vec<_>>(), &e.ty) {
                    return code;
                }
                if name_of(&e.ty).map_or(false, |n| n != ty) && self.prog.type_def(ty).is_none() {
                    return self.err(line, format!("variant of an unknown enum `{ty}`"));
                }
                // a variant of a generic enum names its type arguments (`Level::<i64>::Low`)
                let targs = args_of(&e.ty);
                let path = if !targs.is_empty() && self.prog.type_def(ty).map_or(false, |d| !d.type_params.is_empty()) {
                    format!("{}::<{}>", ident(ty), targs.iter().map(|a| self.ty(a)).collect::<Vec<_>>().join(", "))
                } else {
                    ident(ty)
                };
                if fields.is_empty() {
                    format!("{path}::{}", ident(variant))
                } else {
                    // a field of a recursive enum that reaches it is boxed (see `boxes_field`)
                    let fs: Vec<String> = fields
                        .iter()
                        .map(|(n, v)| {
                            let ft = self.variant_field(ty, variant, n, &v.ty);
                            // a payload is lowered where its field's type is expected, as a class field is: a
                            // `VariantMap` literal is the map, not a record (6.9; D-2005)
                            let code = self.expr_as(v, &ft);
                            if crate::boxes_field(self.prog, ty, &ft) {
                                format!("{}: Box::new({})", ident(n), code)
                            } else {
                                format!("{}: {}", ident(n), code)
                            }
                        })
                        .collect();
                    format!("({path}::{} {{ {} }})", ident(variant), fs.join(", "))
                }
            }
            ExprKind::MakeFailure { ty, fields } => {
                if let Some(code) = self.diverging_operands(&fields.iter().map(|(_, v)| v).collect::<Vec<_>>(), &e.ty) {
                    return code;
                }
                let (code, message) = match self.prog.type_def(ty).map(|d| &d.kind) {
                    Some(TypeKind::Error { code, message, .. }) => (code.clone(), message.clone()),
                    _ => (ty.clone(), String::new()),
                };
                let identity = self.prog.failure_identity(ty);
                let mut s = format!("rt::Failure::new({code:?}, {:?}).identity({identity:?})", source_name(self.f));
                if !message.is_empty() {
                    s.push_str(&format!(".message({message:?})"));
                }
                for (n, v) in fields {
                    let prim = matches!(name_of(&v.ty), Some("Int" | "Int64" | "Int32" | "Int16" | "Int8" | "UInt" | "UInt64" | "UInt32" | "UInt16" | "UInt8" | "Byte" | "Bool" | "Float" | "Decimal" | "String" | "StringView"));
                    if prim {
                        let vc = self.expr(v, Want::Value);
                        s.push_str(&format!(".with({:?}, rt::IntoDyn::into_dyn({vc}))", n));
                    } else if let Some((en, vs)) = payload_free_enum(self.prog, &v.ty) {
                        // the variant is stored beside the display text: a custom `display` is not the discriminant (D-55)
                        let vc = self.expr(v, Want::Value);
                        let arms: Vec<String> = vs.iter().map(|vn| format!("{}::{} => {:?}", ident(&en), ident(vn), vn)).collect();
                        s.push_str(&format!(
                            ".with({:?}, {{ let __v = {vc}; rt::Dyn::Tag {{ variant: match &__v {{ {} }}, shown: rt::Show::show(&__v) }} }})",
                            n,
                            arms.join(", ")
                        ));
                    } else {
                        let vc = self.expr(v, Want::Any);
                        s.push_str(&format!(".with({:?}, rt::Dyn::Other(rt::Show::show(&{vc})))", n));
                    }
                }
                s
            }
            ExprKind::Tuple(es) => {
                let types = match strip(&e.ty) { Type::Tuple(ts) => ts.clone(), _ => vec![] };
                // D-3053: a part typed `StringView` is text of its own natively (`String`), so a view given to it (a
                // `StringView` parameter, a binding of a view, a call whose result is a loan) does not fit (rustc E0308),
                // and a copy of it is one no source `copy` asks for
                if let Some(x) = es.iter().zip(&types).find_map(|(x, t)| (name_of(strip(t)) == Some("StringView") && !t.is_loan() && self.lends_text(x)).then_some(x)) {
                    let shown = match &x.kind {
                        ExprKind::Place(p, _) if p.proj.is_empty() => format!("the view `{}`", self.f.locals[p.local as usize].name),
                        _ => "a view".to_string(),
                    };
                    return self.err(x.line, format!("`{}` holds {shown} in a tuple, whose `StringView` part native code holds as text of its own (D-3053); keep the view in a binding of its own, or hold owned text in the tuple (`(1, String.from(s))`)", self.f.label));
                }
                let parts: Vec<String> = es.iter().enumerate().map(|(i, x)| {
                    let code = self.tuple_part(x);
                    if types.get(i).map_or(false, |t| matches!(strip(t), Type::Optional(_))) && !matches!(strip(&x.ty), Type::Optional(_)) && !matches!(x.kind, ExprKind::Const(Const::Null)) {
                        format!("Some({code})")
                    } else { code }
                }).collect();
                format!("({}{})", parts.join(", "), if parts.len() == 1 { "," } else { "" })
            }
            // a `VariantMap` literal is the map in every position, typed as the checker typed it: an argument, an
            // assignment's source, an element, a map's value, a `??` fallback (6.9; D-2005, D-2058)
            ExprKind::Record(_) if name_of(&e.ty) == Some("VariantMap") => {
                let ty = e.ty.clone();
                self.expr_as(e, &ty)
            }
            ExprKind::Record(fs) => {
                let shape: Vec<(String, Type)> = match strip(&e.ty) {
                    Type::Record(fields) => fields.clone(),
                    _ => fs.iter().map(|(n, v)| (n.clone(), v.ty.clone())).collect(),
                };
                self.audit.records.push(shape.clone());
                let parts: Vec<String> = fs.iter().map(|(n, v)| {
                    let ty = shape.iter().find(|(field, _)| field == n).map(|(_, t)| t).unwrap_or(&v.ty);
                    format!("{}: {}", ident(n), self.expr_as(v, ty))
                }).collect();
                // Same parentheses as a class constructor: `{ ... }.field` can sit in a `match` scrutinee.
                format!("({} {{ {} }})", record_name(&shape), parts.join(", "))
            }
            ExprKind::Closure { func, captures } => self.closure(func, captures, line),
            ExprKind::Interpolate(parts) => {
                let ps: Vec<String> = parts
                    .iter()
                    .map(|p| match p {
                        Part::Lit(s) => format!("{s:?}"),
                        Part::Show(x) => self.expr(x, Want::Any),
                    })
                    .collect();
                format!("rt::interp!({})", ps.join(", "))
            }
            // a field of a value behind a `Shared` handle is read through it (7.8), as a place's is
            ExprKind::Field(a, n) if name_of(&a.ty) == Some("Shared") => format!("{}.read().{}", self.expr(a, Want::Any), ident(n)),
            ExprKind::Field(a, n) => {
                if name_of(&a.ty).is_some_and(|ty| crate::completed_fields(self.prog, ty)) {
                    let base = self.expr(a, Want::Any);
                    return format!("(*({base}).{})", ident(n));
                }
                if want == Want::Value && self.failure_static_text(&a.ty, n) {
                    return format!("({}).{}.to_string()", self.expr(a, Want::Any), ident(n));
                }
                if let Some(refusal) = self.seed_context_field(&a.ty, n) { return refusal; }
                if let ExprKind::Temp { .. } = &a.kind {
                    // the slot keeps the parent until the statement drops it. The field is read through that
                    // borrow, so the reference outlives this expression (a `let` inside a block would not).
                    // A copyable field is copied out. An owned use of the field is a `Place` move, not this projection.
                    let base = self.expr(a, Want::RefMut);
                    if trivial(&e.ty, self.prog) {
                        format!("({base}).{}", ident(n))
                    } else {
                        format!("&({base}).{}", ident(n))
                    }
                } else {
                    // a receiver that is itself a borrow, a field of a statement temporary (`&(slot).tag`), is
                    // parenthesised: `&(slot).tag.n` would borrow the field read rather than read it (D-1026)
                    let r = self.expr(a, Want::Any);
                    if r.starts_with('&') { format!("({r}).{}", ident(n)) } else { format!("{r}.{}", ident(n)) }
                }
            }
            ExprKind::TupleField(a, i) => {
                if let ExprKind::Temp { .. } = &a.kind {
                    // the slot keeps the tuple until the statement drops it. A copyable element is copied out.
                    // An owned element is borrowed here; a consuming use is a `Place` move, not this projection,
                    // because moving out of the slot's shared borrow is rejected by rustc (E0507).
                    let base = self.expr(a, Want::RefMut);
                    if trivial(&e.ty, self.prog) {
                        format!("({base}).{i}")
                    } else {
                        format!("&({base}).{i}")
                    }
                } else {
                    format!("{}.{i}", self.expr(a, Want::Any))
                }
            }
            // an element at a literal index changed where it is, the receiver of an `editable self` method (`us[0].fill(6)`):
            // a place (7.2), reached through the list's own exclusive loan and checked as a marked place is
            // (`&mut (us)[Slot(0)]`), never a copy that would take the change (7.5, X-345; D-2548). A view is never changed;
            // an element at a variable index is a value (7.2), which D-2545 leaves to the owner.
            ExprKind::Index(a, i) if want == Want::RefMut && crate::types::name_of(&a.ty) != Some("ListView") && matches!(i.kind, ExprKind::Const(Const::Int(_))) => {
                format!("({})[rt::collections::Slot({})]", self.expr(a, Want::RefMut), self.expr(i, Want::Value))
            }
            // an element only read (a field of it, a call on it, the list it is, an operand of display or comparison): its
            // place, checked as the index read is, never a copy whose destruction would run a `cleanup` the interpreter
            // and the VM never run, or which an element that is not Copyable does not have (D-2546). A view reads its own
            // slots, which have no such place.
            ExprKind::Index(a, i) if want == Want::Any && !trivial(&e.ty, self.prog) && crate::types::name_of(&a.ty) != Some("ListView") => {
                format!("({})[rt::collections::Slot({})]", self.expr(a, Want::Any), self.expr(i, Want::Value))
            }
            ExprKind::Index(a, i) => {
                // a view or a fixed list reads its own slots, which are not a slice (X-1176)
                let fixed = matches!(crate::types::name_of(&a.ty), Some("ListView" | "FixedList"));
                // an element read where a loan is wanted (a read parameter, an element called) is a loan of its place,
                // never a copy that no source `copy` asks for (X-1323; D-2098); `expr` leaves it unborrowed
                let helper = match (lent_element(e, want, self.prog), fixed) {
                    (true, true) => "rt::fixed::element",
                    (true, false) => "rt::collections::element",
                    (false, true) => "rt::fixed::index",
                    (false, false) => "rt::collections::index",
                };
                format!("{helper}(&{}, {})", self.expr(a, Want::Any), self.expr(i, Want::Value))
            }
            ExprKind::OptField(a, n) => {
                let inner = match strip(&a.ty) {
                    Type::Optional(i) => (**i).clone(),
                    other => other.clone(),
                };
                let ft = self.member_ty(&inner, n);
                let src = self.expr(a, Want::Any);
                if matches!(strip(&e.ty), Type::Optional(i) if i.is_loan() && !trivial(i, self.prog)) {
                    // The projection retains its source loan (7.9). Consuming an Option<&T> keeps the
                    // referent's lifetime; borrowing that option would lend a temporary wrapper instead.
                    // An owned option is lent in place. Neither case clones the projected field.
                    let src = if matches!(strip(&a.ty), Type::Optional(i) if i.is_loan()) { src } else { format!("{src}.as_ref()") };
                    return if matches!(strip(&ft), Type::Optional(_)) {
                        format!("{src}.and_then(|v| v.{}.as_ref())", ident(n))
                    } else {
                        format!("{src}.map(|v| &v.{})", ident(n))
                    };
                }
                let read = if trivial(&ft, self.prog) { format!("v.{}", ident(n)) } else { format!("v.{}.clone()", ident(n)) };
                if matches!(strip(&ft), Type::Optional(_)) {
                    format!("{src}.as_ref().and_then(|v| {read})")
                } else {
                    format!("{src}.as_ref().map(|v| {read})")
                }
            }
            ExprKind::Present(a) => {
                // a literal wrapped into an optional borrowed text is the static text itself (D-390): the
                // option is `Option<&str>` (D-353)
                if opt_loan_text(&e.ty, self.prog) {
                    if let ExprKind::Const(Const::Str(s)) = &a.kind {
                        format!("Some({s:?})")
                    } else {
                        self.wrap_owned("Some", a)
                    }
                } else {
                    self.wrap_owned("Some", a)
                }
            }
            ExprKind::Success(a) => self.wrap_owned("rt::Outcome::Ok", a),
            // a borrowed element with a default (`xs.get(i) ?? ""`): the result is a loan, so the default is borrowed too
            // the canonical codec (6.10): generated `rt::codec::Codec` impls; refinements travel as descriptors
            ExprKind::Codec { op, target, arg } => {
                let bytes = matches!(name_of(&arg.ty), Some("Bytes") | Some("BytesView"));
                match op {
                    CodecOp::ToText | CodecOp::ToBytes => {
                        // Request one borrow of the value, including an already borrowed class or newtype.
                        // A String loan is &str; the codec's owned text implementation is String.
                        let v = if is_string(&arg.ty, self.prog) {
                            let value = self.expr(arg, Want::Any);
                            format!("&rt::show::s(&{value}).to_string()")
                        } else { self.expr(arg, Want::Ref) };
                        let f = match (op, bytes) {
                            (CodecOp::ToText, true) => "bytes_to_text",
                            (CodecOp::ToText, false) => "to_text",
                            (_, true) => "bytes_to_bytes",
                            (_, false) => "to_bytes",
                        };
                        // a value holding a `Bytes` below a list, an optional, a map, a set or a tuple writes it by its
                        // shape, through `BytesCodec` (D-2001)
                        match crate::codec::shape(&arg.ty, self.prog) {
                            Some(s) if !bytes => format!("rt::codec::{f}_as::<{s}, _>({v})"),
                            _ => format!("rt::codec::{f}({v})"),
                        }
                    }
                    CodecOp::ToJson => {
                        let v = if is_string(&arg.ty, self.prog) {
                            let value = self.expr(arg, Want::Any);
                            format!("&rt::show::s(&{value}).to_string()")
                        } else { self.expr(arg, Want::Ref) };
                        let f = if bytes { "bytes_to_json" } else { "to_json" };
                        match crate::codec::shape(&arg.ty, self.prog) {
                            Some(s) if !bytes => format!("rt::codec::to_json_as::<{s}, _>({v})"),
                            _ => format!("rt::codec::{f}({v})"),
                        }
                    }
                    CodecOp::FromJson => {
                        if !crate::codec::codec_able(target, self.prog, &mut vec![]) {
                            return self.err(e.line, format!("`{}` is not Decodable natively", target.show()));
                        }
                        let v = self.expr(arg, Want::Any);
                        // a target holding a `Bytes`, `Bytes` itself included, reads it by its shape (D-2001)
                        match crate::codec::shape(target, self.prog) {
                            Some(s) => format!("rt::codec::from_json_as::<{s}, {}>(&{v}, &{}, {:?})", self.ty(target), crate::codec::refine(target, self.prog), source_name(self.f)),
                            None => format!("rt::codec::from_json::<{}>(&{v}, &{}, {:?})", self.ty(target), crate::codec::refine(target, self.prog), source_name(self.f)),
                        }
                    }
                    CodecOp::FromText | CodecOp::FromBytes => {
                        if !crate::codec::codec_able(target, self.prog, &mut vec![]) {
                            return self.err(e.line, format!("`{}` is not Decodable natively", target.show()));
                        }
                        let v = self.expr(arg, Want::Any);
                        let f = if matches!(op, CodecOp::FromText) { "from_text" } else { "from_bytes" };
                        match crate::codec::shape(target, self.prog) {
                            Some(s) => format!("rt::codec::{f}_as::<{s}, {}>(&{v}, &{}, {:?})", self.ty(target), crate::codec::refine(target, self.prog), source_name(self.f)),
                            None => format!("rt::codec::{f}::<{}>(&{v}, &{}, {:?})", self.ty(target), crate::codec::refine(target, self.prog), source_name(self.f)),
                        }
                    }
                }
            }
            // an optional read parameter is `Option<&T>` (D-2): a borrowed result borrows the fallback too; an owned
            // result copies the present value, as for an optional loan below
            ExprKind::Coalesce(a, b) if matches!(&a.kind, ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef) => {
                let l = match strip(&a.ty) {
                    Type::Optional(inner) => self.opt_read_arg(a, inner),
                    _ => unreachable!(),
                };
                let text = matches!(strip(&a.ty), Type::Optional(i) if is_string(i, self.prog));
                if e.ty.is_loan() && name_of(&b.ty) == Some("Never") {
                    let fallback = self.expr(b, Want::Value);
                    return format!("(match {l} {{ Some(__v) => __v, None => {fallback} }})");
                }
                // a lent result is a reference to the place the arm reads (`&*…`); an owned one reads the place (D-341)
                let deref = if matches!(&e.ty, Type::Loan { .. }) { "&*" } else { "*" };
                if matches!(b.kind, ExprKind::Place(_, Use::Read | Use::Alias)) {
                    // a fallback that is a place: where the result is owned, either side is copied (text, a copyable
                    // value); otherwise it is lent, as the present value is, and the result is a place read or lent
                    let owned_result = !matches!(&e.ty, Type::Loan { .. });
                    let copyable_inner = match strip(&a.ty) {
                        Type::Optional(i) => trivial(i, self.prog) || name_of(i).and_then(|n| self.prog.type_def(n)).map_or(false, |d| d.copyable),
                        _ => false,
                    };
                    if owned_result && text {
                        let fb = format!("AsRef::<str>::as_ref({}).to_string()", self.expr(b, Want::Str));
                        return or_else(format!("{l}.map(|v| v.to_string())"), fb, leaves(b));
                    }
                    if owned_result && copyable_inner {
                        let fb = format!("({}).clone()", self.expr(b, Want::Ref));
                        return or_else(format!("{l}.cloned()"), fb, leaves(b));
                    }
                    let fb = if text { format!("AsRef::<str>::as_ref({})", self.expr(b, Want::Str)) } else { self.expr(b, Want::Ref) };
                    return format!("({deref}(match {l} {{ Some(__v) => __v, None => {fb} }}))");
                }
                // a value that cannot be copied is borrowed, fallback and all, for the statement (as `&T`)
                let copyable = match strip(&a.ty) {
                    Type::Optional(i) => is_string(i, self.prog) || trivial(i, self.prog) || name_of(i).and_then(|n| self.prog.type_def(n)).map_or(false, |d| d.copyable),
                    _ => false,
                };
                if matches!(&e.ty, Type::Loan { .. }) || !copyable {
                    // the fallback is evaluated only when the parameter is null, and lives as a temporary of the
                    // statement either way; the result is a place (`*…`) that is lent or read, never moved. A
                    // fallback that is itself a lent `??` is held as it is, a `Cow` or a `MaybeOwned` (D-339)
                    if matches!(b.kind, ExprKind::Coalesce(..)) && lent_coalesce_ty(&b.ty, self.prog) {
                        let ExprKind::Coalesce(ba, bb) = &b.kind else { unreachable!() };
                        let inner = self.lent_coalesce(ba, bb, &b.ty);
                        return if text {
                            format!("({deref}(match {l} {{ Some(__v) => std::borrow::Cow::Borrowed(__v), None => {inner} }}))")
                        } else {
                            format!("({deref}(match {l} {{ Some(__v) => rt::MaybeOwned::Borrowed(__v), None => {inner} }}))")
                        };
                    }
                    match (&b.kind, text) {
                        (ExprKind::Const(Const::Str(s)), true) => format!("{l}.unwrap_or({s:?})"),
                        (_, true) => format!("({deref}(match {l} {{ Some(__v) => std::borrow::Cow::Borrowed(__v), None => std::borrow::Cow::Owned({}) }}))", self.expr(b, Want::Value)),
                        // a fallback that is a place is lent; a new value is owned
                        _ if matches!(b.kind, ExprKind::Place(_, Use::Read | Use::Alias)) => format!("({deref}(match {l} {{ Some(__v) => __v, None => {} }}))", self.expr(b, Want::Ref)),
                        _ => format!("({deref}(match {l} {{ Some(__v) => rt::MaybeOwned::Borrowed(__v), None => rt::MaybeOwned::Owned({}) }}))", self.expr(b, Want::Value)),
                    }
                } else if text {
                    // a fallback that is itself a lent `??` is made owned in place (D-339)
                    let fb = if matches!(b.kind, ExprKind::Coalesce(..)) && lent_coalesce_ty(&b.ty, self.prog) {
                        let ExprKind::Coalesce(ba, bb) = &b.kind else { unreachable!() };
                        format!("{}.into_owned()", self.lent_coalesce(ba, bb, &b.ty))
                    } else {
                        self.expr(b, Want::Value)
                    };
                    or_else(format!("{l}.map(|v| v.to_string())"), fb, leaves(b))
                } else {
                    let fb = self.expr(b, Want::Value);
                    or_else(format!("{l}.cloned()"), fb, leaves(b))
                }
            }
            // a borrowed result of a non-trivial value (`show(xs.get(0) ?? fallback())`): the fallback runs only when the
            // left side is null (5.7), so it sits in the `None` arm (D-246). The result borrows a temporary of the
            // statement that holds the present value as the left side gives it (a loan, or the copy `m.get(k)` makes)
            // or the fallback: a place lent, a new value owned. Text is read as `&str` (a `Cow`), the rest through a
            // `MaybeOwned`
            ExprKind::Coalesce(a, b) if lent_coalesce_ty(&e.ty, self.prog) => {
                if let Some(lent) = self.lent_coalesce_ref(a, b, &e.ty) {
                    return lent;
                }
                let held = self.lent_coalesce(a, b, &e.ty);
                format!("(&*{held})")
            }
            // an optional loan of a non-trivial value with an owned fallback: the result is owned, so the loan is cloned
            // (a generic body records no types, so there the loan is known from the getter that produced it)
            ExprKind::Coalesce(a, b)
                if (matches!(strip(&a.ty), Type::Optional(i) if matches!(&**i, Type::Loan { inner, .. } if !trivial(inner, self.prog)))
                    && !matches!(&e.ty, Type::Loan { .. }))
                    || (matches!(&a.ty, Type::Unknown(_))
                        && matches!(&a.kind, ExprKind::Call { callee: Callee::Intrinsic(n), .. } if matches!(n.as_str(), "List.get" | "ListView.get" | "Map.get" | "OrderedMap.get"))
                        && !matches!(&b.kind, ExprKind::Place(_, u) if *u != Use::Copy)) =>
            {
                let l = self.expr(a, Want::Value);
                let fb = self.expr(b, Want::Value);
                or_else(format!("{l}.cloned()"), fb, leaves(b))
            }
            ExprKind::Coalesce(a, b) => {
                if matches!(a.kind, ExprKind::Temp { .. }) {
                    // the operand stays in its slot until the statement drops it (7.9). `??` only reads it,
                    // so a discarded result is not moved out and dropped without its trace.
                    let left = self.expr(a, Want::RefMut);
                    let right = self.expr(b, Want::RefMut);
                    format!("(match {left} {{ Some(ref mut __v) => __v, None => {right} }})")
                } else if matches!(&a.kind, ExprKind::Place(_, Use::Read))
                    && matches!(strip(&a.ty), Type::Optional(i) if !trivial(i, self.prog) && !i.is_loan())
                    && (matches!(want, Want::Ref | Want::Str) || matches!(strip(&a.ty), Type::Optional(i) if is_string(i, self.prog)))
                {
                    // lent for a call or an interpolation, a bare owned place on the left is a read loan of it
                    // (D-357, 7.5): the result borrows the value in the place or the fallback, a temporary of the
                    // statement, and the place keeps its value for the uses that follow (D-354). Text borrows
                    // through a `Cow`, as for an optional read parameter above; the rest is a reference into the
                    // place or into the fallback's statement slot, which holds a made or moved value for the
                    // statement's own traced drop (7.9). An owned result of a bare left place is rejected before
                    // the lowering (D-357), so a text one reaches here only as an interpolation part, which reads
                    // the `Cow` as its `&str`
                    let l = self.expr(a, Want::Any);
                    let text = matches!(strip(&a.ty), Type::Optional(i) if is_string(i, self.prog));
                    let lc = l.clone();
                    let cow = move |fb: String| format!("(match {lc}.as_deref() {{ Some(__v) => std::borrow::Cow::Borrowed(__v), None => std::borrow::Cow::Owned({fb}) }})");
                    match (&b.kind, text) {
                        (ExprKind::Const(Const::Str(s)), true) => format!("({l}.as_deref().unwrap_or({s:?}))"),
                        (_, true) if !matches!(want, Want::Ref | Want::Str) => format!("(&*{})", cow(self.expr(b, Want::Value))),
                        (_, true) => cow(self.expr(b, Want::Value)),
                        // every fallback lends as the present value does: a place lends itself, and a value the
                        // fallback makes or moves stays in its statement's slot, which the statement's drop
                        // destroys and announces; taking it into a holder of the statement would drop it
                        // unannounced (D-354)
                        _ => format!("(&*(match {l}.as_ref() {{ Some(__v) => __v, None => {} }}))", self.expr(b, Want::Ref)),
                    }
                } else {
                    // D-3151: `alias place ?? fallback`, an optional held in place and lent, where the result is a value
                    // of its own (the checkers type `let k = alias r.code ?? "-"` as `String`): natively the loan's
                    // present value would be moved out of the place the program only lends, into a reference where a
                    // value is wanted (rustc E0308)
                    if let ExprKind::Place(p, Use::Alias) = &a.kind {
                        if want == Want::Value && !e.ty.is_loan()
                            && matches!(strip(&self.place_ty(p)), Type::Optional(i) if !i.is_loan() && !trivial(i, self.prog)) {
                            return self.err(e.line, format!("`{}` gives `??` a lent optional (`alias …`) where its result is a value of its own: native code would move the present value out of the place the program only lends (D-3151); write `copy … ?? …` for a value of its own, or use the `??` where it is read (`\"${{r.code ?? \"-\"}}\"`)", self.f.label));
                        }
                    }
                    let l = self.expr(a, Want::Value);
                    let fb = self.expr(b, Want::Value);
                    or_else(l, fb, leaves(b))
                }
            }
            ExprKind::OrFail(a) => {
                let failure = |name: &str| match e.test_fail_site {
                    Some((line, col)) => format!("TestFailure::Expect(format!(\"expect:{line}.{col}:actual=failure {{}} expected=success\", {name}.code))"),
                    None => format!("{name}.into()"),
                };
                // a discarded or borrowed success stays in its temporary slot, so the statement drop announces
                // it. Taking it here would drop the handle with no `drop` event (7.9). An owned use still takes.
                if let ExprKind::Temp { local, .. } = &a.kind {
                    if !matches!(want, Want::Value) {
                        let local = *local;
                        // the operand first, so a local it moves (`Outcome.collect(move parts) or fail`) is not
                        // dropped again on the failure exit, as the owned path below orders them (D-1884)
                        let probe = self.expr(a, Want::RefMut);
                        let ab = self.abandon_live();
                        let name = self.names[local as usize].clone();
                        let fail = if ab.is_empty() && !self.is_async {
                            self.fail_ret(&failure("e"))
                        } else {
                            format!("{ab} {}", self.fail_ret(&failure("e")))
                        };
                        let reborrow = match want {
                            Want::RefMut => format!("{name}.as_mut().unwrap().as_mut().unwrap()"),
                            _ => format!("{name}.as_ref().unwrap().as_ref().unwrap()"),
                        };
                        // `unwrap_err` needs `Debug` on the success type. A class with `cleanup` has none, so match the error out.
                        return format!("{{ let __err = {probe}.is_err(); if __err {{ if let Some(Err(e)) = {name}.take() {{ {fail}; }} }} {reborrow} }}");
                    }
                }
                let v = self.expr(a, Want::Value);
                // `place or fail` consumes the outcome the place holds (it is linear, 10.2): the exit below must not
                // destroy the place again, as it would an owned function value it still held (E0382)
                if let ExprKind::Place(p, _) = &a.kind {
                    if p.proj.is_empty() && self.forms[p.local as usize] == Form::Owned && !self.manual.contains(&p.local) && name_of(&a.ty) == Some("Outcome") {
                        self.moved.insert(p.local);
                    }
                }
                let ab = self.abandon_live();
                if ab.is_empty() && !self.is_async {
                    if e.test_fail_site.is_some() {
                        format!("({v}).map_err(|__f| {})?", failure("__f"))
                    } else {
                        format!("{v}?")
                    }
                } else {
                    // The outcome is destroyed inside `outcome_err`. An inlined match keeps that destructor in
                    // this function, and rustc then rejects a drop of a local the operand borrows (a mutex still
                    // borrowed by its lock, E0505). The exit runs after that borrow has ended, in the same order.
                    let id = self.next_id();
                    let tmp = format!("__of{id}");
                    let err = format!("__oe{id}");
                    format!("{{ let {tmp} = {v}; if {tmp}.is_err() {{ let {err} = rt::outcome_err({tmp}); {ab} {}; }} match {tmp} {{ Ok(v) => v, Err(_) => unreachable!() }} }}", self.fail_ret(&failure(&err)))
                }
            }
            ExprKind::OrRecover(a, b) => {
                if recovery_holder_inner(e, self.prog).is_some() {
                    return format!("(&*{})", self.recovery_holder(e));
                }
                // a literal recovered where the result is a borrowed text is the static text itself (D-390),
                // as the `recover` statement's is; where the result is an optional borrowed text it is
                // wrapped (`Option<&str>`, D-353)
                let fb = match &b.kind {
                    ExprKind::Const(Const::Str(s)) if matches!(&e.ty, Type::Loan { inner, origin, .. } if is_string(inner, self.prog) && !origin.is_empty() && origin != "static") => format!("{s:?}"),
                    ExprKind::Const(Const::Str(s)) if opt_loan_text(&e.ty, self.prog) => format!("Some({s:?})"),
                    _ => self.expr_as(b, &e.ty),
                };
                // the success value takes the present layers the expression's deeper optional type adds (D-952)
                let ok = success_injected(&e.ty, &a.ty);
                format!("(match {} {{ Ok(v) => {ok}, Err(_) => {fb} }})", self.expr(a, Want::Value))
            }
            ExprKind::Catch { value, bind, handler } => {
                if recovery_holder_inner(e, self.prog).is_some() {
                    return format!("(&*{})", self.recovery_holder(e));
                }
                let v = self.expr(value, Want::Value);
                let l = self.label();
                self.recover_held.push(false);
                self.recover.push(l.clone());
                self.recover_ty.push(e.ty.clone());
                self.recover_depth.push(self.defers.len());
                let h = self.block_stmts(handler);
                self.recover_depth.pop();
                self.recover_ty.pop();
                self.recover_held.pop();
                self.recover.pop();
                let inner_ty = match strip(&value.ty) {
                    Type::Named(n) if n.name == "Outcome" => n.args.first().cloned(),
                    _ => None,
                };
                let present = matches!(strip(&e.ty), Type::Optional(_)) && inner_ty.map_or(true, |t| !matches!(strip(&t), Type::Optional(_)));
                // the success value takes the present layers the expression's deeper optional type adds (D-952)
                let ok = match fortis_mir::build::success_layers(&e.ty, &value.ty) {
                    0 if present => "Some(v)".to_string(),
                    _ => success_injected(&e.ty, &value.ty),
                };
                format!("(match {v} {{ Ok(v) => {ok}, Err({}) => {l}: {{\n{}\n}} }})", self.binding(*bind), indent(&h, 1))
            }
            ExprKind::If { cond, then, els } => {
                let c = self.expr(cond, Want::Value);
                let a = self.value_block_typed(then, &e.ty);
                let b = self.value_block_typed(els, &e.ty);
                format!("(if {c} {{ {a} }} else {{ {b} }})")
            }
            ExprKind::Match { scrutinee, arms } => self.match_typed(scrutinee, arms, true, &e.ty),
            ExprKind::Block(b) => self.value_block(b),
            ExprKind::Fail(a) if fortis_types::types::known(&a.ty) && name_of(&a.ty) != Some("Failure") && !self.prog.type_def(name_of(&a.ty).unwrap_or("")).map_or(false, |d| matches!(d.kind, TypeKind::Error { .. })) => {
                format!("{{ let _ = {}; rt::dynamic(\"fail of a non-failure value\") }}", self.expr(a, Want::Any))
            }
            ExprKind::Fail(a) => {
                let v = self.expr(a, Want::Value);
                // `fail` leaves the function: the open statements' temporaries and operands in flight drop newest
                // first, before the blocks do (7.9, 10.8; D-920). An expression is not the statement's last word:
                // the statement still drops its temporaries at its end when this branch does not run.
                let ab = self.abandon_live();
                if ab.is_empty() {
                    // `.into()`: a test's result is a TestFailure, which a failure converts into (D-2691)
                    self.fail_ret(&format!("({v}).into()"))
                } else {
                    format!("{{ let __f = {v}; {ab} {} }}", self.fail_ret("__f.into()"))
                }
            }
            ExprKind::Validate { value, lo, hi, length } => {
                let v = self.expr(value, Want::Value);
                let n = if *length && is_string(&value.ty, self.prog) {
                    "rt::text::scalar_count(&__v) as i128".to_string()
                } else if *length {
                    "__v.len() as i128".to_string()
                } else {
                    "__v as i128".to_string()
                };
                let b = |x: &Option<i128>| x.map_or("None".to_string(), |v| format!("Some({v})"));
                format!("{{ let __v = {v}; rt::numeric::validate({n}, {}, {}, {:?}).map(|_| __v) }}", b(lo), b(hi), source_name(self.f))
            }
            ExprKind::Wrap { value, .. } => self.expr(value, Want::Value),
            ExprKind::ToDynamic { iface, value, borrowed } => {
                if matches!(strip(&e.ty), Type::Fn { .. }) {
                    self.audit.dynamic_closures += 1;
                    return format!("(::std::boxed::Box::new({}) as {})", self.expr(value, Want::Value), rust_ty(&e.ty, self.prog));
                }
                let tr = match strip(&e.ty) {
                    Type::Dynamic(n) => dyn_name(&self.dyn_target(n, &value.ty), self.prog),
                    Type::Loan { inner, .. } => match &**inner {
                        Type::Dynamic(n) => dyn_name(&self.dyn_target(n, &value.ty), self.prog),
                        _ => ident(iface),
                    },
                    _ => ident(iface),
                };
                if *borrowed {
                    format!("({} as &dyn {tr})", self.expr(value, Want::Ref))
                } else {
                    format!("(::std::boxed::Box::new({}) as ::std::boxed::Box<dyn {tr}>)", self.expr(value, Want::Value))
                }
            }
            ExprKind::Await(x) => {
                // `await e` (12.3): a cancelled task leaves here, unwinding the open blocks.
                // Temporaries the future borrows are bound around the poll, not inside the future expression.
                self.await_depth += 1;
                let fut = self.awaitable(x);
                self.await_depth -= 1;
                let ab = self.exit_code(0, true);
                let body = if self.test && !self.is_async {
                    format!("rt::task::block_on({fut}).unwrap_or_else(|_| rt::dynamic(\"test task cancelled\"))")
                } else {
                    format!("(match {fut}.await {{ Ok(__v) => __v, Err(__c) => {{ {ab} return Err(__c); }} }})")
                };
                if self.await_lets.is_empty() {
                    body
                } else {
                    let lets = std::mem::take(&mut self.await_lets);
                    format!("{{ {} {body} }}", lets.join(" "))
                }
            }
            // a statement temporary lives in a local until the statement drops it, so an interpolation hole is not
            // dropped inside `rt::interp!` before the enclosing call returns (5.7, 7.9)
            ExprKind::Temp { local, value } => {
                // the slot is hoisted as `None` and filled where this operand is evaluated, so a skipped
                // `&&` / `||` / `??` operand never creates the value (5.7). The `is_none` guard initialises
                // once, including when an intrinsic lowers the expression twice. A read reborrows; an owned
                // use moves the value out, and the statement drop's `take` then finds `None`.
                let n = self.names[*local as usize].clone();
                let holder = if self.temp_inits.contains_key(local) { None } else { recovery_holder_inner(value, self.prog) };
                let v = if let Some(code) = self.temp_inits.get(local).cloned() {
                    code
                } else if let Some(inner) = holder {
                    let code = self.recovery_holder(value);
                    let ann = if is_string(&inner, self.prog) {
                        "std::borrow::Cow<str>".to_string()
                    } else {
                        self.mo_temps.insert(*local);
                        format!("rt::MaybeOwned<{}>", self.ty(&inner))
                    };
                    self.emitted_temps.push(*local);
                    self.hoist.push(format!("let mut {n}: Option<{ann}> = None;"));
                    self.hoist_owners.push(*local);
                    self.forms[*local as usize] = Form::Owned;
                    self.temp_inits.insert(*local, code.clone());
                    self.note_temp(*local);
                    code
                } else {
                    self.emitted_temps.push(*local);
                    let ann = if annotatable(&e.ty, self.prog) { format!(": Option<{}>", self.ty(&e.ty)) } else { String::new() };
                    self.hoist.push(format!("let mut {n}{ann} = None;"));
                    self.hoist_owners.push(*local);
                    self.forms[*local as usize] = Form::Owned;
                    let code = self.expr(value, Want::Value);
                    self.temp_inits.insert(*local, code.clone());
                    self.note_temp(*local);
                    code
                };
                let init = format!("if {n}.is_none() {{ {n} = Some({v}); }}");
                match want {
                    Want::Value if trivial(&e.ty, self.prog) => format!("{{ {init} *{n}.as_ref().unwrap() }}"),
                    Want::Value => format!("{{ {init} {n}.take().unwrap() }}"),
                    Want::RefMut => format!("{{ {init} {n}.as_mut().unwrap() }}"),
                    _ => format!("{{ {init} &*{n}.as_mut().unwrap() }}"),
                }
            }
        }
    }

    /// The value a loan payload may own through a conditional aggregate fallback.
    fn loan_payload_type(ty: &Type) -> Option<&Type> {
        match ty {
            Type::Loan { inner, .. } => Some(inner),
            Type::Optional(inner) => Self::loan_payload_type(inner),
            _ => None,
        }
    }

    /// The class name a dropped value announces, when that value itself has `cleanup` (a field's cleanup is
    /// announced by destroying the field, as the interpreter announces only the instance it drops).
    fn cleanup_trace(&self, ty: &Type) -> Option<String> {
        let n = name_of(ty)?;
        self.prog.type_def(n).filter(|d| d.cleanup.is_some()).map(|_| n.to_string())
    }

    /// The call that destroys an owned value of type `ty`. A type parameter's class, or the class behind a `dynamic`
    /// value, is unknown here: the runtime lets the value's own cleanup announce it, when it has one (D-771, D-959).
    fn drop_call(ty: &Type) -> &'static str {
        match strip(ty) {
            Type::TypeParam(_) => "rt::trace::drop_generic",
            Type::Dynamic(_) => "rt::trace::drop_dynamic",
            _ => "drop",
        }
    }

    /// Statement temporaries, reverse creation order (7.9). Each slot is an `Option`: a skipped operand left
    /// it `None`, and `take` drops only a value that was created. `skip` holds a `for` source this statement
    /// moved into the iterator. An absent optional announces nothing. An `Outcome` announces its success value
    /// only when the success is present. A field or tuple element moved out of the temporary stashes the other
    /// parts; those slots are dropped here, in declaration or index order, after the consumer. No second
    /// `drop Name` (the parent's own cleanup is the only trace, and a moved field of a cleanup parent is not split).
    fn temp_drops(&self, s: &Stmt, skip: &[LocalId]) -> String {
        let moved_fields = field_moved_temps(s);
        let mut out = Vec::new();
        for &t in s.temps.iter().rev() {
            if skip.contains(&t) {
                continue;
            }
            out.push(self.temp_drop(t, moved_fields.contains(&t)));
        }
        out.join(" ")
    }

    /// The drop of one statement temporary's slot, and of the hold slots of the parts a field or element move
    /// left behind. `take` finds `None` when the value was never made or was moved on, so it destroys nothing.
    fn temp_drop(&self, t: LocalId, fields_moved: bool) -> String {
        let mut out = Vec::new();
        let ty = self.f.locals[t as usize].ty.clone();
        let name = self.names[t as usize].clone();
        out.push(if self.mo_temps.contains(&t) { self.temp_holder_drop_slot(&name, &ty) } else { self.temp_drop_slot(&name, &ty) });
        if fields_moved {
            if let Some(fields) = self.splittable_fields(&ty) {
                for (fname, _) in fields {
                    let slot = self.hold_slot(t, &fname);
                    out.push(format!("if let Some(__r) = {slot}.take() {{ drop(__r); }}"));
                }
            }
        }
        let paths = tuple_paths_in_fn(self.f, t);
        if !paths.is_empty() {
            for (slot, _) in self.tuple_hold_plan(t, &ty, &paths) {
                out.push(format!("if let Some(__r) = {slot}.take() {{ drop(__r); }}"));
            }
        }
        out.join(" ")
    }

    /// What an exit runs for the statements open in block `depth`, innermost first: each one's live temporaries
    /// and operands in flight, newest first (5.7, 7.9; D-918..D-920). A transfer statement (`return`, `break`,
    /// `continue`, `give`, `recover`, `fail`) drops its own temporaries itself, after its value, so it is left out.
    fn open_drops(&self, depth: usize) -> Vec<String> {
        let mut out = Vec::new();
        let last = self.open.len().wrapping_sub(1);
        for (i, st) in self.open.iter().enumerate().rev() {
            if st.depth != depth || (i == last && self.in_transfer) {
                continue;
            }
            for l in st.live.iter().rev() {
                match l {
                    Live::Temp(t) if st.skip.contains(t) => {}
                    Live::Temp(t) => out.push(self.temp_drop(*t, st.split.contains(t))),
                    Live::Flight(_, drop) => out.push(drop.clone()),
                    Live::Item(name, local) => match local {
                        Some(l) if self.manual.contains(l) => out.push(format!("drop({name}.take());")),
                        Some(l) if self.moved.contains(l) || self.partial.contains(l) => {}
                        _ => out.push(format!("drop({name});")),
                    },
                }
            }
        }
        out
    }

    /// A statement temporary has been made: it joins the record of the open statement that owns it (5.7; D-920).
    fn note_temp(&mut self, t: LocalId) {
        let at = self.open.iter().rposition(|o| o.temps.contains(&t)).or_else(|| self.open.len().checked_sub(1));
        if let Some(i) = at {
            if !self.open[i].live.iter().any(|l| matches!(l, Live::Temp(x) if *x == t)) {
                self.open[i].live.push(Live::Temp(t));
            }
        }
    }

    /// A field of a statement temporary (7.4, 7.9). The parent slot stays occupied for a read or a copy.
    fn temp_field_use(&mut self, local: LocalId, field: &str, u: Use, ty: &Type, want: Want, line: u32) -> String {
        if u == Use::Move {
            return self.move_temp_field(local, field, line);
        }
        let n = self.names[local as usize].clone();
        let f = ident(field);
        let borrow = if matches!(u, Use::Editable) || matches!(want, Want::RefMut) {
            format!("{n}.as_mut().unwrap().{f}")
        } else {
            format!("{n}.as_ref().unwrap().{f}")
        };
        match (want, u) {
            (Want::Value, Use::Copy) if !trivial(ty, self.prog) => {
                self.audit.clone_at(&self.f.name, line, "copy");
                if is_string(ty, self.prog) {
                    format!("{borrow}.to_string() /* copy */")
                } else {
                    format!("{borrow}.clone() /* copy */")
                }
            }
            (Want::Ref | Want::Str, _) => format!("&{borrow}"),
            (Want::RefMut, _) => format!("&mut {borrow}"),
            _ => borrow,
        }
    }

    /// Move one non-copyable field out of a statement temporary. Every field is stashed, the requested one is
    /// taken now, and `temp_drops` drops whatever is still there at the end of the statement (7.9). A parent
    /// that declares `cleanup` cannot be taken apart in safe Rust (its `Drop` forbids the move); that shape
    /// is a loud refusal.
    fn move_temp_field(&mut self, local: LocalId, field: &str, line: u32) -> String {
        let n = self.names[local as usize].clone();
        let ty = self.local_ty(local).clone();
        let f = ident(field);
        let Some(fields) = self.splittable_fields(&ty) else {
            if crate::declares_cleanup(self.prog, &ty) {
                return self.err(line, format!("moving field `{field}` out of a temporary that declares cleanup"));
            }
            return format!("{{ let mut __mv = {n}.take().unwrap(); __mv.{f} }}");
        };
        self.ensure_hold_slots(local, &fields);
        let split = self.split_stores(&n, &ty, local, &fields);
        let slot = self.hold_slot(local, field);
        format!("{{ {split} {slot}.take().unwrap() }}")
    }

    fn hold_slot(&self, local: LocalId, field: &str) -> String {
        format!("__hold{local}_{}", ident(field))
    }

    /// Fields of a class with no cleanup of its own, or of an anonymous record, in declaration order.
    /// `None` for a cleanup class (it is not taken apart) and for anything else.
    fn splittable_fields(&self, ty: &Type) -> Option<Vec<(String, Type)>> {
        match strip(ty) {
            Type::Record(fs) => Some(fs.clone()),
            Type::Named(n) => {
                let d = self.prog.type_def(&n.name)?;
                if d.cleanup.is_some() {
                    return None;
                }
                let TypeKind::Class { fields } = &d.kind else { return None };
                let map: Vec<(String, Type)> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
                Some(fields.iter().map(|f| (f.name.clone(), crate::subst_type(&f.ty, &map))).collect())
            }
            _ => None,
        }
    }

    fn ensure_hold_slots(&mut self, local: LocalId, fields: &[(String, Type)]) {
        if !self.split_hoisted.insert(local) {
            return;
        }
        for (name, ft) in fields {
            let slot = self.hold_slot(local, name);
            self.hoist.push(format!("let mut {slot}: Option<{}> = None;", self.ty(ft)));
            self.hoist_owners.push(local);
        }
    }

    /// Take the parent once and stash every field. A second move in the same statement finds the slot empty.
    fn split_stores(&self, n: &str, ty: &Type, local: LocalId, fields: &[(String, Type)]) -> String {
        let body = match strip(ty) {
            Type::Named(nm) if crate::recursive_class(self.prog, &nm.name) => {
                let name = ident(&nm.name);
                let pat = fields.iter().map(|(f, _)| ident(f)).collect::<Vec<_>>().join(", ");
                let stores = fields.iter().map(|(f, _)| format!("{} = Some({});", self.hold_slot(local, f), ident(f))).collect::<Vec<_>>().join(" ");
                format!("let {name}(__box) = __mv; let {name}_ {{ {pat}, .. }} = *__box; {stores}")
            }
            _ => fields.iter().map(|(f, _)| format!("{} = Some(__mv.{});", self.hold_slot(local, f), ident(f))).collect::<Vec<_>>().join(" "),
        };
        format!("if {n}.is_some() {{ let __mv = {n}.take().unwrap(); {body} }}")
    }

    /// A tuple element of a statement temporary (7.9). A read or a copy borrows through the path. A move stashes
    /// every element the path does not take, including elements of a tuple the path passes through (`.0.1`).
    fn temp_tuple_use(&mut self, p: &Place, u: Use, ty: &Type, want: Want, line: u32) -> String {
        if u == Use::Move {
            return self.move_temp_tuple(p, line);
        }
        let n = self.names[p.local as usize].clone();
        let path = tuple_proj_path(&p.proj);
        let borrow = if matches!(u, Use::Editable) || matches!(want, Want::RefMut) {
            format!("{n}.as_mut().unwrap(){path}")
        } else {
            format!("{n}.as_ref().unwrap(){path}")
        };
        match (want, u) {
            (Want::Value, Use::Copy) if !trivial(ty, self.prog) => {
                self.audit.clone_at(&self.f.name, line, "copy");
                if is_string(ty, self.prog) {
                    format!("{borrow}.to_string() /* copy */")
                } else {
                    format!("{borrow}.clone() /* copy */")
                }
            }
            (Want::Ref | Want::Str, _) => format!("&{borrow}"),
            (Want::RefMut, _) => format!("&mut {borrow}"),
            _ => borrow,
        }
    }

    /// Move one element out of a statement temporary tuple. The parent is taken once and every element is
    /// stashed; `temp_drops` drops whatever is still there at the end of the statement, after the consumer
    /// (7.9, D-312). The slot stays an `Option`, so the move is not a move out of its shared borrow (E0507).
    fn move_temp_tuple(&mut self, p: &Place, line: u32) -> String {
        let n = self.names[p.local as usize].clone();
        let ty = self.local_ty(p.local).clone();
        let indices: Vec<u32> = p.proj.iter().map(|pr| match pr {
            Proj::Tuple(i) => *i,
            _ => 0,
        }).collect();
        let paths = tuple_paths_in_fn(self.f, p.local);
        let slots = self.tuple_hold_plan(p.local, &ty, &paths);
        let slot = tuple_hold_name(p.local, &indices);
        if !slots.iter().any(|(name, _)| name == &slot) {
            return self.err(line, "moving a tuple element out of a temporary whose shape is not a tuple".to_string());
        }
        self.ensure_tuple_holds(p.local, &slots);
        let split = self.tuple_split_stores(&n, &ty, p.local, &paths);
        format!("{{ {split} {slot}.take().unwrap() }}")
    }

    fn ensure_tuple_holds(&mut self, local: LocalId, slots: &[(String, Type)]) {
        if !self.split_hoisted.insert(local) {
            return;
        }
        for (slot, ft) in slots {
            self.hoist.push(format!("let mut {slot}: Option<{}> = None;", self.ty(ft)));
            self.hoist_owners.push(local);
        }
    }

    /// Element slots for every tuple-element move of `local`, left to right. A path that continues into an
    /// element splits that element; the element a path stops on is one slot.
    fn tuple_hold_plan(&self, local: LocalId, ty: &Type, paths: &[Vec<u32>]) -> Vec<(String, Type)> {
        let mut out = Vec::new();
        self.plan_tuple_holds(local, ty, &[], paths, &mut out);
        out
    }

    fn plan_tuple_holds(&self, local: LocalId, ty: &Type, prefix: &[u32], paths: &[Vec<u32>], out: &mut Vec<(String, Type)>) {
        let Type::Tuple(elems) = strip(ty) else { return };
        for (i, et) in elems.iter().enumerate() {
            let mut path = prefix.to_vec();
            path.push(i as u32);
            let descends = matches!(strip(et), Type::Tuple(_)) && paths.iter().any(|p| p.len() > path.len() && p.starts_with(&path));
            if descends {
                self.plan_tuple_holds(local, et, &path, paths, out);
            } else {
                out.push((tuple_hold_name(local, &path), et.clone()));
            }
        }
    }

    /// Take the parent once and stash every element. A second move in the same statement finds the slot empty.
    fn tuple_split_stores(&self, n: &str, ty: &Type, local: LocalId, paths: &[Vec<u32>]) -> String {
        let body = self.tuple_stash_body("__mv", ty, local, &[], paths);
        format!("if {n}.is_some() {{ let __mv = {n}.take().unwrap(); {body} }}")
    }

    fn tuple_stash_body(&self, src: &str, ty: &Type, local: LocalId, prefix: &[u32], paths: &[Vec<u32>]) -> String {
        let Type::Tuple(elems) = strip(ty) else { return String::new() };
        let mut parts = Vec::new();
        for (i, et) in elems.iter().enumerate() {
            let mut path = prefix.to_vec();
            path.push(i as u32);
            let descends = matches!(strip(et), Type::Tuple(_)) && paths.iter().any(|p| p.len() > path.len() && p.starts_with(&path));
            if descends {
                let binding = format!("__te{}", path.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("_"));
                let inner = self.tuple_stash_body(&binding, et, local, &path, paths);
                parts.push(format!("{{ let {binding} = {src}.{i}; {inner} }}"));
            } else {
                let slot = tuple_hold_name(local, &path);
                parts.push(format!("{slot} = Some({src}.{i});"));
            }
        }
        parts.join(" ")
    }

    fn temp_drop_slot(&self, name: &str, ty: &Type) -> String {
        if let Type::Named(n) = strip(ty) {
            if n.name == "Outcome" {
                let success = n.args.first().cloned();
                let success = success.unwrap_or_else(|| ty.clone());
                let ok = self.drop_owned("__p", &success);
                return format!("if let Some(__slot) = {name}.take() {{ match __slot {{ Ok(__p) => {ok} Err(__e) => {{ drop(__e); }} }} }}");
            }
        }
        let body = self.drop_owned("__slot", ty);
        format!("if let Some(__slot) = {name}.take() {{ {body} }}")
    }

    /// The drop of a slot that holds an `or recover`'s `MaybeOwned` (D-446): the replacement is announced and
    /// destroyed only when it was made; a borrowed success belongs to what the try expression borrows, and its
    /// end announces nothing (7.9).
    fn temp_holder_drop_slot(&self, name: &str, ty: &Type) -> String {
        let trace = self.cleanup_trace(ty).map(|n| format!("if matches!(__slot, rt::MaybeOwned::Owned(_)) {{ rt::trace::event(\"drop {n}\"); }} ")).unwrap_or_default();
        format!("if let Some(__slot) = {name}.take() {{ {trace}drop(__slot); }}")
    }

    /// Drop an owned value. Optional layers are peeled: only a present payload is announced, and an absent
    /// optional announces nothing (7.9).
    fn drop_owned(&self, expr: &str, ty: &Type) -> String {
        let mut layers = 0usize;
        let mut cur = ty;
        loop {
            match strip(cur) {
                Type::Optional(inner) => {
                    layers += 1;
                    cur = inner.as_ref();
                }
                _ => break,
            }
        }
        let trace = self.cleanup_trace(cur).map(|n| format!("rt::trace::event(\"drop {n}\"); ")).unwrap_or_default();
        let drop = Self::drop_call(cur);
        if layers == 0 {
            format!("{{ {trace}{drop}({expr}); }}")
        } else {
            let pat = format!("{}__d{}", "Some(".repeat(layers), ")".repeat(layers));
            format!("{{ if let {pat} = {expr} {{ {trace}{drop}(__d); }} }}")
        }
    }

    fn pull_drops(&mut self) -> String {
        self.in_transfer = true;
        self.transfer_drops.last().cloned().unwrap_or_default()
    }

    fn binding(&self, l: LocalId) -> String {
        let n = &self.names[l as usize];
        if self.f.locals[l as usize].mutable {
            format!("mut {n}")
        } else {
            n.clone()
        }
    }

    fn konst(&mut self, c: &Const, ty: &Type, want: Want) -> String {
        match c {
            Const::Void => "()".into(),
            Const::Bool(b) => b.to_string(),
            Const::Int(n) => format!("{n}{}", int_suffix(ty)),
            Const::Float(b) => {
                let x = f64::from_bits(*b);
                if x.is_finite() {
                    format!("{x:?}f64")
                } else {
                    format!("f64::from_bits({b:#x})")
                }
            }
            Const::Float32(b) => format!("f32::from_bits({b:#x})"),
            Const::Decimal(d) => format!("rt::Decimal::parse({d:?}).unwrap()"),
            Const::Duration(ns) => format!("rt::Duration({ns})"),
            Const::Str(s) => match want {
                Want::Ref | Want::Str | Want::Any => format!("{s:?}"),
                _ => format!("String::from({s:?})"),
            },
            Const::Bytes(b) => format!("vec!{b:?}"),
            Const::Null => "None".into(),
        }
    }

    fn binary(&mut self, op: BinOp, a: &Expr, b: &Expr) -> String {
        let sym = op.symbol();
        if op == BinOp::Eq || op == BinOp::Ne {
            if matches!(b.kind, ExprKind::Const(Const::Null)) {
                let x = self.expr(a, Want::Any);
                return if op == BinOp::Eq { format!("{x}.is_none()") } else { format!("{x}.is_some()") };
            }
            if matches!(a.kind, ExprKind::Const(Const::Null)) {
                let x = self.expr(b, Want::Any);
                return if op == BinOp::Eq { format!("{x}.is_none()") } else { format!("{x}.is_some()") };
            }
        }
        if op == BinOp::Eq || op == BinOp::Ne {
            if let (Type::Optional(ai), Type::Optional(bi)) = (strip(&a.ty), strip(&b.ty)) {
                // Compare read representations. A generic optional parameter is
                // Option<&T>; injected T must be Some(&T), without a Clone bound.
                let x = self.opt_read_arg(a, ai);
                let y = self.opt_read_arg(b, bi);
                return format!("({x} {sym} {y})");
            }
            let (ao, bo) = (matches!(strip(&a.ty), Type::Optional(_)), matches!(strip(&b.ty), Type::Optional(_)));
            if ao != bo && fortis_types::types::known(&a.ty) && fortis_types::types::known(&b.ty) {
                // a present `T` compared with a `T?` (present injection, 6.8)
                let (o, p) = if ao { (a, b) } else { (b, a) };
                let x = self.expr(o, Want::Any);
                let y = self.expr(p, Want::Value);
                let cmp = if is_string(&p.ty, self.prog) { format!("{x}.as_ref().map(|v| rt::show::s(v)) {sym} Some(rt::show::s(&{y}))") } else { format!("{x}.clone() {sym} Some({y})") };
                return format!("({cmp})");
            }
        }
        if op.is_comparison() {
            if fortis_types::types::int_bounds(&a.ty).is_some() && fortis_types::types::int_bounds(&b.ty).is_some() && int_suffix(&a.ty) != int_suffix(&b.ty) {
                // All Fortis integer values fit i128. Compare accepted operands of different
                // machine widths without changing either value (a Byte and an Int literal, D-560).
                return format!("(({} as i128) {sym} ({} as i128))", self.expr(a, Want::Value), self.expr(b, Want::Value));
            }
            if is_string(&a.ty, self.prog) || is_string(&b.ty, self.prog) {
                let x = self.expr(a, Want::Any);
                let y = self.expr(b, Want::Any);
                return format!("(rt::show::s(&{x}) {sym} rt::show::s(&{y}))");
            }
            if trivial(&a.ty, self.prog) && trivial(&b.ty, self.prog) {
                return format!("({} {sym} {})", self.expr(a, Want::Value), self.expr(b, Want::Value));
            }
            return format!("({} {sym} {})", self.expr(a, Want::Ref), self.expr(b, Want::Ref));
        }
        // a signed remainder the checker proved is the language's: `Int.MIN % -1` is 0, as `Int.rem`, the interpreter
        // and the VM give it, where Rust's `%` panics; every other remainder is the same (D-240). A proved `/` never
        // divides the minimum by -1: the checker leaves that division unproved (6.4)
        if op == BinOp::Rem && matches!(rust_ty(&a.ty, self.prog).as_str(), "i64" | "i32" | "i16" | "i8") {
            return format!("({}).wrapping_rem({})", self.expr(a, Want::Value), self.expr(b, Want::Value));
        }
        format!("({} {sym} {})", self.expr(a, Want::Value), self.expr(b, Want::Value))
    }

    /// An argument converted to its parameter's mode.
    /// An optional place where a non-optional value is wanted: the checker narrowed it (`if v != null`), so its
    /// value is unwrapped, moved, copied or lent as the place is used. None when it is not such a place.
    pub fn narrowed(&mut self, e: &Expr, want: &Type) -> Option<String> {
        let ExprKind::Place(p, u) = &e.kind else { return None };
        let declared = self.place_ty(p);
        let Type::Optional(inner) = strip(&declared) else { return None };
        if matches!(strip(want), Type::Optional(_) | Type::TypeParam(_)) || !fortis_types::types::known(want) {
            return None;
        }
        if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef {
            // an optional read parameter is `Option<&T>` (D-2): narrowed, it is the `&T`
            return Some(self.opt_ref_read(p, *u, want, Want::Value, e.line));
        }
        if p.proj.is_empty() && self.manual.contains(&p.local) && matches!(u, Use::Move | Use::Editable) {
            // moved on this path and not on another: taken out of the `Option` that records it (D-2302)
            return Some(self.manual_narrowed(p.local, *u, want, Want::Any, 1, e.line));
        }
        let code = self.place(p);
        let base = if p.proj.is_empty() && self.forms[p.local as usize] != Form::Owned { format!("(*{code})") } else { code };
        if *u == Use::Move {
            self.note_narrowed_move(p);
        }
        Some(match u {
            Use::Move => format!("{base}.unwrap()"),
            // an editable loan of a narrowed optional is `&mut T` (the receiver of `editable p.m()`), not a shared borrow
            Use::Editable => format!("{base}.as_mut().unwrap()"),
            _ if trivial(inner, self.prog) => format!("{base}.unwrap()"),
            Use::Copy => {
                self.audit.clone_at(&self.f.name, e.line, "copy");
                format!("{base}.clone().unwrap()")
            }
            _ => format!("{base}.as_ref().unwrap()"),
        })
    }

    pub fn arg(&mut self, a: &Arg, pty: Option<&Type>) -> String {
        if let Some(code) = pty.and_then(|pt| self.narrowed(&a.value, pt)) {
            return code;
        }
        let t = pty.unwrap_or(&a.value.ty).clone();
        let t = &t;
        if a.mode != Mode::Editable && optional_bottom_conversion(&a.value.ty, t, "__value", self.prog).is_some() {
            let value = self.expr_as(&a.value, t);
            return if a.mode == Mode::Read && !trivial(t, self.prog) && opt_read_inner(t, self.prog).is_none() {
                format!("&({value})")
            } else { value };
        }
        if let Type::Fn { params, param_modes, .. } = strip(t) {
            let mode = if a.mode == Mode::Read && fn_read_borrowed(t) { Want::Ref } else if a.mode == Mode::Editable { Want::RefMut } else { Want::Value };
            if let Some(code) = self.callable_conversion(&a.value, t, mode) {
                return if a.mode == Mode::Read && fn_read_borrowed(t) { format!("&({code})") } else { code };
            }
            // a callable passed for a generic callback whose parameters, at this instantiation, take another form
            // than the callable's own (`fn(T?) Int` takes `Option<&i64>`, a lambda over `Int?` an `Option<i64>`): the
            // callable keeps its own form and an adapter takes the callback's (X-1254)
            if let Some(code) = self.adapted_callable_arg(a, t) {
                return code;
            }
            // a closure value (not a literal) passed where `fn(T) U` takes generic parameters by reference: adapt it
            if !matches!(a.value.kind, ExprKind::Closure { .. }) {
                if let Type::Fn { params: have, .. } = strip(&a.value.ty) {
                    let adapt: Vec<bool> = params.iter().zip(have.iter()).enumerate().map(|(i, (want, h))| fn_param_mode(param_modes, i) == Mode::Read && !trivial(want, self.prog) && trivial(h, self.prog)).collect();
                    if adapt.iter().any(|x| *x) {
                        let f = self.expr(&a.value, Want::Any);
                        let ps: Vec<String> = adapt.iter().enumerate().map(|(i, by_ref)| if *by_ref { format!("__a{i}: &{}", rust_ty(&have[i], self.prog)) } else { format!("__a{i}") }).collect();
                        let cs: Vec<String> = adapt.iter().enumerate().map(|(i, by_ref)| if *by_ref { format!("*__a{i}") } else { format!("__a{i}") }).collect();
                        let body = format!("|{}| ({f})({})", ps.join(", "), cs.join(", "));
                        // the parameter is `&impl Fn`. The adapter is a temporary, so the call borrows it; a place
                        // of the original closure stays a borrow inside the adapter and is not moved (7.9, D-181).
                        return if a.mode == Mode::Read && fn_read_borrowed(t) { format!("&({body})") } else { body };
                    }
                }
            }
            // a closure passed for `fn(T) U` takes each non-trivial (or generic) parameter by reference
            self.closure_refs = Some(params.iter().enumerate().map(|(i, p)| fn_param_mode(param_modes, i) == Mode::Read && !trivial(p, self.prog)).collect());
            self.closure_generic = Some(params.iter().enumerate().map(|(i, p)| fn_param_mode(param_modes, i) == Mode::Read && matches!(strip(p), Type::TypeParam(_))).collect());
            // Read-mode `fn` borrows (`&impl Fn`), and `fn mut` borrows exclusively. `fn once` and `owned` take the value.
            let want = if a.mode == Mode::Editable || (a.mode == Mode::Read && matches!(strip(t), Type::Fn { kind, .. } if kind == "fn mut")) {
                Want::RefMut
            } else if a.mode == Mode::Read && fn_read_borrowed(t) {
                Want::Ref
            } else {
                Want::Value
            };
            let r = self.expr(&a.value, want);
            self.closure_refs = None;
            self.closure_generic = None;
            return r;
        }
        // an optional read parameter is `Option<&T>` (D-2)
        if a.mode == Mode::Read {
            if let Some(inner) = opt_read_inner(t, self.prog) {
                return self.opt_read_arg(&a.value, &inner);
            }
        }
        // a `Shared[T]` value where a `T` is read (a method's receiver, a plain parameter): read through the handle (7.8)
        if a.mode == Mode::Read && pty.map_or(false, |pt| name_of(pt) != Some("Shared")) && name_of(&a.value.ty) == Some("Shared") {
            let v = self.expr(&a.value, Want::Any);
            return if trivial(t, self.prog) { format!("*{v}.read()") } else { format!("&*{v}.read()") };
        }
        match a.mode {
            Mode::Owned => self.expr(&a.value, Want::Value),
            Mode::Editable => self.expr(&a.value, Want::RefMut),
            // a generic parameter is a reference in the generated signature (`x: &T`), whatever the instantiation
            Mode::Read if matches!(strip(t), Type::TypeParam(_)) && pty.is_some() => {
                // a read `String` parameter is a `&str`, but a `T` instantiated with `String` is read as `&String`:
                // the text is copied (outside `noalloc`, which keeps the plain loan)
                if let ExprKind::Place(p, _) = &a.value.kind {
                    if is_string(&a.value.ty, self.prog) && p.proj.is_empty() && self.forms[p.local as usize] != Form::Owned && !self.f.has("noalloc") {
                        return format!("&{}.to_string()", self.expr(&a.value, Want::Str));
                    }
                }
                // A function item has no `PartialEq` or `Show`, so it cannot instantiate `T`. Coerce it to a
                // function pointer, which has both and is still called as `T` (8.4).
                if let Some(fp) = fn_pointer_ty(strip(&a.value.ty), self.prog) {
                    let v = self.expr(&a.value, Want::Any);
                    return format!("&({v} as {fp})");
                }
                if matches!(&a.value.kind, ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef) {
                    // the `Option<&T>` itself, lent (D-2)
                    format!("&{}", self.expr(&a.value, Want::Any))
                } else if matches!(a.value.kind, ExprKind::Place(..)) || lent_element(&a.value, Want::Ref, self.prog) {
                    // a place, or an element's place (X-1323; D-2098): lent
                    self.expr(&a.value, Want::Ref)
                } else {
                    // a temporary (a literal, a call): its owned value, lent for the call
                    format!("&({})", self.expr(&a.value, Want::Value))
                }
            }
            // a value converted to `dynamic I` for a read parameter is lent as `&dyn I`: boxing it would pass a
            // `&Box<dyn I>`, which Rust unsizes (needing `Box<dyn I>: I`) instead of dereferencing (D-148)
            Mode::Read if matches!(strip(t), Type::Dynamic(_)) && matches!(a.value.kind, ExprKind::ToDynamic { .. }) => {
                let ExprKind::ToDynamic { value, .. } = &a.value.kind else { unreachable!() };
                let Type::Dynamic(n) = strip(t) else { unreachable!() };
                let n = self.dyn_target(n, &value.ty);
                format!("({} as &dyn {})", self.expr(value, Want::Ref), dyn_name(&n, self.prog))
            }
            // a `dynamic I` value (a box, a lent `&dyn I`, an element of a list of them) lent where `&dyn I` is read:
            // borrowed as the trait object, whichever it is (D-148)
            Mode::Read if matches!(strip(t), Type::Dynamic(_)) && matches!(strip(&a.value.ty), Type::Dynamic(_)) => {
                let Type::Dynamic(n) = strip(t) else { unreachable!() };
                let Type::Dynamic(have) = strip(&a.value.ty).clone() else { unreachable!() };
                let r = self.expr(&a.value, Want::Ref);
                if have.name == n.name {
                    format!("::std::borrow::Borrow::<dyn {}>::borrow({r})", dyn_name(n, self.prog))
                } else {
                    // a `dynamic B` read as the `dynamic A` that `B` requires: borrowed as `dyn B`, then upcast
                    format!("(::std::borrow::Borrow::<dyn {}>::borrow({r}) as &dyn {})", dyn_name(&have, self.prog), dyn_name(n, self.prog))
                }
            }
            Mode::Read => {
                // the parameter's type decides the passing form (the argument's may be a refinement or a literal's)
                let decide = if fortis_types::types::known(t) && !matches!(strip(t), Type::TypeParam(_)) { t.clone() } else { a.value.ty.clone() };
                if trivial(&decide, self.prog) || loan_is_value(&decide, self.prog) {
                    self.expr(&a.value, Want::Value)
                } else if is_string(&decide, self.prog) {
                    self.expr(&a.value, Want::Str)
                } else {
                    self.expr(&a.value, Want::Ref)
                }
            }
        }
    }

    /// The interface a class value is converted to, with the type arguments the class implements it at: a generic
    /// callee's parameter `dynamic Box[T]` names its own `T`, which the caller instantiates by the value's class
    /// (`Both implements Box[Int]` is `dyn Box<i64>`; D-1550). Any other target is kept as written.
    fn dyn_target(&self, target: &fortis_types::types::NamedT, value: &Type) -> fortis_types::types::NamedT {
        let Some(class) = name_of(value).and_then(|c| self.prog.type_def(c)) else { return target.clone() };
        let Some((_, args)) = class.iface_args.iter().find(|(i, _)| *i == target.name) else { return target.clone() };
        let subst = class.type_params.iter().cloned().zip(args_of(value)).collect();
        let mut out = target.clone();
        out.args = args.iter().map(|a| crate::subst_tparams(a, &subst)).collect();
        out
    }

    /// A class's callable field declared over its type parameters, with the class's instantiation `owner`: the
    /// declared type and the substitution, when the field's form at that instantiation is not its type's own.
    fn generic_callable_field(&self, class: &str, owner: &Type, field: &str) -> Option<(Type, crate::callable::Subst)> {
        let d = self.prog.type_def(class)?;
        if d.type_params.is_empty() || !is_user_module(&d.module) {
            return None;
        }
        let TypeKind::Class { fields } = &d.kind else { return None };
        let decl = fields.iter().find(|f| f.name == field)?.ty.clone();
        if !matches!(strip(&decl), Type::Fn { dynamic: false, .. }) {
            return None;
        }
        let s: crate::callable::Subst = d.type_params.iter().cloned().zip(args_of(owner)).collect();
        let inst = crate::subst_tparams(&decl, &s.clone().into_iter().collect());
        crate::callable::differs(&decl, &s, &inst, &Default::default(), self.prog).then_some((decl, s))
    }

    /// The items of an inline choice of `count` functions of type `ty` (X-1255): its enum, and the generic function that
    /// calls a variant, so a call made before a later statement gives another variant does not need that variant's
    /// type yet. An item inside a generic function names its own type parameters, not the function's (rustc E0401).
    fn choice_items(&self, choice: &str, ty: &Type, count: usize) -> Option<String> {
        let Type::Fn { params, param_modes, ret, kind, modifiers, .. } = strip(ty) else { return None };
        let ps = (0..count).map(|k| format!("__F{k}")).collect::<Vec<_>>().join(", ");
        let vs = (0..count).map(|k| format!("V{k}(__F{k})")).collect::<Vec<_>>().join(", ");
        let fps: Vec<String> = params.iter().enumerate().map(|(i, t)| param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog)).collect();
        let result = callable_result(ret, modifiers, self.prog);
        let r = if result == "()" { String::new() } else { format!(" -> {result}") };
        let (tr, borrow) = if kind == "fn mut" { ("FnMut", "&mut ") } else { ("Fn", "&") };
        let args: Vec<String> = (0..params.len()).map(|i| format!("__a{i}")).collect();
        let typed: Vec<String> = fps.iter().enumerate().map(|(i, t)| format!("__a{i}: {t}")).collect();
        let call = format!(
            "#[allow(dead_code)] fn __call{choice}<{}__F: {tr}({}){r}>(__f: {borrow}__F{}{}){r} {{ __f({}) }}",
            self.item_generics(ty), fps.join(", "), if typed.is_empty() { "" } else { ", " }, typed.join(", "), args.join(", ")
        );
        Some(format!("enum {choice}<{ps}> {{ {vs} }}\n{call}"))
    }

    /// The type parameters `ty` names, with their bounds, as the head of an item's generic list.
    fn item_generics(&self, ty: &Type) -> String {
        let mut tparams = Vec::new();
        crate::callable::params_in(ty, &mut tparams);
        tparams.iter().map(|p| format!("{}, ", generic_param(self.prog, &self.f.bounds, p))).collect()
    }

    /// The items of a collection of functions of different types (`fn_lists`): the choice of them, and the function that
    /// makes each one an element, a closure of the element's type that calls the variant it holds. Every element is made
    /// by that one function, so all have one Rust type, with no box (D-1887).
    fn element_items(&self, list: LocalId, ty: &Type, count: usize) -> Option<String> {
        let choice = format!("__Choice{list}");
        let Type::Fn { params, param_modes, ret, kind, modifiers, .. } = strip(ty) else { return None };
        let fps: Vec<String> = params.iter().enumerate().map(|(i, t)| param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog)).collect();
        let result = callable_result(ret, modifiers, self.prog);
        let r = if result == "()" { String::new() } else { format!(" -> {result}") };
        let (tr, borrow, held) = if kind == "fn mut" { ("FnMut", "&mut ", "mut ") } else { ("Fn", "&", "") };
        let bound = format!("{tr}({}){r}", fps.join(", "));
        let names: Vec<String> = (0..count).map(|k| format!("__F{k}")).collect();
        let bounds = names.iter().map(|n| format!("{n}: {bound}")).collect::<Vec<_>>().join(", ");
        let typed = fps.iter().enumerate().map(|(i, t)| format!("__a{i}: {t}")).collect::<Vec<_>>().join(", ");
        let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
        let arms = (0..count).map(|k| format!("{choice}::V{k}(__g) => __g({args})")).collect::<Vec<_>>().join(", ");
        Some(format!(
            "enum {choice}<{0}> {{ {1} }}\nfn __element{choice}<{2}{bounds}>({held}__c: {choice}<{0}>) -> impl {bound} {{ move |{typed}|{r} {{ match {borrow}__c {{ {arms} }} }} }}",
            names.join(", "), (0..count).map(|k| format!("V{k}(__F{k})")).collect::<Vec<_>>().join(", "), self.item_generics(ty)
        ))
    }

    /// A statement that gives a chosen function binding a function (`chosen_fns`): its initialiser declares the
    /// binding's choice enum and makes the first variant; an assignment makes another (X-1255; D-1101).
    fn chosen_give(&mut self, s: &Stmt, local: LocalId, value: &Expr) -> Option<String> {
        let count = *self.chosen.get(&local)?;
        let i = *self.chosen_at.get(&(s as *const Stmt as usize))?;
        // a function that does not fail, given to a `try fn` binding, is wrapped as for any other binding of one
        let target = self.f.locals[local as usize].ty.clone();
        let v = self.expr_as(value, &target);
        let name = self.names[local as usize].clone();
        let choice = format!("__Choice{local}");
        // a binding moved on one path and not on another is an `Option` (`manual`)
        let held = |v: String| if self.manual.contains(&local) { format!("Some({v})") } else { v };
        if let StmtKind::Let { .. } = s.kind {
            self.forms[local as usize] = Form::Owned;
            let items = self.choice_items(&choice, &target, count)?;
            let first = held(format!("{choice}::V{i}({v})"));
            if let Some(at) = self.deferred_lets.iter().position(|l| *l == local) {
                // declared before its scope's task set, as any other binding there (D-10)
                self.deferred_lets.remove(at);
                self.deferred_decls.push(if self.manual.contains(&local) { format!("{items}\nlet mut {name} = None;") } else { format!("{items}\nlet mut {name};") });
                return Some(format!("{name} = {first};"));
            }
            return Some(format!("{items}\nlet mut {name} = {first};"));
        }
        Some(format!("{name} = {};", held(format!("{choice}::V{i}({v})"))))
    }

    /// A use of a chosen function binding as a function: a closure of its type that calls the variant the binding
    /// holds, lending the binding (moving it, for a move). A call through the binding calls that closure.
    fn chosen_read(&mut self, p: &Place, u: Use, ty: &Type, want: Want, line: u32) -> Option<String> {
        if !p.proj.is_empty() {
            return None;
        }
        let count = *self.chosen.get(&p.local)?;
        let Type::Fn { params, param_modes, ret, kind, modifiers, .. } = strip(&self.f.locals[p.local as usize].ty).clone() else { return None };
        let ps: Vec<String> = params.iter().enumerate().map(|(i, t)| format!("__a{i}: {}", param_ty_in_fn(t, fn_param_mode(&param_modes, i), self.prog))).collect();
        let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
        let result = callable_result(&ret, &modifiers, self.prog);
        let r = if result == "()" { String::new() } else { format!(" -> {result}") };
        let choice = format!("__Choice{}", p.local);
        let comma = if args.is_empty() { "" } else { ", " };
        let arms = (0..count).map(|k| format!("{choice}::V{k}(__g) => __call{choice}(__g{comma}{args})")).collect::<Vec<_>>().join(", ");
        let mutable = kind == "fn mut";
        let code = if u == Use::Move {
            let v = self.place_expr(p, u, ty, Want::Value, line);
            let borrow = if mutable { "&mut " } else { "&" };
            format!("{{ let {}__c = {v}; move |{}|{r} {{ match {borrow}__c {{ {arms} }} }} }}", if mutable { "mut " } else { "" }, ps.join(", "))
        } else {
            let v = self.place_expr(p, u, ty, if mutable { Want::RefMut } else { Want::Ref }, line);
            format!("{{ let __c = {v}; move |{}|{r} {{ match __c {{ {arms} }} }} }}", ps.join(", "))
        };
        Some(match want {
            Want::Ref => format!("&({code})"),
            Want::RefMut => format!("&mut ({code})"),
            _ => code,
        })
    }

    /// A read of a generic class's callable field whose declared form differs from its instantiated type's: the field
    /// lent (moved, for a move) to an adapter of the type's form (X-1254; D-1100).
    fn generic_field_read(&mut self, p: &Place, u: Use, ty: &Type, want: Want, line: u32) -> Option<String> {
        let Some(Proj::Field(field)) = p.proj.last() else { return None };
        let owner = self.place_ty(&Place { local: p.local, proj: p.proj[..p.proj.len() - 1].to_vec() });
        if matches!(strip(&owner), Type::Optional(_)) {
            return None;
        }
        let class = name_of(&owner)?.to_string();
        let (decl, s) = self.generic_callable_field(&class, &owner, field)?;
        let inst = crate::subst_tparams(&decl, &s.clone().into_iter().collect());
        let empty = crate::callable::Subst::new();
        if !self.adapts(&decl, &s, &inst, &empty, line) {
            return None;
        }
        let code = self.place_expr(p, u, ty, if u == Use::Move { Want::Value } else { Want::Ref }, line);
        let adapted = self.adapted(&code, &decl, &s, &inst, &empty);
        Some(match want {
            Want::Ref => format!("&({adapted})"),
            Want::RefMut => format!("&mut ({adapted})"),
            _ => adapted,
        })
    }

    /// The value of a generic class's callable field, adapted from its own form to the one the class declares.
    fn field_callable_in(&mut self, class: &str, owner: &Type, field: &str, v: &Expr) -> Option<String> {
        let (decl, s) = self.generic_callable_field(class, owner, field)?;
        let empty = crate::callable::Subst::new();
        if !self.adapts(&v.ty, &empty, &decl, &s, v.line) {
            return None;
        }
        let code = self.expr(v, Want::Value);
        Some(self.adapted(&code, &v.ty, &empty, &decl, &s))
    }

    /// Whether a function value of type `have` (under `hs`), used where `want` (under `ws`) is expected, gets the
    /// adapter of X-1254. The one place its allocation is judged: an adapter that would copy text where `noalloc`
    /// holds, in this function or for the function type the value is called through, is refused here with
    /// `E-INT-001`, and counts as made, so no other form is tried (X-1323; D-2097). A generic function's callable
    /// never reaches this: it is instantiated at the call instead (`specialise`). `false` when the forms agree or
    /// no adapter exists.
    fn adapts(&mut self, have: &Type, hs: &crate::callable::Subst, want: &Type, ws: &crate::callable::Subst, line: u32) -> bool {
        if crate::callable::adapter("__probe", have, hs, want, ws, self.prog, !self.f.has("noalloc"), 0).is_some() {
            return true;
        }
        if crate::callable::copies_text(have, hs, want, ws, self.prog) {
            let _ = self.err(line, format!(
                "`{}` uses a function value of type `{}` as `{}` where `noalloc` holds: native code would copy the text each call passes it, since the value takes a `String` lent where the call lends a `&str` (D-2101); declare the generic class's callable field or method over `String` itself, or call the value outside `noalloc`",
                self.f.label, have.show(), want.show()));
            return true;
        }
        false
    }

    /// The adapter `adapts` accepted, around `code`; `todo!()` where it refused it (the build stops on the refusal).
    fn adapted(&self, code: &str, have: &Type, hs: &crate::callable::Subst, want: &Type, ws: &crate::callable::Subst) -> String {
        crate::callable::adapter(code, have, hs, want, ws, self.prog, !self.f.has("noalloc"), 0).unwrap_or_else(|| "todo!()".to_string())
    }

    /// The forms a lambda literal's parameters take when it is passed for the callback `t`: a parameter read at a
    /// type parameter is lent (`&i64`), as is one of a type that is not trivial; any other its own form.
    fn lambda_arg_forms(&self, lam: &Function, t: &Type) -> Option<Vec<String>> {
        let Type::Fn { params, param_modes, .. } = strip(t) else { return None };
        if params.len() != lam.params.len() {
            return None;
        }
        Some(lam.params.iter().enumerate().map(|(i, p)| {
            let ty = &lam.locals[p.local as usize].ty;
            let read = fn_param_mode(param_modes, i) == Mode::Read;
            match p.mode {
                Mode::Owned => rust_ty(ty, self.prog),
                Mode::Editable => format!("&mut {}", rust_ty(ty, self.prog)),
                Mode::Read if read && matches!(strip(&params[i]), Type::TypeParam(_)) && !trivial(ty, self.prog) => format!("&{}", rust_ty(ty, self.prog)),
                Mode::Read if read && !trivial(&params[i], self.prog) && trivial(ty, self.prog) => format!("&{}", rust_ty(ty, self.prog)),
                Mode::Read => param_ty_in_fn(ty, Mode::Read, self.prog),
            }
        }).collect())
    }

    /// A callable argument adapted to a generic callback parameter `t` whose forms at this instantiation differ from
    /// the callable's own (X-1254). A lambda literal is made in its own form; a closure value is lent to the adapter
    /// when it is a place, and moved into it otherwise.
    fn adapted_callable_arg(&mut self, a: &Arg, t: &Type) -> Option<String> {
        let Type::Fn { params, param_modes, .. } = strip(t) else { return None };
        let Type::Fn { .. } = strip(&a.value.ty) else { return None };
        let mut s = crate::callable::Subst::new();
        crate::callable::bind(t, &a.value.ty, &mut s);
        if s.is_empty() {
            return None;
        }
        let empty = crate::callable::Subst::new();
        if let ExprKind::Closure { func, .. } = &a.value.kind {
            let lam = self.prog.function(func)?;
            // the forms the lambda would take today, lent at a type parameter: when they are the callback's, the
            // lambda is made in them and needs no adapter
            let today = self.lambda_arg_forms(lam, t)?;
            let want: Vec<String> = params.iter().enumerate().map(|(i, p)| crate::callable::param_form(p, fn_param_mode(param_modes, i), &s, self.prog)).collect();
            if today == want {
                return None;
            }
            if !self.adapts(&a.value.ty, &empty, t, &s, a.value.line) {
                return None;
            }
            let code = self.expr(&a.value, Want::Value);
            let adapted = self.adapted(&code, &a.value.ty, &empty, t, &s);
            return Some(if a.mode == Mode::Read && fn_read_borrowed(t) { format!("&({adapted})") } else { adapted });
        }
        if !self.adapts(&a.value.ty, &empty, t, &s, a.value.line) {
            return None;
        }
        // a binding that holds a choice is read as a closure that lends it (`chosen_read`): the adapter owns that closure
        let chosen = matches!(&a.value.kind, ExprKind::Place(p, _) if p.proj.is_empty() && self.chosen.contains_key(&p.local));
        let place = matches!(a.value.kind, ExprKind::Place(..)) && !chosen;
        let want = match strip(&a.value.ty) {
            Type::Fn { kind, .. } if place && kind == "fn" => Want::Ref,
            Type::Fn { kind, .. } if place && kind == "fn mut" => Want::RefMut,
            _ => Want::Value,
        };
        let code = self.expr(&a.value, want);
        let adapted = self.adapted(&code, &a.value.ty, &empty, t, &s);
        Some(if a.mode == Mode::Read && fn_read_borrowed(t) { format!("&({adapted})") } else { adapted })
    }

    /// Is this a call of an async function, method or closure the program wrote: one whose step is charged at the call
    /// (D-989)? Its body then takes none at its entry.
    fn async_program_call(&self, callee: &Callee, ty: &Type) -> bool {
        match callee {
            Callee::Intrinsic(_) => false,
            Callee::Func(name) => self.prog.function(name).is_some_and(|g| g.has("async") && g.call_is_step()),
            Callee::Virtual { .. } => name_of(ty) == Some("Future"),
            Callee::Value(f) => matches!(strip(&f.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async")),
        }
    }

    /// The name a lifecycle record gives the future this async call makes: the function's or method's own name, and
    /// `lambda` for a closure, as on the interpreter and the VM; None for a call that makes no program future.
    fn future_name(&self, callee: &Callee, ty: &Type) -> Option<String> {
        let asynchronous = match callee {
            Callee::Func(name) => self.prog.function(name).is_some_and(|f| f.has("async")),
            Callee::Value(f) => matches!(strip(&f.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async")),
            Callee::Virtual { .. } => name_of(ty) == Some("Future"),
            _ => false,
        };
        if !asynchronous { return None; }
        match callee {
            Callee::Func(name) => self.prog.function(name).map(source_name),
            Callee::Virtual { method } => Some(method.clone()),
            Callee::Value(_) => Some("lambda".to_string()),
            Callee::Intrinsic(_) => None,
        }
    }

    fn call_with_target(&mut self, callee: &Callee, args: &[Arg], ty: &Type, line: u32, owner_args: &[Type], target: Option<&Type>) -> String {
        let code = self.adapted_call(callee, args, ty, line, owner_args, target);
        self.unwind_guard(callee, ty, code)
    }

    /// In a test build, a call made while a deferred block of this function is registered runs the open deferred
    /// blocks when the case unwinds out of it (a budget that runs out in the callee, a failed `expect` in a closure
    /// it calls), and then lets the unwinding go on: the generated code inlines a deferred block at each exit of its
    /// block, which unwinding passes by (LR 13.3, 14.3; D-1103). The call alone is guarded, so no borrow overlaps
    /// the blocks, and a failure inside them is the case's cleanup's, which never replaces the first (X-873). Other
    /// builds abort on a defect and keep the plain call. Left out: async code, a call inside a deferred block (one
    /// that ends the case leaves the remaining blocks, LR 14.3), and a call whose code leaves the function or lends
    /// its result.
    fn unwind_guard(&mut self, callee: &Callee, ty: &Type, code: String) -> String {
        let registered = self.defers.iter().any(|d| d.iter().any(|(_, b)| b.is_some()));
        if !registered || self.in_defer > 0 || self.is_async || matches!(callee, Callee::Intrinsic(_)) || may_hold_loan(ty) || matches!(ty, Type::Loan { .. })
            || matches!(strip(ty), Type::Fn { .. }) || ["return", "?", ".await", "break", "continue", "async "].iter().any(|t| code.contains(t)) {
            return code;
        }
        // a case that ends (its budget, a failed `expect`) is not a failure unwinding: it runs the open deferred blocks and
        // destroys what it owns, and abandons nothing, as the interpreter and the VM (LR 14.3; D-3061)
        let blocks = self.exit_code(0, false);
        if blocks.trim().is_empty() {
            return code;
        }
        format!(
            "{{ #[cfg(feature = \"fortis_testing\")] let __guarded = match ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {code})) {{ Ok(__value) => __value, Err(__unwinding) => {{ let _ = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {{ {blocks} }})); ::std::panic::resume_unwind(__unwinding) }} }}; #[cfg(not(feature = \"fortis_testing\"))] let __guarded = {code}; __guarded }}"
        )
    }

    fn adapted_call(&mut self, callee: &Callee, args: &[Arg], ty: &Type, line: u32, owner_args: &[Type], target: Option<&Type>) -> String {
        let code = self.call_parts(callee, args, ty, line, owner_args);
        let ty = match target {
            Some(t) if !fortis_types::types::known(ty) => t,
            _ => ty,
        };
        // a generic function's (or a generic class's method's) callable result keeps the form its declaration
        // gives it (`Fn(&T)`); at an instantiation passed by value it is adapted to the call's own type (X-1254)
        if let Callee::Func(name) = callee {
            if let Some(g) = self.prog.function(name) {
                if !g.has("async") && matches!(strip(&g.ret), Type::Fn { dynamic: false, .. }) {
                    let mut s = crate::callable::Subst::new();
                    let (decl, inst) = if g.is_try() {
                        (g.ret.clone(), args_of(ty).first().cloned().unwrap_or_else(|| ty.clone()))
                    } else {
                        (g.ret.clone(), ty.clone())
                    };
                    crate::callable::bind(&decl, &inst, &mut s);
                    let empty = crate::callable::Subst::new();
                    if !s.is_empty() && (!g.is_try() || name_of(ty) == Some("Outcome")) && self.adapts(&decl, &s, &inst, &empty, line) {
                        return if g.is_try() {
                            format!("{code}.map(|__value| {})", self.adapted("__value", &decl, &s, &inst, &empty))
                        } else {
                            self.adapted(&code, &decl, &s, &inst, &empty)
                        };
                    }
                }
            }
        }
        code
    }

    fn call_parts(&mut self, callee: &Callee, args: &[Arg], ty: &Type, line: u32, owner_args: &[Type]) -> String {
        match callee {
            Callee::Intrinsic(name) => intrinsics::call(self, name, args, ty, line),
            Callee::Func(name) => {
                let g = match self.prog.function(name) {
                    Some(g) => g,
                    None => return self.err(line, format!("call of `{name}`, which the program lacks")),
                };
                let rust = match self.fn_names.get(name) {
                    Some(n) => n.clone(),
                    None => return self.err(line, format!("no Rust name for `{name}`")),
                };
                // a call that still needs an instantiation the lowering does not make (X-1323; D-2100)
                if let Some(m) = crate::specialise::refusal(self.f, g, args, ty, self.prog) {
                    return self.err(line, m);
                }
                let rust = if owner_args.is_empty() {
                    rust
                } else if let Some((owner, method)) = rust.rsplit_once("::") {
                    format!("{owner}::<{}>::{method}", owner_args.iter().map(|t| rust_ty(t, self.prog)).collect::<Vec<_>>().join(", "))
                } else { rust };
                // N4 (D-1596): a tuple that holds a loan, where the parameter is a tuple of values, would need a copy
                // of what it borrows natively (`(&T, …)` is not `&(T, …)`), which no source `copy` asks for
                for (i, a) in args.iter().enumerate() {
                    let Some(p) = g.params.iter().find(|p| p.name == a.param).or_else(|| g.params.get(i)) else { continue };
                    if loan_in_tuple(&a.value.ty, self.prog) && !loan_in_tuple(&g.locals[p.local as usize].ty, self.prog)
                        && matches!(strip(&g.locals[p.local as usize].ty), Type::Tuple(_)) {
                        return self.err(line, format!("`{}` passes `{}` a tuple that holds a loan, where its parameter `{}` is a tuple of values: native code would have to copy what the tuple borrows (D-1596); pass the tuple's elements as separate arguments", self.f.label, g.label, p.name));
                    }
                }
                // D-360: the same for a loan in an optional (`(xs.get(0), 1)`) or in a record, given to a parameter that
                // is a tuple or a record of values: `(Option<&T>, i64)` is not `&(Option<T>, i64)` either. A generic
                // parameter (`(T?, Int)`) is instantiated at the call and builds.
                for (i, a) in args.iter().enumerate() {
                    let Some(p) = g.params.iter().find(|p| p.name == a.param).or_else(|| g.params.get(i)) else { continue };
                    if let Some(m) = aggregate_loan_refusal(&self.f.label, &format!("`{}`", g.label), &format!("`{}`", p.name), &a.value, &g.locals[p.local as usize].ty, self.prog) {
                        return self.err(line, m);
                    }
                }
                // arguments in parameter order; when one is an exclusive loan, the others are evaluated first into
                // temporaries (the reservation of 5.7: taking a loan has no effect, so source order is kept)
                let mut ordered = self.ordered_args(g, args, line);
                ordered.extend(self.completed_arguments(g, args, Some(ty)));
                if g.borrows_observation() { ordered.push("__frame".into()); }
                // A generic structural result has the callee's record family in Rust. Rebuild
                // its concrete family by moving each field once, in source order (X-792).
                let result_target = if g.has("async") { args_of(ty).first().cloned().unwrap_or_else(|| ty.clone()) } else { ty.clone() };
                let result_source = if g.is_try() { fortis_types::types::named_args("Outcome", vec![g.ret.clone()]) } else { g.ret.clone() };
                let conversion = record_conversion(&result_source, &result_target, "__record");
                let finish = |call: String| match &conversion {
                    None => call,
                    Some(convert) if g.has("async") => format!("{{ let __future = {call}; async move {{ __future.await.map(|__record| {convert}) }} }}"),
                    Some(convert) => format!("{{ let __record = {call}; {convert} }}"),
                };
                // a generic result lent from the receiver (`(alias T from self)?`) of a trivial instantiation is read by value
                let generic_loan = |t: &Type| matches!(t, Type::Loan { inner, .. } if matches!(**inner, Type::TypeParam(_)));
                let adapt = match &g.ret {
                    Type::Optional(i) if generic_loan(i) && trivial(ty, self.prog) => ".copied()",
                    t if generic_loan(t) && trivial(ty, self.prog) => "__deref",
                    _ => "",
                };
                if adapt == ".copied()" {
                    return format!("{rust}({}).copied()", ordered.join(", "));
                }
                if adapt == "__deref" {
                    return format!("(*{rust}({}))", ordered.join(", "));
                }
                if g.has("async") && g.params.iter().any(|p| p.mode == Mode::Owned) {
                    let owned: Vec<_> = g.params.iter().enumerate().filter(|(_, p)| p.mode == Mode::Owned).map(|(i, p)| {
                        let ty = args.iter().find(|a| a.param == p.name).map(|a| a.value.ty.clone())
                            .unwrap_or_else(|| g.locals[p.local as usize].ty.clone());
                        (i, ty)
                    }).collect();
                    return finish(self.cold_call(&rust, &ordered, &owned));
                }
                let editable = g.params.iter().any(|p| p.mode == Mode::Editable);
                if editable && ordered.len() > 1 {
                    let mut pre = Vec::new();
                    let mut final_args = Vec::new();
                    for (i, (a, p)) in ordered.iter().zip(g.params.iter()).enumerate() {
                        if p.mode == Mode::Editable || a.parse::<f64>().is_ok() || a.ends_with("i64") && a.trim_end_matches("i64").parse::<i64>().is_ok() {
                            final_args.push(a.clone());
                        } else if p.mode == Mode::Read && fn_read_borrowed(&g.locals[p.local as usize].ty) {
                            if let Some(owned) = borrowed_temporary(a) {
                                // `let __a = &{closure}` drops the closure at the semicolon (E0716). Own it here
                                // and lend it at the call, so the caller's block still destroys it (7.9, D-181).
                                pre.push(format!("let __owned{i} = {owned};"));
                                final_args.push(format!("&__owned{i}"));
                            } else {
                                pre.push(format!("let __a{i} = {a};"));
                                final_args.push(format!("__a{i}"));
                            }
                        } else {
                            pre.push(format!("let __a{i} = {a};"));
                            final_args.push(format!("__a{i}"));
                        }
                    }
                    final_args.extend(ordered.iter().skip(g.params.len()).cloned());
                    if pre.is_empty() {
                        return finish(format!("{rust}({})", final_args.join(", ")));
                    }
                    let call = finish(format!("{rust}({})", final_args.join(", ")));
                    // the future borrows these temporaries. Returning them from this block would drop them
                    // before the await (E0597); the await expression holds the lets for the poll.
                    if self.await_depth > 0 && g.has("async") {
                        self.await_lets.extend(pre);
                        return call;
                    }
                    return format!("{{ {} {call} }}", pre.join(" "));
                }
                finish(format!("{rust}({})", ordered.join(", ")))
            }
            Callee::Virtual { method } => {
                // through a type parameter: the bound's trait, named, so neither another bound's method of the same
                // name nor a Rust trait's can capture the call (D-82)
                if let Some(Type::TypeParam(p)) = args.first().map(|r| strip(&r.value.ty).clone()) {
                    if let Some(code) = self.bound_call(&p, method, args, ty) {
                        return code;
                    }
                }
                let recv = match args.first() {
                    // a method of the value behind a `Shared` handle is dispatched on that value (7.8)
                    Some(r) if name_of(&r.value.ty) == Some("Shared") => format!("(*{}.read())", self.expr(&r.value, Want::Any)),
                    Some(r) => self.expr(&r.value, Want::Any),
                    None => return self.err(line, "a virtual call without a receiver"),
                };
                // the trait takes each argument as the interface declares its parameter, in its order; an async
                // method of a `dyn` value is its boxed-future twin
                let declared = match args.first().map(|r| strip(&r.value.ty)) {
                    Some(Type::Dynamic(n)) => self.declared_sig(&n.name, method),
                    _ => None,
                };
                if declared.as_ref().is_some_and(|ms| ms.modifiers.iter().any(|m| m == "async"))
                    && args.first().is_some_and(|a| a.mode == Mode::Owned) {
                    return self.err(line, format!("cold future of async dynamic method `{method}` with owned receiver (D-1583)"));
                }
                let rest = match &declared {
                    Some(ms) => self.declared_args(ms, &args[1..]),
                    None => args[1..].iter().map(|a| self.arg(a, None)).collect(),
                };
                let name = match &declared {
                    Some(ms) if ms.modifiers.iter().any(|m| m == "async") => format!("{}__dyn", ident(method)),
                    _ => ident(method),
                };
                if declared.as_ref().is_some_and(|ms| ms.modifiers.iter().any(|m| m == "async"))
                    && args.iter().any(|a| a.mode == Mode::Owned) {
                    let mut ordered = vec![self.arg(&args[0], None)];
                    ordered.extend(rest);
                    let owned: Vec<_> = args.iter().enumerate().filter(|(_, a)| a.mode == Mode::Owned).map(|(i, a)| (i, a.value.ty.clone())).collect();
                    let code = self.cold_call("__invoke", &ordered, &owned);
                    let passed = (0..ordered.len()).map(|i| format!("__cold{i}")).collect::<Vec<_>>().join(", ");
                    let rest = (1..ordered.len()).map(|i| format!("__cold{i}")).collect::<Vec<_>>().join(", ");
                    return code.replace(&format!("__invoke({passed})"), &format!("__cold0.{name}({rest})"));
                }
                format!("{recv}.{name}({})", rest.join(", "))
            }
            Callee::Value(f) => {
                // `move f(…)` of an async closure: the future owns the closure and its temporary arguments (X-250, X-251)
                let consuming_async = matches!(f.kind, ExprKind::Place(_, Use::Move)) && matches!(strip(&f.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async"));
                let owns_async_argument = args.iter().any(|a| a.mode == Mode::Owned)
                    && matches!(strip(&f.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async"));
                if consuming_async || owns_async_argument {
                    // `owning_launch` moves the closure into the future. Record that before it returns, so a
                    // block-exit drop does not move the same local again (E0382). `expr` below uses `Want::Any`,
                    // which does not record a move.
                    if let ExprKind::Place(p, Use::Move) = &f.kind {
                        if p.proj.is_empty() && !self.manual.contains(&p.local) {
                            self.moved.insert(p.local);
                        }
                    }
                    if let Some(code) = crate::intrinsics::owning_launch(self, callee, args, false, line) {
                        return code;
                    }
                }
                // an element called (`fs[i](x)`) is lent from its place, as a read parameter takes it, never copied:
                // a closure has no copy (X-1323; D-2098). A `fn mut` element would need an exclusive loan.
                let lent = lent_element(f, Want::Ref, self.prog) && matches!(strip(&f.ty), Type::Fn { kind, .. } if kind == "fn");
                let fc = self.expr(f, if lent { Want::Ref } else { Want::Any });
                // a closure call's arguments are not coerced to its parameters: the function type gives their forms
                let ptys: Vec<Type> = match strip(&f.ty) {
                    Type::Fn { params, .. } if params.len() == args.len() => params.clone(),
                    _ => vec![],
                };
                let rest: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| match ptys.get(i) {
                        Some(pt) if a.mode == Mode::Read && opt_read_inner(pt, self.prog).is_some() => self.arg(a, Some(pt)),
                        _ => self.arg(a, None),
                    })
                    .collect();
                if matches!(f.kind, ExprKind::Place(_, Use::Move)) {
                    // `move f(…)` consumes the closure (8.2): it is destroyed when the call returns, after the call's
                    // owned parameters, even when Rust infers `Fn` or `FnMut` for it and would only borrow it (7.9,
                    // X-250; D-30). An async closure's call hands it to its future, which owns it and its arguments
                    // until the body has run. The `let __f = f` below moves the local; record that so a block-exit
                    // drop of a closure that owns a cleanup does not move it again (E0382).
                    if let ExprKind::Place(p, _) = &f.kind {
                        if p.proj.is_empty() && !self.manual.contains(&p.local) {
                            self.moved.insert(p.local);
                        }
                    }
                    let is_async = matches!(strip(&f.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async"));
                    if is_async {
                        let binds: Vec<String> = rest.iter().enumerate().map(|(i, a)| format!("let __a{i} = {a};")).collect();
                        let pass: Vec<String> = (0..rest.len()).map(|i| format!("__a{i}")).collect();
                        return format!("{{ #[allow(unused_mut)] let mut __f = {fc}; {} async move {{ __f({}).await }} }}", binds.join(" "), pass.join(", "));
                    }
                    return format!("{{ #[allow(unused_mut)] let mut __f = {fc}; __f({}) }}", rest.join(", "));
                }
                format!("({fc})({})", rest.join(", "))
            }
        }
    }

    /// Hold owned async arguments outside the unpolled Rust body, in a typed environment.
    fn cold_call(&self, callee: &str, ordered: &[String], owned: &[(usize, Type)]) -> String {
        let mut binds: Vec<_> = ordered.iter().enumerate().map(|(i, value)| format!("let __cold{i} = {value};")).collect();
        let names = owned.iter().rev().map(|(i, _)| format!("__cold{i}")).collect::<Vec<_>>().join(", ");
        let consume: String = owned.iter().rev().map(|(i, ty)| self.completed_value(ty, &format!("__cold{i}"), "__reported_by")).collect();
        binds.push(format!("let __cold = rt::task::OwnedEnvironment::new(({names},), move |__values, __reported_by| {{ let ({names},) = __values; {consume} }});"));
        let pass = (0..ordered.len()).map(|i| format!("__cold{i}")).collect::<Vec<_>>().join(", ");
        format!("{{ {} async move {{ let ({names},) = __cold.take(); {callee}({pass}).await }} }}", binds.join(" "))
    }

    /// The declared signature of an interface method (the program's interfaces, D-82): `Self` and the interface's
    /// parameters stay type parameters, so an argument is passed as the trait takes it.
    fn declared_sig(&self, iface: &str, method: &str) -> Option<MethodSig> {
        for x in iface_closure(self.prog, iface) {
            if let Some(d) = self.prog.type_def(&x) {
                if is_user_iface(self.prog, &x) {
                    if let Some(ms) = d.sigs.iter().find(|s| s.name == method) {
                        return Some(ms.clone());
                    }
                }
            }
        }
        None
    }

    /// The arguments of a call through a trait, in the declared parameters' order (a named argument may come in
    /// any order), each passed as its declared type is.
    fn declared_args(&mut self, ms: &MethodSig, args: &[Arg]) -> Vec<String> {
        let by_name = ms.params.iter().all(|(n, _, _)| args.iter().filter(|a| a.param == *n).count() <= 1) && args.iter().all(|a| ms.params.iter().any(|(n, _, _)| *n == a.param));
        if by_name {
            // each argument by its own identity, so an operand already bound in flight is that binding (D-919)
            let picks: Vec<(usize, Type)> = ms.params.iter().filter_map(|(n, _, t)| args.iter().position(|a| a.param == *n).map(|i| (i, t.clone()))).collect();
            picks.into_iter().map(|(i, t)| self.arg(&args[i], Some(&t))).collect()
        } else {
            args.iter().enumerate().map(|(k, a)| { let t = ms.params.get(k).map(|(_, _, t)| t.clone()); self.arg(a, t.as_ref()) }).collect()
        }
    }

    /// A call through a type parameter `p`: the trait of the bound interface that declares the method, by path; or
    /// a core interface's comparison through `PartialEq`/`PartialOrd`, which every implementation honours (D-82).
    fn bound_call(&mut self, p: &str, method: &str, args: &[Arg], ty: &Type) -> Option<String> {
        let bounds = self.f.bounds.clone();
        let recv = |g: &mut Self| match args[0].mode {
            Mode::Read => g.expr(&args[0].value, Want::Ref),
            Mode::Editable => g.expr(&args[0].value, Want::RefMut),
            Mode::Owned => g.expr(&args[0].value, Want::Value),
        };
        for (_, i, _) in bounds.iter().filter(|(bp, _, _)| bp == p) {
            for x in iface_closure(self.prog, i) {
                if !is_user_iface(self.prog, &x) {
                    continue;
                }
                let ms = match self.prog.type_def(&x).and_then(|d| d.sigs.iter().find(|s| s.name == method && s.receiver.is_some()).cloned()) {
                    Some(ms) => ms,
                    None => continue,
                };
                let r = recv(self);
                let mut all = vec![r];
                all.extend(self.declared_args(&ms, &args[1..]));
                let callee = format!("{}::{}", ident(&x), ident(method));
                if ms.modifiers.iter().any(|m| m == "async") && args.iter().any(|a| a.mode == Mode::Owned) {
                    let owned: Vec<_> = args.iter().enumerate().filter(|(_, a)| a.mode == Mode::Owned).map(|(i, a)| (i, a.value.ty.clone())).collect();
                    return Some(self.cold_call(&callee, &all, &owned));
                }
                return Some(format!("{callee}({})", all.join(", ")));
            }
        }
        let tp = Type::TypeParam(p.to_string());
        match (method, args.len()) {
            // `Displayable` is `rt::Show`: `display` writes the text interpolation shows into the builder (D-930)
            ("display", 2) if bounds.iter().any(|(bp, i, _)| bp == p && iface_closure(self.prog, i).iter().any(|x| is_core_iface(self.prog, x, "Displayable"))) => {
                let r = recv(self);
                let into = self.expr(&args[1].value, Want::RefMut);
                Some(format!("({into}).append({r})"))
            }
            // a call written on a type parameter takes its steps, as the program's own `equals` or `compare` it reaches
            // through `PartialEq` or `PartialOrd` would not if reached implicitly (14.3; D-993)
            ("equals", 2) => {
                let r = recv(self);
                let o = self.arg(&args[1], Some(&tp));
                let t = rust_ty(&tp, self.prog);
                Some(format!("{{ #[cfg(feature = \"fortis_testing\")] let _written = rt::testing::Written::of::<{t}>(); ::std::cmp::PartialEq::eq({r}, {o}) }}"))
            }
            ("compare", 2) => {
                let r = recv(self);
                let o = self.arg(&args[1], Some(&tp));
                let ord = rust_ty(ty, self.prog);
                let t = rust_ty(&tp, self.prog);
                let (less, equal, greater) = (ident("Less"), ident("Equal"), ident("Greater"));
                Some(format!(
                    "{{ #[cfg(feature = \"fortis_testing\")] let _written = rt::testing::Written::of::<{t}>(); match ::std::cmp::PartialOrd::partial_cmp({r}, {o}) {{ Some(::std::cmp::Ordering::Less) => {ord}::{less}, Some(::std::cmp::Ordering::Greater) => {ord}::{greater}, _ => {ord}::{equal} }} }}"
                ))
            }
            _ => None,
        }
    }

    /// An argument lowered from its copy with the parameter's mode: an operand already bound (D-916) is that binding.
    fn arg_of_copy(&mut self, a: &Arg, copy: &Arg, pty: &Type) -> String {
        let bound = self.preset.get(&(&a.value as *const Expr as usize)).cloned();
        let key = &copy.value as *const Expr as usize;
        if let Some(name) = &bound {
            self.preset.insert(key, name.clone());
        }
        let code = self.arg(copy, Some(pty));
        if bound.is_some() {
            self.preset.remove(&key);
        }
        code
    }

    fn ordered_args(&mut self, g: &Function, args: &[Arg], line: u32) -> Vec<String> {
        let mut out = Vec::new();
        let lend = self.mixed_optional_params(g, args);
        for p in &g.params {
            let pty = g.locals[p.local as usize].ty.clone();
            match args.iter().find(|a| a.param == p.name) {
                Some(a) if lend.contains(&p.name) => {
                    // one instantiation for every argument of the type parameter: each optional lent in its read
                    // form, `Option<&T>` (D-186)
                    let inner = opt_read_inner(&a.value.ty, self.prog).or_else(|| match &a.value.ty {
                        Type::Optional(i) => match &**i { Type::Loan { inner, .. } => Some((**inner).clone()), _ => None },
                        _ => None,
                    });
                    match inner {
                        Some(inner) => out.push(format!("&({})", self.opt_read_arg(&a.value, &inner))),
                        None => {
                            let mut a2 = a.clone();
                            a2.mode = p.mode;
                            let code = self.arg_of_copy(a, &a2, &pty);
                            out.push(code);
                        }
                    }
                }
                Some(a) => {
                    let mut a2 = a.clone();
                    a2.mode = p.mode;
                    let code = self.arg_of_copy(a, &a2, &pty);
                    out.push(code);
                }
                None => match &p.default {
                    Some(d) => {
                        let a2 = Arg { param: p.name.clone(), mode: p.mode, value: d.clone() };
                        out.push(self.arg(&a2, Some(&pty)));
                    }
                    None => out.push(self.err(line, format!("missing argument `{}`", p.name))),
                },
            }
        }
        out
    }

    /// An optional argument already in its read form, `Option<&T>`: an optional read parameter or a binding of one
    /// (D-2), or an optional loan such as `xs.get(0)` (D-338).
    fn optional_lent(&self, e: &Expr) -> bool {
        if let ExprKind::Place(p, _) = &e.kind {
            if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef {
                return true;
            }
        }
        matches!(&e.ty, Type::Optional(i) if matches!(&**i, Type::Loan { inner, mode, .. } if mode != "editable" && !trivial(inner, self.prog)))
    }

    /// The read parameters whose arguments would instantiate one type parameter with two representations: one
    /// argument a lent optional (`Option<&T>`) and another an optional the caller owns (`Option<T>`). The type
    /// parameter must appear only as the bare type of read parameters, never in the result or inside another
    /// parameter's type, so lending every one of its optionals changes nothing outside the call (D-186).
    fn mixed_optional_params(&self, g: &Function, args: &[Arg]) -> HashSet<String> {
        let mut lend = HashSet::new();
        let mut groups: Vec<(String, Vec<&Param>)> = Vec::new();
        for p in &g.params {
            if p.mode != Mode::Read {
                continue;
            }
            if let Type::TypeParam(tp) = strip(&g.locals[p.local as usize].ty) {
                match groups.iter_mut().find(|(n, _)| n == tp) {
                    Some((_, ps)) => ps.push(p),
                    None => groups.push((tp.clone(), vec![p])),
                }
            }
        }
        for (tp, ps) in groups {
            if ps.len() < 2 || mentions_param(&g.ret, &tp) {
                continue;
            }
            let elsewhere = g.params.iter().any(|q| !ps.iter().any(|p| p.name == q.name) && mentions_param(&g.locals[q.local as usize].ty, &tp));
            if elsewhere {
                continue;
            }
            let values: Vec<(&str, &Expr)> = ps.iter()
                .filter_map(|p| args.iter().find(|a| a.param == p.name).map(|a| (p.name.as_str(), &a.value)))
                .collect();
            let lent = values.iter().any(|(_, e)| self.optional_lent(e));
            let owned = values.iter().any(|(_, e)| !self.optional_lent(e) && opt_read_inner(&e.ty, self.prog).is_some());
            if lent && owned {
                lend.extend(values.iter().filter(|(_, e)| !matches!(e.kind, ExprKind::Const(Const::Null))).map(|(n, _)| n.to_string()));
            }
        }
        lend
    }

    fn closure(&mut self, func: &str, captures: &[Expr], line: u32) -> String {
        let lam = match self.prog.function(func) {
            Some(l) => l,
            None => return self.err(line, format!("lambda `{func}` missing")),
        };
        let cdef = lam.closure.clone().unwrap_or(ClosureDef { kind: "fn".into(), captures: vec![] });
        let mut pre = Vec::new();
        let explicit = cdef.captures.iter().any(|c| c.mode != CaptureMode::Implicit);
        // each capture's Rust name and form inside the closure: an implicit one is the enclosing binding itself
        // (Rust captures it by reference); a loan is bound before a `move` closure; the captures the closure owns
        // (`copy`, `move`, bare) are the fields of one tuple, in capture-list order. The body names the whole tuple
        // first, so the closure takes all of it (Rust 2021 would take only the fields the body uses and drop the rest
        // where the closure is made), and destroying the closure drops the fields in order (7.9, X-250; D-30).
        self.labels += 1;
        let env = format!("__env{}", self.labels);
        let mut owned: Vec<String> = Vec::new();
        let mut owned_types = Vec::new();
        let mut plan: Vec<(LocalId, String, Form)> = Vec::new();
        // `move t` of a binding that owns its `??` fallback (`let t = empty.get(0) ?? move d`): the closure takes the
        // binding's holder as a field of the env tuple, so it owns that value and destroys it when the consuming
        // call ends, or in index order inside a tuple the body moved it into (7.9; D-378). Inside the body the
        // capture is the holder's reference, as the binding was outside (D-367); a real loan stays a reference.
        let mut held_caps: Vec<(LocalId, usize)> = Vec::new();
        for (cd, v) in cdef.captures.iter().zip(captures) {
            match cd.mode {
                CaptureMode::Implicit => {
                    if let ExprKind::Place(p, _) = &v.kind {
                        plan.push((cd.local, self.names[p.local as usize].clone(), self.forms[p.local as usize]));
                    }
                }
                CaptureMode::Alias | CaptureMode::Editable => {
                    let n = format!("cap_{}", ident(&cd.name));
                    // a loan of an optional read parameter is its `Option<&T>` (D-2)
                    let opt_ref = matches!(&v.kind, ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef);
                    let (init, form) = if opt_ref {
                        (self.expr(v, Want::Any), Form::OptRef)
                    } else if cd.mode == CaptureMode::Alias {
                        (self.expr(v, Want::Ref), Form::Ref)
                    } else {
                        (self.expr(v, Want::RefMut), Form::RefMut)
                    };
                    pre.push(format!("let {n} = {init};"));
                    plan.push((cd.local, n, form));
                }
                CaptureMode::Move if matches!(&v.kind, ExprKind::Place(p, Use::Move) if p.proj.is_empty() && self.held.contains_key(&p.local)) => {
                    let ExprKind::Place(p, _) = &v.kind else { unreachable!() };
                    self.moved.insert(p.local);
                    held_caps.push((cd.local, owned.len()));
                    owned.push(self.held[&p.local].clone());
                    owned_types.push((v.ty.clone(), true));
                }
                _ => {
                    plan.push((cd.local, format!("{env}.{}", owned.len()), Form::Owned));
                    owned.push(self.expr(v, Want::Value));
                    owned_types.push((v.ty.clone(), false));
                }
            }
        }
        if !owned.is_empty() {
            let parts: Vec<_> = (0..owned.len()).map(|i| format!("__capture{i}")).collect();
            let consume: String = owned_types.iter().zip(&parts).map(|((ty, held), part)| {
                if *held {
                    let consume = self.completed_value(strip(ty), "__owned", "__reported_by");
                    format!("match {part} {{ rt::MaybeOwned::Owned(__owned) => {{ {consume} }}, rt::MaybeOwned::Borrowed(_) => {{}} }}")
                } else { self.completed_value(ty, part, "__reported_by") }
            }).collect();
            pre.push(format!("let mut {env} = rt::task::OwnedEnvironment::new(({},), move |__values, __reported_by| {{ let ({},) = __values; {consume} }});", owned.join(", "), parts.join(", ")));
        }
        let start_label = self.labels + 1000;
        let as_future = std::mem::take(&mut self.closure_as_future);
        let constructor = std::mem::take(&mut self.closure_as_constructor);
        let async_lambda = crate::cancellation::function(lam);
        let mut sub = FnGen::new(self.prog, lam, self.audit, self.fn_names);
        sub.labels = start_label;
        sub.box_result = matches!(strip(&lam.ret), Type::Fn { .. });
        if as_future || async_lambda {
            sub.is_async = true;
        }
        for (l, n, form) in plan {
            sub.names[l as usize] = n;
            sub.forms[l as usize] = form;
        }
        // a held capture keeps its own name, bound to the holder's reference at the top of the body (D-378)
        let mut held_binds: Vec<String> = Vec::new();
        for (l, i) in &held_caps {
            let holder = format!("{env}.{i}");
            sub.forms[*l as usize] = Form::Ref;
            sub.held.insert(*l, holder.clone());
            held_binds.push(format!("let {} = &*{holder};", sub.names[*l as usize]));
        }
        let refs = self.closure_refs.take();
        let generic = self.closure_generic.take();
        let mut params: Vec<String> = Vec::new();
        for (i, p) in lam.params.iter().enumerate() {
            let t = lam.locals[p.local as usize].ty.clone();
            let by_ref = refs.as_ref().and_then(|r| r.get(i).copied()).unwrap_or(false);
            let is_generic = generic.as_ref().and_then(|r| r.get(i).copied()).unwrap_or(false);
            let pt = match p.mode {
                Mode::Owned => rust_ty(&t, self.prog),
                Mode::Editable => format!("&mut {}", rust_ty(&t, self.prog)),
                Mode::Read if is_generic && !trivial(&t, self.prog) => {
                    sub.forms[p.local as usize] = Form::Ref;
                    format!("&{}", rust_ty(&t, self.prog))
                }
                Mode::Read if by_ref && trivial(&t, self.prog) => {
                    sub.forms[p.local as usize] = Form::Ref;
                    format!("&{}", rust_ty(&t, self.prog))
                }
                Mode::Read => {
                    if opt_read_inner(&t, self.prog).is_some() {
                        sub.forms[p.local as usize] = Form::OptRef;
                    } else if !trivial(&t, self.prog) {
                        sub.forms[p.local as usize] = Form::Ref;
                    }
                    param_ty_in_fn(&t, Mode::Read, self.prog)
                }
            };
            params.push(format!("{}: {pt}", sub.names[p.local as usize]));
        }
        let return_type = if let Type::Fn { .. } = strip(&lam.ret) {
            let mut boxed = strip(&lam.ret).clone();
            if let Type::Fn { dynamic, .. } = &mut boxed { *dynamic = true; }
            rust_ty(&boxed, self.prog)
        } else { rust_ty(&lam.ret, self.prog) };
        let ret = if lam.is_try() { format!("rt::Outcome<{return_type}>") } else { return_type };
        // a closure declares no lifetimes: a view `from` a capture is returned with its lifetime elided
        let ret = elide_lifetimes(&ret);
        let body = match &lam.body {
            Some(b) => sub.fn_body(b),
            None => "todo!()".into(),
        };
        // a closure's call is an activation of its task (LR 10.8; X-1299): an async one's count belongs to the task
        // that polls it
        let body = format!("let __depth = rt::stack::{}();\n{body}", if as_future || async_lambda { "enter_async" } else { "enter" });
        let body = if owned.is_empty() { body } else {
            let take = if cdef.kind.contains("once") || as_future { format!("let mut {env} = {env}.take();\n") } else { String::new() };
            format!("{take}let _ = &{env};\n{}{body}", held_binds.iter().map(|b| format!("{b}\n")).collect::<String>())
        };
        let (sub_labels, sub_errors) = (sub.labels, std::mem::take(&mut sub.errors));
        drop(sub);
        self.labels = sub_labels;
        self.errors.extend(sub_errors);
        // implicit captures are by reference; a `fn` closure over trivial values only takes copies (it may escape)
        let all_trivial = cdef.captures.iter().all(|c| trivial(&lam.locals[c.local as usize].ty, self.prog));
        let mv = if explicit || (cdef.kind == "fn" && all_trivial) { "move " } else { "" };
        let closure = if as_future {
            // blocking work as a future: the closure's body runs when the scheduler reaches the task; pooled work's
            // future is made where it runs (D-1526)
            let block = format!("async move {{\n{}\n}}", indent(&body, 1));
            if constructor { format!("move || {block}") } else { block }
        } else if async_lambda {
            format!("async {mv}|{}| -> rt::task::Async<{ret}> {{\n{}\n}}", params.join(", "), indent(&body, 1))
        } else {
            format!("{mv}|{}| -> {ret} {{\n{}\n}}", params.join(", "), indent(&body, 1))
        };
        if pre.is_empty() {
            closure
        } else {
            format!("{{\n{}\n{}\n}}", indent(&pre.join("\n"), 1), indent(&closure, 1))
        }
    }

    // ---- blocks and statements --------------------------------------------------------------------------------

    /// A function body: its statements, then `Ok(())` when a `try` function can fall off the end.
    pub fn fn_body(&mut self, b: &Block) -> String {
        if !self.box_result && matches!(strip(&self.f.ret), Type::Fn { dynamic: false, .. }) {
            self.callable_choice = Some(0);
            let body = self.fn_body_inner(b);
            let count = self.callable_choice.take().unwrap();
            if count > 0 { return self.callable_choice_body(body, count); }
            return body;
        }
        // D-1617: each `return` of a future is its own state machine; with more than one, every return gives its
        // place in a nest of choices (`rt::task::first`/`rest`), so the function has one result type
        let returns = future_returns(self.prog, b);
        if name_of(strip(&self.f.ret)) == Some("Future") && returns > 1 {
            self.future_choice = Some((0, returns));
            let body = self.fn_body_inner(b);
            let (lowered, _) = self.future_choice.take().unwrap();
            if lowered != returns {
                return self.err(self.f.line, format!("a function that returns a future from {returns} `return`s lowered {lowered} of them"));
            }
            return body;
        }
        self.fn_body_inner(b)
    }

    fn callable_choice_body(&self, body: String, count: usize) -> String {
        let Type::Fn { params, param_modes, kind, modifiers, ret, .. } = strip(&self.f.ret) else { unreachable!() };
        let types = (0..count).map(|i| format!("__F{i}")).collect::<Vec<_>>();
        let variants = types.iter().enumerate().map(|(i, t)| format!("V{i}({t})")).collect::<Vec<_>>();
        let ps = params.iter().enumerate().map(|(i, t)| format!("__a{i}: {}", param_ty_in_fn(t, fn_param_mode(param_modes, i), self.prog))).collect::<Vec<_>>();
        let args = (0..params.len()).map(|i| format!("__a{i}")).collect::<Vec<_>>().join(", ");
        let asynchronous = modifiers.iter().any(|m| m == "async");
        let wait = if asynchronous { ".await" } else { "" };
        let arms = (0..count).map(|i| format!("__CallableChoice::V{i}(f) => f({args}){wait}")).collect::<Vec<_>>();
        let borrow = match kind.as_str() { "fn mut" => "&mut ", "fn once" => "", _ => "&" };
        let result = callable_result(ret, modifiers, self.prog);
        let result = if asynchronous { format!("rt::task::Async<{result}>") } else { result };
        let callback = format!("{}move |{}| -> {result} {{ match {borrow}__choice {{ {} }} }}", if asynchronous { "async " } else { "" }, ps.join(", "), arms.join(", "));
        let construction = if self.is_async { format!("(async {{ {body} }}).await?") } else { format!("(|| {{ {body} }})()") };
        let construction = if self.is_try { format!("{construction}?") } else { construction };
        format!("enum __CallableChoice<{}> {{ {} }}\nlet mut __choice = {construction};\n{}", types.join(", "), variants.join(", "), self.wrap_ok(&callback))
    }

    fn fn_body_inner(&mut self, b: &Block) -> String {
        // a branch-moved parameter is shadowed for the whole body: the caller's value moves into the wrapper once
        let mut heads = Vec::new();
        for p in &self.f.params {
            if self.manual.contains(&p.local) && self.forms[p.local as usize] == Form::Owned {
                let n = self.names[p.local as usize].clone();
                heads.push(format!("let mut {n} = Some({n});"));
            }
        }
        let mut s = self.block_stmts(b);
        if !heads.is_empty() {
            s = format!("{}\n{s}", heads.join("\n"));
        }
        // a call of a function, method, closure or cleanup written in the program is one step of a test case's
        // budget (14.3, X-870); the test's own body is not a call. An async one takes it at the call, where its future
        // is made, so the body does not (D-989)
        if self.f.call_is_step() && !self.f.has("async") {
            s = format!("{}\n{s}", self.step_code());
        }
        let falls = !crate::terminates(b);
        if falls {
            // the function's own exit: its live owned parameters with a cleanup are destroyed last (7.9)
            let tail = self.exit_code(0, false);
            if !tail.is_empty() {
                s.push_str(&format!("\n{tail}"));
            }
        }
        if falls && (self.is_try || self.is_async) {
            s.push_str(&format!("\n#[allow(unreachable_code)]\n{}", self.wrap_ok("()")));
        }
        s
    }

    /// A block used as a value (`give`): a labelled block. `ty` is the block's value type (a give into an
    /// optional is wrapped).
    fn value_block_typed(&mut self, b: &Block, ty: &Type) -> String {
        self.value_block_from(b, ty, self.defers.len())
    }

    /// A match arm's `give` exits its payload frame as well as its body (7.9; X-802; D-769).
    fn value_block_from(&mut self, b: &Block, ty: &Type, exit_depth: usize) -> String {
        let l = self.label();
        self.give.push(l.clone());
        self.give_ty.push(ty.clone());
        self.give_depth.push(exit_depth);
        let s = self.block_stmts(b);
        self.give_depth.pop();
        self.give_ty.pop();
        self.give.pop();
        format!("{l}: {{\n{}\n}}", indent(&s, 1))
    }

    fn value_block(&mut self, b: &Block) -> String {
        self.value_block_typed(b, &fortis_types::types::unknown(""))
    }

    /// One step of a test case's budget (14.3, X-870). In a cleanup's own body, a step that finds the case's
    /// remaining cleanups abandoned returns from the generated cleanup at once, never unwinding inside `Drop` (X-873).
    fn step_code(&self) -> String {
        if self.f.closure.is_none() && self.f.label.starts_with("cleanup ") {
            "#[cfg(feature = \"fortis_testing\")] { if rt::testing::cleanup_step() { return; } }".to_string()
        } else {
            "#[cfg(feature = \"fortis_testing\")] rt::testing::step();".to_string()
        }
    }

    /// A pass of a loop written in the program is a step of a test case's budget (14.3, X-870). While a deferred block
    /// of this function is registered, a budget that runs out at that step runs the open deferred blocks before the
    /// case unwinds out of the function, and then lets the unwinding go on, as `unwind_guard` does for a call: the
    /// generated code inlines a deferred block at each exit of its block, which unwinding passes by (LR 13.3, 14.3;
    /// D-2981, the rest of D-1000). The step alone is guarded, so no borrow overlaps the blocks; the step is synchronous,
    /// so an `async` function's loop is guarded too, unless its open blocks await (D-3061). Left out: a cleanup's own body
    /// (whose step returns) and a deferred block's own loops.
    fn loop_step_code(&mut self) -> String {
        let plain = self.step_code();
        let registered = self.defers.iter().any(|d| d.iter().any(|(_, b)| b.is_some()));
        let cleanup = self.f.closure.is_none() && self.f.label.starts_with("cleanup ");
        if !registered || cleanup || self.in_defer > 0 {
            return plain;
        }
        // a case that ends (its budget, a failed `expect`) is not a failure unwinding: it runs the open deferred blocks and
        // destroys what it owns, and abandons nothing, as the interpreter and the VM (LR 14.3; D-3061)
        let blocks = self.exit_code(0, false);
        if blocks.trim().is_empty() || (self.is_async && blocks.contains(".await")) {
            return plain;
        }
        format!(
            "#[cfg(feature = \"fortis_testing\")] {{ if let Err(__unwinding) = ::std::panic::catch_unwind(rt::testing::step) {{ let _ = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {{ {blocks} }})); ::std::panic::resume_unwind(__unwinding) }} }}"
        )
    }

    pub fn block_stmts(&mut self, b: &Block) -> String {
        self.abandonable.push(vec![]);
        self.cleanups.push(vec![]);
        self.discards.push(vec![]);
        // a deferred block runs at every exit of its block once its `defer` was reached, inlined there (C.1)
        let flags: Vec<String> = b.defers.iter().map(|_| format!("__defer{}", self.next_id())).collect();
        self.defers.push(flags.iter().map(|f| (f.clone(), None)).collect());
        let scope = self.pending_scope.take();
        self.scopes.push(scope.clone());
        self.quiet.push(false);
        let mut out: Vec<String> = flags.iter().map(|f| format!("let mut {f} = false;")).collect();
        out.push(format!("#[cfg(feature = \"fortis_testing\")] rt::testing::tick({});", b.line));
        // one step of a test case's budget at each pass of a loop written in the program (14.3, X-870)
        if std::mem::take(&mut self.step_block) && self.f.written_in_program() {
            let step = self.loop_step_code();
            out.push(step);
        }
        if let Some(sv) = &scope {
            out.insert(0, format!("let {sv} = rt::task::Scope::new();"));
            // the block's own locals that do not depend on the task set are declared before it, in their order, so
            // that Rust drops them after it (a task may borrow them; the scope joins its tasks before the block's
            // locals go, 12.5, 7.9) (D-10). A local whose initialiser reads the set, or a local that does, stays after
            // it: a task handle, a closure or a loan of the set.
            // A local stays after the set only when its value may hold a loan of the set: its initialiser reads the
            // set (or such a local) and its type can hold a loan (a task, a future, a closure, a loan or a view). An
            // owned result (`let b = await t`) holds none (X-137), so it is declared early like the rest, and the
            // block's owners keep their reverse initialisation order (7.9).
            // `depends`: the locals whose values come from the set (transitively, through an alias declared early);
            // `bound`: those of them declared after it
            let mut depends: Vec<LocalId> = Vec::new();
            let mut bound: Vec<LocalId> = Vec::new();
            for s in &b.stmts {
                let (binds, init) = match &s.kind {
                    StmtKind::Let { local, init } => (vec![*local], init),
                    StmtKind::LetPattern { pattern, init } => {
                        let mut v = Vec::new();
                        collect_binds(pattern, &mut v);
                        (v, init)
                    }
                    _ => continue,
                };
                let mut read = Vec::new();
                crate::locals_read(init, &mut read);
                let reads_set = read.iter().any(|l| self.names[*l as usize] == *sv || depends.contains(l));
                if reads_set {
                    depends.extend(binds.iter().copied());
                }
                if reads_set && binds.iter().any(|l| may_hold_loan(&self.local_ty(*l).clone())) {
                    bound.extend(binds);
                } else if matches!(s.kind, StmtKind::Let { .. }) {
                    self.deferred_lets.extend(binds);
                } else {
                    self.deferred_binds.extend(binds);
                }
            }
        }
        let decls_at = self.deferred_decls.len();
        for s in &b.stmts {
            if let StmtKind::Defer(i) = &s.kind {
                // a deferred block that ends the case leaves the block's remaining deferred blocks (LR 14.3): its
                // calls are not guarded (`unwind_guard`)
                self.in_defer += 1;
                let body = self.block(&b.defers[*i]);
                self.in_defer -= 1;
                let depth = self.defers.len() - 1;
                self.defers[depth][*i].1 = Some(body);
                out.push(format!("{} = true;", flags[*i]));
                continue;
            }
            let code = self.stmt(s);
            out.push(match self.statement_marker(s, &code) {
                Some(marker) => format!("{marker}\n{code}"),
                None => code,
            });
            match &s.kind {
                StmtKind::Let { local, init } => {
                    let local = *local;
                    let t = self.local_ty(local).clone();
                    // a user class implementing Abandonable (a task is cancelled and joined by its scope instead, 12.4),
                    // held by its owner: a local that holds a loan of one (`let r = alias tx`) abandons nothing (D-338)
                    let ab = self.forms[local as usize] == Form::Owned
                        && name_of(&t).filter(|n| *n != "Task").and_then(|n| self.prog.type_def(n)).map_or(false, |d| d.implements.iter().any(|i| i == "Abandonable"));
                    if ab {
                        self.abandonable.last_mut().unwrap().push(local);
                    }
                    self.note_cleanup_local(local);
                    // a closure's type is a function, so it does not own a cleanup itself. An owned capture does.
                    // Dropping the closure in its initialisation slot destroys that capture before an earlier local
                    // (7.9); leaving it to Rust's scope end runs it after those explicit drops.
                    self.note_closure_cleanup(local, init);
                    // a binding that may own its value is destroyed with its block, when it owns it (D-361)
                    if self.held_opt.contains(&local) && !self.manual.contains(&local) {
                        let ls = self.cleanups.last_mut().unwrap();
                        if !ls.contains(&local) {
                            ls.push(local);
                        }
                    }
                    // a binding that holds its `??` fallback is destroyed with its block too, when it owns it (D-380)
                    if self.held.contains_key(&local) {
                        let ls = self.cleanups.last_mut().unwrap();
                        if !ls.contains(&local) {
                            ls.push(local);
                        }
                    }
                }
                StmtKind::LetPattern { pattern, .. } => {
                    // once: the same binding used to be registered again below, so a cleanup local was dropped
                    // twice (E0382) and traced twice
                    for l in pattern_locals(pattern) {
                        self.note_cleanup_local(l);
                    }
                }
                _ => {}
            }
        }
        // the block's normal end runs its own registered deferred blocks (unless control never reaches it)
        let depth = self.defers.len() - 1;
        if !b.terminates() {
            let tail = self.exit_code(depth, false);
            if !tail.is_empty() {
                out.push(tail);
            }
        }
        let decls: Vec<String> = self.deferred_decls.drain(decls_at..).collect();
        for (i, d) in decls.into_iter().enumerate() {
            out.insert(i, d);
        }
        self.defers.pop();
        self.scopes.pop();
        self.quiet.pop();
        self.abandonable.pop();
        self.cleanups.pop();
        self.discards.pop();
        out.join("\n")
    }

    /// The future `await x` polls; its output is `rt::task::Async<T>`.
    fn awaitable(&mut self, x: &Expr) -> String {
        let fut = self.awaited_future(x);
        if name_of(&x.ty) == Some("Task") {
            return fut;
        }
        // inside open scopes, the root's idle pass runs their children while this await waits (12.3); the
        // enclosing scope wraps outermost, so its children run first
        let open: Vec<String> = self.scopes.iter().flatten().cloned().collect();
        open.iter().rev().fold(fut, |f, sv| format!("{sv}.waiting({f})"))
    }

    /// Consume every owned part in destruction order. The owner supplies the report
    /// label, so joins, scopes, abandonment and supervisors share this operation.
    pub(crate) fn completed_value(&self, ty: &Type, value: &str, reported_by: &str) -> String {
        completed_value_for(self.prog, ty, value, reported_by, crate::completed::parameters(self.f))
    }

    pub(crate) fn completed_arguments(&self, f: &Function, args: &[Arg], result: Option<&Type>) -> Vec<String> {
        let types = crate::completed::arguments(f, args, result);
        crate::completed::parameters(f).iter().map(|name| {
            let ty = types.get(name).cloned().unwrap_or_else(|| Type::TypeParam(name.clone()));
            if let Type::TypeParam(parameter) = strip(&ty) {
                if crate::completed::parameters(self.f).contains(parameter) { return crate::completed::parameter(parameter); }
            }
            let consume = self.completed_value(&ty, "__value", "__reported_by");
            // the label is lent for any lifetime the callee's `Fn(T, &str)` bound names, also when the argument is
            // bound before the call (a cold call's environment; D-1555)
            format!("move |__value, __reported_by: &str| {{ {consume} }}")
        }).collect()
    }

    fn abandoned_join_value(&self, ty: &Type, value: &str) -> String {
        self.completed_value(ty, value, "\"abandoned\"")
    }

    pub(crate) fn joined_future(&mut self, args: &[Arg]) -> String {
        let a = self.expr(&args[0].value, Want::Value);
        let b = self.expr(&args[1].value, Want::Value);
        let ta = args_of(&args[0].value.ty);
        let tb = args_of(&args[1].value.ty);
        let da = self.abandoned_join_value(&ta[0], "__value");
        let db = self.abandoned_join_value(&tb[0], "__value");
        format!("{{ let __left = {a}; let __right = {b}; rt::task::join_values(__left, __right, move |__value| {{ {da} }}, move |__value| {{ {db} }}) }}")
    }

    pub(crate) fn intrinsic_future(&mut self, name: &str, args: &[Arg]) -> String {
        let future = match name {
            "Clock.sleep" => {
                let clock = match &args[0].value {
                    e if name_of(&e.ty) == Some("Shared") => format!("{{ let __clock = *{}.read(); __clock }}", self.expr(e, Want::Any)),
                    e => self.expr(e, Want::Value),
                };
                let duration = self.expr(&args[1].value, Want::Value);
                format!("({clock}).sleep({duration})")
            }
            "Mutex.lock" => {
                // cold until polled (X-1135); it suspends while another task holds the lock (12.7; D-1614)
                let receiver = self.expr(&args[0].value, Want::Ref);
                let lock = if name_of(&args[0].value.ty) == Some("Shared") { "__mutex.read().lock()" } else { "__mutex.lock()" };
                format!("{{ let __mutex = {receiver}; {lock} }}")
            }
            _ => unreachable!(),
        };
        format!("rt::task::FutureValue::new({name:?}, {future})")
    }

    fn awaited_future(&mut self, x: &Expr) -> String {
        if name_of(&x.ty) == Some("Task") {
            return format!("{}.join()", self.expr(x, Want::Value));
        }
        let result = args_of(&x.ty);
        let dispose = self.abandoned_join_value(&result[0], "__value");
        format!("rt::task::awaited_dispose(::std::future::IntoFuture::into_future({}), |__value| {{ {dispose} }})", self.expr(x, Want::Value))
    }

    /// A success value as the function returns it: `Ok` for `try`, and again `Ok` for `async` (whose `Err` is the
    /// cancellation exit).
    pub fn wrap_ok(&self, v: &str) -> String {
        let v = if self.is_try { format!("Ok({v})") } else { v.to_string() };
        if self.is_async {
            format!("Ok({v})")
        } else {
            v
        }
    }

    /// A failure leaving the function: `return Err(f)`, inside `Ok` for an async function.
    pub fn fail_ret(&self, f: &str) -> String {
        if self.is_async {
            format!("return Ok(Err({f}))")
        } else {
            format!("return Err({f})")
        }
    }

    fn next_id(&mut self) -> usize {
        self.labels += 1;
        self.labels
    }

    /// What leaving the open blocks from `from` inward runs, innermost first: each block's registered deferred
    /// blocks in reverse order, then, when unwinding a failure or cancellation, `abandon` on its live Abandonable
    /// locals in reverse initialisation order (5.1, 12.4). A deferred block runs as cleanup (12.1).
    pub fn exit_code(&mut self, from: usize, unwinding: bool) -> String {
        let mut out = Vec::new();
        for depth in (from..self.defers.len()).rev() {
            // the statements open in this block made their values after its locals: theirs go first (D-920)
            out.extend(self.open_drops(depth));
            // a scope's exit: its unjoined tasks are cancelled and joined, before the block's deferred blocks (12.5)
            let scope = self.scopes.get(depth).cloned().flatten();
            let registered: Vec<&String> = self.defers[depth].iter().filter(|(_, b)| b.is_some()).map(|(f, _)| f).collect();
            let mut noisy: Vec<String> = registered.iter().map(|f| f.to_string()).collect();
            let mut owed = false;
            if let Some(sv) = &scope {
                noisy.push(format!("{sv}.has_tasks()"));
            }
            // a live Abandonable (when unwinding) or a live local whose own class has a cleanup also ends loans
            // observably. A wrapper that only holds such a value is dropped with the block but does not itself
            // end loans (the interpreter traces `loans-end` for the class that declares cleanup). Depth 0 is the
            // function itself, whose owned parameters are destroyed after its body block (7.9).
            // a match arm's bindings are quiet: they are traced when still live, and they are not a block, so
            // they do not end loans (7.9, 9.8)
            let quiet = self.quiet.get(depth).copied().unwrap_or(false);
            if !quiet {
                let live = |ls: Option<&Vec<LocalId>>, moved: &HashSet<LocalId>| ls.map_or(false, |v| v.iter().any(|l| !moved.contains(l)));
                // a manual local's flag, not the flow-insensitive `moved` set, says whether it is still there
                let declares = |l: &LocalId| crate::declares_cleanup(self.prog, &self.f.locals[*l as usize].ty);
                let own_live = self.cleanups.get(depth).map_or(false, |v| v.iter().any(|l| !self.manual.contains(l) && !self.held.contains_key(l) && self.forms[*l as usize] == Form::Owned && !self.moved.contains(l) && declares(l)));
                let manual_live: Vec<String> = self
                    .cleanups
                    .get(depth)
                    .map(|v| {
                        // an optional one ends them while it holds a value, as `opt_live` (D-2302)
                        let holds = |l: &LocalId| matches!(strip(&self.f.locals[*l as usize].ty), Type::Optional(i) if !i.is_loan() && crate::declares_cleanup(self.prog, i));
                        v.iter().filter(|l| self.manual.contains(l) && declares(l)).map(|l| if self.flagged.contains(l) { held_flag(*l) } else { format!("{}.is_some()", self.names[*l as usize]) })
                            .chain(v.iter().filter(|l| self.manual.contains(l) && holds(l) && !self.edited.contains(l)).map(|l| format!("matches!({}, Some(Some(_)))", self.names[*l as usize])))
                            .collect()
                    })
                    .unwrap_or_default();
                // a binding that holds its `??` fallback owns a value only when the fallback was taken (D-380)
                let held_live: Vec<String> = self
                    .cleanups
                    .get(depth)
                    .map(|v| {
                        v.iter()
                            .filter(|l| self.held.contains_key(l) && !self.moved.contains(l) && crate::declares_cleanup(self.prog, loan_inner(&self.f.locals[**l as usize].ty)))
                            .map(|l| format!("matches!({}, rt::MaybeOwned::Owned(_))", self.held[l]))
                            .chain(v.iter().filter(|l| self.held_opt.contains(l) && !self.moved.contains(l) && crate::declares_cleanup(self.prog, &held_inner(&self.f.locals[**l as usize].ty)))
                                .map(|l| format!("matches!({}, Some(rt::MaybeOwned::Owned(_)))", self.names[*l as usize])))
                            .collect()
                    })
                    .unwrap_or_default();
                // an owned optional place ends loans observably only while it holds a value (7.9): its null is
                // silent, as the interpreter's cell of an absent value is
                let opt_live: Vec<String> = self
                    .cleanups
                    .get(depth)
                    .map(|v| {
                        v.iter()
                            .filter(|l| {
                                !self.manual.contains(l) && !self.held.contains_key(l) && !self.moved.contains(l) && !self.partial.contains(l) && !self.edited.contains(l)
                                    && self.forms[**l as usize] == Form::Owned
                                    && matches!(strip(&self.f.locals[**l as usize].ty), Type::Optional(i) if !i.is_loan() && crate::declares_cleanup(self.prog, i))
                            })
                            .map(|l| format!("{}.is_some()", self.names[*l as usize]))
                            .collect()
                    })
                    .unwrap_or_default();
                if depth > 0 && ((unwinding && live(self.abandonable.get(depth), &self.moved)) || own_live) {
                    noisy = vec!["true".into()];
                }
                // depth 0 is the function: an owned parameter is destroyed after the body, and that drop is not a
                // loans-end of the function itself. A branch-moved parameter is the same (7.9, D-181).
                if depth > 0 {
                    noisy.extend(manual_live);
                    noisy.extend(held_live);
                    noisy.extend(opt_live);
                }
                // a live value whose type is a type parameter (at any optional depth) runs a cleanup only when its
                // instantiation declares one: when nothing else ended the loans, the exit owes its `loans-end` to
                // that value's drop, which records it when a cleanup claims it (7.9; D-889)
                let generic_live = depth > 0
                    && self.cleanups.get(depth).map_or(false, |v| {
                        v.iter().any(|l| {
                            !self.manual.contains(l) && !self.held.contains_key(l) && !self.moved.contains(l) && !self.partial.contains(l)
                                && self.forms[*l as usize] == Form::Owned
                                && crate::generic_value(&self.f.locals[*l as usize].ty)
                        })
                    });
                // an optional that a closure edits, too, only its own drop can tell (D-2304)
                let edited_live = depth > 0 && self.cleanups.get(depth).map_or(false, |v| v.iter().any(|l| self.edited.contains(l) && self.pays_loans_end(*l).is_some()));
                if generic_live || edited_live {
                    owed = true;
                    if noisy.is_empty() {
                        out.push("rt::trace::owe_loans_end();".into());
                    } else {
                        out.push(format!("if {} {{ rt::trace::event(\"loans-end\"); }} else {{ rt::trace::owe_loans_end(); }}", noisy.join(" || ")));
                    }
                } else if !noisy.is_empty() {
                    out.push(format!("if {} {{ rt::trace::event(\"loans-end\"); }}", noisy.join(" || ")));
                }
            }
            if let Some(sv) = &scope {
                out.push(format!("let _ = {sv}.finish().await;"));
            }
            for (flag, body) in self.defers[depth].iter().rev() {
                if let Some(b) = body {
                    out.push(format!("if {flag} {{ rt::trace::event(\"defer\"); let __cleanup_depth = rt::records::CleanupDepth::enter(); {b} }}"));
                }
            }
            if unwinding && depth < self.abandonable.len() {
                for l in self.abandonable[depth].iter().rev() {
                    let t = self.f.locals[*l as usize].ty.clone();
                    let Some(n) = name_of(&t) else { continue };
                    let abandon_type = if rust_ty(&t, self.prog) == "rt::data::Tx" { "rt::data::Tx".to_string() } else { ident(n) };
                    if self.manual.contains(l) {
                        let name = self.names[*l as usize].clone();
                        out.push(format!("if let Some(__held) = {name}.take() {{ rt::trace::event(\"abandon {n}\"); {}::abandon(__held); }}", abandon_type));
                        continue;
                    }
                    if self.moved.contains(l) || self.partial.contains(l) {
                        continue;
                    }
                    out.push(format!("rt::trace::event(\"abandon {n}\"); {}::abandon({});", abandon_type, self.names[*l as usize]));
                }
            }
            if let Some(sv) = &scope {
                // the scope ends here: its futures may borrow locals of its body
                out.push(format!("drop({sv});"));
            }
            // the block's live owned locals that own a cleanup (their class, or a field or payload of it) are
            // destroyed next, in reverse initialisation order (7.9). The trace names a class that itself declares
            // cleanup, as the interpreter's does; a field's cleanup is the value's own Drop, not a second event.
            // Explicit, not Rust's scope end: an early exit from a nested block must destroy the inner block's
            // locals before the outer block's deferred blocks run (D-181). The move also keeps Rust from dropping
            // the value a second time when the scope ends.
            let ls = self.cleanups.get(depth).cloned().unwrap_or_default();
            for l in ls.iter().rev() {
                // a binding that may own its value destroys it here, in its turn, when it owns it (D-361)
                if self.held_opt.contains(l) {
                    if self.moved.contains(l) || self.partial.contains(l) {
                        continue;
                    }
                    let inner = held_inner(&self.f.locals[*l as usize].ty);
                    let trace = crate::cleanup_name(self.prog, &inner).map(|n| format!("rt::trace::event(\"drop {n}\"); ")).unwrap_or_default();
                    out.push(format!("if let Some(rt::MaybeOwned::Owned(__v)) = {}.take() {{ {trace}drop(__v); }}", self.names[*l as usize]));
                    continue;
                }
                // a binding that holds its `??` fallback destroys that value here, in its turn and traced as the
                // interpreter does, when it owns it; a loan it holds ends and destroys nothing (D-367, D-380)
                if let Some(holder) = self.held.get(l).cloned() {
                    if self.moved.contains(l) || self.partial.contains(l) {
                        continue;
                    }
                    let inner = loan_inner(&self.f.locals[*l as usize].ty).clone();
                    let trace = crate::cleanup_name(self.prog, &inner).map(|n| format!("rt::trace::event(\"drop {n}\"); ")).unwrap_or_default();
                    out.push(format!("if let rt::MaybeOwned::Owned(__v) = {holder} {{ {trace}drop(__v); }}"));
                    continue;
                }
                if self.forms[*l as usize] != Form::Owned {
                    continue;
                }
                // a guard ends in its turn, releasing the lock before its mutex is destroyed (12.7; D-1683)
                if self.mutex_guard(&self.f.locals[*l as usize].ty) && !self.manual.contains(l) {
                    if !self.moved.contains(l) && !self.partial.contains(l) {
                        out.push(format!("drop({});", self.names[*l as usize]));
                    }
                    continue;
                }
                // Loan-typed aggregate parts can be references or owned fallbacks. End each in reverse binding order,
                // using its runtime ownership, before the next payload's cleanup (X-802; D-769).
                if let Some(inner) = Self::loan_payload_type(&self.f.locals[*l as usize].ty) {
                    if self.partial.contains(l) || (self.moved.contains(l) && !self.manual.contains(l)) {
                        continue;
                    }
                    let name = &self.names[*l as usize];
                    let value = if self.manual.contains(l) { format!("{name}.take()") } else { name.clone() };
                    let trace = crate::cleanup_name(self.prog, inner).map(|n| format!("Some({n:?})")).unwrap_or_else(|| "None".into());
                    out.push(format!("rt::drop_loan_payload({value}, {trace});"));
                    continue;
                }
                let abandoned = unwinding && self.abandonable.get(depth).map_or(false, |a| a.contains(l));
                if self.manual.contains(l) {
                    if abandoned {
                        continue;
                    }
                    let name = self.names[*l as usize].clone();
                    let mut body = String::new();
                    if let Some(n) = crate::cleanup_name(self.prog, &self.f.locals[*l as usize].ty) {
                        body.push_str(&format!("rt::trace::event(\"drop {n}\"); "));
                    } else if let Type::Optional(i) = strip(&self.f.locals[*l as usize].ty) {
                        // an optional's drop is announced for the value it holds (D-2302)
                        if let Some(n) = crate::cleanup_name(self.prog, i).filter(|_| !i.is_loan()) {
                            let pay = self.pays_loans_end(*l).unwrap_or_default();
                            body.push_str(&format!("if __held.is_some() {{ {pay}rt::trace::event(\"drop {n}\"); }} "));
                        }
                    }
                    body.push_str(&format!("{}(__held);", Self::drop_call(&self.f.locals[*l as usize].ty)));
                    out.push(format!("if let Some(__held) = {name}.take() {{ {body} }}"));
                    continue;
                }
                if self.moved.contains(l) || self.partial.contains(l) || abandoned {
                    continue;
                }
                // an owned optional place is destroyed by taking the value it holds: the drop is announced for
                // that value alone, as the interpreter announces the cell's instance alone, and its null drops
                // in silence (7.9)
                if let Type::Optional(inner) = strip(&self.f.locals[*l as usize].ty) {
                    if !inner.is_loan() {
                        let name = self.names[*l as usize].clone();
                        // a type parameter under any number of optional layers is destroyed through every layer by
                        // the generic drop, so its class announces it (D-888); a nested optional announces its
                        // present payload's class, as the interpreter does; an owned parameter, which Rust binds
                        // without `mut`, is destroyed by move (D-890)
                        let ty = self.f.locals[*l as usize].ty.clone();
                        let mut payload: &Type = inner;
                        while let Type::Optional(i) = payload {
                            payload = i;
                        }
                        let nested = matches!(strip(inner), Type::Optional(_)) && !payload.is_loan();
                        if crate::generic_value(&ty) || nested || self.f.params.iter().any(|p| p.local == *l) {
                            out.push(self.drop_owned(&name, &ty));
                            continue;
                        }
                        let mut body = String::new();
                        if let Some(n) = crate::cleanup_name(self.prog, inner) {
                            body.push_str(&self.pays_loans_end(*l).unwrap_or_default());
                            body.push_str(&format!("rt::trace::event(\"drop {n}\"); "));
                        }
                        body.push_str(&format!("{}(__held);", Self::drop_call(inner)));
                        out.push(format!("if let Some(__held) = {name}.take() {{ {body} }}"));
                        continue;
                    }
                }
                if let Some(n) = crate::cleanup_name(self.prog, &self.f.locals[*l as usize].ty) {
                    out.push(format!("rt::trace::event(\"drop {n}\");"));
                }
                out.push(format!("{}({});", Self::drop_call(&self.f.locals[*l as usize].ty), self.names[*l as usize]));
            }
            // fields matched by `_` follow the named bindings, in declaration order, with no `drop` trace:
            // destroying a field through the consumed value is not a second drop of a local (7.9, 9.8)
            if let Some(ds) = self.discards.get(depth).cloned() {
                out.extend(ds);
            }
            if owed {
                out.push("rt::trace::settle_loans_end();".into());
            }
        }
        out.join(" ")
    }

    /// What a failure leaving the function runs: the open statements' temporaries and operands in flight and
    /// the open blocks' exits, innermost first, with `abandon` for each live Abandonable local (7.9, 12.4).
    fn abandon_live(&mut self) -> String {
        self.exit_code(0, true)
    }

    /// An aggregate (a constructor, a variant, a tuple, a record, a call) one of whose operands can leave the
    /// statement (`or fail`, `fail`, or a `return`, `break`, `continue` or `fail` in a `catch` handler, a match arm
    /// or a branch) after an earlier operand that owns a cleanup was evaluated: Rust would drop that operand by
    /// itself, after the blocks' locals and with no trace. Bind the operands, in evaluation order, up to the last
    /// one that can leave, and build the aggregate from the bindings: an exit destroys the operands evaluated
    /// before it first, newest first, announced as the interpreter and the VM do (7.9, 11.3; D-916, D-919). A
    /// call through an interface bound or a dynamic value has its receiver as operand 0, and a call of a closure
    /// value has the closure (evaluated first). Places and literals have no effect and stay in place. A statement
    /// temporary is made in its turn into its slot. An operand that is a loan of a computed value (`local.view()`,
    /// a `??` whose left side lends) is bound in its turn too: what it borrows is a place or a statement temporary's
    /// slot, both of which outlive the statement, so the owned operands beside it are destroyed in order (D-951).
    fn in_flight_operands(&mut self, e: &Expr, render: &mut dyn FnMut(&mut Self) -> String) -> Option<String> {
        let key = e as *const Expr as usize;
        if self.binding_operands.contains(&key) || self.open.is_empty() {
            return None;
        }
        let ops: Vec<(&Expr, bool)> = match &e.kind {
            ExprKind::Call { callee: Callee::Func(_) | Callee::Intrinsic(_) | Callee::Virtual { .. }, args } => args.iter().map(|a| (&a.value, a.mode == Mode::Owned)).collect(),
            // a consumed closure (`move f(…)`) is handed to the call: it keeps the ordinary lowering
            ExprKind::Call { callee: Callee::Value(f), args } if !matches!(f.kind, ExprKind::Place(_, Use::Move)) => {
                std::iter::once((&**f, false)).chain(args.iter().map(|a| (&a.value, a.mode == Mode::Owned))).collect()
            }
            ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::Record(fields) => fields.iter().map(|(_, x)| (x, true)).collect(),
            ExprKind::Tuple(es) => es.iter().map(|x| (x, true)).collect(),
            _ => return None,
        };
        let carries = |g: &Self, x: &Expr, owned: bool| owned && !x.ty.is_loan() && !matches!(x.kind, ExprKind::Const(_)) && g.explicit_drop_ty(&x.ty);
        let inert = |x: &Expr| matches!(x.kind, ExprKind::Place(_, Use::Read | Use::Alias | Use::Editable | Use::Copy) | ExprKind::Const(_));
        let leaves = ops.iter().rposition(|(x, _)| can_leave(x)).filter(|&l| (0..l).any(|i| carries(self, ops[i].0, ops[i].1)));
        // a function call that names its arguments out of its parameters' order: Rust would evaluate them in
        // parameter order, so the operands with an effect are made first, in source order, statement temporaries
        // into their slots, and the call passes them in parameter order (5.7, 5.8; D-1145)
        let reordered = if self.reordered_operands(e) { ops.iter().rposition(|(x, _)| !inert(x)) } else { None };
        let last = leaves.max(reordered)?;
        let audit = self.audit.clone();
        let errors = self.errors.len();
        let mut lines = Vec::new();
        let mut names = Vec::new();
        // the operands join the record of the innermost open statement, after what it made before them (D-918)
        let at = self.open.len() - 1;
        for (x, owned) in ops.iter().take(last + 1) {
            if inert(x) {
                continue;
            }
            // a statement temporary is made here, in its turn, into its slot (which joins the statement's record);
            // the aggregate then reads the slot, whose `is_none` guard does not make the value again (5.7; D-920)
            if let ExprKind::Temp { local, .. } = &x.kind {
                let _ = self.expr(x, Want::Any);
                if let Some(code) = self.temp_inits.get(local).cloned() {
                    let n = self.names[*local as usize].clone();
                    lines.push(format!("if {n}.is_none() {{ {n} = Some({code}); }}"));
                }
                continue;
            }
            let code = self.expr(x, Want::Value);
            let name = format!("__inflight{}", self.next_id());
            lines.push(format!("let {name} = {code};"));
            if carries(self, x, *owned) {
                let drop = self.drop_owned(&name, &x.ty);
                self.open[at].live.push(Live::Flight(name.clone(), drop));
            }
            names.push(name.clone());
            self.preset.insert(*x as *const Expr as usize, name);
        }
        // handed on: the aggregate owns them from here
        self.open[at].live.retain(|l| !matches!(l, Live::Flight(n, _) if names.contains(n)));
        self.binding_operands.insert(key);
        let body = render(self);
        self.binding_operands.remove(&key);
        for (x, _) in ops.iter().take(last + 1) {
            self.preset.remove(&(*x as *const Expr as usize));
        }
        // every binding must be the operand the aggregate uses: a path that lowers a copy of an operand would
        // evaluate it twice, so it keeps the ordinary lowering instead
        if !names.iter().all(|n| self.preset_hits.remove(n)) {
            names.iter().for_each(|n| { self.preset_hits.remove(n); });
            *self.audit = audit;
            self.errors.truncate(errors);
            return None;
        }
        Some(format!("{{ {} {body} }}", lines.join(" ")))
    }

    /// Whether `e` calls a function of the program with two or more arguments that have an effect, named in an
    /// order other than its parameters', so that Rust's parameter-order evaluation would change their order
    /// (5.7, 5.8; D-1145). fortis-mir binds most such arguments first (`ordered_call`); this covers the ones it
    /// leaves in place, statement temporaries above all, whose slots keep their destruction at the statement's end.
    /// A call whose result may borrow an argument (a loan, a view, a future) keeps the ordinary lowering.
    fn reordered_operands(&self, e: &Expr) -> bool {
        let ExprKind::Call { callee: Callee::Func(f), args } = &e.kind else { return false };
        let effects: Vec<&Arg> = args.iter().filter(|a| !matches!(a.value.kind, ExprKind::Place(..) | ExprKind::Const(_))).collect();
        if effects.len() < 2 || lends_result(&e.ty) {
            return false;
        }
        let Some(fd) = self.prog.function(f) else { return false };
        let order: Vec<usize> = effects.iter().map(|a| fd.params.iter().position(|p| p.name == a.param).unwrap_or(usize::MAX)).collect();
        !order.windows(2).all(|w| w[0] <= w[1])
    }

    fn block(&mut self, b: &Block) -> String {
        format!("{{\n{}\n}}", indent(&self.block_stmts(b), 1))
    }

    /// The line marker before a statement's code (`// fortis line 21`), so that rustc's error in the generated Rust maps
    /// to the statement it came from rather than to its function's first line (E-INT-002, PROG-CMP-05); the function's
    /// own marker (`// fortis: main::function main line 17`) names the function. None for a statement that writes no
    /// code or has no line, and for one woven in from another module, whose line is that module's.
    fn statement_marker(&self, s: &Stmt, code: &str) -> Option<String> {
        let own = s.source.first().map_or(true, |p| &*p.module == self.f.lexical_module());
        (s.line > 0 && own && !code.trim().is_empty()).then(|| format!("// fortis line {}", s.line))
    }

    /// A slice returned as a view of a text parameter (`StringView from text`): borrowed, not copied (7.6).
    fn text_view(&mut self, e: &Expr) -> Option<String> {
        let inner = match &e.kind {
            ExprKind::OrFail(inner) => inner,
            _ => return None,
        };
        match &inner.kind {
            ExprKind::Call { callee: Callee::Intrinsic(n), args } if (n == "StringView.slice" || n == "String.slice") && args.len() == 3 => {
                let a: Vec<String> = args.iter().map(|x| self.arg(x, None)).collect();
                Some(format!("rt::text::slice_view({}, {}, {})?", a[0], a[1], a[2]))
            }
            _ => None,
        }
    }

    /// A returned expression that is already `Option<&str>`: a call of a function, method or closure whose own
    /// result is an optional loan of text (its signature is concrete), or a read of an optional read parameter
    /// (D-2's `Option<&str>`); anything else (an intrinsic, a generic prelude call, a binding of one, `null`, an
    /// `if`, `match` or value block of them) is `Option<&String>` and bridges in `ret` (D-353).
    fn answers_opt_text(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Call { callee: Callee::Func(name), .. } => self.prog.function(name).map_or(false, |g| opt_loan_text(&g.ret, self.prog)),
            ExprKind::Call { callee: Callee::Value(head), .. } => matches!(&head.ty, Type::Fn { ret, .. } if opt_loan_text(ret, self.prog)),
            ExprKind::Place(p, _) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef => true,
            _ => false,
        }
    }

    /// A failed `expect` (LR 14): its evidence `ev` is built, the case is marked ended, so the cleanups that follow
    /// take no step of its budget (X-871), and the deferred blocks of every open block run, after the statement's own
    /// temporaries, as on every other exit of a block (LR 12; D-1000). Then a test function returns the evidence, and
    /// a lambda unwinds to the runner with it (a lambda cannot return the test's result).
    fn expect_failed(&mut self, ev: &str) -> String {
        let drops = self.transfer_drops.last().cloned().unwrap_or_default();
        let pre = self.exit_code(0, false);
        let end = if self.f.closure.is_some() { "rt::expect_failed(__ev);" } else { "return Err(TestFailure::Expect(__ev));" };
        format!("{{ let __ev = {ev}; #[cfg(feature = \"fortis_testing\")] rt::testing::end_case(&__ev); {drops} {pre} {end} }}")
    }

    /// The holder a binding that may own its value starts with (D-361): an `if`'s branches each give theirs, a loan
    /// lent and a value of its own owned; any other initialiser is one or the other.
    fn held_value(&mut self, init: &Expr) -> String {
        if let ExprKind::If { cond, then, els } = &init.kind {
            let c = self.expr(cond, Want::Value);
            self.held_give_depth.push(self.give.len() + 1);
            let a = self.value_block_typed(then, &init.ty);
            let b = self.value_block_typed(els, &init.ty);
            self.held_give_depth.pop();
            return format!("(if {c} {{ {a} }} else {{ {b} }})");
        }
        let v = self.expr(init, Want::Value);
        self.held_wrap(init, v)
    }

    /// An optional loan `v`, the code of `e`, as the holder of a binding that may own its value: a loan is lent, and a
    /// value of its own is owned, so the binding destroys only that (7.9; D-361).
    fn held_wrap(&self, e: &Expr, v: String) -> String {
        let variant = if lent_value(e, self.prog) { "Borrowed" } else { "Owned" };
        format!("({v}).map(rt::MaybeOwned::{variant})")
    }

    fn ret(&mut self, v: Option<&Expr>) -> String {
        // a guard returned from the block local that holds it (`return g`) is the guard itself handed on, as `return x`
        // of a local moves it (X-345): it moves, where a guard read as a value elsewhere is an alias of it, so the
        // lock travels to the caller (12.7; D-1140)
        let moved;
        let v = match v {
            Some(e) => match &e.kind {
                ExprKind::Place(p, Use::Read)
                    if p.proj.is_empty()
                        && self.forms[p.local as usize] == Form::Owned
                        && !self.f.params.iter().any(|q| q.local == p.local)
                        && name_of(strip(&e.ty)) == Some("MutexGuard")
                        && !crate::types::user_type("MutexGuard", self.prog) =>
                {
                    moved = Expr { kind: ExprKind::Place(p.clone(), Use::Move), ..e.clone() };
                    Some(&moved)
                }
                // an exclusive loan of a number or a Boolean is returned as its value: no program writes through one, as it
                // can through a trivial class's, whose methods may edit it (7.5, 7.6; D-2314)
                ExprKind::Place(p, Use::Editable) if matches!(&self.f.ret, Type::Loan { inner, .. } if crate::types::scalar(inner)) => {
                    moved = Expr { kind: ExprKind::Place(p.clone(), Use::Read), ty: strip(&e.ty).clone(), ..e.clone() };
                    Some(&moved)
                }
                _ => Some(e),
            },
            None => None,
        };
        let by_ref = matches!(&self.f.ret, Type::Loan { .. }) && !loan_is_value(&self.f.ret, self.prog);
        // a returned exclusive loan is the `&mut` itself, reborrowed from the editable parameter or receiver it
        // comes from (`&mut *c`): the signature is `&mut T`, which a read reference does not match (D-185)
        let by_mut = by_ref && matches!(&self.f.ret, Type::Loan { mode, .. } if mode == "editable");
        let text_loan = matches!(&self.f.ret, Type::Loan { inner, .. } if is_string(inner, self.prog));
        // a byte string returned as a bytes view is the static slice itself (D-390): the signature is `&[u8]`,
        // which the literal's `&[..]` is, where the owned `vec!` would be a reference to a temporary
        let bytes_view = matches!(&self.f.ret, Type::Loan { inner, .. } if name_of(inner) == Some("BytesView"));
        // D-3071: a binding native code holds as text of its own, returned as a loan of the text it views. A
        // `StringView`'s `slice` names no `from self`, so its result bound to a local is an owned copy natively, and a
        // reference to that copy cannot outlive the function (rustc E0515)
        if let Some(e) = v.filter(|_| by_ref && text_loan) {
            if let ExprKind::Place(p, _) = &e.kind {
                let l = p.local as usize;
                let local_ty = &self.f.locals[l].ty;
                if p.proj.is_empty() && self.forms[l] == Form::Owned && !self.f.params.iter().any(|q| q.local == p.local)
                    && !matches!(local_ty, Type::Loan { .. }) && is_string(local_ty, self.prog) {
                    let name = self.f.locals[l].name.clone();
                    return self.err(e.line, format!("`{}` returns `{name}`, a `{}` that native code holds as text of its own (a `StringView`'s `slice` is an owned copy natively), as a loan of the text it views (D-3071); slice the `String` itself (`text.slice(0, 1) or fail`), whose slice is a view natively too, or return the slice expression directly (`return v.slice(0, 1) or fail`)", self.f.label, local_ty.show()));
                }
                // D-3170: a `let mut` view whose every value is lent (`lent_views`, a `&str`), returned as a loan of the
                // result's origin, that some statement also gives a view of another parameter (on a path that returns
                // something else): Rust gives the binding one lifetime, the result's, so rustc refused the other
                // parameter's loan (E0621) even where that path does not return the binding
                if p.proj.is_empty() && self.lent_views.contains(&p.local) {
                    let result = crate::result_origin(&self.f.ret).map(str::to_owned);
                    let other = view_roots(self.f, p.local).into_iter()
                        .find_map(|l| self.f.params.iter().find(|q| q.local == l && Some(&q.name) != result.as_ref()).map(|q| q.name.clone()));
                    if let Some(other) = other {
                        let name = self.f.locals[p.local as usize].name.clone();
                        let from = result.unwrap_or_else(|| "its origin".into());
                        return self.err(e.line, format!("`{}` returns `{name}`, a `StringView` binding that a statement also gives a view of `{other}`, as a loan of `{from}`: native code gives the binding one lifetime, its result's (D-3170); give the binding only views of `{from}`, and return `{other}`'s view where it is taken or keep it in a binding of its own", self.f.label));
                    }
                }
            }
        }
        let view = match v {
            Some(e) if by_ref && text_loan => self.text_view(e),
            _ => None,
        };
        let mut val = match (view, v) {
            (Some(code), _) => code,
            (None, Some(e)) if bytes_view && matches!(&e.kind, ExprKind::Const(Const::Bytes(_))) => {
                let ExprKind::Const(Const::Bytes(b)) = &e.kind else { unreachable!() };
                format!("&{b:?}")
            }
            (None, Some(e)) if !by_mut && !by_ref => self.expr_as(e, &self.f.ret.clone()),
            (None, Some(e)) => self.expr(e, if by_mut { Want::RefMut } else { Want::Ref }),
            (None, None) => "()".into(),
        };
        if v.is_some() {
            if let Some(index) = &mut self.callable_choice {
                val = format!("__CallableChoice::V{}({val})", *index);
                *index += 1;
            }
            let refails = v.is_some_and(|e| refail_return(self.prog, e));
            if let Some((index, count)) = self.future_choice.as_mut().filter(|_| !refails) {
                val = future_place(val, *index, *count);
                *index += 1;
            }
        }
        // an optional loan of text is `Option<&str>` in the signature; a value that is not already one bridges
        // here (D-353). A `null` needs no bridge: its `None` is the option the signature says, and a bare `None`
        // gives the bridge's generic referent nothing to infer (D-390)
        if let Some(e) = v {
            if opt_loan_text(&self.f.ret, self.prog) && !self.answers_opt_text(e) && !matches!(e.kind, ExprKind::Const(Const::Null)) {
                val = format!("rt::text::opt_view({val})");
            }
        }
        if self.box_result && v.is_some() {
            // any callable boxes to the closure's `Box<dyn Fn…>` result (an already boxed one, as a `Box<Box<…>>`)
            val = format!("Box::new({val})");
            self.audit.boxed_results += 1;
        }
        // an outcome returned from a function that is not `try` (a woven handler chain): a failure there is
        // outside the checked language (the interpreter's dynamic error)
        if let Some(e) = v {
            if !self.is_try && name_of(&e.ty) == Some("Outcome") && name_of(&self.f.ret) != Some("Outcome") {
                val = format!("{val}.unwrap_or_else(|f| rt::dynamic(&format!(\"`fail` in a function without `try` ({{}})\", f.code)))");
            }
        }
        let drops = self.pull_drops();
        let pre = self.exit_code(0, false);
        let wrapped = self.wrap_ok("__ret");
        if !pre.is_empty() || !drops.is_empty() {
            return format!("{{ let __ret = {val}; {drops} {pre} return {wrapped}; }}");
        }
        format!("return {};", self.wrap_ok(&val))
    }

    fn stmt(&mut self, s: &Stmt) -> String {
        let mark = self.hoist.len();
        let skip = rust_moved_temps(s);
        let drops = self.temp_drops(s, &skip);
        self.transfer_drops.push(drops.clone());
        let saved = self.in_transfer;
        self.in_transfer = false;
        self.open.push(OpenStmt { depth: self.defers.len() - 1, temps: s.temps.clone(), skip, split: field_moved_temps(s), live: vec![] });
        let body = self.stmt_body(s);
        self.open.pop();
        let transferred = self.in_transfer;
        self.in_transfer = saved;
        self.transfer_drops.pop();
        // the drop text is built before the body lowers, and an `or recover`'s holder slot is known only once
        // the body has lowered its temporary (D-446): rebuilt here, the drop of that slot announces a made
        // replacement only (7.9)
        let drops = if s.temps.iter().any(|t| self.mo_temps.contains(t)) { self.temp_drops(s, &rust_moved_temps(s)) } else { drops };
        let inits_all = self.hoist.split_off(mark);
        let owners = self.hoist_owners.split_off(mark);
        let mut inits = Vec::new();
        let mut bubble_l = Vec::new();
        let mut bubble_o = Vec::new();
        for (owner, line) in owners.into_iter().zip(inits_all) {
            if s.temps.contains(&owner) {
                inits.push(line);
            } else {
                bubble_o.push(owner);
                bubble_l.push(line);
            }
        }
        self.hoist_owners.extend(bubble_o);
        self.hoist.extend(bubble_l);
        if inits.is_empty() && (transferred || drops.is_empty()) {
            return body;
        }
        let mut parts = inits;
        if !body.is_empty() {
            parts.push(body);
        }
        if !transferred && !drops.is_empty() {
            parts.push(drops);
        }
        parts.join("\n")
    }

    fn stmt_body(&mut self, s: &Stmt) -> String {
        let line = s.line;
        match &s.kind {
            StmtKind::Let { local, init } => {
                if let Some(code) = self.chosen_give(s, *local, init) {
                    return code;
                }
                self.launch_detachable = self.detachable.contains(local);
                let t = self.local_ty(*local).clone();
                let editable = matches!(&t, Type::Loan { mode, .. } if mode == "editable") || matches!(&init.kind, ExprKind::Place(_, Use::Editable));
                let value_loan = !editable && (trivial(&t, self.prog) || loan_is_value(&t, self.prog));
                let form = match &init.kind {
                    _ if value_loan => Form::Owned,
                    // a loan of an optional read parameter is its `Option<&T>` (D-2)
                    ExprKind::Place(p, Use::Alias) if p.proj.is_empty() && self.forms[p.local as usize] == Form::OptRef => Form::OptRef,
                    ExprKind::Place(_, Use::Alias) => Form::Ref,
                    ExprKind::Place(_, Use::Editable) => Form::RefMut,
                    _ if matches!(&t, Type::Loan { mode, .. } if mode == "editable") => Form::RefMut,
                    _ if matches!(&t, Type::Loan { .. }) => Form::Ref,
                    _ if self.lent_fns.contains(local) || self.lent_views.contains(local) => Form::Ref,
                    _ => Form::Owned,
                };
                self.forms[*local as usize] = form;
                self.held.remove(local);
                if self.held_opt.contains(local) && form == Form::Owned && !self.manual.contains(local) && !self.deferred_lets.contains(local) {
                    let v = self.held_value(init);
                    self.note_future(*local, init);
                    return format!("let mut {} = {v};", self.names[*local as usize]);
                }
                // a binding of a lent `??` that can give a value of its own names that value's holder beside it, so a
                // move of the binding into a tuple moves what it owns with it (7.9; D-367). The binding is the
                // holder's reference, as the statement's temporary was.
                let holds = match &init.kind {
                    ExprKind::Coalesce(a, b) => self.holds_fallback(a, b, &init.ty),
                    _ => recovery_holder_inner(init, self.prog).is_some_and(|t| !is_string(&t, self.prog)),
                };
                if form == Form::Ref && !self.f.locals[*local as usize].mutable && !self.deferred_lets.contains(local) && holds {
                    let held = match &init.kind {
                        ExprKind::Coalesce(a, b) => self.lent_coalesce(a, b, &init.ty),
                        _ => self.recovery_holder(init),
                    };
                    let holder = format!("__held{local}");
                    let name = self.names[*local as usize].clone();
                    self.held.insert(*local, holder.clone());
                    self.note_future(*local, init);
                    return format!("let {holder} = {held}; let {name} = &*{holder};");
                }
                // a binding moved from such a binding (`let q = move t`) takes the holder with it, so the value is
                // destroyed with the new binding's block, in its order (7.9; D-380)
                if let ExprKind::Place(p, Use::Move) = &init.kind {
                    if p.proj.is_empty() && form == Form::Ref && !self.f.locals[*local as usize].mutable && !self.deferred_lets.contains(local) {
                        if let Some(src) = self.held.get(&p.local).cloned() {
                            self.moved.insert(p.local);
                            let holder = format!("__held{local}");
                            let name = self.names[*local as usize].clone();
                            self.held.insert(*local, holder.clone());
                            self.note_future(*local, init);
                            return format!("let {holder} = {src}; let {name} = &*{holder};");
                        }
                    }
                }
                let v = match form {
                    Form::Owned if matches!(&init.kind, ExprKind::Const(Const::Int(_))) || matches!(&init.kind, ExprKind::Unary(UnOp::Neg, x) if matches!(x.kind, ExprKind::Const(Const::Int(_)))) => {
                        let n = match &init.kind {
                            ExprKind::Const(Const::Int(n)) => *n,
                            ExprKind::Unary(_, x) => match &x.kind {
                                ExprKind::Const(Const::Int(n)) => -n,
                                _ => 0,
                            },
                            _ => 0,
                        };
                        // a literal given to an optional binding (an aspect's `n: Int? = null` given `16`) is present
                        // once per optional layer (D-1883)
                        let (mut layer, mut depth) = (strip(&t), 0);
                        while let Type::Optional(inner) = layer {
                            layer = strip(inner);
                            depth += 1;
                        }
                        let mut lit = format!("({n}{})", int_suffix(layer));
                        for _ in 0..depth {
                            lit = format!("Some({lit})");
                        }
                        lit
                    }
                    Form::Owned => self.expr_as(init, &t),
                    Form::Ref => self.expr(init, Want::Ref),
                    Form::RefMut => self.expr(init, Want::RefMut),
                    Form::OptRef => self.expr(init, Want::Any),
                };
                // an owned binding is declared `mut`: a method that edits its receiver needs it (lint allowed), and so is
                // one lent an element of a list of functions and later another (`lent_fns`)
                let mutable = form == Form::Owned || self.lent_fns.contains(local) || self.lent_views.contains(local);
                let manual = form == Form::Owned && self.manual.contains(local);
                let stored = if manual { format!("Some({v})") } else { v.clone() };
                // an owned binding carries its type (it settles numeric literals and empty collections). A manual
                // local's type is `Option<T>`, which the annotation would not name. A generic whose use lost its
                // arguments is annotated from the initialiser, or left to inference: `: Chain` is not a type (D-55).
                let ann_src = annotation_type(&t, &init.ty, self.prog);
                let ann = if !manual && form == Form::Owned && annotatable(&ann_src, self.prog) && !matches!(init.kind, ExprKind::Closure { .. }) && spelled(self.prog, &ann_src) {
                    format!(": {}", self.ty(&ann_src))
                } else if let (Some(p), Form::Owned) = (self.reassigned.get(local), form) {
                    if manual { format!(": Option<{p}>") } else { format!(": {p}") }
                } else if let (Some(FnList::Pointers(p)), Form::Owned) = (self.fn_lists.forms.get(local), form) {
                    if manual { format!(": Option<{p}>") } else { format!(": {p}") }
                } else if self.lent_views.contains(local) {
                    // a text literal and a lent `String` both give the view (D-3068)
                    ": &str".to_string()
                } else {
                    String::new()
                };
                let elements = match self.fn_lists.forms.get(local) {
                    Some(FnList::Choice(ty, count)) => self.element_items(*local, ty, *count).map(|x| format!("{x}\n")).unwrap_or_default(),
                    _ => String::new(),
                };
                self.note_future(*local, init);
                let name = self.names[*local as usize].clone();
                if let Some(i) = self.deferred_lets.iter().position(|l| l == local) {
                    // declared before its scope's task set (D-10): here it is initialised. The flag starts false so
                    // an exit generated before this statement, which does not yet list the local, is the only exit
                    // that could see it uninitialised; this statement's own exits are later.
                    self.deferred_lets.remove(i);
                    if manual {
                        let flag = if self.flagged.contains(local) { format!("\nlet mut {} = false;", held_flag(*local)) } else { String::new() };
                        self.deferred_decls.push(format!("{elements}let mut {name}{ann} = None;{flag}"));
                        return format!("{name} = {stored}; {}", self.note_held(*local, true));
                    }
                    self.deferred_decls.push(format!("{elements}let {}{name}{ann};", if mutable { "mut " } else { "" }));
                    return format!("{name} = {stored};");
                }
                let flag = if manual && self.flagged.contains(local) { format!("\nlet mut {} = true;", held_flag(*local)) } else { String::new() };
                format!("{elements}let {}{name}{ann} = {stored};{flag}", if mutable || manual { "mut " } else { "" })
            }
            StmtKind::LetPattern { pattern, init } => {
                // an optional the checker narrowed to present (`if pair == null { return }`, then `let (a, b) = move
                // pair`) is unwrapped first, as every other narrowed use is (D-981)
                let present = match (&init.kind, pattern) {
                    (ExprKind::Place(p, _), Pattern::Tuple(_) | Pattern::Record(_) | Pattern::Class { .. }) => match strip(&self.place_ty(p)) {
                        Type::Optional(inner) => Some((**inner).clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let v = match (&init.kind, &present) {
                    // a moved local: taken, so that an exit after the destructuring finds it empty and destroys
                    // nothing twice
                    (ExprKind::Place(p, Use::Move), Some(_)) if p.proj.is_empty() && self.forms[p.local as usize] == Form::Owned && !self.manual.contains(&p.local) => {
                        format!("{}.take().unwrap()", self.place(p))
                    }
                    _ => match present.as_ref().and_then(|t| self.narrowed(init, t)) {
                        Some(code) => code,
                        None => self.expr(init, Want::Value),
                    },
                };
                let (at, guards_at) = (self.arm_prelude.len(), self.arm_guards.len());
                // bindings declared before their scope's task set (D-10) are bound here under fresh names, then moved in
                let mut binds = Vec::new();
                collect_binds(pattern, &mut binds);
                let early: Vec<(LocalId, String)> = binds
                    .iter()
                    .filter(|l| self.deferred_binds.contains(l))
                    .map(|l| (*l, std::mem::replace(&mut self.names[*l as usize], format!("__dp{l}"))))
                    .collect();
                self.deferred_binds.retain(|l| !binds.contains(l));
                self.guard_prelude.clear();
                self.pat_guards.clear();
                self.pat_ref = false;
                self.arm_discards.clear();
                self.discard_ord.clear();
                // a partial pattern drops a discarded owning part at the end of the scope; name it and drop it
                // here, which is when the destructuring releases it (7.9, D-305). The drop is not traced: the
                // part is not a block local. A fallback that still matches `_` records the same drop.
                let mut discards = Vec::new();
                let p = self.let_pat(pattern, present.as_ref().unwrap_or(&init.ty), &mut discards);
                let mut extra = std::mem::take(&mut self.arm_discards);
                extra.sort_by(|a, b| a.0.cmp(&b.0));
                let extra_drops: Vec<String> = extra.into_iter().map(|(_, s)| s).collect();
                let mut moves = Vec::new();
                for (l, name) in early {
                    let tmp = std::mem::replace(&mut self.names[l as usize], name.clone());
                    self.deferred_decls.push(format!("let mut {name};"));
                    moves.push(format!("{name} = {tmp};"));
                }
                if !moves.is_empty() {
                    self.arm_prelude.push(moves.join(" "));
                }
                // a boxed class's contents are destructured after the binding (D-3); a `let` pattern is irrefutable.
                // a boxed enum field's extractions follow the binding (D-55). A let has no guard, so the selection
                // fragments are dropped and only the extractions run.
                let mut prelude: Vec<String> = self.arm_prelude.drain(at..).collect();
                self.arm_guards.truncate(guards_at);
                self.boxed_locals.clear();
                self.last_box = None;
                self.guard_prelude.clear();
                self.pat_guards.clear();
                self.guard_as_ref.clear();
                self.in_guard = false;
                for l in pattern_locals(pattern) {
                    if self.manual.contains(&l) {
                        let n = self.names[l as usize].clone();
                        prelude.push(format!("let mut {n} = Some({n});"));
                    }
                }
                let mut lines = vec![format!("let {p} = {v};")];
                lines.extend(discards);
                lines.extend(prelude);
                // the `Some` wrap of a fallback `_` is in the prelude, so its take runs after that wrap
                lines.extend(extra_drops);
                lines.join("\n")
            }
            StmtKind::Assign { place, value, drop_old } => {
                if place.proj.is_empty() {
                    if let Some(code) = self.chosen_give(s, place.local, value) {
                        self.note_given_again(place.local);
                        return code;
                    }
                    self.note_future(place.local, value);
                }
                if place.proj.is_empty() && self.manual.contains(&place.local) && self.forms[place.local as usize] == Form::Owned {
                    let v = self.expr(value, Want::Value);
                    let name = self.names[place.local as usize].clone();
                    // the replacement is built while the old value is still held: the right-hand side may read
                    // this place (7.9). The old value is destroyed after that, then the new one is stored.
                    // Assignment does not emit `drop Name`; the interpreter traces that for a block exit or an
                    // owned parameter, and the cleanup method still runs.
                    let drop_prev = if *drop_old { format!("if let Some(__held) = {name}.take() {{ drop(__held); }} ") } else { String::new() };
                    return format!("{{ let __new = {v}; {drop_prev}{name} = Some(__new); {}}}", self.note_held(place.local, true));
                }
                let lent = place.proj.is_empty() && (self.lent_fns.contains(&place.local) || self.lent_views.contains(&place.local));
                let v = self.expr(value, if lent { Want::Ref } else { Want::Value });
                if place.proj.is_empty() {
                    self.note_given_again(place.local);
                }
                if place.proj.is_empty() && self.held_opt.contains(&place.local) {
                    return format!("{} = {};", self.names[place.local as usize], self.held_wrap(value, v));
                }
                format!("{} = {v};", self.lvalue(place))
            }
            StmtKind::Compound { place, op, value } => {
                // `x op= e` is `x = x op e` (LR 1.1), evaluated left to right (5.7): `x` is read into a temporary
                // before `e` runs (Rust's `x op= e` on primitives evaluates `e` first), and the result is stored
                // into the place `x` names after `e` has run (D-60). The operands are numbers, so the read copies.
                let code = self.place(place);
                let read = if place.proj.is_empty() && self.forms[place.local as usize] != Form::Owned { format!("(*{code})") } else { code };
                let lv = self.lvalue(place);
                let v = self.expr(value, Want::Value);
                // a signed `%=` is the language's remainder, as `%` is (D-240)
                if *op == BinOp::Rem && matches!(rust_ty(&value.ty, self.prog).as_str(), "i64" | "i32" | "i16" | "i8") {
                    return format!("{{ let __lhs = {read}; {lv} = __lhs.wrapping_rem({v}); }}");
                }
                format!("{{ let __lhs = {read}; {lv} = __lhs {} {v}; }}", op.symbol())
            }
            StmtKind::Expr(e) => {
                // a statement temporary's value is created by evaluating this expression (the hoist is only
                // `let mut slot = None`), so the expression has to be emitted (5.7, 7.9)
                let c = self.expr(e, Want::Any);
                if name_of(&e.ty) == Some("Never") && matches!(e.kind, ExprKind::Call { .. }) {
                    format!("{c};\nunreachable!(\"a call of type Never returned\");")
                } else {
                    format!("{c};")
                }
            }
            StmtKind::Discard(e) => {
                // a discarded statement temporary fills its hoist and is not moved out; the statement drops it (7.9)
                if matches!(e.kind, ExprKind::Temp { .. }) {
                    format!("let _ = {};", self.expr(e, Want::Any))
                } else if let ExprKind::Place(p, u) = &e.kind {
                    // `discard place` reads the place (7.2): the binding still owns the value and drops it at block
                    // exit. Emitting the owned name would move it, so a later block-exit drop is a second move
                    // (E0382) and the value would die at this statement, before a later use of the block (D-181).
                    // `discard move place` does consume it now, as a temporary of this statement (7.9).
                    if p.proj.is_empty() && self.forms[p.local as usize] == Form::Owned && !trivial(&e.ty, self.prog) {
                        let name = self.names[p.local as usize].clone();
                        let manual = self.manual.contains(&p.local);
                        if *u == Use::Move {
                            let lty = self.f.locals[p.local as usize].ty.clone();
                            let mut trace = String::new();
                            // an optional whose value has a cleanup traces its drop when it holds one, as the
                            // interpreter and the VM do (D-2812)
                            let mut present = None;
                            if let Some(n) = crate::cleanup_name(self.prog, &lty) {
                                trace = format!("rt::trace::event(\"drop {n}\"); ");
                            } else if let Type::Optional(inner) = strip(&lty) {
                                present = crate::cleanup_name(self.prog, inner);
                            }
                            let drop = Self::drop_call(&lty);
                            if manual {
                                if let Some(n) = &present {
                                    trace = format!("if __held.is_some() {{ rt::trace::event(\"drop {n}\"); }} ");
                                }
                                return format!("{}if let Some(__held) = {name}.take() {{ {trace}{drop}(__held); }}", self.note_held(p.local, false));
                            }
                            if let Some(n) = &present {
                                trace = format!("if {name}.is_some() {{ rt::trace::event(\"drop {n}\"); }} ");
                            }
                            self.moved.insert(p.local);
                            return format!("{{ {trace}{drop}({name}); }}");
                        }
                        if matches!(u, Use::Read | Use::Alias) {
                            if manual {
                                return format!("let _ = {name}.as_ref();");
                            }
                            return format!("let _ = &{name};");
                        }
                    }
                    format!("let _ = {};", self.expr(e, Want::Any))
                } else if let ExprKind::Call { callee, .. } = &e.kind {
                    // a future made by an async call the program wrote, discarded before it is polled: it never
                    // starts, so it writes its `not_started` lifecycle record, as on the interpreter and the VM (12.3)
                    let code = format!("let _ = {};", self.expr(e, Want::Any));
                    match self.future_name(callee, &e.ty) {
                        Some(fname) => format!("{code} rt::records::not_started({fname:?});"),
                        None => code,
                    }
                } else {
                    format!("let _ = {};", self.expr(e, Want::Any))
                }
            }
            StmtKind::Drop(p) => {
                // A manual local is `Option`: `.take()` drops it only when a value is present, and the trace
                // sits in that arm so an empty slot announces nothing (7.9, D-181). A place already in `moved`
                // was destroyed by that move, so it is not dropped again. One trace per destroyed value.
                let ty = self.place_ty(p);
                let trace = self.cleanup_trace(&ty).map(|n| format!("rt::trace::event(\"drop {n}\"); ")).unwrap_or_default();
                let drop = Self::drop_call(&ty);
                if p.proj.is_empty() && self.manual.contains(&p.local) {
                    let name = self.names[p.local as usize].clone();
                    format!("{}if let Some(__held) = {name}.take() {{ {trace}{drop}(__held); }}", self.note_held(p.local, false))
                } else if self.moved.contains(&p.local) {
                    String::new()
                } else {
                    let code = self.place_expr(p, Use::Move, &ty, Want::Value, line);
                    format!("{{ {trace}{drop}({code}); }}")
                }
            }
            StmtKind::If { cond, then, els } => {
                let c = self.expr(cond, Want::Value);
                let a = self.block(then);
                match els {
                    Some(b) => {
                        let b = self.block(b);
                        format!("if {c} {a} else {b}")
                    }
                    None => format!("if {c} {a}"),
                }
            }
            StmtKind::Loop { label, body } => {
                let rl = self.loop_label(label);
                let l = format!("{rl}: ");
                self.loops.push((label.clone(), self.defers.len(), rl));
                self.step_block = true;
                let b = self.block(body);
                self.loops.pop();
                format!("{l}loop {b}")
            }
            StmtKind::For { label, binding, source, body } => {
                let rl = self.loop_label(label);
                let l = format!("{rl}: ");
                let var = binding.map_or("_".to_string(), |b| self.names[b as usize].clone());
                // a loop that owns its items, whose items may own a cleanup: its iterator is named, so that an exit
                // from the body that leaves the loop (`return`, `fail`, a `break` or `continue` of an outer loop)
                // destroys the current item and then the items not yet visited, in order, before the enclosing
                // blocks' locals, as the interpreter and the VM do; Rust would drop them after (7.9; D-948)
                let mut owning_iter = false;
                let src = match source {
                    ForSource::Range { lo, hi, inclusive } => {
                        if let Some(b) = binding {
                            self.forms[*b as usize] = Form::Owned;
                        }
                        // each bound in parentheses: a bound with an operand in flight is a block, and `0..{ … }` in a
                        // `for` header reads the block as the loop's body (D-944)
                        format!("({}){}({})", self.expr(lo, Want::Value), if *inclusive { "..=" } else { ".." }, self.expr(hi, Want::Value))
                    }
                    ForSource::Items(e) => {
                        let kind = name_of(&e.ty).unwrap_or("");
                        // an `OrderedMap` iterates as a `Map` does, in its own (key) order (6.7; X-1174)
                        let kind = if kind == "OrderedMap" { "Map" } else { kind };
                        // a field or element of a statement temporary (`for i in make().items`) stays in the slot the
                        // statement drops at its end: the loop walks it through a borrow, as it walks a place (7.9;
                        // D-938)
                        let of_temp = projects_temp(e);
                        // a cursor is what `iterate()` of a class that implements `Iterable` gave the loop (5.3, D-545):
                        // it lends its items, so the loop owns none of them
                        let moving = kind != "ListCursor" && !of_temp && !stored_read(e);
                        if let Some(b) = binding {
                            let et = self.local_ty(*b).clone();
                            self.forms[*b as usize] = if moving || trivial(&et, self.prog) { Form::Owned } else { Form::Ref };
                        }
                        // a statement temporary moves into the iterator (`Want::Value`). The statement does not
                        // drop it again (`rust_moved_temps`)
                        let src = self.expr(e, if moving || matches!(e.kind, ExprKind::Temp { .. }) { Want::Value } else { Want::Any });
                        let src = if of_temp { format!("({src})") } else { src };
                        let triv = binding.map_or(true, |b| trivial(&self.local_ty(b).clone(), self.prog));
                        if moving && kind != "ListCursor" {
                            let item = match binding {
                                Some(b) => Some(self.local_ty(*b).clone()),
                                None if kind == "Map" => match args_of(&e.ty).as_slice() {
                                    [k, v] => Some(Type::Tuple(vec![k.clone(), v.clone()])),
                                    _ => None,
                                },
                                None => args_of(&e.ty).first().cloned(),
                            };
                            owning_iter = item.map_or(false, |t| self.explicit_drop_ty(&t));
                        }
                        match (kind, moving) {
                            ("ListCursor", _) if triv => format!("{src}.copied()"),
                            ("ListCursor", _) => src,
                            ("Map" | "FixedMap", true) => format!("{src}.into_entries()"),
                            ("Set", true) => format!("{src}.into_items()"),
                            ("Map" | "FixedMap", false) | ("Set", false) if triv => format!("{src}.iter().cloned()"),
                            (_, true) => src,
                            (_, false) if triv => format!("{src}.iter().copied()"),
                            _ => format!("{src}.iter()"),
                        }
                    }
                };
                let iter = format!("__forit{}", self.next_id());
                let item = if owning_iter && binding.is_none() { format!("__foritem{}", self.next_id()) } else { var.clone() };
                let at = self.open.len().wrapping_sub(1);
                if owning_iter {
                    // newest first at an exit: the current item, then the iterator with the items it still holds
                    self.open[at].live.push(Live::Flight(iter.clone(), format!("drop({iter});")));
                    self.open[at].live.push(Live::Item(item.clone(), *binding));
                }
                self.loops.push((label.clone(), self.defers.len(), rl));
                self.step_block = true;
                let b = self.block(body);
                self.loops.pop();
                if owning_iter {
                    self.open[at].live.retain(|x| !matches!(x, Live::Flight(n, _) | Live::Item(n, _) if *n == iter || *n == item));
                }
                // a binding moved on one path is `Option` (D-181). The iterator yields `T`, so the body wraps it
                // before any `.take()`. The wrapper encloses the body's drops.
                let b = if let Some(id) = binding {
                    if self.manual.contains(id) && self.forms[*id as usize] == Form::Owned {
                        format!("{{\nlet mut {var} = Some({var});\n{b}\n}}")
                    } else {
                        b
                    }
                } else {
                    b
                };
                if owning_iter {
                    // the item lives until the end of its iteration, as a `for` binding does
                    return format!("{{ let mut {iter} = ::std::iter::IntoIterator::into_iter({src});\n{l}while let Some({item}) = {iter}.next() {b} }}");
                }
                format!("{l}for {var} in {src} {b}")
            }
            StmtKind::Break(l) | StmtKind::Continue(l) => {
                let word = if matches!(s.kind, StmtKind::Break(_)) { "break" } else { "continue" };
                let target = match l {
                    Some(name) => self.loops.iter().rev().find(|(x, _, _)| x.as_deref() == Some(name.as_str())).map(|(_, d, r)| (*d, r.clone())),
                    None => self.loops.last().map(|(_, d, r)| (*d, r.clone())),
                };
                let drops = self.pull_drops();
                let pre = target.as_ref().map(|(d, _)| self.exit_code(*d, false)).unwrap_or_default();
                let jump = match &target {
                    Some((_, r)) => format!("{word} {r};"),
                    None => format!("{word};"),
                };
                if pre.is_empty() && drops.is_empty() {
                    jump
                } else {
                    format!("{{ {drops} {pre} {jump} }}")
                }
            }
            StmtKind::Return(v) => self.ret(v.as_ref()),
            StmtKind::Give(e) => {
                // a literal given into a borrowed text value is the static text itself (D-390), as a literal
                // recovered into one is; an owned text (`StringView` with no origin, or `static`) keeps the
                // owned `String::from`. A `present` into an optional borrowed text (`Option<&str>`, D-353) is
                // wrapped as the option the signature says, its value read as a `str`
                let give_opt_text = self.give_ty.last().map_or(false, |t| opt_loan_text(t, self.prog));
                let borrowed_text = give_opt_text || self.give_ty.last().map_or(false, |t| matches!(t, Type::Loan { inner, origin, .. } if is_string(inner, self.prog) && !origin.is_empty() && origin != "static"));
                let mut v = match &e.kind {
                    ExprKind::Const(Const::Str(s)) if borrowed_text => format!("{s:?}"),
                    ExprKind::Present(a) if give_opt_text => match &a.kind {
                        ExprKind::Const(Const::Str(s)) => format!("Some({s:?})"),
                        _ => format!("Some(AsRef::<str>::as_ref({}))", self.expr(a, Want::Str)),
                    },
                    _ => self.expr(e, Want::Value),
                };
                if let Some(t) = self.give_ty.last() {
                    if matches!(strip(t), Type::Optional(_)) && !matches!(strip(&e.ty), Type::Optional(_)) && !matches!(e.kind, ExprKind::Const(Const::Null)) && fortis_types::types::known(&e.ty) && name_of(&e.ty) != Some("Never") {
                        v = format!("Some({v})");
                    }
                }
                if self.held_give_depth.last() == Some(&self.give.len()) {
                    v = self.held_wrap(e, v);
                }
                let drops = self.pull_drops();
                let pre = self.give_depth.last().copied().map(|d| self.exit_code(d, false)).unwrap_or_default();
                match self.give.last() {
                    Some(l) if pre.is_empty() && drops.is_empty() => format!("break {l} {v};"),
                    Some(l) => format!("{{ let __gv = {v}; {drops} {pre} break {l} __gv; }}"),
                    None => self.err(line, "`give` outside a value block"),
                }
            }
            StmtKind::Recover(e) => {
                // a literal recovered into a borrowed text value is the static text itself
                let borrowed_text = self.recover_ty.last().map_or(false, |t| matches!(t, Type::Loan { inner, .. } if is_string(inner, self.prog)) || name_of(t) == Some("StringView"));
                let v = if self.recover_held.last() == Some(&true) {
                    let ty = self.recover_ty.last().unwrap().clone();
                    self.holder_value(e, loan_inner(&ty))
                } else {
                    match &e.kind {
                        ExprKind::Const(Const::Str(s)) if borrowed_text => format!("{s:?}"),
                        _ => { let ty = self.recover_ty.last().cloned().unwrap_or_else(|| e.ty.clone()); self.expr_as(e, &ty) },
                    }
                };
                let drops = self.pull_drops();
                let pre = self.recover_depth.last().copied().map(|d| self.exit_code(d, false)).unwrap_or_default();
                match self.recover.last() {
                    Some(l) if pre.is_empty() && drops.is_empty() => format!("break {l} {v};"),
                    Some(l) => format!("{{ let __rv = {v}; {drops} {pre} break {l} __rv; }}"),
                    None => self.err(line, "`recover` outside a catch"),
                }
            }
            StmtKind::Fail(e) if fortis_types::types::known(&e.ty) && name_of(&e.ty) != Some("Failure") && !self.prog.type_def(name_of(&e.ty).unwrap_or("")).map_or(false, |d| matches!(d.kind, TypeKind::Error { .. })) => {
                let v = self.expr(e, Want::Any);
                format!("{{ let _ = {v}; rt::dynamic(\"fail of a non-failure value\") }}")
            }
            StmtKind::Fail(e) => {
                let v = self.expr(e, Want::Value);
                let drops = self.pull_drops();
                let ab = self.abandon_live();
                format!("{{ let __f = {v}; {drops} {ab} {}; }}", self.fail_ret("__f.into()"))
            }
            StmtKind::Block(b) => self.block(b),
            StmtKind::Match { scrutinee, arms } => format!("{};", self.match_(scrutinee, arms, false)),
            StmtKind::Capture { field, value } => {
                let v = self.expr(value, Want::Any);
                format!("__frame.capture({field:?}, rt::Show::show(&{v}));")
            }
            StmtKind::Record { schema, fields } => {
                // written straight to the record stream in key order: an integer, a Boolean or text without a heap
                // allocation (11.4, C.3); any other value by its display
                let mut fs: Vec<(String, String)> = fields
                    .iter()
                    .map(|(n, v)| {
                        let base = name_of(&v.ty).unwrap_or("");
                        let val = if matches!(base, "Int" | "Bool") {
                            format!("&({}) as &dyn rt::records::Value", self.expr(v, Want::Value))
                        } else if is_string(&v.ty, self.prog) {
                            format!("&({}) as &dyn rt::records::Value", self.expr(v, Want::Str))
                        } else {
                            format!("&rt::records::Shown(&{}) as &dyn rt::records::Value", self.expr(v, Want::Any))
                        };
                        (n.clone(), val)
                    })
                    .collect();
                // the statement's own order, which the record's text keeps (X-1227), when it is not the key order
                let order: Vec<String> = fs.iter().map(|(n, _)| n.clone()).collect();
                fs.sort_by(|a, b| a.0.cmp(&b.0));
                let sorted = fs.iter().map(|(n, _)| n).eq(&order);
                let items: Vec<String> = fs.iter().map(|(n, v)| format!("({n:?}, {v})")).collect();
                // a counted schema's labels, in declaration order (R12, X-908)
                let counted = match fortis_mir::metrics::counted_labels(self.prog, schema) {
                    Some(labels) => format!("Some(&[{}])", labels.iter().map(|l| format!("{l:?}")).collect::<Vec<_>>().join(", ")),
                    None => "None".to_string(),
                };
                let (call, order) = if sorted { ("event_with", String::new()) } else { ("event_in", format!("&{order:?}, ")) };
                // the record and the counter name the schema as declared (LR 13; D-2370)
                let declared = fortis_mir::metrics::declared(schema);
                format!("rt::records::{call}({declared:?}, {}, {order}&[{}], {counted});", crate::schema_version(self.prog, schema), items.join(", "))
            }
            StmtKind::Report { value, bind } => {
                let v = self.expr(value, Want::Value);
                let mut s = format!("let __reported = {v}; rt::records::report(&__reported, \"report\");");
                if let Some(b) = bind {
                    s.push_str(&format!(" let {} = rt::Report {{ code: __reported.code() }};", self.names[*b as usize]));
                }
                s
            }
            // `defer` and `scope` lower with the asynchronous rows (DEL-39)
            StmtKind::Defer(_) => self.err(line, "a `defer` outside its block's statement list"),
            StmtKind::Scope { local, body } => {
                if !self.is_async {
                    return self.err(line, "`scope` outside an async function");
                }
                let name = self.names[*local as usize].clone();
                self.forms[*local as usize] = Form::Owned;
                self.pending_scope = Some(name);
                self.block(body)
            }
            StmtKind::Expect { cond, column, snapshot: Some(name), .. } => {
                // the value's text (a String) against the runner's snapshot file (14, X-861)
                let value = self.expr(cond, Want::Value);
                let fail = self.expect_failed("__m");
                let module = &self.f.module;
                format!("if let Some(__m) = rt::snapshot::check({module:?}, {name:?}, rt::show::s(&{value}), {}, {column}) {{ {fail} }}", self.prog.source_line(self.f.lexical_module(), cond.line))
            }
            StmtKind::Expect { cond, column, failure: Some(code), failure_identity, .. } => {
                let value = self.expr(cond, Want::Value);
                let expected = if code.is_empty() { "failure".to_string() } else { format!("failure {code}") };
                let ev = format!("format!(\"expect:{}.{column}:actual={{}} expected={expected}\", __actual)", self.prog.source_line(self.f.lexical_module(), cond.line));
                let fail = self.expect_failed(&ev);
                format!("{{ let __actual = match {value} {{ Ok(_) => Some(String::from(\"success\")), Err(__failure) => if ({code:?}.is_empty() && {failure_identity:?}.is_empty()) || __failure.matches({code:?}, {failure_identity:?}) {{ None }} else {{ Some(format!(\"failure {{}}\", __failure.code)) }} }}; if let Some(__actual) = __actual {{ {fail} }} }}")
            }
            StmtKind::Expect { cond, evidence: Some((_, sym, _)), column, .. } if matches!(cond.kind, ExprKind::Binary(..)) => {
                // a comparison's operands are evaluated once and compared through references; the evidence shows
                // those values (14; X-121)
                let (op, a, b) = match &cond.kind {
                    ExprKind::Binary(op, a, b) => (*op, &**a, &**b),
                    _ => unreachable!(),
                };
                let bind = |g: &mut Self, x: &Expr, name: &str| -> (String, String) {
                    if trivial(&x.ty, g.prog) {
                        (format!("let {name} = &({});", g.expr(x, Want::Value)), name.to_string())
                    } else {
                        (format!("let {name} = &({});", g.expr(x, Want::Ref)), format!("(*{name})"))
                    }
                };
                let a_null = matches!(a.kind, ExprKind::Const(Const::Null));
                let b_null = matches!(b.kind, ExprKind::Const(Const::Null));
                let (la, ra) = if a_null { (String::new(), String::new()) } else { bind(self, a, "__ea") };
                let (lb, rb) = if b_null { (String::new(), String::new()) } else { bind(self, b, "__eb") };
                let (ao, bo) = (matches!(strip(&a.ty), Type::Optional(_)), matches!(strip(&b.ty), Type::Optional(_)));
                let cmp = if a_null || b_null {
                    let o = if a_null { &rb } else { &ra };
                    if op == BinOp::Eq { format!("{o}.is_none()") } else { format!("{o}.is_some()") }
                } else if ao != bo {
                    let (o, p) = if ao { (&ra, &rb) } else { (&rb, &ra) };
                    let pe = if ao { b } else { a };
                    if is_string(&pe.ty, self.prog) {
                        format!("({o}.as_ref().map(|v| rt::show::s(v)) {} Some(rt::show::s({p})))", op.symbol())
                    } else {
                        format!("({o}.as_ref() {} Some({p}))", op.symbol())
                    }
                } else if is_string(&a.ty, self.prog) || is_string(&b.ty, self.prog) {
                    format!("(rt::show::s({ra}) {} rt::show::s({rb}))", op.symbol())
                } else {
                    format!("(*{ra} {} *{rb})", op.symbol())
                };
                let show = |r: &str, null: bool| if null { "\"null\".to_string()".to_string() } else { format!("rt::Show::show({r})") };
                let ev = format!("format!(\"actual={{}} expected={sym} {{}}\", {}, {})", show(&ra, a_null), show(&rb, b_null));
                let ev = format!("format!(\"expect:{}.{column}:{{}}\", {ev})", self.prog.source_line(self.f.lexical_module(), cond.line));
                let fail = self.expect_failed(&ev);
                format!("{{\n    {la}\n    {lb}\n    if !{cmp} {{\n        {fail}\n    }}\n}}")
            }
            StmtKind::Expect { cond, evidence, column, .. } => {
                let c = self.expr(cond, Want::Value);
                let ev = match evidence {
                    Some((a, op, b)) => {
                        let x = self.expr(a, Want::Any);
                        let y = self.expr(b, Want::Any);
                        format!("format!(\"actual={{}} expected={op} {{}}\", rt::Show::show(&{x}), rt::Show::show(&{y}))")
                    }
                    None => "String::from(\"actual=false expected=true\")".into(),
                };
                // the evidence re-evaluates the operands on failure only, as the interpreter does (14); inside a closure
                // the failure unwinds to the test runner (test builds unwind), as the interpreter's exception does
                let ev = format!("format!(\"expect:{}.{column}:{{}}\", {ev})", self.prog.source_line(self.f.lexical_module(), cond.line));
                // the evidence is built before the case ends, as in the other arms, since it re-evaluates the operands
                let fail = self.expect_failed(&ev);
                format!("if !({c}) {{\n    {fail}\n}}")
            }
        }
    }

    fn match_(&mut self, scrutinee: &Expr, arms: &[Arm], value: bool) -> String {
        self.match_typed(scrutinee, arms, value, &fortis_types::types::unknown(""))
    }

    fn match_typed(&mut self, scrutinee: &Expr, arms: &[Arm], value: bool, ty: &Type) -> String {
        let want_opt = matches!(strip(ty), Type::Optional(_));
        // a statement temporary is an `Option`. An arm that binds by value takes the value out (the statement's
        // `take` then finds `None`). A pattern that only discriminates (`One { h: _, .. }`) does not move in
        // Rust, so the value stays in the slot and the statement drops it (7.9).
        // `match copy s` or `match move s` over text with literal arms compares a `str` of the scrutinee, and an arm
        // that binds the whole text owns it: the binding takes the owned value, held beside the match (D-2571)
        let mut owned_text: Option<(String, String)> = None;
        let (s, by_ref) = if let ExprKind::Temp { .. } = &scrutinee.kind {
            // an arm that binds by value moves the temporary out (`Want::Value`). A pattern that only
            // discriminates borrows the slot, and the statement drops it (7.9).
            if arms_bind_owned(arms) {
                (self.expr(scrutinee, Want::Value), false)
            } else {
                (self.expr(scrutinee, Want::RefMut), true)
            }
        } else {
            let place_move = matches!(scrutinee.kind, ExprKind::Place(_, Use::Move));
            // `match copy p` matches an independent duplicate of `p`, which the match owns as it owns a fresh value
            // (7.5, 9.8; D-2571, D-2811): its bindings take their values out of the copy
            let copied = matches!(scrutinee.kind, ExprKind::Place(_, Use::Copy));
            let moving = place_move || copied || !stored_read(scrutinee);
            // `match move place` whose arms neither bind nor open the value is not a Rust move: a whole-value
            // `_` leaves the local in place, and the block drops and traces it (D-300). A pattern that opens
            // the value moves it, so a field matched by `_` drops with the arm (D-315). An arm that binds
            // moves the scrutinee, and a wildcard arm drops it there.
            let keep = place_move && !arms_bind_owned(arms) && !arms.iter().any(|a| pattern_opens(&a.pattern));
            let triv = trivial(&scrutinee.ty, self.prog);
            let strings = arms.iter().any(|a| matches!(a.pattern, Pattern::Literal(Const::Str(_))));
            let take = !keep && (moving || triv);
            let binds_text = arms.iter().any(|a| matches!(a.pattern, Pattern::Bind(l) if is_string(self.local_ty(l), self.prog)));
            let s = if strings && take && binds_text {
                let tmp = format!("__mtext{}", self.next_id());
                owned_text = Some((tmp.clone(), format!("let {tmp} = {};", self.expr(scrutinee, Want::Value))));
                format!("rt::show::s(&{tmp})")
            } else if strings {
                format!("rt::show::s(&{})", self.expr(scrutinee, Want::Any))
            } else if take {
                self.expr(scrutinee, Want::Value)
            } else {
                self.expr(scrutinee, Want::Ref)
            };
            let by_ref = !take || strings;
            // `null` matched (`match null`, `if let present(x) = null`) is `Never?`, which Rust cannot infer from a bare
            // `None` (D-2817): Never is `()` natively
            let s = if matches!(scrutinee.kind, ExprKind::Const(Const::Null)) && !strings { "None::<()>".to_string() } else { s };
            (s, by_ref)
        };
        let mut out = Vec::new();
        // a match on an optional loan of a type parameter (`match items.get(i) { present(x) => … }`, `Option<&T>`) binds
        // `x` as the `&T` itself, so a comparison or a call reads it as the reference it is, not as `&&T` (X-577)
        let loan_of_param = !by_ref && matches!(&scrutinee.ty, Type::Optional(i) if matches!(&**i, Type::Loan { inner, .. } if matches!(&**inner, Type::TypeParam(_))));
        for a in arms {
            for l in &a.locals {
                let lt = self.local_ty(*l).clone();
                self.forms[*l as usize] = if by_ref && !trivial(&lt, self.prog) {
                    Form::Ref
                } else if by_ref || (loan_of_param && matches!(strip(&lt), Type::TypeParam(_))) {
                    Form::Ref
                } else {
                    Form::Owned
                };
            }
            self.arm_prelude.clear();
            self.arm_guards.clear();
            self.boxed_locals.clear();
            self.last_box = None;
            self.guard_prelude.clear();
            self.pat_guards.clear();
            self.guard_as_ref.clear();
            self.in_guard = false;
            self.pat_ref = by_ref;
            self.arm_discards.clear();
            self.discard_ord.clear();
            let mut p = self.pattern(&a.pattern, &scrutinee.ty);
            let mut discs = std::mem::take(&mut self.arm_discards);
            discs.sort_by(|a, b| a.0.cmp(&b.0));
            let disc_stmts: Vec<String> = discs.into_iter().map(|(_, s)| s).collect();
            for l in &a.locals {
                if self.manual.contains(l) && self.forms[*l as usize] == Form::Owned {
                    let n = self.names[*l as usize].clone();
                    // after the box prelude's `let name = *name`, so the wrapper holds `T` and the guard, which
                    // ran on the raw binding, is already done
                    self.arm_prelude.push(format!("let mut {n} = Some({n});"));
                }
            }
            let mut boxed_guards = std::mem::take(&mut self.arm_guards);
            let boxed_locals = std::mem::take(&mut self.boxed_locals);
            let last_box = self.last_box.take();
            if matches!(a.pattern, Pattern::Is { .. }) && name_of(&scrutinee.ty) == Some("Outcome") {
                // `is E(...)` over an outcome matches its failure
                let (bind, guard) = p.split_once(" if ").map(|(b, g)| (b.to_string(), g.to_string())).unwrap_or((p.clone(), String::new()));
                p = format!("Err({bind}) if {guard}");
            }
            let prelude = std::mem::take(&mut self.arm_prelude).join(" ");
            // a boxed enum binding is borrowed for the guard by the same dereference the arm's body uses (D-55)
            let gp = std::mem::take(&mut self.guard_prelude).join(" ");
            // a guard runs before the prelude: one that reads a boxed class's bindings runs inside the outermost box's
            // test, where they are bound by reference (D-3). A boxed enum payload, and any binding a guard
            // fragment introduced, is read as `&T` for that guard and restored before the arm body (D-55).
            let pgs = std::mem::take(&mut self.pat_guards);
            let noted = std::mem::take(&mut self.guard_as_ref);
            let reads_boxed = a.guard.as_ref().map_or(false, |g| {
                let mut used = Vec::new();
                crate::locals_read(g, &mut used);
                used.iter().any(|l| boxed_locals.contains(l))
            });
            // does not capture `self`: the guard expression borrows it on the next line
            fn mark_ref(forms: &mut [Form], ids: &[LocalId]) -> Vec<(LocalId, Form)> {
                let mut saved = Vec::new();
                for l in ids {
                    if !saved.iter().any(|(id, _)| id == l) {
                        saved.push((*l, forms[*l as usize]));
                        forms[*l as usize] = Form::Ref;
                    }
                }
                saved
            }
            let g = match (&a.guard, reads_boxed, &last_box) {
                (Some(g), true, Some((b, inner, nested, pushed))) if p == *b => {
                    let mut ids = boxed_locals.clone();
                    ids.extend(noted.iter().copied());
                    let saved = mark_ref(&mut self.forms, &ids);
                    let ug = self.expr(g, Want::Value);
                    for (l, f) in saved {
                        self.forms[l as usize] = f;
                    }
                    let ug = if gp.is_empty() { ug } else { format!("{{ {gp} ({ug}) }}") };
                    // `if let` rather than `match`: a record pattern is irrefutable, and its wildcard arm would be
                    // unreachable. An irrefutable `if let` is allowed in the generated crate.
                    let ug = nest_pat_guards(&ug, &pgs);
                    if *pushed {
                        boxed_guards.pop();
                    }
                    let mut conds: Vec<String> = nested.iter().map(|c| format!("({c})")).collect();
                    conds.push(format!("({ug})"));
                    boxed_guards.push(format!("matches!(&*{b}.0, {inner} if {})", conds.join(" && ")));
                    String::new()
                }
                (Some(g), true, _) => {
                    self.err(g.line, "an arm guard that reads a binding of a class pattern nested inside another pattern");
                    String::new()
                }
                (Some(g), false, _) => {
                    let saved = mark_ref(&mut self.forms, &noted);
                    let ug = self.expr(g, Want::Value);
                    for (l, f) in saved {
                        self.forms[l as usize] = f;
                    }
                    let ug = if gp.is_empty() { ug } else { format!("{{ {gp} ({ug}) }}") };
                    let cond = nest_pat_guards(&ug, &pgs);
                    format!(" if ({cond})")
                }
                (None, _, _) => {
                    if pgs.is_empty() {
                        String::new()
                    } else {
                        let cond = nest_pat_guards("true", &pgs);
                        format!(" if ({cond})")
                    }
                }
            };
            let g = if boxed_guards.is_empty() {
                if !g.is_empty() && p.contains(" if ") { g.replacen(" if ", " && ", 1) } else { g }
            } else {
                // the pattern's own condition (an `is` pattern), then the boxed contents', then the arm's guard
                let mut conds: Vec<String> = Vec::new();
                if let Some((pp, pg)) = p.clone().split_once(" if ") {
                    p = pp.to_string();
                    conds.push(format!("({pg})"));
                }
                conds.extend(boxed_guards.iter().map(|c| format!("({c})")));
                if let Some(ug) = g.strip_prefix(" if ") {
                    conds.push(format!("({ug})"));
                }
                format!(" if {}", conds.join(" && "))
            };
            // a by-value arm owns its bindings. They are a quiet frame: `return`, `break` and `fail` trace the
            // ones still live, and the fall-through does too. A binding the arm gives back is moved while the
            // body is lowered, and `exit_code` skips it. The frame is not a block, so it does not emit
            // `loans-end` (7.9, 9.8). A function value, and a value that only owns a cleanup through a field,
            // is dropped here too, before an outer `defer` (D-181).
            let mut arm_clean = Vec::new();
            if !by_ref {
                let mut binds = Vec::new();
                collect_binds(&a.pattern, &mut binds);
                for l in binds {
                    let ty = self.local_ty(l);
                    // a lent payload of a type parameter is a plain reference (B5): only a payload that owns a cleanup
                    // may be an owned fallback here
                    let conditional = Self::loan_payload_type(ty).map_or(false, |inner| matches!(strip(inner), Type::Fn { .. }) || crate::owns_cleanup(self.prog, inner, &mut Vec::new()));
                    if self.forms[l as usize] == Form::Owned && (self.explicit_drop_ty(ty) || conditional) {
                        arm_clean.push(l);
                    }
                }
            }
            // `_` fields are recorded on the same quiet frame and run after the named bindings (7.9, 9.8).
            // The frame is pushed before the body, so a `return` inside the arm destroys them first.
            let arm_depth = if by_ref || (arm_clean.is_empty() && disc_stmts.is_empty()) {
                None
            } else {
                let depth = self.defers.len();
                self.abandonable.push(vec![]);
                self.cleanups.push(arm_clean);
                self.discards.push(disc_stmts);
                self.defers.push(vec![]);
                self.scopes.push(None);
                self.quiet.push(true);
                Some(depth)
            };
            // an arm binding the whole text over its `str` takes the owned text once its guard has read the `str`
            let owned_bind = match (&owned_text, &a.pattern) {
                (Some((tmp, _)), Pattern::Bind(l)) if is_string(self.local_ty(*l), self.prog) => {
                    self.forms[*l as usize] = Form::Owned;
                    Some(format!("let mut {} = {tmp};", self.names[*l as usize]))
                }
                _ => None,
            };
            let body = match &a.body {
                ArmBody::Expr(e) => {
                    if value {
                        // a literal arm of a value match into a borrowed text is the static text itself
                        // (D-390), as a given one is; a `present` into an optional borrowed text is wrapped
                        // as the option the signature says, its value read as a `str`
                        let opt_text = opt_loan_text(ty, self.prog);
                        let borrowed_text = opt_text || matches!(ty, Type::Loan { inner, origin, .. } if is_string(inner, self.prog) && !origin.is_empty() && origin != "static");
                        let v = match &e.kind {
                            ExprKind::Const(Const::Str(s)) if borrowed_text => format!("{s:?}"),
                            ExprKind::Present(a) if opt_text => match &a.kind {
                                ExprKind::Const(Const::Str(s)) => format!("Some({s:?})"),
                                _ => format!("Some(AsRef::<str>::as_ref({}))", self.expr(a, Want::Str)),
                            },
                            _ => self.expr(e, Want::Value),
                        };
                        if want_opt && !matches!(strip(&e.ty), Type::Optional(_)) && !matches!(e.kind, ExprKind::Const(Const::Null)) && fortis_types::types::known(&e.ty) && name_of(&e.ty) != Some("Never") {
                            format!("Some({v})")
                        } else {
                            v
                        }
                    } else {
                        format!("{{ {}; }}", self.expr(e, Want::Any))
                    }
                }
                ArmBody::Block(b) => {
                    if value {
                        self.value_block_from(b, ty, arm_depth.unwrap_or(self.defers.len()))
                    } else {
                        self.block(b)
                    }
                }
            };
            // the fall-through drop is inside the prelude. A manual binding's `let mut name = Some(name)`
            // has to be in scope for that `.take()`, not only for the arm body (D-181). `exit_code` is generated
            // after the body, so a binding the arm moved is already in `moved` and is not dropped here.
            // A value arm keeps that result: the drops run after it is bound, and the prelude's `Option` wrap
            // stays outside this block so the `_` take can see it.
            let body = if let Some(depth) = arm_depth {
                let terminates = match &a.body {
                    ArmBody::Block(b) => b.terminates(),
                    ArmBody::Expr(e) => matches!(e.kind, ExprKind::Fail(_)) || matches!(&e.ty, Type::Named(n) if n.name == "Never"),
                };
                let tail = if terminates { String::new() } else { self.exit_code(depth, false) };
                self.quiet.pop();
                self.scopes.pop();
                self.defers.pop();
                self.discards.pop();
                self.cleanups.pop();
                self.abandonable.pop();
                if tail.is_empty() {
                    body
                } else if value {
                    format!("{{ let __ret = {{ {body} }}; {tail} __ret }}")
                } else {
                    format!("{{ {body} {tail} }}")
                }
            } else {
                body
            };
            let body = if prelude.is_empty() { body } else { format!("{{ {prelude} {body} }}") };
            let body = match owned_bind {
                Some(bind) => format!("{{ #[allow(unused_mut)] {bind} {body} }}"),
                None => body,
            };
            out.push(format!("{p}{g} => {body},"));
        }
        // a match the checker proved exhaustive by its arms may still need a catch-all for Rust
        if !arms.iter().any(|a| matches!(a.pattern, Pattern::Wildcard | Pattern::Otherwise(_) | Pattern::Bind(_))) {
            out.push("#[allow(unreachable_patterns)]\n_ => unreachable!(\"match proved exhaustive\"),".into());
        }
        let m = format!("match {s} {{\n{}\n}}", indent(&out.join("\n"), 1));
        match owned_text {
            Some((_, hold)) => format!("{{ {hold} {m} }}"),
            None => m,
        }
    }

    fn owns(&self, t: &Type) -> bool {
        crate::owns_cleanup(self.prog, t, &mut Vec::new())
    }

    /// `field` as it is inside `owner`: a generic class's field is declared as the parameter, and the value's
    /// type carries the argument (`Box[N]`'s `item: T` is `N`).
    fn instantiate(&self, owner: &Type, field: &Type) -> Type {
        let params = name_of(owner).and_then(|n| self.prog.type_def(n)).map(|d| d.type_params.clone()).unwrap_or_default();
        if params.is_empty() {
            return field.clone();
        }
        let map: Vec<(String, Type)> = params.into_iter().zip(args_of(owner)).collect();
        crate::subst_type(field, &map)
    }

    fn class_fields_inst(&self, ty_name: &str, owner: &Type) -> Vec<(String, Type)> {
        match self.prog.type_def(ty_name).map(|d| &d.kind) {
            Some(TypeKind::Class { fields }) => fields.iter().map(|f| (f.name.clone(), self.instantiate(owner, &f.ty))).collect(),
            _ => vec![],
        }
    }

    fn variant_fields_inst(&self, enum_ty: &str, variant: &str, owner: &Type) -> Vec<(String, Type)> {
        match self.prog.type_def(enum_ty).map(|d| &d.kind) {
            Some(TypeKind::Enum { variants }) => variants.iter().find(|v| v.name == variant).map(|v| v.fields.iter().map(|(n, ft)| (n.clone(), self.instantiate(owner, ft))).collect()).unwrap_or_default(),
            _ => vec![],
        }
    }

    fn discard_temp(&mut self, drops: &mut Vec<String>) -> String {
        let n = format!("__discard{}", self.next_id());
        drops.push(format!("std::mem::drop({n});"));
        n
    }

    fn with_parts(path: &str, parts: &[String]) -> String {
        if parts.is_empty() { format!("{path} {{ .. }}") } else { format!("{path} {{ {}, .. }}", parts.join(", ")) }
    }

    /// A `let` pattern. A discarded subtree that owns a cleanup is bound and dropped at this statement: Rust
    /// drops a wildcard of a partial pattern only at the end of the scope (7.9, D-305). A match pattern drops
    /// its `_` fields with the arm instead (`bind_wildcard`).
    fn let_pat(&mut self, p: &Pattern, t: &Type, drops: &mut Vec<String>) -> String {
        if pure_discard(p) && self.owns(t) {
            return self.discard_temp(drops);
        }
        match p {
            Pattern::Tuple(ps) => {
                let items = match strip(t) {
                    Type::Tuple(ts) => ts.clone(),
                    _ => vec![],
                };
                if items.len() != ps.len() {
                    return self.pattern(p, t);
                }
                let parts: Vec<String> = ps.iter().zip(items.iter()).map(|(sp, ft)| self.let_pat(sp, ft, drops)).collect();
                format!("({})", parts.join(", "))
            }
            Pattern::Class { ty, fields } => {
                if crate::recursive_class(self.prog, ty) {
                    return self.pattern(p, t);
                }
                let cfs = self.class_fields_inst(ty, t);
                if cfs.is_empty() || fields.iter().any(|(n, _)| !cfs.iter().any(|(x, _)| x == n)) {
                    return self.pattern(p, t);
                }
                let mut parts = Vec::new();
                for (n, ft) in &cfs {
                    if let Some((_, sp)) = fields.iter().find(|(x, _)| x == n) {
                        parts.push(format!("{}: {}", ident(n), self.let_pat(sp, ft, drops)));
                    } else if self.owns(ft) {
                        let d = self.discard_temp(drops);
                        parts.push(format!("{}: {d}", ident(n)));
                    }
                }
                Self::with_parts(&class_path(ty, self.prog), &parts)
            }
            Pattern::Variant { ty, variant, fields } => {
                let vt = self.variant_fields_inst(ty, variant, t);
                let boxed = fields.iter().any(|(n, _)| vt.iter().find(|(x, _)| x == n).map_or(false, |(_, ft)| crate::boxes_field(self.prog, ty, ft)));
                if fields.is_empty() || vt.is_empty() || boxed || fields.iter().any(|(n, _)| !vt.iter().any(|(x, _)| x == n)) {
                    return self.pattern(p, t);
                }
                let mut parts = Vec::new();
                for (n, ft) in &vt {
                    if let Some((_, sp)) = fields.iter().find(|(x, _)| x == n) {
                        parts.push(format!("{}: {}", ident(n), self.let_pat(sp, ft, drops)));
                    } else if self.owns(ft) {
                        let d = self.discard_temp(drops);
                        parts.push(format!("{}: {d}", ident(n)));
                    }
                }
                Self::with_parts(&format!("{}::{}", ident(ty), ident(variant)), &parts)
            }
            Pattern::Record(fs) => {
                let shape = match strip(t) {
                    Type::Record(rf) => rf.clone(),
                    _ => vec![],
                };
                if shape.is_empty() || fs.iter().any(|(n, _)| !shape.iter().any(|(x, _)| x == n)) {
                    return self.pattern(p, t);
                }
                let mut parts = Vec::new();
                for (n, ft) in &shape {
                    if let Some((_, sp)) = fs.iter().find(|(x, _)| x == n) {
                        parts.push(format!("{}: {}", ident(n), self.let_pat(sp, ft, drops)));
                    } else if self.owns(ft) {
                        let d = self.discard_temp(drops);
                        parts.push(format!("{}: {d}", ident(n)));
                    }
                }
                Self::with_parts(&record_name(&shape), &parts)
            }
            Pattern::Present(i) => {
                let inner = match strip(t) {
                    Type::Optional(x) => (**x).clone(),
                    other => other.clone(),
                };
                format!("Some({})", self.let_pat(i, &inner, drops))
            }
            Pattern::Success(i) => {
                let inner = args_of(t).first().cloned().unwrap_or_else(|| t.clone());
                format!("Ok({})", self.let_pat(i, &inner, drops))
            }
            Pattern::Failure(i) => format!("Err({})", self.let_pat(i, &fortis_types::types::named("Failure"), drops)),
            _ => self.pattern(p, t),
        }
    }

    /// The declared type of a variant's field (the expression's own type when it is not found).
    fn variant_field(&self, ty: &str, variant: &str, field: &str, fallback: &Type) -> Type {
        match self.prog.type_def(ty).map(|d| &d.kind) {
            Some(TypeKind::Enum { variants }) => variants.iter().find(|v| &v.name == variant).and_then(|v| v.fields.iter().find(|(x, _)| x == field)).map(|(_, ft)| ft.clone()),
            _ => None,
        }
        .unwrap_or_else(|| fallback.clone())
    }

    /// A consuming `_` of a non-trivial value. The name is wrapped in `Option` by the arm prelude and taken
    /// when the arm exits, so the arm scope's own drop sees `None` and does not destroy it twice. A reference
    /// pattern, a guard fragment and a trivial value stay `_` (7.9, 9.8; D-150).
    fn bind_wildcard(&mut self, ft: &Type) -> String {
        if self.pat_ref || self.in_guard || trivial(ft, self.prog) {
            return "_".into();
        }
        let name = format!("__disc{}", self.next_id());
        self.arm_prelude.push(format!("let mut {name} = Some({name});"));
        self.arm_discards.push((self.discard_ord.clone(), format!("if let Some(__held) = {name}.take() {{ drop(__held); }}")));
        name
    }

    /// Push `idx` (the field's place in its type's declaration) for the pattern of that field. The saved path
    /// is restored by the caller. Sorting the paths lexicographically drops a nested `_` before a later sibling.
    fn set_discard_ord(&mut self, idx: u32) -> Vec<u32> {
        let saved = self.discard_ord.clone();
        self.discard_ord.push(idx);
        saved
    }

    /// The trait a `dynamic I` scrutinee is a trait object of, owned or lent.
    fn dyn_trait_of(&self, t: &Type) -> Option<String> {
        match strip(t) {
            Type::Dynamic(n) => Some(dyn_name(n, self.prog)),
            Type::Loan { inner, .. } => match &**inner {
                Type::Dynamic(n) => Some(dyn_name(n, self.prog)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `is Class` over a `dynamic I` (DQ1, X-894): the arm binds the trait object and tests the value behind it with
    /// `Any`; `as p` reads it back as the class (lent in a match by reference, owned in a moving one), and field
    /// patterns, which the checkers allow only in a moving match, take its fields.
    fn dynamic_is(&mut self, ty: &str, bind: Option<LocalId>, fields: &[(String, Pattern)], tr: &str) -> String {
        let path = rust_ty(&fortis_types::types::named(ty), self.prog);
        let cls = if path.contains('<') || !path.contains("::") { ident(ty) } else { path };
        let n = format!("__dyn{}", self.next_id());
        if let Some(b) = bind {
            let name = self.names[b as usize].clone();
            if self.forms[b as usize] == Form::Owned {
                self.arm_prelude.push(format!("let {name} = *{n}.{tr}__into_any().downcast::<{cls}>().unwrap();"));
            } else {
                self.arm_prelude.push(format!("let {name} = {n}.{tr}__any().downcast_ref::<{cls}>().unwrap();"));
            }
        } else if !fields.is_empty() {
            let value = format!("{n}_value");
            self.arm_prelude.push(format!("let {value} = *{n}.{tr}__into_any().downcast::<{cls}>().unwrap();"));
            for (field, sp) in fields {
                if let Pattern::Bind(l) = sp {
                    self.forms[*l as usize] = Form::Owned;
                    self.arm_prelude.push(format!("let {} = {value}.{};", self.names[*l as usize], ident(field)));
                }
            }
        }
        format!("{n} if {n}.{tr}__any().is::<{cls}>()")
    }

    pub fn pattern(&mut self, p: &Pattern, t: &Type) -> String {
        match p {
            Pattern::Wildcard => self.bind_wildcard(t),
            Pattern::Bind(l) => {
                // a binding inside a guard fragment matches `&T` (match ergonomics). The guard reads it as a
                // reference; an owned arm binding is extracted separately for the body.
                if self.in_guard && !trivial(&self.local_ty(*l).clone(), self.prog) {
                    self.guard_as_ref.push(*l);
                }
                self.names[*l as usize].clone()
            },
            Pattern::Literal(c) => match c {
                Const::Int(n) => n.to_string(),
                Const::Str(s) => format!("{s:?}"),
                Const::Bool(b) => b.to_string(),
                other => self.konst(other, t, Want::Value),
            },
            // a range pattern's closed interval (9.8, X-517); the build clipped its open ends to the base's range
            Pattern::Range { lo, hi } => format!("{}..={}", lo.unwrap_or(i128::MIN), hi.unwrap_or(i128::MAX)),
            Pattern::Null => "None".into(),
            Pattern::Present(i) => {
                let inner = match strip(t) {
                    Type::Optional(x) => (**x).clone(),
                    other => other.clone(),
                };
                let saved = self.set_discard_ord(0);
                let s = format!("Some({})", self.pattern(i, &inner));
                self.discard_ord = saved;
                s
            }
            Pattern::Success(i) => {
                let inner = args_of(t).first().cloned().unwrap_or_else(|| t.clone());
                let saved = self.set_discard_ord(0);
                let s = format!("Ok({})", self.pattern(i, &inner));
                self.discard_ord = saved;
                s
            }
            Pattern::Failure(i) => {
                let saved = self.set_discard_ord(0);
                let s = format!("Err({})", self.pattern(i, &fortis_types::types::named("Failure")));
                self.discard_ord = saved;
                s
            }
            Pattern::Variant { ty, variant, fields } => {
                if fields.is_empty() {
                    let payload = match self.prog.type_def(ty).map(|d| &d.kind) {
                        Some(TypeKind::Enum { variants }) => variants.iter().find(|v| &v.name == variant).map_or(false, |v| !v.fields.is_empty()),
                        _ => false,
                    };
                    return if payload { format!("{}::{} {{ .. }}", ident(ty), ident(variant)) } else { format!("{}::{}", ident(ty), ident(variant)) };
                }
                let vt: Vec<(String, Type)> = match self.prog.type_def(ty).map(|d| &d.kind) {
                    Some(TypeKind::Enum { variants }) => variants.iter().find(|v| &v.name == variant).map(|v| v.fields.clone()).unwrap_or_default(),
                    _ => vec![],
                };
                let mut fs = Vec::new();
                for (n, sp) in fields {
                    let (idx, ft) = vt
                        .iter()
                        .enumerate()
                        .find(|(_, (x, _))| x == n)
                        .map(|(i, (_, ft))| (i as u32, ft.clone()))
                        .unwrap_or_else(|| (0, t.clone()));
                    let saved = self.set_discard_ord(idx);
                    fs.push(self.variant_field_pat(ty, n, sp, &ft));
                    self.discard_ord = saved;
                }
                format!("{}::{} {{ {}, .. }}", ident(ty), ident(variant), fs.join(", "))
            }
            Pattern::Class { ty, fields } if crate::recursive_class(self.prog, ty) => {
                // a class that contains itself is a boxed newtype (`Node(Box<Node_>)`), and Rust cannot match through
                // a box: the pattern binds the value, the arm's prelude moves the box's contents out and destructures
                // them, and refutable contents become a guard that tests them by reference first (D-3)
                self.labels += 1;
                let b = format!("__box{}", self.labels);
                let class_fields: Vec<(String, Type)> = match self.prog.type_def(ty).map(|d| &d.kind) {
                    Some(TypeKind::Class { fields }) => fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect(),
                    _ => vec![],
                };
                let (at, guards_at) = (self.arm_prelude.len(), self.arm_guards.len());
                let mut fs = Vec::new();
                for (n, sp) in fields {
                    let (idx, ft) = class_fields
                        .iter()
                        .enumerate()
                        .find(|(_, (x, _))| x == n)
                        .map(|(i, (_, ft))| (i as u32, ft.clone()))
                        .unwrap_or_else(|| (0, t.clone()));
                    let saved = self.set_discard_ord(idx);
                    fs.push(format!("{}: {}", ident(n), self.pattern(sp, &ft)));
                    self.discard_ord = saved;
                }
                let inner = format!("{}_ {{ {}, .. }}", ident(ty), fs.join(", "));
                // the guards of nested boxes test bindings of this pattern: they go inside its test
                let nested: Vec<String> = self.arm_guards.drain(guards_at..).collect();
                let pushed = fields.iter().any(|(_, sp)| refutable(sp)) || !nested.is_empty();
                if pushed {
                    let cond = if nested.is_empty() { String::new() } else { format!(" if {}", nested.join(" && ")) };
                    self.arm_guards.push(format!("matches!(&*{b}.0, {inner}{cond})"));
                }
                let nested_kept = nested;
                // every binding of the contents is made by the prelude
                for (_, sp) in fields {
                    collect_binds(sp, &mut self.boxed_locals);
                }
                self.last_box = Some((b.clone(), inner.clone(), nested_kept, pushed));
                self.arm_prelude.insert(at, format!("let {inner} = *{b}.0 else {{ unreachable!(\"the arm tested it\") }};"));
                b
            }
            Pattern::Class { ty, fields } => {
                let class_fields = self.class_fields_inst(ty, t);
                let mut fs = Vec::new();
                for (n, sp) in fields {
                    // the field's own type, so a trivial field stays `_` and a nested pattern sees that type
                    let (idx, ft) = class_fields
                        .iter()
                        .enumerate()
                        .find(|(_, (x, _))| x == n)
                        .map(|(i, (_, ft))| (i as u32, ft.clone()))
                        .unwrap_or_else(|| (0, t.clone()));
                    let saved = self.set_discard_ord(idx);
                    fs.push(format!("{}: {}", ident(n), self.pattern(sp, &ft)));
                    self.discard_ord = saved;
                }
                // a runtime type (`Capabilities`) is named by its runtime path
                let path = rust_ty(&fortis_types::types::named(ty), self.prog);
                let path = if path.contains('<') || !path.contains("::") { ident(ty) } else { path };
                format!("{path} {{ {}, .. }}", fs.join(", "))
            }
            Pattern::Is { ty, bind, fields } if self.dyn_trait_of(t).is_some() => {
                let tr = self.dyn_trait_of(t).unwrap();
                self.dynamic_is(ty, *bind, fields, &tr)
            }
            Pattern::Is { ty, bind, fields } => {
                let code = match self.prog.type_def(ty).map(|d| &d.kind) {
                    Some(TypeKind::Error { code, .. }) => code.clone(),
                    _ => ty.clone(),
                };
                let n = bind.map_or("__f".to_string(), |b| self.names[b as usize].clone());
                // payload fields bound by name: primitives typed, others by their display form
                for (field, sp) in fields {
                    if let Pattern::Bind(l) = sp {
                        let lt = self.local_ty(*l).clone();
                        self.forms[*l as usize] = Form::Owned;
                        // a payload-free enum carries its variant beside its display text (`Dyn::Tag`): matching the
                        // display would panic when `display` is not the variant's name (D-55)
                        let enum_variants = match name_of(&lt) {
                            Some(en) => match self.prog.type_def(en).map(|d| &d.kind) {
                                Some(TypeKind::Enum { variants }) if variants.iter().all(|v| v.fields.is_empty()) => {
                                    Some((en.to_string(), variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>()))
                                }
                                _ => None,
                            },
                            None => None,
                        };
                        let acc = match name_of(&lt) {
                            Some("Int" | "Int64") => format!("{n}.int({field:?})"),
                            Some("String" | "StringView") => format!("{n}.text({field:?})"),
                            Some("Bool") => format!("{n}.boolean({field:?})"),
                            Some("Decimal") => format!("{n}.decimal({field:?})"),
                            _ => match enum_variants {
                                Some((en, vs)) => {
                                    let arms: Vec<String> = vs.iter().map(|v| format!("{v:?} => {}::{}", ident(&en), ident(v))).collect();
                                    format!("match {n}.tag({field:?}).as_str() {{ {}, _ => unreachable!(\"a payload field the checker typed\") }}", arms.join(", "))
                                }
                                None => format!("{n}.field({field:?})"),
                            },
                        };
                        self.arm_prelude.push(format!("let {} = {acc};", self.names[*l as usize]));
                    }
                }
                { let identity = self.prog.failure_identity(ty); format!("{n} if {n}.matches({code:?}, {identity:?})") }
            }
            Pattern::Tuple(ps) => {
                let items = match strip(t) {
                    Type::Tuple(ts) => ts.clone(),
                    _ => vec![],
                };
                let mut parts = Vec::new();
                for (i, sp) in ps.iter().enumerate() {
                    let ft = items.get(i).cloned().unwrap_or_else(|| t.clone());
                    let saved = self.set_discard_ord(i as u32);
                    parts.push(self.pattern(sp, &ft));
                    self.discard_ord = saved;
                }
                format!("({})", parts.join(", "))
            }
            Pattern::Record(fs) => {
                let shape = match strip(t) {
                    Type::Record(rf) => rf.clone(),
                    _ => vec![],
                };
                let mut parts = Vec::new();
                for (n, sp) in fs {
                    let (idx, ft) = shape
                        .iter()
                        .enumerate()
                        .find(|(_, (x, _))| x == n)
                        .map(|(i, (_, ft))| (i as u32, ft.clone()))
                        .unwrap_or_else(|| (0, t.clone()));
                    let saved = self.set_discard_ord(idx);
                    parts.push(format!("{}: {}", ident(n), self.pattern(sp, &ft)));
                    self.discard_ord = saved;
                }
                format!("{} {{ {}, .. }}", record_name(&shape), parts.join(", "))
            }
            Pattern::Otherwise(b) => match b {
                Some(b) => self.names[*b as usize].clone(),
                None => self.bind_wildcard(t),
            },
        }
    }

    /// A closure that owns a cleanup through a `move`, `copy` or bare capture. Implicit and loan captures do not.
    fn note_closure_cleanup(&mut self, local: LocalId, init: &Expr) {
        if self.forms[local as usize] != Form::Owned {
            return;
        }
        let ExprKind::Closure { func, captures } = &init.kind else { return };
        let Some(lam) = self.prog.function(func) else { return };
        let Some(cdef) = &lam.closure else { return };
        let owns = cdef.captures.iter().zip(captures.iter()).any(|(cd, v)| {
            matches!(cd.mode, CaptureMode::Value | CaptureMode::Copy | CaptureMode::Move) && crate::owns_cleanup(self.prog, &v.ty, &mut Vec::new())
        });
        if !owns {
            return;
        }
        let ls = self.cleanups.last_mut().unwrap();
        if !ls.contains(&local) {
            ls.push(local);
        }
    }

    /// An owned local that owns a cleanup, or any owned function value, is destroyed with its block, not at
    /// Rust's scope end (7.9, D-181). A function value's captures are destroyed with it, including a closure
    /// that was moved or returned into the local: its type is `Fn`, which does not itself own a cleanup.
    fn note_cleanup_local(&mut self, local: LocalId) {
        if self.forms[local as usize] != Form::Owned {
            return;
        }
        let t = self.local_ty(local).clone();
        if self.explicit_drop_ty(&t) || self.mutex_guard(&t) {
            let ls = self.cleanups.last_mut().unwrap();
            if !ls.contains(&local) {
                ls.push(local);
            }
        }
    }

    /// A built-in `MutexGuard`. It holds the mutex's state, so Rust's own scope end, after the explicit drops, would
    /// keep the protected value alive past its mutex's turn: the guard is dropped explicitly in its own turn, which
    /// releases the lock before the mutex, and so its value, is destroyed (7.9, 12.7; D-1683).
    fn mutex_guard(&self, t: &Type) -> bool {
        name_of(strip(t)) == Some("MutexGuard") && !crate::types::user_type("MutexGuard", self.prog)
    }

    /// A value whose block-end drop must be explicit: it owns a `cleanup`, or it is a function value whose
    /// captures might (7.9).
    fn explicit_drop_ty(&self, t: &Type) -> bool {
        matches!(strip(t), Type::Fn { .. }) || crate::may_own_cleanup(self.prog, t)
    }

    /// One field of a variant pattern. A field that lowers as `Box<T>` is not matched by looking inside the box
    /// (that needs the unstable `box` pattern). A name binds the box and the arm reborrows or moves it; any other
    /// pattern selects through `box.as_ref()` in a guard fragment, and the arm body extracts the bindings.
    fn variant_field_pat(&mut self, enum_ty: &str, field: &str, sp: &Pattern, ft: &Type) -> String {
        if !crate::boxes_field(self.prog, enum_ty, ft) {
            return format!("{}: {}", ident(field), self.pattern(sp, ft));
        }
        let bind = match sp {
            Pattern::Bind(l) | Pattern::Otherwise(Some(l)) => Some(*l),
            _ => None,
        };
        if let Some(l) = bind {
            let nm = self.names[l as usize].clone();
            if self.in_guard {
                self.guard_as_ref.push(l);
                self.guard_prelude.push(format!("let {nm} = {nm}.as_ref();"));
            } else if self.forms[l as usize] == Form::Owned && !self.pat_ref {
                self.guard_as_ref.push(l);
                self.guard_prelude.push(format!("let {nm} = {nm}.as_ref();"));
                self.arm_prelude.push(format!("let {nm} = *{nm};"));
            } else {
                let d = format!("let {nm} = {nm}.as_ref();");
                self.guard_prelude.push(d.clone());
                self.arm_prelude.push(d);
                self.guard_as_ref.push(l);
            }
            return format!("{}: {nm}", ident(field));
        }
        if matches!(sp, Pattern::Wildcard | Pattern::Otherwise(None)) {
            // the box is the field. Dropping it drops what it holds; `_` would leave that until the outer
            // value drops (7.9, 9.8).
            return format!("{}: {}", ident(field), self.bind_wildcard(ft));
        }
        let tmp = format!("__bx{}", self.next_id());
        let idx = self.pat_guards.len();
        self.pat_guards.push((format!("{tmp}.as_ref()"), String::new()));
        let saved = self.in_guard;
        self.in_guard = true;
        let inner = self.pattern(sp, ft);
        self.in_guard = saved;
        self.pat_guards[idx].1 = inner;
        if !saved {
            let src = if self.pat_ref { format!("{tmp}.as_ref()") } else { format!("*{tmp}") };
            self.extract(sp, ft, &src, self.pat_ref);
        }
        format!("{}: {tmp}", ident(field))
    }

    /// Bindings a nested pattern needs in the arm body, taken out of an expression the guard already proved
    /// matches. `by_ref` means `expr` is `&T` (a ref match, or `box.as_ref()`); otherwise it is an owned `T`.
    fn extract(&mut self, p: &Pattern, t: &Type, expr: &str, by_ref: bool) {
        if !pattern_binds(p) {
            return;
        }
        if !self.contains_box(p, t) {
            match p {
                Pattern::Bind(l) | Pattern::Otherwise(Some(l)) => {
                    let nm = self.names[*l as usize].clone();
                    self.arm_prelude.push(format!("let {nm} = {expr};"));
                }
                Pattern::Wildcard | Pattern::Otherwise(None) => {}
                _ => {
                    let plain = self.plain_pat(p, t);
                    self.emit_let_pat(&plain, expr, self.pat_refutable(p));
                }
            }
            return;
        }
        match p {
            Pattern::Variant { ty, variant, fields } => {
                let mut parts = Vec::new();
                let mut nested: Vec<(String, Pattern, Type, bool)> = Vec::new();
                for (n, sp) in fields {
                    let ft = self.variant_field(ty, variant, n, t);
                    let boxed = crate::boxes_field(self.prog, ty, &ft);
                    if boxed || self.contains_box(sp, &ft) {
                        let tmp = format!("__ex{}", self.next_id());
                        parts.push(format!("{}: {tmp}", ident(n)));
                        nested.push((tmp, sp.clone(), ft, boxed));
                    } else if pattern_binds(sp) {
                        parts.push(format!("{}: {}", ident(n), self.plain_pat(sp, &ft)));
                    } else {
                        parts.push(format!("{}: _", ident(n)));
                    }
                }
                let pat = if parts.is_empty() {
                    format!("{}::{}", ident(ty), ident(variant))
                } else {
                    format!("{}::{} {{ {}, .. }}", ident(ty), ident(variant), parts.join(", "))
                };
                let refutable = self.enum_refutable(ty);
                self.emit_let_pat(&pat, expr, refutable);
                for (tmp, sp, ft, boxed) in nested {
                    let src = if boxed {
                        if by_ref { format!("{tmp}.as_ref()") } else { format!("*{tmp}") }
                    } else {
                        tmp
                    };
                    self.extract(&sp, &ft, &src, by_ref);
                }
            }
            Pattern::Present(inner) => {
                let inner_ty = match strip(t) {
                    Type::Optional(x) => (**x).clone(),
                    _ => t.clone(),
                };
                self.extract_wrapped("Some", inner, &inner_ty, expr, by_ref);
            }
            Pattern::Success(inner) => {
                let inner_ty = args_of(t).first().cloned().unwrap_or_else(|| t.clone());
                self.extract_wrapped("Ok", inner, &inner_ty, expr, by_ref);
            }
            Pattern::Failure(inner) => {
                self.extract_wrapped("Err", inner, &fortis_types::types::named("Failure"), expr, by_ref);
            }
            Pattern::Tuple(ps) => {
                let items = match strip(t) {
                    Type::Tuple(ts) => ts.clone(),
                    _ => vec![],
                };
                let mut parts = Vec::new();
                let mut nested: Vec<(String, Pattern, Type)> = Vec::new();
                for (i, sp) in ps.iter().enumerate() {
                    let ft = items.get(i).cloned().unwrap_or_else(|| t.clone());
                    if self.contains_box(sp, &ft) {
                        let tmp = format!("__ex{}", self.next_id());
                        parts.push(tmp.clone());
                        nested.push((tmp, sp.clone(), ft));
                    } else if pattern_binds(sp) {
                        parts.push(self.plain_pat(sp, &ft));
                    } else {
                        parts.push("_".into());
                    }
                }
                let refutable = self.pat_refutable(p);
                self.emit_let_pat(&format!("({})", parts.join(", ")), expr, refutable);
                for (tmp, sp, ft) in nested {
                    self.extract(&sp, &ft, &tmp, by_ref);
                }
            }
            Pattern::Record(fs) => {
                let shape = match strip(t) {
                    Type::Record(rf) => rf.clone(),
                    _ => vec![],
                };
                let refutable = self.pat_refutable(p);
                let name = record_name(&shape);
                let fallback = t.clone();
                self.extract_named(&name, fs, &|n| shape.iter().find(|(x, _)| x == n).map(|x| x.1.clone()).unwrap_or_else(|| fallback.clone()), expr, by_ref, refutable);
            }
            Pattern::Class { ty, fields } => {
                let path = class_path(ty, self.prog);
                let refutable = self.pat_refutable(p);
                let prog = self.prog;
                let ty = ty.clone();
                self.extract_named(&path, fields, &|n| class_field_ty(prog, &ty, n), expr, by_ref, refutable);
            }
            _ => {}
        }
    }

    /// `let Some(tmp) = expr` (or `Ok` / `Err`) and continue into a pattern that still contains a box.
    fn extract_wrapped(&mut self, ctor: &str, inner: &Pattern, inner_ty: &Type, expr: &str, by_ref: bool) {
        if self.contains_box(inner, inner_ty) {
            let tmp = format!("__ex{}", self.next_id());
            self.emit_let_pat(&format!("{ctor}({tmp})"), expr, true);
            self.extract(inner, inner_ty, &tmp, by_ref);
        } else {
            let plain = format!("{ctor}({})", self.plain_pat(inner, inner_ty));
            self.emit_let_pat(&plain, expr, true);
        }
    }

    fn extract_named(&mut self, path: &str, fields: &[(String, Pattern)], field_ty: &dyn Fn(&str) -> Type, expr: &str, by_ref: bool, refutable: bool) {
        let mut parts = Vec::new();
        let mut nested: Vec<(String, Pattern, Type)> = Vec::new();
        for (n, sp) in fields {
            let ft = field_ty(n);
            if self.contains_box(sp, &ft) {
                let tmp = format!("__ex{}", self.next_id());
                parts.push(format!("{}: {tmp}", ident(n)));
                nested.push((tmp, sp.clone(), ft));
            } else if pattern_binds(sp) {
                parts.push(format!("{}: {}", ident(n), self.plain_pat(sp, &ft)));
            } else {
                parts.push(format!("{}: _", ident(n)));
            }
        }
        self.emit_let_pat(&format!("{path} {{ {}, .. }}", parts.join(", ")), expr, refutable);
        for (tmp, sp, ft) in nested {
            self.extract(&sp, &ft, &tmp, by_ref);
        }
    }

    fn emit_let_pat(&mut self, pat: &str, expr: &str, refutable: bool) {
        if refutable {
            self.arm_prelude.push(format!("let {pat} = {expr} else {{ unreachable!(\"a pattern the checker proved\") }};"));
        } else {
            self.arm_prelude.push(format!("let {pat} = {expr};"));
        }
    }

    fn enum_refutable(&self, ty: &str) -> bool {
        match self.prog.type_def(ty).map(|d| &d.kind) {
            Some(TypeKind::Enum { variants }) => variants.len() != 1,
            _ => true,
        }
    }

    /// A pattern Rust can reject (a specific variant, `Some`, `Ok`). A struct or tuple pattern is refutable when
    /// one of its fields is.
    fn pat_refutable(&self, p: &Pattern) -> bool {
        match p {
            Pattern::Variant { ty, .. } => self.enum_refutable(ty),
            Pattern::Present(_) | Pattern::Null | Pattern::Success(_) | Pattern::Failure(_) => true,
            Pattern::Tuple(ps) => ps.iter().any(|sp| self.pat_refutable(sp)),
            Pattern::Record(fs) | Pattern::Class { fields: fs, .. } => fs.iter().any(|(_, sp)| self.pat_refutable(sp)),
            _ => false,
        }
    }

    /// Whether the pattern matches through a boxed field of a recursive enum.
    fn contains_box(&self, p: &Pattern, t: &Type) -> bool {
        match p {
            Pattern::Variant { ty, variant, fields } => fields.iter().any(|(n, sp)| {
                let ft = self.variant_field(ty, variant, n, t);
                crate::boxes_field(self.prog, ty, &ft) || self.contains_box(sp, &ft)
            }),
            Pattern::Present(i) => {
                let inner = match strip(t) {
                    Type::Optional(x) => (**x).clone(),
                    _ => t.clone(),
                };
                self.contains_box(i, &inner)
            }
            Pattern::Success(i) => {
                let inner = args_of(t).first().cloned().unwrap_or_else(|| t.clone());
                self.contains_box(i, &inner)
            }
            Pattern::Failure(i) => self.contains_box(i, &fortis_types::types::named("Failure")),
            Pattern::Tuple(ps) => {
                let items = match strip(t) {
                    Type::Tuple(ts) => ts.clone(),
                    _ => vec![],
                };
                ps.iter().enumerate().any(|(i, sp)| self.contains_box(sp, items.get(i).unwrap_or(t)))
            }
            Pattern::Record(fs) => {
                let shape = match strip(t) {
                    Type::Record(rf) => rf.clone(),
                    _ => vec![],
                };
                fs.iter().any(|(n, sp)| {
                    let ft = shape.iter().find(|(x, _)| x == n).map(|x| x.1.clone()).unwrap_or_else(|| t.clone());
                    self.contains_box(sp, &ft)
                })
            }
            Pattern::Class { ty, fields } => fields.iter().any(|(n, sp)| self.contains_box(sp, &class_field_ty(self.prog, ty, n))),
            _ => false,
        }
    }

    /// A pattern string with no box peeling. The caller has already checked the pattern contains no boxed field.
    fn plain_pat(&self, p: &Pattern, t: &Type) -> String {
        match p {
            Pattern::Wildcard => "_".into(),
            Pattern::Bind(l) => self.names[*l as usize].clone(),
            Pattern::Otherwise(b) => b.map_or("_".to_string(), |b| self.names[b as usize].clone()),
            Pattern::Literal(c) => match c {
                Const::Int(n) => n.to_string(),
                Const::Str(s) => format!("{s:?}"),
                Const::Bool(b) => b.to_string(),
                _ => "_".into(),
            },
            // a range pattern's closed interval (9.8, X-517); the build clipped its open ends to the base's range
            Pattern::Range { lo, hi } => format!("{}..={}", lo.unwrap_or(i128::MIN), hi.unwrap_or(i128::MAX)),
            Pattern::Null => "None".into(),
            Pattern::Present(i) => {
                let inner = match strip(t) {
                    Type::Optional(x) => (**x).clone(),
                    _ => t.clone(),
                };
                format!("Some({})", self.plain_pat(i, &inner))
            }
            Pattern::Success(i) => {
                let inner = args_of(t).first().cloned().unwrap_or_else(|| t.clone());
                format!("Ok({})", self.plain_pat(i, &inner))
            }
            Pattern::Failure(i) => format!("Err({})", self.plain_pat(i, &fortis_types::types::named("Failure"))),
            Pattern::Variant { ty, variant, fields } => {
                if fields.is_empty() {
                    return format!("{}::{}", ident(ty), ident(variant));
                }
                let vt: Vec<(String, Type)> = match self.prog.type_def(ty).map(|d| &d.kind) {
                    Some(TypeKind::Enum { variants }) => variants.iter().find(|v| &v.name == variant).map(|v| v.fields.clone()).unwrap_or_default(),
                    _ => vec![],
                };
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(n, sp)| {
                        let ft = vt.iter().find(|(x, _)| x == n).map(|x| x.1.clone()).unwrap_or_else(|| t.clone());
                        format!("{}: {}", ident(n), self.plain_pat(sp, &ft))
                    })
                    .collect();
                format!("{}::{} {{ {}, .. }}", ident(ty), ident(variant), fs.join(", "))
            }
            Pattern::Class { ty, fields } => {
                let fs: Vec<String> = fields.iter().map(|(n, sp)| format!("{}: {}", ident(n), self.plain_pat(sp, &class_field_ty(self.prog, ty, n)))).collect();
                format!("{} {{ {}, .. }}", class_path(ty, self.prog), fs.join(", "))
            }
            Pattern::Tuple(ps) => {
                let items = match strip(t) {
                    Type::Tuple(ts) => ts.clone(),
                    _ => vec![],
                };
                let parts: Vec<String> = ps.iter().enumerate().map(|(i, sp)| self.plain_pat(sp, items.get(i).unwrap_or(t))).collect();
                format!("({})", parts.join(", "))
            }
            Pattern::Record(fs) => {
                let shape = match strip(t) {
                    Type::Record(rf) => rf.clone(),
                    _ => vec![],
                };
                let parts: Vec<String> = fs
                    .iter()
                    .map(|(n, sp)| {
                        let ft = shape.iter().find(|(x, _)| x == n).map(|x| x.1.clone()).unwrap_or_else(|| t.clone());
                        format!("{}: {}", ident(n), self.plain_pat(sp, &ft))
                    })
                    .collect();
                format!("{} {{ {}, .. }}", record_name(&shape), parts.join(", "))
            }
            Pattern::Is { .. } => "_".into(),
        }
    }
}

/// Reify the fields of an abstract structural result without allocation, copying or type erasure.
fn record_conversion(from: &Type, to: &Type, value: &str) -> Option<String> {
    match (strip(from), strip(to)) {
        (Type::Record(source), Type::Record(target)) if record_name(source) != record_name(target) => {
            let mut fields = Vec::new();
            for (name, have) in source {
                let (_, want) = target.iter().find(|(n, _)| n == name)?;
                let access = format!("{value}.{}", ident(name));
                fields.push(format!("{}: {}", ident(name), record_conversion(have, want, &access).unwrap_or(access)));
            }
            Some(format!("{} {{ {} }}", record_name(target), fields.join(", ")))
        }
        (Type::Optional(a), Type::Optional(b)) => record_conversion(a, b, "__field").map(|v| format!("{value}.map(|__field| {v})")),
        (Type::Named(a), Type::Named(b)) if a.name == "Outcome" && b.name == "Outcome" && a.package.is_empty() && b.package.is_empty() => {
            record_conversion(a.args.first()?, b.args.first()?, "__field").map(|v| format!("{value}.map(|__field| {v})"))
        }
        _ => None,
    }
}

/// Whether dropping a value of type `t` may use a loan it holds: a task handle, a future or a guard (their drop runs
/// code over what they borrow), or a type not known here. A plain loan, a view or a closure holds its loans without
/// using them when dropped, and an owned value holds none (X-137), so Rust lets those outlive the task set (D-10).
/// Widen only the uninhabited payload of an optional. Mapping preserves every
/// tag and evaluates the source once; the innermost closure cannot be called.
fn optional_bottom_conversion(source: &Type, target: &Type, value: &str, prog: &Program) -> Option<String> {
    match (strip(source), strip(target)) {
        (Type::Optional(a), Type::Optional(b)) => {
            optional_bottom_conversion(a, b, "__bottom", prog).map(|inner| format!("{value}.map(|__bottom: {}| {inner})", rust_ty(a, prog)))
        }
        // the `Never` expression still runs, and diverges (a `fail`, a `return`): only what would follow it is
        // unreachable. Dropping it would turn an expression-position `fail` into a panic (D-1761)
        (a, b) if name_of(a) == Some("Never") && !user_type("Never", prog) && name_of(b) != Some("Never") && !matches!(b, Type::Unknown(_)) => {
            Some(format!("{{ let _ = {value}; unreachable!(\"Never has no value\") }}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod optional_bottom_tests {
    use super::*;
    use fortis_types::types::{named, optional};

    #[test]
    fn widening_preserves_every_optional_layer() {
        fortis_testkit::forall(|r| r.between(1, 16) as usize, 64, Some(832), |&depth| {
            let wrap = |mut t| { for _ in 0..depth { t = optional(t); } t };
            let code = optional_bottom_conversion(&wrap(named("Never")), &wrap(named("Int")), "value", &Program::default()).unwrap();
            assert_eq!(code.matches(".map(").count(), depth);
            assert_eq!(code.matches("value.map").count(), 1);
        });
    }

    #[test]
    fn inferred_absence_compiles_and_keeps_its_presence_layers() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let prog = Program::default();
        let mut source = String::from("fn main() {\n");
        for depth in 1..=4 {
            let wrap = |mut t| { for _ in 0..depth { t = optional(t); } t };
            let target = wrap(named("Int"));
            for present in [false, true] {
                let mut absence = "None".to_string();
                if present { for _ in 1..depth { absence = format!("Some({absence})"); } }
                let value = format!("(if true {{ {absence} }} else {{ {absence} }})");
                let code = optional_bottom_conversion(&wrap(named("Never")), &target, &value, &prog).unwrap();
                source.push_str(&format!("let actual: {} = {code}; assert_eq!(actual, {absence});\n", rust_ty(&target, &prog)));
            }
        }
        source.push('}');
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("fortis-absence-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let bin = dir.join("absence");
        let mut child = Command::new("rustc").args(["--edition=2021", "--crate-name", "absence", "-"]).arg("-o").arg(&bin)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(source.as_bytes()).unwrap();
        let compiled = child.wait_with_output().unwrap();
        let ran = compiled.status.success().then(|| Command::new(&bin).output().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(compiled.status.success(), "{}\n{source}", String::from_utf8_lossy(&compiled.stderr));
        let ran = ran.unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    }

    #[test]
    fn a_never_value_still_runs_and_diverges() {
        // D-1761: an expression-position `fail` is `return Err(..)`; the conversion keeps it, so the function fails
        // instead of reaching `unreachable!`, at the top level and inside an optional
        use std::io::Write;
        use std::process::{Command, Stdio};
        let prog = Program::default();
        let int = optional_bottom_conversion(&named("Never"), &named("Int"), "return Err(7)", &prog).unwrap();
        assert!(int.contains("return Err(7)"), "{int}");
        let opt = optional_bottom_conversion(&named("Never"), &optional(named("Int")), "return Err(8)", &prog).unwrap();
        assert!(opt.contains("return Err(8)"), "{opt}");
        let source = format!(
            "#![allow(unreachable_code)]\nfn one() -> Result<i64, i64> {{ let v: i64 = {int}; Ok(v) }}\nfn two() -> Result<Option<i64>, i64> {{ let v: Option<i64> = {opt}; Ok(v) }}\nfn main() {{ assert_eq!(one(), Err(7)); assert_eq!(two(), Err(8)); }}\n"
        );
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("fortis-never-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let bin = dir.join("never");
        let mut child = Command::new("rustc").args(["--edition=2021", "--crate-name", "never", "-"]).arg("-o").arg(&bin)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(source.as_bytes()).unwrap();
        let compiled = child.wait_with_output().unwrap();
        let ran = compiled.status.success().then(|| Command::new(&bin).output().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(compiled.status.success(), "{}\n{source}", String::from_utf8_lossy(&compiled.stderr));
        let ran = ran.unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    }

    #[test]
    fn widening_does_not_convert_inhabited_payloads_or_containers() {
        for target in [named("Int"), named("String")] {
            assert!(optional_bottom_conversion(&optional(named("Bool")), &optional(target), "value", &Program::default()).is_none());
        }
        assert!(optional_bottom_conversion(&optional(named("Never")), &optional(named("Never")), "value", &Program::default()).is_none());
        assert!(optional_bottom_conversion(&named("List"), &named("Map"), "value", &Program::default()).is_none());
    }

    #[test]
    fn a_user_class_named_never_is_not_uninhabited() {
        let mut prog = Program::default();
        prog.types.push(TypeDef {
            name: "Never".into(), module: "main".into(),
            kind: TypeKind::Class { fields: vec![] },
            type_params: vec![], bounds: vec![], trivial: true, copyable: true, copyable_at_arguments: true,
            implements: vec![], derives: vec![], mixins: vec![], lifetimes: vec![],
            cleanup: None, methods: vec![], iface_args: vec![], requires: vec![], sigs: vec![],
        });
        assert!(optional_bottom_conversion(&optional(named("Never")), &optional(named("Int")), "value", &prog).is_none());
    }
}

fn may_hold_loan(t: &Type) -> bool {
    match strip(t) {
        Type::Unknown(_) | Type::TypeParam(_) | Type::Dynamic(_) => true,
        Type::Optional(i) => may_hold_loan(i),
        Type::Tuple(ts) => ts.iter().any(may_hold_loan),
        Type::Named(n) => matches!(n.name.as_str(), "Task" | "Future" | "Scope" | "MutexGuard") || n.args.iter().any(may_hold_loan),
        _ => false,
    }
}

/// A type whose Rust spelling is complete without inference: no loans, functions, unknowns or lifetimes.
fn annotatable(t: &Type, prog: &Program) -> bool {
    if name_of(t).and_then(|n| prog.type_def(n)).map_or(false, |d| !callable_slots(d, prog).is_empty()) { return false; }
    match t {
        Type::Loan { .. } | Type::Fn { .. } | Type::Unknown(_) | Type::Dynamic(_) => false,
        // a future's, a task's and a scope's Rust types are unnameable or carry lifetimes: inferred
        Type::Named(n) if matches!(n.name.as_str(), "Future" | "Task" | "Scope") => false,
        Type::Named(n) => {
            let declared = rust_ty(t, prog) != ident(&n.name) || prog.type_def(&n.name).map_or(false, |d| matches!(d.kind, TypeKind::Class { .. } | TypeKind::Enum { .. }));
            declared && n.name != "ListCursor" && prog.type_def(&n.name).map_or(true, |d| d.lifetimes.is_empty()) && n.args.iter().all(|a| annotatable(a, prog))
        }
        Type::Refined { .. } | Type::TypeParam(_) => true,
        Type::Optional(i) => annotatable(i, prog),
        Type::Tuple(ts) => ts.iter().all(|x| annotatable(x, prog)),
        Type::Record(fs) => fs.iter().all(|(_, x)| annotatable(x, prog)),
    }
}

/// A generic use whose arguments were dropped (`Chain` for `Chain[T]`) is annotated from the initialiser when
/// that still names them. `: Chain` is not a Rust type (D-55).
fn annotation_type(local: &Type, init: &Type, prog: &Program) -> Type {
    let generic = |t: &Type| name_of(t).and_then(|n| prog.type_def(n)).map_or(false, |d| !d.type_params.is_empty());
    if generic(local) && args_of(local).is_empty() && !args_of(init).is_empty() {
        init.clone()
    } else {
        local.clone()
    }
}

/// Whether `t` can be written as a Rust type. A generic definition with no arguments cannot (`Chain`).
fn spelled(prog: &Program, t: &Type) -> bool {
    match name_of(t).and_then(|n| prog.type_def(n)) {
        Some(d) if !d.type_params.is_empty() && args_of(t).is_empty() => false,
        _ => true,
    }
}

/// Whether a `??` fallback borrows all it gives: a place read or lent, or a lent `??` whose left side is a loan and
/// whose own fallback is wholly borrowed (D-345).
fn wholly_borrowed(b: &Expr, prog: &Program) -> bool {
    match &b.kind {
        _ if name_of(&b.ty) == Some("Never") => true,
        ExprKind::Const(Const::Str(_)) => true,
        ExprKind::Place(_, Use::Read | Use::Alias) => true,
        ExprKind::Coalesce(ba, bb) => lent_coalesce_ty(&b.ty, prog) && matches!(strip(&ba.ty), Type::Optional(i) if i.is_loan()) && wholly_borrowed(bb, prog),
        ExprKind::OrRecover(_, fallback) => b.ty.is_loan() && wholly_borrowed(fallback, prog),
        ExprKind::Catch { handler, .. } => b.ty.is_loan() && !recover_owns(handler, prog),
        ExprKind::Call { .. } | ExprKind::OrFail(_) => b.ty.is_loan(),
        _ => false,
    }
}

/// The inner type of a recovery's successful loan when a replacement may own a value
/// (D-446, R23): the statement temporary of it holds a `MaybeOwned` (a `Cow` for text), so a borrowed success and an
/// owned replacement sit in one slot, and the statement's drop destroys and announces a made replacement as the
/// interpreter does (7.9). A wholly borrowed replacement needs no value of the statement's own.
fn recovery_holder_inner(e: &Expr, prog: &Program) -> Option<Type> {
    let (value, owns) = match &e.kind {
        ExprKind::OrRecover(a, b) => (&**a, !wholly_borrowed(b, prog)),
        ExprKind::Catch { value, handler, .. } => (&**value, recover_owns(handler, prog)),
        _ => return None,
    };
    let Type::Named(n) = strip(&value.ty) else { return None };
    if n.name != "Outcome" || !owns { return None; }
    let Type::Loan { inner, mode, .. } = n.args.first()? else { return None };
    // a loan whose code is the value itself (a guard, a cursor): a moved replacement is that value too (D-1140)
    if mode == "editable" || trivial(inner, prog) || loan_is_value(n.args.first()?, prog) { return None; }
    Some((**inner).clone())
}

/// Inspect only this handler's recover statements, never those of a nested catch expression.
fn recover_owns(b: &Block, prog: &Program) -> bool {
    b.stmts.iter().any(|s| match &s.kind {
        StmtKind::Recover(e) => !wholly_borrowed(e, prog),
        StmtKind::Block(b) | StmtKind::Loop { body: b, .. } | StmtKind::For { body: b, .. } | StmtKind::Scope { body: b, .. } => recover_owns(b, prog),
        StmtKind::If { then, els, .. } => recover_owns(then, prog) || els.as_ref().is_some_and(|b| recover_owns(b, prog)),
        StmtKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if recover_owns(b, prog))),
        _ => false,
    })
}

/// Whether a `??` of this type is lent: its result borrows a non-trivial value (D-246).
fn lent_coalesce_ty(t: &Type, prog: &Program) -> bool {
    matches!(t, Type::Loan { inner, .. } if !trivial(inner, prog))
}

/// `opt ?? fallback` of an `Option` and its fallback's code: inline, as a `match`, when the fallback may leave the
/// function (an `or fail`'s `?`, a `fail`), which a closure cannot; otherwise `unwrap_or_else` evaluates it lazily
/// all the same (5.7).
fn or_else(opt: String, fallback: String, inline: bool) -> String {
    if inline {
        format!("(match {opt} {{ Some(__v) => __v, None => {fallback} }})")
    } else {
        format!("{opt}.unwrap_or_else(|| {fallback})")
    }
}

/// Whether evaluating `e` can leave the statement it is part of before its aggregate is built: `or fail` or a
/// `fail` expression, or a `return`, `break`, `continue` or `fail` statement in a block inside it (a `catch`
/// handler, a match arm, a branch, a value block). A loop inside the operand whose `break` stays inside it is
/// counted too: binding the operands then costs nothing but a `let` (7.9; D-919).
fn can_leave(e: &Expr) -> bool {
    fn block_leaves(b: &Block) -> bool {
        b.stmts.iter().any(|s| match &s.kind {
            StmtKind::Return(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Fail(_) => true,
            StmtKind::If { then, els, .. } => block_leaves(then) || els.as_ref().map_or(false, block_leaves),
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } | StmtKind::For { body, .. } => block_leaves(body),
            StmtKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if block_leaves(b))),
            _ => false,
        })
    }
    let mut found = false;
    crate::visit_expr(e, &mut |x| {
        found |= match &x.kind {
            ExprKind::OrFail(_) | ExprKind::Fail(_) => true,
            ExprKind::Catch { handler, .. } => block_leaves(handler),
            ExprKind::If { then, els, .. } => block_leaves(then) || block_leaves(els),
            ExprKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if block_leaves(b))),
            ExprKind::Block(b) => block_leaves(b),
            _ => false,
        };
    });
    found
}

/// Whether a value of type `t` may borrow what made it: a loan, a view, a future or a task, directly or inside an
/// optional or a tuple (D-1145).
fn lends_result(t: &Type) -> bool {
    match strip(t) {
        Type::Loan { .. } => true,
        Type::Optional(i) => lends_result(i),
        Type::Tuple(items) => items.iter().any(lends_result),
        Type::Named(n) => n.package.is_empty() && matches!(n.name.as_str(), "StringView" | "BytesView" | "ListView" | "Future" | "Task" | "Outcome") && (n.name != "Outcome" || n.args.first().is_some_and(lends_result)),
        _ => false,
    }
}

/// A field or tuple element, at any depth, of a statement temporary: its value stays in the temporary's slot.
fn projects_temp(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Field(a, _) | ExprKind::TupleField(a, _) => matches!(a.kind, ExprKind::Temp { .. }) || projects_temp(a),
        _ => false,
    }
}

/// Whether evaluating `e` may leave the enclosing function: an `or fail`, a `fail`, or a block of statements (a
/// `catch` handler, an `if` or `match` with blocks) that may `return`. A lambda's body is its own function.
fn leaves(e: &Expr) -> bool {
    let mut found = false;
    crate::visit_expr(e, &mut |x| {
        found |= matches!(x.kind, ExprKind::OrFail(_) | ExprKind::Fail(_) | ExprKind::Catch { .. } | ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_));
    });
    found
}

pub fn int_suffix(t: &Type) -> &'static str {
    match name_of(t) {
        Some("Int32") => "i32",
        Some("Int16") => "i16",
        Some("Int8") => "i8",
        Some("UInt") | Some("UInt64") => "u64",
        Some("UInt32") => "u32",
        Some("UInt16") => "u16",
        Some("UInt8") | Some("Byte") => "u8",
        Some("Float") => "f64",
        _ => "i64",
    }
}

/// What a `for` or a `match` reads without owning it: a place read without `move`, or an element or a field of one,
/// however deep (`grid[0]`, `rows[i].items`, `opts[0]`). The collection still holds it, so it is lent, never copied
/// and destroyed by the reader (7.5, 7.9; D-2546; the VM's `stored_read`, D-2547). A move or a fresh value (a call's
/// result, a statement temporary) is the reader's own.
pub fn stored_read(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Place(_, u) => !matches!(u, Use::Move),
        ExprKind::Index(a, _) | ExprKind::Field(a, _) | ExprKind::TupleField(a, _) => stored_read(a),
        _ => false,
    }
}

/// The interpreter's name for a function in failure origins: `main`, `parse`, `method`.
/// An element read (`xs[i]`) where a loan is wanted, of a type that is not trivial: it is lent from its place
/// (`rt::collections::element`), as a read parameter takes it, instead of copied and the copy borrowed. A trivial
/// element is copied out, as a read of one always is (X-1323; D-2098).
pub fn lent_element(e: &Expr, want: Want, prog: &Program) -> bool {
    matches!(e.kind, ExprKind::Index(..)) && matches!(want, Want::Ref | Want::Str) && !trivial(&e.ty, prog)
}

pub fn source_name(f: &Function) -> String {
    let l = &f.label;
    l.strip_prefix("function ").or_else(|| l.strip_prefix("method ").map(|m| m.rsplit('.').next().unwrap_or(m))).unwrap_or(l).split('#').next().unwrap_or("").to_string()
}

pub fn global_fn(module: &str, name: &str) -> String {
    format!("const_{}_{}", ident(&module.replace('.', "_")), ident(name))
}

/// The `let mut` bindings of a plain function (`fn`, neither `async` nor `dynamic`) that a later statement gives
/// another function, each with the function pointer type it is declared with (D-965). Each named function and each
/// lambda is a Rust type of its own, so such a binding would not build as the first function's type; a pointer holds
/// any of them that captures nothing, and calls, passes and returns as the function itself, without allocating. A
/// binding that is also given a lambda that captures is left out: a box would allocate where the checker proves
/// `noalloc` (11.3), so it stays a loud refusal natively (D-1101).
pub(crate) fn reassigned_fns(prog: &Program, f: &Function) -> HashMap<LocalId, String> {
    let Some(body) = &f.body else { return HashMap::new() };
    // a function that does not fail, given to a `try fn` binding, is wrapped in a closure that holds it: not a pointer
    let widened = |l: LocalId, e: &Expr| {
        let fails = |t: &Type| matches!(strip(t), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "try"));
        f.locals.get(l as usize).is_some_and(|d| fails(&d.ty)) && !fails(&e.ty)
    };
    let pointer = |l: LocalId, e: &Expr| !widened(l, e) && match &e.kind {
        ExprKind::FuncRef(_) => true,
        ExprKind::Closure { func, captures } => {
            captures.is_empty() && prog.function(func).and_then(|c| c.closure.as_ref()).map_or(false, |c| c.captures.is_empty())
        }
        _ => false,
    };
    // for each local: whether every function it is given (its initialiser too) could be a pointer, and whether a
    // statement assigns it at all
    let mut given: HashMap<LocalId, (bool, bool)> = HashMap::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| match &s.kind {
        StmtKind::Let { local, init } => {
            let e = given.entry(*local).or_insert((true, false));
            e.0 &= pointer(*local, init);
        }
        StmtKind::Assign { place, value, .. } if place.proj.is_empty() => {
            let e = given.entry(place.local).or_insert((true, false));
            e.0 &= pointer(place.local, value);
            e.1 = true;
        }
        _ => {}
    });
    given
        .into_iter()
        .filter(|(l, (all, assigned))| *all && *assigned && f.locals.get(*l as usize).map_or(false, |d| d.mutable))
        .filter_map(|(l, _)| Some((l, fn_pointer_ty(&f.locals[l as usize].ty, prog)?)))
        .collect()
}

/// The `let mut` bindings of a synchronous function type that are given a function after their initialiser and are
/// not all function pointers (`reassigned_fns`): one may hold a closure that captures, which a pointer cannot. Each
/// holds an inline choice of the functions it is given, an enum with a variant per giving statement, called
/// through a `match` (X-1255; D-1101, D-1873): no box, so a `noalloc` function may hold one. Also each giving
/// statement's variant, by the statement's address.
pub(crate) fn chosen_fns(prog: &Program, f: &Function, reassigned: &HashMap<LocalId, String>) -> (HashMap<LocalId, usize>, HashMap<usize, usize>) {
    let Some(body) = &f.body else { return (HashMap::new(), HashMap::new()) };
    let eligible = |l: LocalId| {
        !reassigned.contains_key(&l)
            && f.locals.get(l as usize).map_or(false, |d| {
                d.mutable && d.kind == LocalKind::Let && matches!(&d.ty, Type::Fn { dynamic: false, modifiers, kind, .. } if !modifiers.iter().any(|m| m == "async") && kind != "fn once")
            })
    };
    let sources = FnSources::of(prog, f, body, reassigned);
    let mut count: HashMap<LocalId, usize> = HashMap::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| {
        let local = match &s.kind {
            StmtKind::Let { local, .. } => *local,
            StmtKind::Assign { place, .. } if place.proj.is_empty() => place.local,
            _ => return,
        };
        if eligible(local) && sources.chosen(local) {
            let n = count.entry(local).or_insert(0);
            at.insert(s as *const Stmt as usize, *n);
            *n += 1;
        }
    });
    (count, at)
}

/// Where a function value comes from, when that settles its Rust type: a named function and each lambda have a type of
/// their own, a program function's concrete function result is that function's `impl Fn`, an owned parameter has the
/// type of its own `impl Fn`, and a binding that holds a pointer (`reassigned_fns`) or a choice (`chosen_fns`) is read
/// as one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FnSource {
    Own(String),
    Result(String),
    Param(LocalId),
    Pointer,
    Chosen(LocalId),
}

/// Whether two of the functions given to one place certainly have different Rust types, so the place cannot hold them as
/// they are. A value whose source is not known (an `if`, a field) may have the type of any, and two values of one source
/// have one type: a place given only those is left as it is.
fn differ(given: &[Option<FnSource>]) -> bool {
    let mut known = given.iter().flatten();
    known.next().is_some_and(|first| known.any(|x| x != first))
}

/// One function given to a place: its source, another binding's value moved to it, or a value of no known source.
#[derive(Clone, Debug)]
enum FnGiven {
    From(FnSource),
    Binding(LocalId),
    Unknown,
}

/// What a body's bindings of a concrete function type are given: the initialiser and each later value, in order.
struct FnSources<'p> {
    reassigned: &'p HashMap<LocalId, String>,
    given: HashMap<LocalId, Vec<FnGiven>>,
}

impl<'p> FnSources<'p> {
    fn of(prog: &Program, f: &Function, body: &Block, reassigned: &'p HashMap<LocalId, String>) -> FnSources<'p> {
        let mut given: HashMap<LocalId, Vec<FnGiven>> = HashMap::new();
        crate::visit_block_with(body, &mut |_| {}, &mut |s| {
            let (local, value) = match &s.kind {
                StmtKind::Let { local, init } => (*local, init),
                StmtKind::Assign { place, value, .. } if place.proj.is_empty() => (place.local, value),
                _ => return,
            };
            if f.locals.get(local as usize).is_some_and(|d| matches!(&d.ty, Type::Fn { dynamic: false, .. })) {
                given.entry(local).or_default().push(fn_given(prog, f, value));
            }
        });
        // a parameter's own value comes before any it is given
        for p in &f.params {
            if let Some(gs) = given.get_mut(&p.local) {
                gs.insert(0, FnGiven::Unknown);
            }
        }
        FnSources { reassigned, given }
    }

    fn sources(&self, given: &[FnGiven], seen: &mut Vec<LocalId>) -> Vec<Option<FnSource>> {
        given.iter().map(|g| match g {
            FnGiven::From(s) => Some(s.clone()),
            FnGiven::Binding(l) => self.source(*l, seen),
            FnGiven::Unknown => None,
        }).collect()
    }

    /// The source of a binding's value where it is moved on.
    fn source(&self, l: LocalId, seen: &mut Vec<LocalId>) -> Option<FnSource> {
        if self.reassigned.contains_key(&l) {
            return Some(FnSource::Pointer);
        }
        if seen.contains(&l) {
            return None;
        }
        seen.push(l);
        let all = self.sources(self.given.get(&l)?, seen);
        seen.pop();
        if chooses(&all) {
            return Some(FnSource::Chosen(l));
        }
        let first = all.first()?.clone()?;
        all.iter().all(|s| s.as_ref() == Some(&first)).then_some(first)
    }

    /// Whether a binding holds an inline choice of the functions it is given.
    fn chosen(&self, l: LocalId) -> bool {
        self.given.get(&l).is_some_and(|given| chooses(&self.sources(given, &mut vec![l])))
    }
}

/// Whether a binding given these functions, one after another, holds a choice of them.
fn chooses(given: &[Option<FnSource>]) -> bool {
    // a binding that starts as a pointer stays one: rustc makes each named function it is given later a pointer too
    let pointer = matches!(given.first(), Some(Some(FnSource::Pointer))) && given.iter().all(|g| matches!(g, Some(FnSource::Pointer | FnSource::Own(_))));
    given.len() > 1 && !pointer && (differ(given) || given.iter().all(|g| matches!(g, Some(FnSource::Own(_)))))
}

/// One function value given to a place, seen through `or fail`.
fn fn_given(prog: &Program, f: &Function, e: &Expr) -> FnGiven {
    match &e.kind {
        ExprKind::FuncRef(n) => FnGiven::From(FnSource::Own(n.clone())),
        ExprKind::Closure { func, .. } => FnGiven::From(FnSource::Own(func.clone())),
        ExprKind::Call { callee: Callee::Func(n), .. } => match prog.function(n) {
            Some(g) if g.written_in_program() && matches!(&g.ret, Type::Fn { dynamic: false, .. }) => FnGiven::From(FnSource::Result(n.clone())),
            _ => FnGiven::Unknown,
        },
        ExprKind::Place(p, Use::Move) if p.proj.is_empty() => match f.params.iter().find(|x| x.local == p.local) {
            // a lambda's parameter has no `impl Fn` of its own: rustc infers its type
            Some(x) if x.mode == Mode::Owned && f.closure.is_none() => FnGiven::From(FnSource::Param(p.local)),
            Some(_) => FnGiven::Unknown,
            None => FnGiven::Binding(p.local),
        },
        ExprKind::OrFail(x) => fn_given(prog, f, x),
        _ => FnGiven::Unknown,
    }
}

/// How a collection of functions of different Rust types holds them.
enum FnList {
    /// every function captures nothing: the collection's Rust type, with a function pointer for its element
    Pointers(String),
    /// one may capture: each element is made by one function from an inline choice of this many (`element_items`)
    Choice(Type, usize),
}

/// The collections of `fn_lists`, and each function given to one that holds a choice: the collection, its variant and the
/// element's type.
#[derive(Default)]
struct FnLists {
    forms: HashMap<LocalId, FnList>,
    items: HashMap<usize, (LocalId, usize, Type)>,
}

/// D-2573: functions of different Rust types (a closure that captures, beside another function) put in one collection
/// where no local binding of a declared `fn` element type holds them (`fn_lists`): a list literal returned, passed or
/// nested as it is (`return [f, g]`, `runAll([f, g])`, `[[f, g]]`), or a collection whose elements hold the functions
/// in a tuple, a record or an optional (`ps.push(("inc", f))`). One Rust collection holds one closure type, and an
/// element that holds a function has no type for the others (rustc E0308). Functions that capture nothing still build
/// (rustc makes them pointers). The line and the refusal, or None.
pub(crate) fn closure_list_refusal(prog: &Program, f: &Function) -> Option<(u32, String)> {
    let body = f.body.as_ref()?;
    let concrete = |t: &Type| matches!(strip(t), Type::Fn { dynamic: false, .. });
    let holds = |t: &Type| {
        fn walk(t: &Type, concrete: &dyn Fn(&Type) -> bool) -> bool {
            match strip(t) {
                Type::Tuple(ts) => ts.iter().any(|x| concrete(x) || walk(x, concrete)),
                Type::Record(fs) => fs.iter().any(|(_, x)| concrete(x) || walk(x, concrete)),
                Type::Optional(i) => concrete(i) || walk(i, concrete),
                _ => false,
            }
        }
        walk(t, &concrete)
    };
    let reassigned = reassigned_fns(prog, f);
    let lists = fn_lists(prog, f, &reassigned);
    let sources = FnSources::of(prog, f, body, &reassigned);
    let captures = |n: &str| prog.function(n).and_then(|g| g.closure.as_ref()).is_some_and(|c| !c.captures.is_empty());
    let mixed = |given: &[FnGiven]| {
        let from = sources.sources(given, &mut Vec::new());
        let pointers = from.iter().all(|s| s.as_ref().map_or(true, |s| match s { FnSource::Own(n) => !captures(n), s => *s == FnSource::Pointer }));
        differ(&from) && !pointers
    };
    // the functions an element holds, by their path inside it (a tuple's or a record's part, an optional's value)
    fn parts<'e>(e: &'e Expr, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, &'e Expr)>) {
        match &e.kind {
            ExprKind::Tuple(xs) => xs.iter().enumerate().for_each(|(i, x)| { path.push(i); parts(x, path, out); path.pop(); }),
            ExprKind::Record(fs) => fs.iter().enumerate().for_each(|(i, (_, x))| { path.push(i); parts(x, path, out); path.pop(); }),
            ExprKind::Present(x) => parts(x, path, out),
            _ if matches!(strip(&e.ty), Type::Fn { dynamic: false, .. }) => out.push((path.clone(), e)),
            _ => {}
        }
    }
    let element = |t: &Type| -> Option<Type> {
        let Type::Named(n) = strip(t) else { return None };
        if user_type(&n.name, prog) {
            return None;
        }
        match n.name.as_str() {
            "List" => n.args.first().cloned(),
            "Map" => n.args.get(1).cloned(),
            _ => None,
        }
    };
    let mut found: Option<(u32, String)> = None;
    // the elements given to each local collection whose element holds a function in a part: by a call, and by the
    // literal that makes it
    let mut held: HashMap<LocalId, Vec<(Vec<usize>, FnGiven)>> = HashMap::new();
    let mut held_at: HashMap<LocalId, u32> = HashMap::new();
    let mut made: Vec<(LocalId, u32, Vec<(Vec<usize>, FnGiven)>)> = Vec::new();
    crate::visit_block_with(body, &mut |e| {
        let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind else { return };
        // a list literal of functions that no binding of a declared `fn` element type holds
        if found.is_none() && n == "List.of" && args_of(&e.ty).first().is_some_and(concrete)
            && !args.iter().any(|a| lists.items.contains_key(&(&a.value as *const Expr as usize))) {
            let given: Vec<FnGiven> = args.iter().map(|a| fn_given(prog, f, &a.value)).collect();
            if mixed(&given) {
                found = Some((e.line, format!("`{}` puts different functions in a list literal that no local binding of a declared `fn` element type holds (D-2573): native code holds one closure type in one list; bind the list to a local first (`let fs: List[fn(Int) Int] = [f, g]`, then use `fs`), or declare the element `dynamic fn`", f.label)));
            }
        }
        // an element that holds a function in a part, given to a local collection
        let Some(Arg { value: Expr { kind: ExprKind::Place(p, Use::Editable), .. }, .. }) = args.first() else { return };
        if !p.proj.is_empty() || !element(&f.locals[p.local as usize].ty).is_some_and(|t| holds(&t)) {
            return;
        }
        for a in &args[1..] {
            let mut out = Vec::new();
            parts(&a.value, &mut Vec::new(), &mut out);
            for (path, x) in out {
                held.entry(p.local).or_default().push((path, fn_given(prog, f, x)));
                held_at.entry(p.local).or_insert(e.line);
            }
        }
    }, &mut |s| {
        if let StmtKind::Let { local, init: Expr { kind: ExprKind::Call { callee: Callee::Intrinsic(n), args }, line, .. } } = &s.kind {
            if n == "List.of" && element(&f.locals[*local as usize].ty).is_some_and(|t| holds(&t)) {
                let mut given = Vec::new();
                for a in args {
                    let mut out = Vec::new();
                    parts(&a.value, &mut Vec::new(), &mut out);
                    given.extend(out.into_iter().map(|(path, x)| (path, fn_given(prog, f, x))));
                }
                made.push((*local, *line, given));
            }
        }
    });
    if found.is_some() {
        return found;
    }
    for (l, line, given) in made {
        held_at.insert(l, line);
        held.entry(l).or_default().extend(given);
    }
    let mut locals: Vec<_> = held.into_iter().collect();
    locals.sort_by_key(|(l, _)| *l);
    for (l, given) in locals {
        let mut paths: Vec<Vec<usize>> = given.iter().map(|(p, _)| p.clone()).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let at: Vec<FnGiven> = given.iter().filter(|(p, _)| *p == path).map(|(_, g)| g.clone()).collect();
            if mixed(&at) {
                let name = &f.locals[l as usize].name;
                return Some((held_at[&l], format!("`{}` gives `{name}` elements that hold different functions in a tuple, a record or an optional (D-2573): native code gives the element one closure type; declare the function's part `dynamic fn` (`List[(String, dynamic fn(Int) Int)]`)", f.label)));
            }
        }
    }
    None
}

/// The `List`s and `Map`s of concrete functions this function makes and fills (`List.of(a)`, `fs.push(b)`, `m.set(k, f)`,
/// `fs[i] = g`) with functions that certainly have different Rust types, which one Rust collection cannot hold as they
/// are (D-1887). Functions that capture nothing are held as pointers, as a `let mut` binding holds them (D-965); otherwise
/// each is an inline choice behind one closure type. Neither boxes. A collection another function made, or one this
/// function fills through a field, a loan or a lambda, is left as it is.
fn fn_lists(prog: &Program, f: &Function, reassigned: &HashMap<LocalId, String>) -> FnLists {
    let mut out = FnLists::default();
    let Some(body) = &f.body else { return out };
    let element = |l: LocalId| -> Option<Type> {
        let d = f.locals.get(l as usize).filter(|d| d.kind == LocalKind::Let)?;
        let Type::Named(n) = &d.ty else { return None };
        let t = match n.name.as_str() {
            _ if !n.package.is_empty() && !fortis_types::decls::is_standard(&n.package) || user_type(&n.name, prog) => return None,
            "List" => n.args.first()?,
            "Map" => n.args.get(1)?,
            _ => return None,
        };
        matches!(t, Type::Fn { dynamic: false, modifiers, kind, .. } if !modifiers.iter().any(|m| m == "async") && kind != "fn once").then(|| t.clone())
    };
    if !(0..f.locals.len()).any(|l| element(l as LocalId).is_some()) {
        return out;
    }
    let given: std::cell::RefCell<HashMap<LocalId, Vec<(usize, FnGiven, bool)>>> = Default::default();
    let made: std::cell::RefCell<HashSet<LocalId>> = Default::default();
    let elsewhere: std::cell::RefCell<HashSet<LocalId>> = Default::default();
    let fails = |t: &Type| matches!(strip(t), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "try"));
    let give = |l: LocalId, e: &Expr| {
        let widened = element(l).is_some_and(|t| fails(&t)) && !fails(&e.ty);
        given.borrow_mut().entry(l).or_default().push((e as *const Expr as usize, fn_given(prog, f, e), widened));
    };
    let whole = |l: LocalId, e: &Expr| match &e.kind {
        ExprKind::Call { callee: Callee::Intrinsic(n), args } if n == "List.of" => args.iter().for_each(|a| give(l, &a.value)),
        ExprKind::Call { callee: Callee::Intrinsic(n), .. } if n == "List.default" || n == "Map.default" => {}
        _ => {
            elsewhere.borrow_mut().insert(l);
        }
    };
    crate::visit_block_with(body, &mut |e| {
        let ExprKind::Call { callee: Callee::Intrinsic(_), args } = &e.kind else { return };
        let Some(Arg { value: Expr { kind: ExprKind::Place(p, Use::Editable), .. }, .. }) = args.first() else { return };
        if p.proj.is_empty() && element(p.local).is_some() {
            args[1..].iter().filter(|a| a.mode == Mode::Owned && matches!(strip(&a.value.ty), Type::Fn { .. })).for_each(|a| give(p.local, &a.value));
        }
    }, &mut |s| match &s.kind {
        StmtKind::Let { local, init } if element(*local).is_some() => {
            made.borrow_mut().insert(*local);
            whole(*local, init);
        }
        StmtKind::Assign { place, value, .. } if element(place.local).is_some() => match place.proj.as_slice() {
            [] => whole(place.local, value),
            [Proj::Index(_)] => give(place.local, value),
            _ => {}
        },
        _ => {}
    });
    let sources = FnSources::of(prog, f, body, reassigned);
    let captures = |n: &str| prog.function(n).and_then(|g| g.closure.as_ref()).is_some_and(|c| !c.captures.is_empty());
    for (l, gs) in given.into_inner() {
        let Some(ty) = element(l).filter(|_| made.borrow().contains(&l) && !elsewhere.borrow().contains(&l)) else { continue };
        let kinds: Vec<FnGiven> = gs.iter().map(|(_, g, _)| g.clone()).collect();
        let from = sources.sources(&kinds, &mut Vec::new());
        if !differ(&from) {
            continue;
        }
        let pointer = |s: &FnSource, widened: bool| !widened && match s {
            FnSource::Own(n) => !captures(n),
            s => *s == FnSource::Pointer,
        };
        // a value of no known source may be a pointer as well, and rustc says if it is not
        let pointers = from.iter().zip(&gs).all(|(s, (_, _, w))| s.as_ref().map_or(true, |s| pointer(s, *w)));
        if let (true, Some(p)) = (pointers, fn_pointer_ty(&ty, prog)) {
            let mut held = f.locals[l as usize].ty.clone();
            if let Type::Named(n) = &mut held {
                if let Some(last) = n.args.last_mut() {
                    *last = Type::TypeParam("__element".into());
                }
            }
            out.forms.insert(l, FnList::Pointers(rust_ty(&held, prog).replace("__element", &p)));
            continue;
        }
        gs.iter().enumerate().for_each(|(k, (key, _, _))| {
            out.items.insert(*key, (l, k, ty.clone()));
        });
        out.forms.insert(l, FnList::Choice(ty, gs.len()));
    }
    out
}

/// The bindings of an element of a list of functions (`let f = fs[i]`, and a `let mut` given only such elements), or of
/// a list of lists, optionals or tuples of them: each is a loan of the element's place, as `for f in fs` and `fs[i](x)`
/// lend it, where a copy would need a Rust `Clone` the element has not (D-2102). Only a plain `fn` is lent, since it
/// changes nothing it captured: a loan of it and a copy are one value. The element has no `Clone` when it is a box
/// (`dynamic fn`) or when its type is hidden behind `impl Fn`, as a parameter's is, a program function's result and a
/// choice's (`fn_lists`); a list this function made of its own closures keeps the copy, which outlives a later change of the list. A use that
/// needs the function itself (a return, a `push` while the binding is used) is still refused by rustc, never given
/// another value. So is a program with a closure whose destruction can be seen (`quiet_captures`): the interpreter and
/// the VM destroy what the element captured with the binding, and a loan destroys it with the list (D-2300).
fn lent_fns(prog: &Program, f: &Function, lists: &FnLists) -> HashSet<LocalId> {
    let Some(body) = &f.body else { return HashSet::new() };
    // the locals given the result of a program function whose declared result holds a function type
    let mut opaque: HashSet<LocalId> = HashSet::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| {
        if let StmtKind::Let { local, init } = &s.kind {
            if opaque_result(prog, init) {
                opaque.insert(*local);
            }
        }
    });
    let lends = |e: &Expr| {
        let ExprKind::Index(list, _) = &e.kind else { return false };
        let ExprKind::Place(p, _) = &list.kind else { return false };
        let hidden = || f.closure.is_none() && f.params.iter().any(|x| x.local == p.local) || opaque.contains(&p.local)
            || matches!(lists.forms.get(&p.local), Some(FnList::Choice(..)));
        holds_boxed_fn(&e.ty) || matches!(strip(&e.ty), Type::Fn { kind, .. } if kind == "fn") && hidden()
    };
    let mut given: HashMap<LocalId, bool> = HashMap::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| match &s.kind {
        StmtKind::Let { local, init } => *given.entry(*local).or_insert(true) &= lends(init),
        StmtKind::Assign { place, value, .. } if place.proj.is_empty() => *given.entry(place.local).or_insert(true) &= lends(value),
        _ => {}
    });
    let function = |l: LocalId| f.locals.get(l as usize).is_some_and(|d| !d.mutable || matches!(strip(&d.ty), Type::Fn { .. }));
    let lent: HashSet<LocalId> = given.into_iter().filter(|(l, all)| *all && function(*l)).map(|(l, _)| l).collect();
    if lent.is_empty() || quiet_captures(prog) { lent } else { HashSet::new() }
}

/// The `let mut` bindings of a text view (`let mut here: StringView = ""`) that a later statement gives another view
/// (`here = local.trim()`, `here = text`): each is a `&str`, a loan of whatever it was last given, as the checkers
/// judge it, and not an owned copy of its first value, which a view assigned later is not (rustc E0308; D-3068). Only
/// a binding whose every value is lent (a place read or aliased, a call whose result is a loan, a text literal) is
/// one; a binding also given text of its own keeps its owned form.
fn lent_views(prog: &Program, f: &Function) -> HashSet<LocalId> {
    let Some(body) = &f.body else { return HashSet::new() };
    let view = |l: LocalId| f.locals.get(l as usize).is_some_and(|d| {
        d.mutable && d.kind == LocalKind::Let && matches!(strip(&d.ty), Type::Named(n) if n.name == "StringView" && !user_type("StringView", prog))
    });
    let lent = |e: &Expr| matches!(e.kind, ExprKind::Const(Const::Str(_))) || lent_value(e, prog);
    let mut all_lent: HashMap<LocalId, bool> = HashMap::new();
    let mut assigned: HashSet<LocalId> = HashSet::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| match &s.kind {
        StmtKind::Let { local, init } if view(*local) => *all_lent.entry(*local).or_insert(true) &= lent(init),
        StmtKind::Assign { place, value, .. } if view(place.local) => {
            let given = place.proj.is_empty() && lent(value);
            *all_lent.entry(place.local).or_insert(true) &= given;
            assigned.insert(place.local);
        }
        _ => {}
    });
    all_lent.into_iter().filter(|(l, all)| *all && assigned.contains(l)).map(|(l, _)| l).collect()
}

/// The places whose loans a binding is given, by its `let` and by every assignment of the whole binding: for each value,
/// the local it lends from, through the calls whose result is a loan of an argument (`b.trim()` lends from `b`) and
/// `or fail` (D-3170). A value whose loan this cannot follow names none.
fn view_roots(f: &Function, local: LocalId) -> Vec<LocalId> {
    fn origin(t: &Type) -> Option<&str> {
        match t {
            Type::Loan { origin, .. } if !origin.is_empty() && origin != "static" => Some(origin),
            _ => None,
        }
    }
    fn root(e: &Expr, want: Option<&str>) -> Option<LocalId> {
        match &e.kind {
            ExprKind::Place(p, _) => Some(p.local),
            ExprKind::OrFail(x) => root(x, origin(&e.ty).or(want)),
            ExprKind::Call { args, .. } => {
                let o = origin(&e.ty).or(want)?;
                args.iter().find(|a| a.param == o).and_then(|a| root(&a.value, None))
            }
            _ => None,
        }
    }
    let Some(body) = &f.body else { return Vec::new() };
    let mut out = Vec::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| match &s.kind {
        StmtKind::Let { local: l, init } if *l == local => out.extend(root(init, None)),
        StmtKind::Assign { place, value, .. } if place.local == local && place.proj.is_empty() => out.extend(root(value, None)),
        _ => {}
    });
    out
}

/// Whether no closure of the program owns a capture whose destruction the program could see: one that runs a `cleanup`,
/// or that gives up a `Shared` (a `Weak` sees it), a lock or a task.
fn quiet_captures(prog: &Program) -> bool {
    fn quiet(t: &Type, prog: &Program, seen: &mut Vec<String>) -> bool {
        // what a function captured is judged where its own closure is
        if matches!(t, Type::Loan { .. }) || matches!(strip(t), Type::Fn { .. }) || trivial(t, prog) || is_string(t, prog) {
            return true;
        }
        match strip(t) {
            Type::Optional(i) => quiet(i, prog, seen),
            Type::Tuple(ts) => ts.iter().all(|x| quiet(x, prog, seen)),
            Type::Record(fs) => fs.iter().all(|(_, x)| quiet(x, prog, seen)),
            Type::Named(n) => {
                if user_type(&n.name, prog) && !fortis_types::decls::is_standard(&n.package) {
                    let Some(d) = prog.type_def(&n.name) else { return false };
                    if seen.contains(&n.name) {
                        return true;
                    }
                    seen.push(n.name.clone());
                    let fields: Vec<&Type> = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().map(|f| &f.ty).collect(),
                        TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter().map(|(_, t)| t)).collect(),
                        _ => return false,
                    };
                    return d.cleanup.is_none() && d.type_params.is_empty() && fields.into_iter().all(|x| quiet(x, prog, seen));
                }
                matches!(n.name.as_str(), "List" | "Array" | "Map" | "OrderedMap" | "Set" | "FixedList" | "FixedMap" | "Bytes")
                    && n.args.iter().all(|x| matches!(x, Type::Unknown(_)) || x.show().starts_with('#') || quiet(x, prog, seen))
            }
            _ => false,
        }
    }
    prog.functions.iter().all(|g| g.closure.as_ref().map_or(true, |c| {
        c.captures.iter().all(|x| !matches!(x.mode, CaptureMode::Value | CaptureMode::Copy | CaptureMode::Move) || quiet(&g.locals[x.local as usize].ty, prog, &mut Vec::new()))
    }))
}

/// Whether a type is a plain `dynamic fn`, or a list, an optional or a tuple that holds one and no other kind of function:
/// its Rust form holds a `Box<dyn Fn…>`, which has no `Clone`.
fn holds_boxed_fn(t: &Type) -> bool {
    fn changes(t: &Type) -> bool {
        match strip(t) {
            Type::Fn { kind, .. } => kind != "fn",
            Type::Named(n) => n.args.iter().any(changes),
            Type::Optional(i) => changes(i),
            Type::Tuple(ts) => ts.iter().any(changes),
            _ => false,
        }
    }
    fn boxed(t: &Type) -> bool {
        match strip(t) {
            Type::Fn { dynamic, .. } => *dynamic,
            Type::Named(n) if matches!(n.name.as_str(), "List" | "Array") && (n.package.is_empty() || fortis_types::decls::is_standard(&n.package)) => n.args.first().is_some_and(boxed),
            Type::Optional(i) => boxed(i),
            Type::Tuple(ts) => ts.iter().any(boxed),
            _ => false,
        }
    }
    boxed(t) && !changes(t)
}

/// Whether an expression is the result of a program function that declares a concrete function type in it
/// (`func table() List[fn(Int) Int]`): its Rust type is an `impl Fn` the caller cannot name or copy.
fn opaque_result(prog: &Program, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call { callee: Callee::Func(n), .. } => prog.function(n).is_some_and(|g| g.written_in_program() && names_concrete_fn(&g.ret)),
        ExprKind::OrFail(x) | ExprKind::Await(x) => opaque_result(prog, x),
        _ => false,
    }
}

/// Whether a type names a function type that is not `dynamic`.
fn names_concrete_fn(t: &Type) -> bool {
    match t {
        Type::Fn { dynamic, .. } => !dynamic,
        Type::Named(n) | Type::Dynamic(n) => n.args.iter().any(names_concrete_fn),
        Type::Refined { base, .. } => base.args.iter().any(names_concrete_fn),
        Type::Optional(i) | Type::Loan { inner: i, .. } => names_concrete_fn(i),
        Type::Tuple(ts) => ts.iter().any(names_concrete_fn),
        Type::Record(fs) => fs.iter().any(|(_, x)| names_concrete_fn(x)),
        _ => false,
    }
}

/// The value type a binding of an optional loan lends: `T` of `(alias T)?`, which the IR also spells as a loan of
/// `T?`; None for any other type.
fn optional_loan_of(t: &Type) -> Option<Type> {
    match t {
        Type::Optional(i) => match &**i {
            Type::Loan { inner, mode, .. } if mode != "editable" => Some((**inner).clone()),
            _ => None,
        },
        Type::Loan { inner, mode, .. } if mode != "editable" => match &**inner {
            Type::Optional(x) => Some((**x).clone()),
            _ => None,
        },
        _ => None,
    }
}

fn held_inner(t: &Type) -> Type {
    optional_loan_of(t).unwrap_or_else(|| t.clone())
}

/// Whether a value given to a binding of an optional loan is lent (a loan, or `null`), rather than a value of its own
/// (a moved place, a made value). Judged by the expression's form: the type of `present(move d)` there is the
/// binding's own.
fn lent_value(e: &Expr, prog: &Program) -> bool {
    let loan_typed = |t: &Type| t.is_loan() || matches!(strip(t), Type::Optional(i) if i.is_loan());
    match &e.kind {
        ExprKind::Present(x) | ExprKind::Wrap { value: x, .. } => lent_value(x, prog),
        ExprKind::Const(Const::Null) => true,
        ExprKind::Place(_, Use::Read | Use::Alias) => true,
        ExprKind::Place(_, _) | ExprKind::Construct { .. } | ExprKind::Variant { .. } => false,
        ExprKind::Call { .. } | ExprKind::OrFail(_) => loan_typed(&e.ty),
        _ => wholly_borrowed(e, prog) || loan_typed(&e.ty),
    }
}

/// Whether a value block gives a value of its own anywhere in its statements (not in a nested expression's block).
fn gives_owned(b: &Block, prog: &Program) -> bool {
    b.stmts.iter().any(|s| match &s.kind {
        StmtKind::Give(e) => !lent_value(e, prog),
        StmtKind::Block(b) | StmtKind::Loop { body: b, .. } | StmtKind::For { body: b, .. } | StmtKind::Scope { body: b, .. } => gives_owned(b, prog),
        StmtKind::If { then, els, .. } => gives_owned(then, prog) || els.as_ref().is_some_and(|b| gives_owned(b, prog)),
        StmtKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if gives_owned(b, prog))),
        _ => false,
    })
}

/// The local bindings of an optional loan of a non-trivial value (`(alias T)?`, not text) that may own the value they
/// hold, decided as the program runs (D-361): one bound to an `if` that gives a loan on one branch and a value of its
/// own on another, or one that a later statement gives a value of its own. The interpreter and the VM hold either and
/// destroy only a value the binding owns; natively each is an `Option<rt::MaybeOwned<T>>`.
pub(crate) fn held_optionals(prog: &Program, f: &Function) -> HashSet<LocalId> {
    let Some(body) = &f.body else { return HashSet::new() };
    let eligible = |l: LocalId| {
        f.locals.get(l as usize).is_some_and(|d| {
            d.kind != LocalKind::Param
                && optional_loan_of(&d.ty).is_some_and(|t| {
                    !trivial(&t, prog) && !is_string(&t, prog) && !name_of(&t).and_then(|n| prog.type_def(n)).is_some_and(|c| !c.lifetimes.is_empty())
                })
        })
    };
    let mut out = HashSet::new();
    crate::visit_block_with(body, &mut |_| {}, &mut |s| match &s.kind {
        StmtKind::Let { local, init } if eligible(*local) => {
            if let ExprKind::If { then, els, .. } = &init.kind {
                if gives_owned(then, prog) || gives_owned(els, prog) {
                    out.insert(*local);
                }
            }
        }
        StmtKind::Assign { place, value, .. } if place.proj.is_empty() && eligible(place.local) && !lent_value(value, prog) => {
            out.insert(place.local);
        }
        _ => {}
    });
    out
}

/// The task locals a function detaches (`scope.detach(t, supervisor)`): their launches own what they hold.
/// Whether a tuple type holds a loan of a value that is not trivial, at any depth (D-1596).
fn loan_in_tuple(t: &Type, prog: &Program) -> bool {
    match strip(t) {
        Type::Tuple(ts) => ts.iter().any(|e| matches!(e, Type::Loan { inner, .. } if !trivial(inner, prog)) || loan_in_tuple(e, prog)),
        _ => false,
    }
}

/// D-360's refusal, or None: an argument that holds a loan inside a tuple or a record (directly, in an optional, in a
/// nested tuple or record; by a literal's parts or by its type) where the parameter's matching part is a value, not
/// generic: `(Option<&T>, i64)` is not `&(Option<T>, i64)`, and lowering it would copy what the aggregate borrows. The
/// parameter may itself be optional (`(Token?, Int)?`); a part of it that names a type parameter is instantiated at the
/// call and builds (`(T?, Int)`, `(Token?, T)` at its `T`). Shared by calls of functions, function values and
/// `dynamic` methods (the outside review's follow-up).
pub(crate) fn aggregate_loan_refusal(caller: &str, callee: &str, param_name: &str, arg: &Expr, param: &Type, prog: &Program) -> Option<String> {
    let param = match strip(param) { Type::Optional(i) => &**i, t => t };
    if !matches!(strip(param), Type::Tuple(_) | Type::Record(_)) {
        return None;
    }
    let mut paths: Vec<Vec<String>> = Vec::new();
    arg_loans(arg, prog, &mut Vec::new(), &mut paths);
    let mismatched = paths.iter().filter(|p| !p.is_empty()).any(|path| match part_at(param, path) {
        Some(pt) => !matches!(strip(pt), Type::Loan { .. }) && !mentions_type_param(pt),
        None => false,
    });
    if !mismatched {
        return None;
    }
    let shape = if matches!(strip(param), Type::Tuple(_)) { "a tuple" } else { "a record" };
    Some(format!("`{caller}` passes {callee} {shape} that holds a loan, where its parameter {param_name} is {shape} of values: native code would have to copy what the {} borrows (D-360); keep the loan in its own binding and pass it in a parameter of its own", &shape[2..]))
}

/// The paths (tuple positions, record fields) inside an argument that hold a loan of a value that is not one in Rust.
fn arg_loans(e: &Expr, prog: &Program, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match &e.kind {
        ExprKind::Tuple(items) => items.iter().enumerate().for_each(|(i, x)| { path.push(i.to_string()); arg_loans(x, prog, path, out); path.pop(); }),
        ExprKind::Record(fields) => fields.iter().for_each(|(k, x)| { path.push(k.clone()); arg_loans(x, prog, path, out); path.pop(); }),
        ExprKind::Temp { value, .. } | ExprKind::Present(value) => arg_loans(value, prog, path, out),
        // `alias own` in a literal that takes the parameter's type is a loan whatever type the literal gives it
        ExprKind::Place(_, Use::Alias | Use::Editable) if !trivial(&e.ty, prog) && !loan_is_value(&e.ty, prog) => out.push(path.clone()),
        _ => type_loans(&e.ty, prog, path, out),
    }
}

fn type_loans(t: &Type, prog: &Program, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match t {
        Type::Loan { .. } if !loan_is_value(t, prog) => out.push(path.clone()),
        Type::Optional(i) => type_loans(i, prog, path, out),
        Type::Tuple(ts) => ts.iter().enumerate().for_each(|(i, x)| { path.push(i.to_string()); type_loans(x, prog, path, out); path.pop(); }),
        Type::Record(fs) => fs.iter().for_each(|(k, x)| { path.push(k.clone()); type_loans(x, prog, path, out); path.pop(); }),
        _ => {}
    }
}

/// The part of a parameter's type at a path of tuple positions and record fields, an optional being transparent.
fn part_at<'t>(t: &'t Type, path: &[String]) -> Option<&'t Type> {
    let Some((head, rest)) = path.split_first() else { return Some(t) };
    match strip(t) {
        Type::Optional(i) => part_at(i, path),
        Type::Tuple(ts) => head.parse::<usize>().ok().and_then(|i| ts.get(i)).and_then(|x| part_at(x, rest)),
        Type::Record(fs) => fs.iter().find(|(k, _)| k == head).and_then(|(_, x)| part_at(x, rest)),
        _ => None,
    }
}

/// Whether a type names a type parameter anywhere.
pub(crate) fn mentions_type_param(t: &Type) -> bool {
    match t {
        Type::TypeParam(_) => true,
        Type::Named(n) | Type::Dynamic(n) => n.args.iter().any(mentions_type_param),
        Type::Refined { base, .. } => base.args.iter().any(mentions_type_param),
        Type::Optional(i) | Type::Loan { inner: i, .. } => mentions_type_param(i),
        Type::Tuple(ts) => ts.iter().any(mentions_type_param),
        Type::Record(fs) => fs.iter().any(|(_, t)| mentions_type_param(t)),
        Type::Fn { params, ret, .. } => params.iter().any(mentions_type_param) || mentions_type_param(ret),
        Type::Unknown(_) => false,
    }
}

/// The `index`-th of `count` futures as its place in a nest of choices: `rest` `index` times around `first`, the last
/// without `first` (D-1617, D-1852).
fn future_place(code: String, index: usize, count: usize) -> String {
    let inner = if index + 1 == count { code } else { format!("rt::task::first({code})") };
    format!("{}{inner}{}", "rt::task::rest(".repeat(index), ")".repeat(index))
}

/// How many `return`s with a value a body has, outside its closures (D-1617).
fn future_returns(prog: &Program, b: &Block) -> usize {
    let mut n = 0;
    crate::visit_block_with(b, &mut |_| {}, &mut |s| {
        if matches!(&s.kind, StmtKind::Return(Some(e)) if !refail_return(prog, e)) { n += 1; }
    });
    n
}

/// A `return` whose value is the success of a handler chain that only fails again (D-1552): that value is never
/// made, so it is not one of the futures a function chooses between (D-1617), and the chain's generic success type
/// takes the function's own result type.
fn refail_return(prog: &Program, e: &Expr) -> bool {
    let mut found = false;
    crate::visit_expr(e, &mut |x| {
        if let ExprKind::Call { callee: Callee::Func(n), .. } = &x.kind {
            found |= prog.function(n).is_some_and(crate::refail_only);
        }
    });
    found
}

fn detached_tasks(f: &Function) -> std::collections::HashSet<LocalId> {
    let mut out = std::collections::HashSet::new();
    fn walk_block(b: &Block, out: &mut std::collections::HashSet<LocalId>) {
        for s in &b.stmts {
            walk_stmt(s, out);
        }
        for d in &b.defers {
            walk_block(d, out);
        }
    }
    fn walk_stmt(s: &Stmt, out: &mut std::collections::HashSet<LocalId>) {
        match &s.kind {
            StmtKind::Expr(e) | StmtKind::Discard(e) => walk_expr(e, out),
            StmtKind::If { then, els, .. } => {
                walk_block(then, out);
                if let Some(b) = els {
                    walk_block(b, out);
                }
            }
            StmtKind::Loop { body, .. } | StmtKind::For { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => walk_block(body, out),
            _ => {}
        }
    }
    fn walk_expr(e: &Expr, out: &mut std::collections::HashSet<LocalId>) {
        match &e.kind {
            ExprKind::Temp { value, .. } => walk_expr(value, out),
            ExprKind::Call { callee: Callee::Intrinsic(n), args } if n == "Scope.detach" => {
                if let Some(ExprKind::Place(p, _)) = args.get(1).map(|a| &a.value.kind) {
                    out.insert(p.local);
                }
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|a| walk_expr(&a.value, out)),
            ExprKind::Field(a, _) | ExprKind::TupleField(a, _) | ExprKind::Unary(_, a) | ExprKind::Await(a) => walk_expr(a, out),
            _ => {}
        }
    }
    if let Some(b) = &f.body {
        walk_block(b, &mut out);
    }
    out
}

/// `&'name T` as `&T` (and `&'name mut T` as `&mut T`), keeping `'static`.
fn elide_lifetimes(t: &str) -> String {
    let mut out = String::new();
    let mut rest = t;
    while let Some(i) = rest.find("&'") {
        out.push_str(&rest[..i + 1]);
        let after = &rest[i + 2..];
        let end = after.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(after.len());
        let name = &after[..end];
        if name == "static" {
            out.push_str(&format!("'{name}"));
            rest = &after[end..];
        } else {
            rest = after[end..].strip_prefix(' ').unwrap_or(&after[end..]);
        }
    }
    out.push_str(rest);
    out
}

fn tuple_proj_path(proj: &[Proj]) -> String {
    proj.iter().map(|pr| match pr { Proj::Tuple(i) => format!(".{i}"), _ => String::new() }).collect()
}

fn tuple_hold_name(local: LocalId, path: &[u32]) -> String {
    let tail = path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("_");
    format!("__tup{local}_{tail}")
}

/// Every tuple-element move of `local` in this function (`.0`, `.0.1`). The stash and the statement drop
/// use the same paths, so a part the move does not take is still dropped at the end of the statement (7.9).
fn tuple_paths_in_fn(f: &Function, local: LocalId) -> Vec<Vec<u32>> {
    let mut all: HashMap<LocalId, Vec<Vec<u32>>> = HashMap::new();
    if let Some(body) = &f.body {
        note_tuple_block(body, &mut all);
    }
    all.remove(&local).unwrap_or_default()
}

fn note_tuple_block(b: &Block, out: &mut HashMap<LocalId, Vec<Vec<u32>>>) {
    for s in &b.stmts {
        note_tuple_stmt(s, out);
    }
    for d in &b.defers {
        note_tuple_block(d, out);
    }
}

fn push_tuple_place(p: &Place, out: &mut HashMap<LocalId, Vec<Vec<u32>>>) {
    if p.proj.is_empty() || !p.proj.iter().all(|pr| matches!(pr, Proj::Tuple(_))) {
        return;
    }
    let path = p.proj.iter().map(|pr| match pr { Proj::Tuple(i) => *i, _ => 0 }).collect();
    out.entry(p.local).or_default().push(path);
}

fn note_tuple_stmt(s: &Stmt, out: &mut HashMap<LocalId, Vec<Vec<u32>>>) {
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } | StmtKind::Assign { value: init, .. } | StmtKind::Compound { value: init, .. } | StmtKind::Expr(init) | StmtKind::Discard(init) | StmtKind::Return(Some(init)) | StmtKind::Give(init) | StmtKind::Recover(init) | StmtKind::Fail(init) | StmtKind::Capture { value: init, .. } | StmtKind::Report { value: init, .. } | StmtKind::Expect { cond: init, .. } => note_tuple_expr(init, out),
        StmtKind::Drop(p) => push_tuple_place(p, out),
        StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) => {}
        StmtKind::If { cond, then, els } => {
            note_tuple_expr(cond, out);
            note_tuple_block(then, out);
            if let Some(b) = els {
                note_tuple_block(b, out);
            }
        }
        StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => note_tuple_block(body, out),
        StmtKind::For { source, body, .. } => {
            match source {
                ForSource::Items(e) => note_tuple_expr(e, out),
                ForSource::Range { lo, hi, .. } => {
                    note_tuple_expr(lo, out);
                    note_tuple_expr(hi, out);
                }
            }
            note_tuple_block(body, out);
        }
        StmtKind::Match { scrutinee, arms } => {
            note_tuple_expr(scrutinee, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    note_tuple_expr(g, out);
                }
                match &a.body {
                    ArmBody::Expr(e) => note_tuple_expr(e, out),
                    ArmBody::Block(b) => note_tuple_block(b, out),
                }
            }
        }
        StmtKind::Record { fields, .. } => {
            for (_, e) in fields {
                note_tuple_expr(e, out);
            }
        }
    }
}

fn note_tuple_expr(e: &Expr, out: &mut HashMap<LocalId, Vec<Vec<u32>>>) {
    match &e.kind {
        ExprKind::Place(p, Use::Move) => push_tuple_place(p, out),
        ExprKind::Const(_) | ExprKind::Place(_, _) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
        ExprKind::Codec { arg, .. } | ExprKind::Unary(_, arg) | ExprKind::Field(arg, _) | ExprKind::TupleField(arg, _) | ExprKind::OptField(arg, _) | ExprKind::Present(arg) | ExprKind::Success(arg) | ExprKind::OrFail(arg) | ExprKind::Fail(arg) | ExprKind::Validate { value: arg, .. } | ExprKind::Wrap { value: arg, .. } | ExprKind::Await(arg) | ExprKind::ToDynamic { value: arg, .. } | ExprKind::Temp { value: arg, .. } => note_tuple_expr(arg, out),
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
            note_tuple_expr(a, out);
            note_tuple_expr(b, out);
        }
        ExprKind::Call { callee, args } => {
            if let Callee::Value(v) = callee {
                note_tuple_expr(v, out);
            }
            for a in args {
                note_tuple_expr(&a.value, out);
            }
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => {
            for (_, v) in fields {
                note_tuple_expr(v, out);
            }
        }
        ExprKind::Tuple(xs) => {
            for x in xs {
                note_tuple_expr(x, out);
            }
        }
        ExprKind::Closure { captures, .. } => {
            for c in captures {
                note_tuple_expr(c, out);
            }
        }
        ExprKind::Interpolate(parts) => {
            for p in parts {
                if let Part::Show(x) = p {
                    note_tuple_expr(x, out);
                }
            }
        }
        ExprKind::Catch { value, handler, .. } => {
            note_tuple_expr(value, out);
            note_tuple_block(handler, out);
        }
        ExprKind::If { cond, then, els } => {
            note_tuple_expr(cond, out);
            note_tuple_block(then, out);
            note_tuple_block(els, out);
        }
        ExprKind::Match { scrutinee, arms } => {
            note_tuple_expr(scrutinee, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    note_tuple_expr(g, out);
                }
                match &a.body {
                    ArmBody::Expr(x) => note_tuple_expr(x, out),
                    ArmBody::Block(b) => note_tuple_block(b, out),
                }
            }
        }
        ExprKind::Block(b) => note_tuple_block(b, out),
    }
}

/// Temporaries this statement moves a field out of (`Use::Move` of one field). The statement drops the
/// stashed siblings; a nested statement's own temporary is not in this statement's `temps` (7.9).
fn field_moved_temps(s: &Stmt) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    note_field_move_stmt(s, &mut out);
    out
}

fn note_field_move_stmt(s: &Stmt, out: &mut HashSet<LocalId>) {
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } | StmtKind::Assign { value: init, .. } | StmtKind::Compound { value: init, .. } | StmtKind::Expr(init) | StmtKind::Discard(init) | StmtKind::Return(Some(init)) | StmtKind::Give(init) | StmtKind::Recover(init) | StmtKind::Fail(init) | StmtKind::Capture { value: init, .. } | StmtKind::Report { value: init, .. } | StmtKind::Expect { cond: init, .. } => note_field_move_expr(init, out),
        StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => {}
        StmtKind::If { cond, then, els } => {
            note_field_move_expr(cond, out);
            note_field_move_block(then, out);
            if let Some(b) = els {
                note_field_move_block(b, out);
            }
        }
        StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => note_field_move_block(body, out),
        StmtKind::For { source, body, .. } => {
            match source {
                ForSource::Items(e) => note_field_move_expr(e, out),
                ForSource::Range { lo, hi, .. } => {
                    note_field_move_expr(lo, out);
                    note_field_move_expr(hi, out);
                }
            }
            note_field_move_block(body, out);
        }
        StmtKind::Match { scrutinee, arms } => {
            note_field_move_expr(scrutinee, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    note_field_move_expr(g, out);
                }
                match &a.body {
                    ArmBody::Expr(e) => note_field_move_expr(e, out),
                    ArmBody::Block(b) => note_field_move_block(b, out),
                }
            }
        }
        StmtKind::Record { fields, .. } => {
            for (_, e) in fields {
                note_field_move_expr(e, out);
            }
        }
    }
}

fn note_field_move_block(b: &Block, out: &mut HashSet<LocalId>) {
    for s in &b.stmts {
        note_field_move_stmt(s, out);
    }
    for d in &b.defers {
        note_field_move_block(d, out);
    }
}

fn note_field_move_expr(e: &Expr, out: &mut HashSet<LocalId>) {
    match &e.kind {
        ExprKind::Place(p, Use::Move) => {
            if p.proj.len() == 1 && matches!(p.proj[0], Proj::Field(_)) {
                out.insert(p.local);
            }
        }
        ExprKind::Const(_) | ExprKind::Place(_, _) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
        ExprKind::Codec { arg, .. } | ExprKind::Unary(_, arg) | ExprKind::Field(arg, _) | ExprKind::TupleField(arg, _) | ExprKind::OptField(arg, _) | ExprKind::Present(arg) | ExprKind::Success(arg) | ExprKind::OrFail(arg) | ExprKind::Fail(arg) | ExprKind::Validate { value: arg, .. } | ExprKind::Wrap { value: arg, .. } | ExprKind::Await(arg) | ExprKind::ToDynamic { value: arg, .. } | ExprKind::Temp { value: arg, .. } => note_field_move_expr(arg, out),
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
            note_field_move_expr(a, out);
            note_field_move_expr(b, out);
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                note_field_move_expr(&a.value, out);
            }
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => {
            for (_, v) in fields {
                note_field_move_expr(v, out);
            }
        }
        ExprKind::Tuple(xs) => {
            for x in xs {
                note_field_move_expr(x, out);
            }
        }
        ExprKind::Closure { captures, .. } => {
            for c in captures {
                note_field_move_expr(c, out);
            }
        }
        ExprKind::Interpolate(parts) => {
            for p in parts {
                if let Part::Show(x) = p {
                    note_field_move_expr(x, out);
                }
            }
        }
        ExprKind::Catch { value, handler, .. } => {
            note_field_move_expr(value, out);
            note_field_move_block(handler, out);
        }
        ExprKind::If { cond, then, els } => {
            note_field_move_expr(cond, out);
            note_field_move_block(then, out);
            note_field_move_block(els, out);
        }
        ExprKind::Match { scrutinee, arms } => {
            note_field_move_expr(scrutinee, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    note_field_move_expr(g, out);
                }
                match &a.body {
                    ArmBody::Expr(x) => note_field_move_expr(x, out),
                    ArmBody::Block(b) => note_field_move_block(b, out),
                }
            }
        }
        ExprKind::Block(b) => note_field_move_block(b, out),
    }
}

/// Temporaries this statement moves into Rust, which therefore drops them. A `for` source always moves. A
/// match does not: its scrutinee stays in the `Option` unless an arm binds by value, and that path `take`s
/// the slot itself, so the statement's `take` finds `None` (7.9).
fn rust_moved_temps(s: &Stmt) -> Vec<LocalId> {
    let mut out = Vec::new();
    note_moved_stmt(s, &mut out);
    out
}

fn note_moved_stmt(s: &Stmt, out: &mut Vec<LocalId>) {
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } | StmtKind::Assign { value: init, .. } | StmtKind::Compound { value: init, .. } | StmtKind::Expr(init) | StmtKind::Discard(init) | StmtKind::Return(Some(init)) | StmtKind::Give(init) | StmtKind::Recover(init) | StmtKind::Fail(init) | StmtKind::Capture { value: init, .. } | StmtKind::Report { value: init, .. } | StmtKind::Expect { cond: init, .. } => note_moved_expr(init, out),
        StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => {}
        StmtKind::If { cond, then, els } => {
            note_moved_expr(cond, out);
            note_moved_block(then, out);
            if let Some(b) = els {
                note_moved_block(b, out);
            }
        }
        StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => note_moved_block(body, out),
        StmtKind::For { source, body, .. } => {
            match source {
                ForSource::Items(e) => {
                    if let ExprKind::Temp { local, .. } = &e.kind {
                        out.push(*local);
                    }
                    note_moved_expr(e, out);
                }
                ForSource::Range { lo, hi, .. } => {
                    note_moved_expr(lo, out);
                    note_moved_expr(hi, out);
                }
            }
            note_moved_block(body, out);
        }
        StmtKind::Match { scrutinee, arms } => {
            note_moved_match(scrutinee, arms, out);
        }
        StmtKind::Record { fields, .. } => {
            for (_, e) in fields {
                note_moved_expr(e, out);
            }
        }
    }
}

fn note_moved_block(b: &Block, out: &mut Vec<LocalId>) {
    for s in &b.stmts {
        note_moved_stmt(s, out);
    }
    for d in &b.defers {
        note_moved_block(d, out);
    }
}

fn note_moved_match(scrutinee: &Expr, arms: &[Arm], out: &mut Vec<LocalId>) {
    // the scrutinee temporary is not moved into the match. A binding arm `take`s the `Option`; every other
    // pattern leaves it there, and the statement drops it (7.9).
    let _ = arms;
    note_moved_expr(scrutinee, out);
    for a in arms {
        if let Some(g) = &a.guard {
            note_moved_expr(g, out);
        }
        match &a.body {
            ArmBody::Expr(e) => note_moved_expr(e, out),
            ArmBody::Block(b) => note_moved_block(b, out),
        }
    }
}

fn note_moved_expr(e: &Expr, out: &mut Vec<LocalId>) {
    match &e.kind {
        ExprKind::Const(_) | ExprKind::Place(_, _) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
        ExprKind::Codec { arg, .. } | ExprKind::Unary(_, arg) | ExprKind::Field(arg, _) | ExprKind::TupleField(arg, _) | ExprKind::OptField(arg, _) | ExprKind::Present(arg) | ExprKind::Success(arg) | ExprKind::OrFail(arg) | ExprKind::Fail(arg) | ExprKind::Validate { value: arg, .. } | ExprKind::Wrap { value: arg, .. } | ExprKind::Await(arg) | ExprKind::ToDynamic { value: arg, .. } | ExprKind::Temp { value: arg, .. } => note_moved_expr(arg, out),
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
            note_moved_expr(a, out);
            note_moved_expr(b, out);
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                note_moved_expr(&a.value, out);
            }
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => {
            for (_, v) in fields {
                note_moved_expr(v, out);
            }
        }
        ExprKind::Tuple(xs) => {
            for x in xs {
                note_moved_expr(x, out);
            }
        }
        ExprKind::Closure { captures, .. } => {
            for c in captures {
                note_moved_expr(c, out);
            }
        }
        ExprKind::Interpolate(parts) => {
            for p in parts {
                if let Part::Show(x) = p {
                    note_moved_expr(x, out);
                }
            }
        }
        ExprKind::Catch { value, handler, .. } => {
            note_moved_expr(value, out);
            note_moved_block(handler, out);
        }
        ExprKind::If { cond, then, els } => {
            note_moved_expr(cond, out);
            note_moved_block(then, out);
            note_moved_block(els, out);
        }
        ExprKind::Match { scrutinee, arms } => note_moved_match(scrutinee, arms, out),
        ExprKind::Block(b) => note_moved_block(b, out),
    }
}

/// The owned parameters of `f` that own a cleanup, directly or through a field: the function's oldest values,
/// destroyed at its exit after its body block unless moved (7.9). The trace names only a class that itself
/// declares cleanup.
fn owned_cleanup_params(prog: &Program, f: &Function) -> Vec<LocalId> {
    f.params
        .iter()
        .filter(|p| p.mode == Mode::Owned)
        .filter(|p| {
            let t = &f.locals[p.local as usize].ty;
            matches!(strip(t), Type::Fn { .. }) || crate::may_own_cleanup(prog, t)
        })
        .map(|p| p.local)
        .collect()
}

/// Guard fragments are stored outermost first. Nesting them in that order tests an inner binding before the
/// outer `if let` introduces it. Reversing makes the first fragment the innermost test (D-55).
fn nest_pat_guards(inner: &str, pgs: &[(String, String)]) -> String {
    pgs.iter().rev().fold(inner.to_string(), |acc, (sc, pat)| format!("if let {pat} = {sc} {{ {acc} }} else {{ false }}"))
}

/// A payload-free enum's variants, when `t` is one. Its display text is not a discriminant (D-55).
fn payload_free_enum(prog: &Program, t: &Type) -> Option<(String, Vec<String>)> {
    let en = name_of(t)?;
    let d = prog.type_def(en)?;
    let TypeKind::Enum { variants } = &d.kind else { return None };
    if !variants.is_empty() && variants.iter().all(|v| v.fields.is_empty()) {
        Some((en.to_string(), variants.iter().map(|v| v.name.clone()).collect()))
    } else {
        None
    }
}

/// Locals moved where the move might not run: a branch, a loop, a deferred block, a handler, or the right
/// operand of `&&`, `||` or `??`. Only those that own a cleanup or are function values are stored as `Option`;
/// a straight-line move is already recorded in `moved` and dropped by that move (D-181), unless a branch then gives the
/// local another value, which an exit finds there or not (D-2303).
fn manual_locals(prog: &Program, f: &Function, edited: &HashSet<LocalId>, flagged: &HashSet<LocalId>) -> HashSet<LocalId> {
    let mut found = HashSet::new();
    if let Some(b) = &f.body {
        walk_block_moves(b, 0, &mut found);
        // an exit asks one whose class has a cleanup whether it holds a value, so one that a closure edits has a flag
        // (`flagged`); a function that a closure edits is left to Rust
        let asked = |t: &Type| matches!(strip(t), Type::Fn { .. }) || crate::declares_cleanup(prog, t);
        found.extend(given_in_a_branch(b).into_iter().filter(|l| !edited.contains(l) || flagged.contains(l) || !asked(&f.locals[*l as usize].ty)));
    }
    found.retain(|l| {
        let t = &f.locals[*l as usize].ty;
        matches!(strip(t), Type::Fn { .. }) || crate::may_own_cleanup(prog, t)
    });
    found
}

/// The locals a body moves on its straight line and that a later branch, loop or nested block gives another value, before
/// the straight line does (D-2303).
fn given_in_a_branch(body: &Block) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    let mut moved: HashSet<LocalId> = HashSet::new();
    let gives = |s: &Stmt| matches!(&s.kind, StmtKind::Assign { place, .. } if place.proj.is_empty());
    let mut all = 0;
    crate::visit_block_with(body, &mut |_| {}, &mut |s| all += gives(s) as usize);
    if all == body.stmts.iter().filter(|s| gives(s)).count() {
        return out;
    }
    for s in &body.stmts {
        let one = Block { stmts: vec![s.clone()], ..Default::default() };
        let mut straight = None;
        crate::visit_block_with(&one, &mut |_| {}, &mut |x| {
            if let StmtKind::Assign { place, .. } = &x.kind {
                if place.proj.is_empty() {
                    if std::ptr::eq(x, &one.stmts[0]) {
                        straight = Some(place.local);
                    } else if moved.contains(&place.local) {
                        out.insert(place.local);
                    }
                }
            }
        });
        walk_stmt_moves(s, 1, &mut moved);
        if let Some(l) = straight {
            moved.remove(&l);
        }
    }
    out
}

/// The locals of a body that a closure captures `editable`.
fn edited_by_closures(body: &Block) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    crate::visit_block_with(body, &mut |e| {
        if let ExprKind::Closure { captures, .. } = &e.kind {
            out.extend(captures.iter().filter_map(|c| match &c.kind {
                ExprKind::Place(p, Use::Editable) => Some(p.local),
                _ => None,
            }));
        }
    }, &mut |_| {});
    out
}

/// The `let` locals of a class with a cleanup that a closure edits. Held as an `Option` (`manual_locals`), such a local has
/// a flag beside it: a block's exit records that its loans end before it destroys its first local, so it asks whether this
/// one holds a value while the closure, a later local, still borrows it (rustc E0502; D-2304).
fn flagged_locals(prog: &Program, f: &Function, edited: &HashSet<LocalId>) -> HashSet<LocalId> {
    let Some(b) = &f.body else { return HashSet::new() };
    let mut lets = HashSet::new();
    crate::visit_block_with(b, &mut |_| {}, &mut |s| {
        if let StmtKind::Let { local, .. } = &s.kind {
            lets.insert(*local);
        }
    });
    lets.retain(|l| edited.contains(l) && crate::declares_cleanup(prog, &f.locals[*l as usize].ty));
    lets
}

/// The Rust name of a `flagged` local's flag.
fn held_flag(local: LocalId) -> String {
    format!("__holds{local}")
}

fn walk_block_moves(b: &Block, cond: u32, out: &mut HashSet<LocalId>) {
    for s in &b.stmts {
        walk_stmt_moves(s, cond, out);
    }
    // a defer runs only when its registration was reached
    for d in &b.defers {
        walk_block_moves(d, cond + 1, out);
    }
}

fn walk_stmt_moves(s: &Stmt, cond: u32, out: &mut HashSet<LocalId>) {
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => walk_expr_moves(init, cond, out),
        StmtKind::Assign { value, .. } | StmtKind::Discard(value) | StmtKind::Expr(value) | StmtKind::Give(value) | StmtKind::Recover(value) | StmtKind::Fail(value) | StmtKind::Capture { value, .. } | StmtKind::Report { value, .. } => {
            walk_expr_moves(value, cond, out)
        }
        StmtKind::Return(v) => {
            if let Some(e) = v {
                walk_expr_moves(e, cond, out);
            }
        }
        StmtKind::Compound { value, .. } => walk_expr_moves(value, cond, out),
        StmtKind::Record { fields, .. } => {
            for (_, e) in fields {
                walk_expr_moves(e, cond, out);
            }
        }
        StmtKind::Expect { cond: c, evidence, .. } => {
            walk_expr_moves(c, cond, out);
            if let Some((a, _, b)) = evidence {
                walk_expr_moves(a, cond, out);
                walk_expr_moves(b, cond, out);
            }
        }
        StmtKind::If { cond: c, then, els } => {
            walk_expr_moves(c, cond, out);
            walk_block_moves(then, cond + 1, out);
            if let Some(e) = els {
                walk_block_moves(e, cond + 1, out);
            }
        }
        StmtKind::Loop { body, .. } => walk_block_moves(body, cond + 1, out),
        StmtKind::For { source, body, .. } => {
            match source {
                ForSource::Range { lo, hi, .. } => {
                    walk_expr_moves(lo, cond, out);
                    walk_expr_moves(hi, cond, out);
                }
                ForSource::Items(e) => walk_expr_moves(e, cond, out),
            }
            walk_block_moves(body, cond + 1, out);
        }
        // a nested block runs whenever its parent does: it is not itself a branch
        StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => walk_block_moves(b, cond, out),
        StmtKind::Match { scrutinee, arms } => {
            walk_expr_moves(scrutinee, cond, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    walk_expr_moves(g, cond + 1, out);
                }
                match &a.body {
                    ArmBody::Expr(e) => walk_expr_moves(e, cond + 1, out),
                    ArmBody::Block(b) => walk_block_moves(b, cond + 1, out),
                }
            }
        }
        StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => {}
    }
}

fn walk_expr_moves(e: &Expr, cond: u32, out: &mut HashSet<LocalId>) {
    if cond > 0 {
        if let ExprKind::Place(p, Use::Move) = &e.kind {
            if p.proj.is_empty() {
                out.insert(p.local);
            }
        }
    }
    match &e.kind {
        ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
            walk_expr_moves(a, cond, out);
            walk_expr_moves(b, cond + 1, out);
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            walk_expr_moves(a, cond, out);
            walk_expr_moves(b, cond, out);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. } => walk_expr_moves(a, cond, out),
        ExprKind::Call { callee, args } => {
            if let Callee::Value(v) = callee {
                walk_expr_moves(v, cond, out);
            }
            for a in args {
                walk_expr_moves(&a.value, cond, out);
            }
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => {
            for (_, x) in fields {
                walk_expr_moves(x, cond, out);
            }
        }
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => {
            for x in es {
                walk_expr_moves(x, cond, out);
            }
        }
        ExprKind::Interpolate(parts) => {
            for p in parts {
                if let Part::Show(x) = p {
                    walk_expr_moves(x, cond, out);
                }
            }
        }
        ExprKind::Catch { value, handler, .. } => {
            walk_expr_moves(value, cond, out);
            walk_block_moves(handler, cond + 1, out);
        }
        ExprKind::If { cond: c, then, els } => {
            walk_expr_moves(c, cond, out);
            walk_block_moves(then, cond + 1, out);
            walk_block_moves(els, cond + 1, out);
        }
        ExprKind::Match { scrutinee, arms } => {
            walk_expr_moves(scrutinee, cond, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    walk_expr_moves(g, cond + 1, out);
                }
                match &a.body {
                    ArmBody::Expr(x) => walk_expr_moves(x, cond + 1, out),
                    ArmBody::Block(b) => walk_block_moves(b, cond + 1, out),
                }
            }
        }
        ExprKind::Block(b) => walk_block_moves(b, cond, out),
        ExprKind::Codec { arg, .. } => walk_expr_moves(arg, cond, out),
        ExprKind::Temp { value, .. } => walk_expr_moves(value, cond, out),
        ExprKind::Const(_) | ExprKind::Place(_, _) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
    }
}

fn class_path(ty: &str, prog: &Program) -> String {
    let path = rust_ty(&fortis_types::types::named(ty), prog);
    if path.contains('<') || !path.contains("::") {
        ident(ty)
    } else {
        path
    }
}

fn class_field_ty(prog: &Program, ty: &str, field: &str) -> Type {
    match prog.type_def(ty).map(|d| &d.kind) {
        Some(TypeKind::Class { fields }) => fields.iter().find(|f| f.name == field).map(|f| f.ty.clone()).unwrap_or_else(|| fortis_types::types::unknown("")),
        _ => fortis_types::types::unknown(""),
    }
}

fn pattern_binds(p: &Pattern) -> bool {
    match p {
        Pattern::Bind(_) | Pattern::Otherwise(Some(_)) => true,
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => pattern_binds(i),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().any(|(_, sp)| pattern_binds(sp)),
        Pattern::Tuple(ps) => ps.iter().any(pattern_binds),
        Pattern::Is { bind, fields, .. } => bind.is_some() || fields.iter().any(|(_, sp)| pattern_binds(sp)),
        _ => false,
    }
}

fn pattern_locals(p: &Pattern) -> Vec<LocalId> {
    let mut out = Vec::new();
    fn walk(p: &Pattern, out: &mut Vec<LocalId>) {
        match p {
            Pattern::Bind(l) | Pattern::Otherwise(Some(l)) => out.push(*l),
            Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => walk(i, out),
            Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => {
                for (_, sp) in fields {
                    walk(sp, out);
                }
            }
            Pattern::Tuple(ps) => {
                for sp in ps {
                    walk(sp, out);
                }
            }
            Pattern::Is { bind, fields, .. } => {
                if let Some(l) = bind {
                    out.push(*l);
                }
                for (_, sp) in fields {
                    walk(sp, out);
                }
            }
            _ => {}
        }
    }
    walk(p, &mut out);
    out
}

/// `v`, the success value of an `or recover` or a `catch`, wrapped in the present layers the expression's type adds
/// to the outcome's success type (6.8; D-952).
fn success_injected(result: &Type, outcome: &Type) -> String {
    let k = fortis_mir::build::success_layers(result, outcome);
    format!("{}v{}", "Some(".repeat(k), ")".repeat(k))
}

/// Runtime disposal preserves the source type, including a generic caller's type argument.
fn completed_value_for(prog: &Program, ty: &Type, value: &str, reported_by: &str, parameters: Vec<String>) -> String {
    let consumer = CompletedConsumer { prog, parameters };
    let mut helpers = Vec::new();
    let body = consumer.completed_value_inner(ty, value, reported_by, &mut HashMap::new(), &mut helpers);
    format!("{} {body}", helpers.join(" "))
}
struct CompletedConsumer<'p> { prog: &'p Program, parameters: Vec<String> }
impl CompletedConsumer<'_> {
    fn completed_value_inner(&self, ty: &Type, value: &str, reported_by: &str,
        active: &mut HashMap<String, String>, helpers: &mut Vec<String>) -> String {
        if name_of(ty).is_some_and(|n| crate::recursive_class(self.prog, n) || crate::recursive_enum(self.prog, n)) {
            let mut parameters = std::collections::BTreeSet::new();
            crate::type_params_in(ty, &mut parameters);
            let callbacks: Vec<_> = parameters.iter().filter(|p| self.parameters.contains(*p)).map(|p| crate::completed::parameter(p)).collect();
            let passed = if callbacks.is_empty() { String::new() } else { format!(", {}", callbacks.join(", ")) };
            let generics = if parameters.is_empty() { String::new() } else { format!("<{}>", parameters.iter().map(|p| ident(p)).collect::<Vec<_>>().join(", ")) };
            let declarations: String = parameters.iter().filter(|p| self.parameters.contains(*p)).map(|p| format!(", {}: impl Fn({}, &str) + Copy + 'static", crate::completed::parameter(p), ident(p))).collect();
            let key = rust_ty(ty, self.prog);
            if let Some(helper) = active.get(&key) { return format!("{helper}({value}, {reported_by}{passed});"); }
            let helper = format!("__consume_recursive{}", helpers.len());
            active.insert(key.clone(), helper.clone());
            let slot = helpers.len();
            helpers.push(String::new());
            let body = self.completed_value_body(ty, "__value", "__reported_by", active, helpers);
            helpers[slot] = format!("fn {helper}{generics}(__value: {key}, __reported_by: &str{declarations}) {{ {body} }}");
            active.remove(&key);
            return format!("{helper}({value}, {reported_by}{passed});");
        }
        self.completed_value_body(ty, value, reported_by, active, helpers)
    }

    fn completed_value_body(&self, ty: &Type, value: &str, reported_by: &str,
        active: &mut HashMap<String, String>, helpers: &mut Vec<String>) -> String {
        if ty.is_loan() { return format!("let _ = {value};"); }
        match strip(ty) {
            Type::Fn { .. } => format!("rt::task::consume_environment({value}, {reported_by});"),
            Type::Named(n) if n.name == "Future" => format!("rt::task::consume_environment({value}, {reported_by});"),
            Type::TypeParam(name) if self.parameters.contains(name) => format!("{}({value}, {reported_by});", crate::completed::parameter(name)),
            Type::TypeParam(_) => format!("rt::trace::drop_generic({value});"),
            Type::Optional(inner) => {
                let body = self.completed_value_inner(inner, "__present", reported_by, active, helpers);
                format!("if let Some(__present) = {value} {{ {body} }}")
            }
            Type::Tuple(items) => {
                let names: Vec<_> = (0..items.len()).map(|i| format!("__part{i}")).collect();
                let body: String = items.iter().zip(&names).map(|(t, n)| self.completed_value_inner(t, n, reported_by, active, helpers)).collect();
                format!("{{ let ({},) = {value}; {body} }}", names.join(", "))
            }
            Type::Record(fields) => {
                let body: String = fields.iter().map(|(name, ty)| self.completed_value_inner(ty, &format!("__completed.{}", ident(name)), reported_by, active, helpers)).collect();
                format!("{{ let __completed = {value}; {body} }}")
            }
            Type::Named(n) if n.name == "Outcome" => {
                let body = self.completed_value_inner(&n.args[0], "__success", reported_by, active, helpers);
                format!("match {value} {{ Ok(__success) => {{ {body} }}, Err(__failure) => rt::records::report(&__failure, {reported_by}) }};")
            }
            Type::Named(n) if n.name == "Failure" => format!("rt::records::report(&{value}, {reported_by});"),
            Type::Named(n) if matches!(n.name.as_str(), "List" | "Array" | "FixedList" | "Set") => {
                let body = self.completed_value_inner(&n.args[0], "__item", reported_by, active, helpers);
                let items = if n.name == "Set" { format!("{value}.into_items()") } else { value.to_string() };
                format!("for __item in {items} {{ {body} }}")
            }
            // a variant map's keys are its variants' names, which hold nothing (6.9; X-1173)
            Type::Named(n) if n.name == "VariantMap" => {
                let val = self.completed_value_inner(&n.args[1], "__item", reported_by, active, helpers);
                format!("for (_, __item) in {value} {{ {val} }}")
            }
            Type::Named(n) if matches!(n.name.as_str(), "Map" | "OrderedMap" | "FixedMap") => {
                let key = self.completed_value_inner(&n.args[0], "__key", reported_by, active, helpers);
                let val = self.completed_value_inner(&n.args[1], "__item", reported_by, active, helpers);
                format!("for (__key, __item) in {value}.into_entries() {{ {key} {val} }}")
            }
            Type::Named(n) => {
                if let Some(d) = self.prog.type_def(&n.name) {
                    if d.implements.iter().any(|i| i == "Abandonable") && n.name != "Task" {
                        let receiver = if rust_ty(ty, self.prog) == "rt::data::Tx" { "rt::data::Tx".into() } else { ident(&n.name) };
                        return format!("rt::trace::event(\"abandon {}\"); {receiver}::abandon({value});", n.name);
                    }
                    let map: Vec<_> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
                    if d.cleanup.is_some() {
                        let mut setup = String::new();
                        if crate::completed_fields(self.prog, &n.name) {
                            setup.push_str("__completed.__completed_cleanup(); ");
                            if let TypeKind::Class { fields } = &d.kind {
                                for field in fields {
                                    let body = self.completed_value_inner(&crate::subst_type(&field.ty, &map), "__field", reported_by, active, helpers);
                                    setup.push_str(&format!("{{ let __field = __completed.{}.take(); {body} }} ", ident(&field.name)));
                                }
                            }
                        }
                        return format!("{{ let mut __completed = {value}; {setup} drop(__completed); }}");
                    }
                    match &d.kind {
                        TypeKind::Class { fields } if d.cleanup.is_none() => {
                            let body: String = fields.iter().map(|f| self.completed_value_inner(&crate::subst_type(&f.ty, &map), &format!("__completed.{}", ident(&f.name)), reported_by, active, helpers)).collect();
                            let value = if crate::recursive_class(self.prog, &n.name) { format!("*({value}).0") } else { value.to_string() };
                            return format!("{{ let __completed = {value}; {body} }}");
                        }
                        TypeKind::Enum { variants } => {
                            let arms: Vec<_> = variants.iter().map(|variant| {
                                let fields = variant.fields.iter().map(|(name, _)| ident(name)).collect::<Vec<_>>().join(", ");
                                let pattern = if variant.fields.is_empty() { String::new() } else { format!(" {{ {fields} }}") };
                                let body: String = variant.fields.iter().map(|(name, ty)| self.completed_value_inner(&crate::subst_type(ty, &map), &if crate::boxes_field(self.prog, &n.name, ty) { format!("*{}", ident(name)) } else { ident(name) }, reported_by, active, helpers)).collect();
                                format!("{}::{}{pattern} => {{ {body} }}", ident(&n.name), ident(&variant.name))
                            }).collect();
                            return format!("match {value} {{ {}, _ => {{}} }}", arms.join(", "));
                        }
                        TypeKind::Newtype { repr } => return self.completed_value_inner(&crate::subst_type(repr, &map), value, reported_by, active, helpers),
                        _ => {}
                    }
                }
                format!("{}({value});", FnGen::drop_call(ty))
            }
            _ => format!("{}({value});", FnGen::drop_call(ty)),
        }
    }

}
