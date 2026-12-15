//! Statement and expression typing over declaration tables (DEL-07, DEL-11..DEL-25 analyses): a port of
//! checker/typer.py. One walk per body threads types, interval facts, ownership state, the effect summary and open
//! obligations; what a rule cannot decide is `Unknown` and produces no record (PROG-DIA-02).

mod aspects;
pub mod http;
/// The job kit's validator (Platform 5.5; X-1410).
pub mod jobs;
pub mod expr;
mod patterns;
pub mod pool_placement;
mod reading;
mod stmts;
mod storage;
mod temporaries;
mod web_sessions;

#[cfg(test)]
mod test_ownership;

#[cfg(test)]
mod test_obligations;

#[cfg(test)]
mod test_effects;

#[cfg(test)]
mod test_authority_keys;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};

use crate::decls::{Decl, DeclChecker, DeclRef, Sig};
use crate::effects::{library_summary, Summary, AUTHORITIES};
use crate::intervals::{self as iv, Facts, Interval};
use crate::literals::{is_interp, is_strlit};
use crate::owners::{loan_eq, overlaps, root_of, Loan, LoanData, Owners};
use crate::types::*;
pub use crate::types::{past_budget, type_size};

#[derive(Clone, Debug)]
pub struct Binding {
    pub ty: Type,
    pub mutable: bool,
    pub kind: String,
    pub depth: i64,
    pub hook_place: Option<String>,
    pub hook_borrow_only: bool,
    pub absent_callable: bool, // constant null aspect argument (11.8)
    /// an immutable `let` a launch initialised: (its scope, why its future is not seen) (12.5; X-956)
    pub launched: Option<((String, i64), Option<String>)>,
}

pub struct EnvFrame {
    parent: Option<Env>,
    vars: RefCell<HashMap<String, Binding>>,
}
pub type Env = Rc<EnvFrame>;
/// A constant in the cycle walk (4.2; X-1317): ("const", module, name, ""), ("assoc", module, Type, name) or a field
/// default a constructor evaluates, ("field", module, Type, field).
pub type ConstKey = (String, String, String, String);

pub fn env_new(parent: Option<&Env>) -> Env {
    Rc::new(EnvFrame { parent: parent.cloned(), vars: RefCell::new(HashMap::new()) })
}
pub fn env_lookup(env: &Env, n: &str) -> Option<Binding> {
    let mut e = Some(env.clone());
    while let Some(f) = e {
        if let Some(b) = f.vars.borrow().get(n) {
            return Some(b.clone());
        }
        e = f.parent.clone();
    }
    None
}
pub fn env_get(env: &Env, n: &str) -> Option<Type> {
    env_lookup(env, n).map(|b| b.ty)
}
pub fn env_set(env: &Env, n: &str, t: Type, mutable: bool, kind: &str) {
    env.vars.borrow_mut().insert(n.to_string(), Binding { ty: t, mutable, kind: kind.to_string(), depth: 0, hook_place: None, hook_borrow_only: false, absent_callable: false, launched: None });
}
/// Mutate the binding where it is found (the reference mutates the Binding object).
pub fn env_update<F: FnOnce(&mut Binding)>(env: &Env, n: &str, f: F) {
    let mut e = Some(env.clone());
    while let Some(fr) = e {
        if let Some(b) = fr.vars.borrow_mut().get_mut(n) {
            f(b);
            return;
        }
        e = fr.parent.clone();
    }
}
pub fn env_local(env: &Env, n: &str) -> Option<Binding> {
    env.vars.borrow().get(n).cloned()
}

pub const OPEN_SCRUTINEE: &[&str] = &["Int", "String", "StringView", "Failure", "Scalar", "Byte", "Decimal", "Duration", "Timestamp"];

/// An expression as the source spells it, for a message: `move d`, `make(console, "x")`.
pub fn source_text(n: N<'_>) -> String {
    let mut s = String::new();
    for t in n.tokens() {
        let text = t.text.as_str();
        let glue = matches!(text, "," | ")" | "]" | ".")
            || (matches!(text, "(" | "[") && s.chars().last().map_or(false, |c| c.is_alphanumeric() || c == '_'))
            || s.ends_with(['(', '[', '.']);
        if !s.is_empty() && !glue {
            s.push(' ');
        }
        s.push_str(text);
    }
    s
}

pub fn ftok<'a>(n: N<'a>) -> &'a Token {
    n.first_token().expect("a node with a token")
}
pub fn ctok<'a>(c: C<'a>) -> &'a Token {
    match c {
        C::T(t) => t,
        C::N(n) => ftok(n),
    }
}
pub fn synth(text: &str, line: usize, col: usize) -> Token {
    Token { generated: None, rewritten: "", kind: Kind::Punct, text: text.into(), line, col, interps: vec![], closes_type_args: false, holes: Default::default() }
}

#[derive(Clone, Debug, Default)]
pub struct ClosureInfo {
    pub kind: String,
    pub captures: Vec<(String, String)>,
    pub linear: bool,
    pub eff: Option<Summary>,
}

/// A unit of a module's pass (`Typer::units`): a declaration by name, an implement block (its index and
/// `Interface for Target`), a test or property (its index among the module's declarations and `test "name"`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Unit {
    Decl(String),
    Implement(usize, String),
    /// an extension method of the module: its index in the table's extensions and its label (9.9)
    Extend(usize, String),
    Test(usize, String),
}

impl Unit {
    /// The unit's stable ID.
    pub fn id(&self) -> String {
        match self {
            Unit::Decl(n) => format!("decl {n}"),
            Unit::Implement(_, s) => format!("implement {s}"),
            Unit::Extend(_, s) => format!("extend {s}"),
            Unit::Test(_, s) => s.clone(),
        }
    }
}

/// Lowering facts for one applied mixin method. The same syntax nodes can have different types at two
/// applications, and source positions belong to the mixin's file rather than the applying class's file.
/// The owned bindings of the function being typed whose cleanup waits for its exits (R5, X-822): each registration
/// (key, charged type, token) in order, and the keys some exit, unwind or code-running statement reached while owned.
#[derive(Default, Clone)]
pub struct Drops {
    pub pending: Vec<(String, Type, Token)>,
    pub hit: BTreeSet<String>,
    /// the keys whose destruction may run code (a cleanup, an environment, a future, an unseen type)
    pub runs: BTreeSet<String>,
    /// for each enclosing statement being typed, the keys owned at its start: values it may still hold in flight
    pub stack: Vec<BTreeSet<String>>,
}

#[derive(Default, Clone)]
pub struct MixinBodyFacts {
    pub legacy_conversions: HashMap<(usize, usize), crate::migrate::LegacyConversion>,
    pub legacy_conversion_sources: HashMap<(usize, usize), Type>,
    pub node_types: HashMap<usize, Type>,
    pub closure_info: HashMap<usize, ClosureInfo>,
    pub implicit_moves: BTreeSet<usize>,
    pub checked_ops: BTreeSet<(usize, usize)>,
    pub region_types: BTreeMap<(usize, usize), String>,
    pub refine_ops: BTreeMap<(usize, usize), (Option<Int>, Option<Int>, String)>,
    pub implied_fails: BTreeSet<(usize, usize)>,
    pub implied_regions: BTreeSet<(usize, usize)>,
}

type EffectWorklist = Rc<RefCell<crate::effect_worklist::Worklist<((usize, String), String)>>>;

type EffectModules<'a> = Rc<RefCell<BTreeMap<(usize, String), (DeclChecker<'a>, BTreeMap<String, Summary>)>>>;

pub struct Typer<'a> {
    pub dc: DeclChecker<'a>,
    pub module: String,
    pub package: String,
    pub aliases: BTreeMap<String, String>,
    pub authority_scope: BTreeSet<String>,
    pub self_type: Option<Type>,
    pub self_mode: String,
    pub ret_type: Option<Type>,
    pub in_try: bool,
    pub ctx: Vec<String>,
    pub arm_types: Vec<Vec<(Type, Token)>>,
    pub loop_labels: Vec<Option<String>>,
    pub give_seen: Vec<bool>,
    pub facts: Facts,
    pub coll_path: Option<String>,
    /// `a.count()` of an `Array[T, N]`, by its name token: N (D-1891)
    pub array_counts: BTreeMap<(usize, usize), Int>,
    /// the `[` of each index read of a `List`, `Array` or `FixedList`, by line and column: its element, at a literal
    /// index, is a place (7.2; D-2369)
    pub element_indexes: std::collections::HashSet<(usize, usize)>,
    /// the receiver's path while a chain's method call is typed, when the receiver is a list's element (7.2; D-2369)
    pub coll_element: Option<String>,
    /// ... as written, for an element at a variable index (D-2545)
    pub coll_element_text: Option<String>,
    /// `declared_type`: a place's type only, its index judged where it is read (D-2545)
    pub declaring: bool,
    /// the index of a marked place, a binding, whose facts `index_proof` reads (D-2545)
    pub index_path: Option<String>,
    pub own: Owners,
    pub depth: i64,
    pub arg_mode: Option<String>,
    pub receiver: Option<(String, String)>,
    pub in_marker: bool,
    pub pending: Option<(String, String, Token)>,
    /// `copy` markers already E-OWN-002, by line and column (D-341)
    pub copy_refused: std::collections::HashSet<(usize, usize)>,
    pub res_stack: Vec<Vec<(String, String)>>,
    pub infer_capture_node: Option<usize>,
    pub capture_probe_node: Option<usize>,
    pub capture_uses: Vec<(String, String, Token)>,
    pub lambda_kind: Vec<String>,
    /// The statement temporaries (R28, X-862): every value a statement makes and has not handed to an owner yet, as
    /// (type, token, block depth, linear, node id, statement); registered where it becomes fresh (`infer`), released
    /// where it is handed on, destroyed at the statement's end and at every exit that leaves it (7.9, 11.3, 10.1).
    pub in_flight: Vec<(Type, Token, i64, bool, usize, u64)>,
    /// temporaries a call, constructor, tuple or record takes once it is made
    pub handing: Vec<usize>,
    /// linear temporaries already reported lost (one record each)
    pub temps_reported: BTreeSet<(usize, usize)>,
    /// The next `expect_type` judges a loan, not a conversion (X-883).
    pub lending: bool,
    /// ... a loan of an existing place, which converts only at the top level (DQ5).
    pub lending_place: bool,
    /// async calls whose future owns a linear value (12.3; D-978)
    pub linear_futures: BTreeSet<(usize, usize)>,
    /// each call's callee token: whether the call is async (12.3; D-987)
    pub call_sites: BTreeMap<(usize, usize), bool>,
    /// pool work native code keeps on the scheduler's thread, named at check time (12.5; X-1451): each call's callee and
    /// argument types, each body's awaits and scopes, and the pool launches (pool_placement.rs)
    pub pool_calls: BTreeMap<(usize, usize), pool_placement::PoolCall<'a>>,
    pub pool_facts: BTreeMap<String, pool_placement::PoolFacts>,
    pub pool_launches: Vec<pool_placement::PoolLaunch<'a>>,
    /// each method call's receiver type, at its name token, and the depth of lambda bodies being typed
    pub pool_receivers: BTreeMap<(usize, usize), Type>,
    pub pool_lambda_depth: usize,
    /// typing a mixin of another module in a class's view (pool_placement.rs `pool_active`)
    pub pool_foreign_view: bool,
    /// a pattern that owns what it matches (an owning `match`, a destructuring `let`), and the arm pattern whose own
    /// catch-all E-MAT-002 already reports: a `_` or `otherwise` there drops a linear value (9.8; D-976)
    pub pattern_owner: (bool, Option<usize>),
    /// the statement whose temporaries are being registered
    pub stmt_tag: u64,
    pub stmt_serial: u64,
    /// the conversion just typed takes its source (a newtype conversion, a member written `owned`)
    pub conversion_takes: bool,
    /// where each statement's records start
    pub stmt_records: HashMap<u64, usize>,
    /// the receiver of the call being typed is a fresh value (D-937)
    pub fresh_receiver: bool,
    /// per postfix chain: whether its value is fresh (D-937)
    pub chain_fresh: HashMap<usize, bool>,
    /// Deferred cleanup charges of the function being typed (R5, X-822).
    pub drops: Option<Drops>,
    /// (declaration, what was done to a value of it) for each analysis that passed DROP_BUDGET, for a record where a
    /// token is (D-2562, D-3051)
    pub drop_overflows: RefCell<Vec<(String, String)>>,
    pub last_closure: Option<ClosureInfo>,
    /// Typing an aspect's argument (a `responses:` map, X-1173).
    /// typing the HTTP kit's own argument of this name (its `responses:` and `failures:` maps; X-1173, X-1182)
    pub kit_argument: Option<String>,
    /// (index token, record index) of a refused map index place, for its `set` correction (D-1675)
    pub map_place_refused: Option<(Token, usize, bool, Type)>,
    pub last_closure_eff: Option<Summary>,
    pub closures: BTreeMap<String, ClosureInfo>,
    pub discharges: Vec<(usize, String)>,
    pub eff: Summary,
    pub fresh: BTreeSet<String>,
    pub editable_params: BTreeSet<String>,
    pub summaries: BTreeMap<String, Summary>,
    /// the summary labels the pass looked up (an incremental check depends on exactly these, DEL-46)
    pub requested: RefCell<BTreeSet<String>>,
    pub storage_substitution: BTreeMap<String, Type>,
    pub storage_calls: BTreeSet<String>,
    pub storage_failed: bool,
    pub storage_expected: Option<Box<Type>>,
    pub web_session_heads: Vec<(DeclChecker<'a>, fortis_di::application::Head)>,
    /// where each call of an issuer's `verifier` (`fortis.security.issuers`) is, (line, column) of its method name,
    /// which `Authenticators.of`'s proof accepts as an API credential (X-1417)
    pub issuer_verifiers: BTreeSet<(usize, usize)>,
    /// the body of the test being typed, which is no declaration's: `Authenticators.of`'s proof follows its locals
    /// (D-2871)
    pub test_block: Option<N<'a>>,
    pub current_label: String,
    /// the body being typed is `pure`: a correction never names `report` (D-926)
    pub current_pure: bool,
    pub call_decl: Option<DeclRef<'a>>,
    pub call_label: String,
    pub final_pass: bool,
    pub reported: BTreeSet<String>,
    pub schema: Option<DeclRef<'a>>,
    pub schema_unknown: bool,
    pub aspect_bindings: BTreeMap<(usize, usize), BTreeMap<String, (String, String)>>,
    pub current_aspects: Vec<N<'a>>,
    pub caps_calls: usize,
    /// the type parameters of the body being typed, and its owner's and its own `where` bounds with arguments (6.10)
    pub tparams_in_scope: BTreeSet<String>,
    /// in a mixin's body, the applying class's type parameters: in scope for the types of values (`self`), but no
    /// name in the body denotes them, as its names resolve in the mixin's declaring module (9.6; D-960)
    pub mixin_hidden: BTreeSet<String>,
    pub where_in_scope: Vec<(String, NamedT)>,
    /// the body's own `X: linear` parameters (6.12, 10.7): each is a linear type inside its body
    pub linear_in_scope: BTreeSet<String>,
    /// a generic class's bounds, for the method call checked next (D-171)
    pub pending_owner_where: Vec<(String, NamedT)>,
    /// constants whose value is being typed (a cycle guard; D-149)
    pub const_stack: BTreeSet<String>,
    pub elaborations: Vec<String>,
    pub defer_depth: i64,
    /// the type of every expression node (and of each postfix step) of the final pass, when `record_types` is set:
    /// the typed IR builder reads it (fortis-mir)
    pub class_pattern_uses: BTreeSet<(usize, usize)>,
    /// each bare variant read from its expected enum (9.7), by position, with that enum's (module, name): the
    /// resolver keeps it declared whether or not the enum is imported, and an import binding the enum is used (D-905)
    pub bare_variant_uses: BTreeMap<(usize, usize), (String, String)>,
    /// those of them that are an operand of `==` or `!=`: only there may the enum be one this module does not import
    pub compared_variants: BTreeSet<(usize, usize)>,
    /// each call argument a coercion converts (8.5; D-3002), as (line, column of its first token, its length in
    /// scalars on that line, the coercion's name as the parameter writes it); a coerced parameter a call leaves to its
    /// default is at the callee's name, and a function with coerced parameters taken as a value at its name, one entry
    /// per coercion, so two at one place are both kept. `fortis view --review` marks them (`fortis_view::coercion_markers`)
    pub coerced_args: BTreeSet<(usize, usize, usize, String)>,
    pub node_types: Option<HashMap<usize, Type>>,
    /// the type a `give`/`recover` value joins, when known
    pub branch_expected: Vec<Option<Type>>,
    /// typing a branch value whose target type is known
    pub branch_target: bool,
    pub record_types: bool,
    pub closure_info: HashMap<usize, ClosureInfo>,
    /// the returned expressions that move a local `let` binding without `move` (`return x`, X-345): the typed IR
    /// builder makes them moves, as it does `return move x`
    pub implicit_moves: BTreeSet<usize>,
    /// the markers the declaration already shows (X-345), by (line, column): an `editable` before a receiver or a
    /// `fn mut` callee whose root may change, and a `move` in `return move x` of a local. The formatter drops them;
    /// the unmarked form is checked exactly as the marked one
    pub redundant_markers: BTreeSet<(usize, usize)>,
    /// the checked-arithmetic regions being typed: their operators' (line, column), the checked ones, and whether one
    /// was rejected with `E-REF-002` (6.4, X-345)
    pub regions: Vec<(BTreeSet<(usize, usize)>, Vec<Token>, bool)>,
    /// typing an interpolation hole, where no `or fail` may stand (3.6)
    pub hole_depth: usize,
    /// typing a constant expression's string: its holes show only constant displays (5.1; D-3111)
    pub const_string: bool,
    /// the constant expressions being typed, where a route group may stand (D-3116)
    pub const_depth: usize,
    /// the first and last token positions of the postfix chain being typed
    pub chain_span: Option<((usize, usize), (usize, usize))>,
    /// the expression whose value `expect_value` judges (D-2960)
    pub expected_value: Option<N<'a>>,
    /// where an argument is a pun, `sku` for `sku: sku` (D-2960)
    pub punned: std::collections::BTreeSet<(usize, usize)>,
    /// the span of the `??` left operand being typed, where an optional is wanted
    pub optional_left: Option<((usize, usize), (usize, usize))>,
    /// (line, column) of every operator typed as the checked operation (6.4, X-345); the IR builder lowers these
    pub checked_ops: BTreeSet<(usize, usize)>,
    /// (line, column) of every operator in a checked region on an integer type with the checked family -> that type,
    /// whose checked operation the operator is (6.4, X-1377); the IR builder names the operation by it
    pub region_types: BTreeMap<(usize, usize), String>,
    /// (line, column) of an arithmetic newtype's operator in a checked region whose construction is checked -> (low,
    /// high, newtype): the region's `x as N` step there (6.9, X-1404), which the IR builder lowers
    pub refine_ops: BTreeMap<(usize, usize), (Option<Int>, Option<Int>, String)>,
    /// an arithmetic newtype expression's span -> its interval (6.9, X-1404)
    pub nt_ivs: HashMap<(usize, usize, usize, usize), iv::Interval>,
    /// the interval of the last arithmetic newtype operation typed (6.9, X-1404)
    pub nt_result_iv: Option<iv::Interval>,
    /// P0 (6.4, 6.13; X-1402): the `as` a handler handles directly, and those of them proved, for `proved_handler`;
    /// and the place types the facts sharpened while a conversion's operand was typed, for its declared type
    pub handled_as: BTreeSet<(usize, usize)>,
    pub p0_conversions: BTreeMap<(usize, usize), (&'static str, Type, Type)>,
    pub sharpened: RefCell<Option<BTreeMap<String, Type>>>,
    /// narrowing a `||` operand: a null test narrows nothing there (R12; X-1402)
    pub or_depth: usize,
    /// the first cut's intervals (X-1402; D-2610): an expression's, by its node, where narrower than its type's, and each
    /// prelude length call's, by its name; `fine_of` reads them, and they decide proofs but never make a type
    pub fine_iv: HashMap<usize, Interval>,
    pub length_calls: BTreeMap<(usize, usize), Interval>,
    pub last_fine: Option<Interval>,
    /// > 0 while typing the arguments of a call the checker could not resolve (D-304)
    pub unresolved_args: usize,
    /// while `unresolved_args` > 0, the order in which each expression was last typed: an unresolved call's argument
    /// list types each expression in it once, never again one typed since the list began (D-2387)
    pub typed_order: HashMap<usize, u64>,
    pub typed_count: u64,
    /// rewrites into the v0.0.2 forms that mean the same, found while typing (X-345; `crate::migrate`)
    pub migrations: Vec<crate::migrate::Edit>,
    /// Retired conversions resolved by identity, for the formatter (X-552).
    pub legacy_conversions: HashMap<(usize, usize), crate::migrate::LegacyConversion>,
    /// (line, column) of the method name of each call resolved to an extension method -> its (module, block, name):
    /// every backend calls that function directly (9.9; X-1403)
    pub extension_calls: HashMap<(usize, usize), (String, usize, String)>,
    /// (import path, name) of each imported extension method a call resolved to: the use of its braced import (9.9)
    pub used_extensions: BTreeSet<(String, String)>,
    /// Checked sources for retired to and validate calls; unknown is never proof of a total rewrite (X-542).
    pub legacy_conversion_sources: HashMap<(usize, usize), Type>,
    /// A call argument whose expected target comes from an inferred type parameter, not a written type.
    pub inferred_conversion_target: bool,
    /// `Int.add(a, b)` and its family by call node: whether the operator form would be unproved (6.4, X-345)
    pub int_calls: HashMap<usize, bool>,
    pub text_integer_parses: BTreeSet<usize>,
    pub refined_integer_validations: BTreeSet<usize>,
    pub guards: Vec<(String, i64, Token)>,
    pub scope_depths: Vec<(String, i64)>,
    /// a launch's token -> the loans its task carries (12.5; X-956)
    pub launch_loans: HashMap<(usize, usize), Vec<Loan>>,
    pub deferred: Vec<(i64, BTreeSet<String>, Token)>,
    /// (block depth, deferred block) registered in the blocks being walked (D-75)
    pub defer_bodies: Vec<(i64, N<'a>)>,
    pub defer_cancellations: BTreeMap<(usize, usize), (bool, BTreeSet<String>)>,
    /// (depth, states) per if-expression branch, match arm and catch block: the states at each `give`/`recover`, after
    /// the cleanup they run (D-76)
    pub exit_frames: Vec<(i64, Vec<Facts>)>,
    /// Beside exit_frames: the observation frame's captured fields at each `give`/`recover` (13; D-1823)
    pub give_captures: Vec<Vec<crate::owners::Ordered<String>>>,
    /// Deferred block position -> (field, state, capture token) for each field it captures (13; D-1449)
    pub defer_captures: BTreeMap<(usize, usize), Vec<(String, String, Option<Token>)>>,
    /// Field -> its latest `capture` statement's field token (13)
    pub capture_tokens: BTreeMap<String, Token>,
    /// The frame at the body's success and failure exits, for its hooks (13; D-1448)
    pub body_exits: (Vec<crate::owners::Ordered<String>>, Vec<crate::owners::Ordered<String>>),
    /// Deferred captures already reported as a second capture (13)
    pub second_captures: BTreeSet<(usize, usize)>,
    /// (label, depth, states, break owners, continue owners) per loop: the states at each `break` (D-72), and the
    /// ownership at each `break` and each `continue`, whose loans are live at the loop's exit (D-362)
    pub break_frames: Vec<(Option<String>, i64, Vec<Facts>, Vec<Owners>, Vec<Owners>)>,
    /// Hidden owned linear remainders: loop depth and item token (D-588).
    pub linear_loops: Vec<(i64, Token)>,
    /// per if-expression branch, match arm and catch block: the loans each `give`/`recover` value carries, handed to
    /// the expression's consumer (7.3; D-355, D-395)
    pub arm_loans: Vec<Vec<Loan>>,
    /// per branch: whether a `give`/`recover` value is one of the function's own (D-389)
    pub arm_owned: Vec<bool>,
    /// the id of each expression node whose value owns a bearing part beside a loan it holds (7.9; D-369)
    pub owned_parts: std::collections::HashSet<usize>,
    /// the bindings that own such a part: a loan drawn from one is a loan of it (D-369, D-388)
    pub part_owners: BTreeSet<String>,
    /// the bindings a tuple or record literal initialised: the function's own value (7.6; D-2979)
    pub built_values: BTreeSet<String>,
    /// the view bindings whose loan an assignment gave them: they may be assigned again (D-3070)
    pub assigned_views: BTreeSet<String>,
    /// the id of each `p ?? v` node whose value may be the bare owned place `p`'s, with `p` (D-357)
    pub coalesced_places: HashMap<usize, String>,
    /// the statements after the one being walked, in its block (D-75)
    pub block_rest: Vec<N<'a>>,
    /// every place whose facts were discarded, in order, for the module check (D-74, D-77)
    pub inval_log: Vec<String>,
    pub catch_bound: Vec<String>,
    pub carried: Vec<Loan>,
    /// temporaries an async call's future lends, until their statement ends (12.3; D-31)
    pub carried_temps: Vec<(Token, usize)>,
    /// calls being checked, innermost last: a temporary is recorded with the depth of the call it is lent to
    pub temporary_values: std::collections::HashSet<usize>,
    pub temporary_borrows: Vec<Token>,
    pub temporary_receiver: bool,
    /// the names the receiver expression of the method call typed next reads (D-1595)
    pub receiver_span: Option<BTreeSet<String>>,
    pub optional_arguments: bool,
    pub optional_scopes: Vec<(BTreeMap<String, (Token, i64)>, Token)>,
    pub call_depth: usize,
    pub use_ok: bool,
    /// expected type of the call about to be checked, consumed by it
    pub pending_call_expected: Option<Type>,
    /// expected type of a chain's last call, copied across at the call itself
    pub result_expected: Option<Type>,
    pub level_values: Vec<BTreeMap<String, (Option<N<'a>>, Env)>>,
    /// the function IR of every body typed in the final pass (fortis-ir adds the control-flow graphs)
    pub ir_out: Vec<crate::journal::FnIr>,
    /// the head tokens of the function being typed (corrections insert modifiers before `func`)
    pub head_toks: Vec<Token>,
    /// making the function being typed `try` would add a record at another use of it, so E-ERR-001 offers no `try `
    /// (D-2012; the Python checker's `try_breaks_a_use`)
    pub try_breaks: bool,
    /// the lambda whose claims are judged is expected as a function type that is not `recovers` (D-2012)
    pub lambda_recovers_breaks: bool,
    /// a binding an `if let` or `while let` lends: (its form, the name, the place), so its messages name the form
    /// written (5.2; X-1414)
    pub if_let_loans: HashMap<String, (String, String, String)>,
    /// the body of the function being typed, and whether that function is `noalloc`, for the marker corrections (D-2012)
    pub head_body: Option<N<'a>>,
    pub head_noalloc: bool,
    /// how often each name is written in the module being typed, and that module's tree (D-2012)
    pub name_uses: BTreeMap<String, usize>,
    pub name_uses_tree: Option<usize>,
    /// the type names written in the module, and its last token, for the `Failure(…)` correction (D-2015)
    pub upper_uses: BTreeSet<String>,
    pub module_last_tok: Option<Token>,
    /// the module's tokens with its interpolation holes', and each one's index by position and text, for the
    /// correction of an associated constant read through a value (X-1318)
    pub path_toks: Vec<Token>,
    pub path_index: HashMap<(usize, usize, String), usize>,
    /// the `fn` (and `mut`) tokens of the lambdas being typed (corrections strengthen a closure's kind)
    pub lambda_toks: Vec<(Token, Option<Token>)>,
    pub hole_trees: Vec<Rc<fortis_syntax::Parsed>>,
    /// each call's callee by its name token's position: (`try`, declared `@ignorable`) (5.5, 14; X-345)
    pub architecture_enabled: bool,
    pub architecture_calls: Vec<crate::architecture::CallFact>,
    pub call_sigs: HashMap<(usize, usize), (bool, bool)>,
    /// `Config.load` sites, by the `load` token's position -> the annotated binding's type (Platform 10.1, X-905)
    pub config_targets: HashMap<(usize, usize), Type>,
    /// the next call checks only its first n arguments: a `Logger` call's message, its fields following (X-907)
    pub call_args_limit: Option<usize>,
    /// typing a test or property body: `or fail` is implied (14, X-345)
    pub test_body: bool,
    /// inside a test or property body, lambdas included: `expect` is allowed (14)
    pub in_test_code: bool,
    /// (line, column) of each snapshot `expect` -> what it compares: `text`, `lines`, `display` (14, X-859)
    pub snapshot_kinds: BTreeMap<(usize, usize), &'static str>,
    /// typing a mixin's body at an application: only the class's exported members (9.6)
    pub mixin_view: Option<String>,
    /// (applying class identity, class name, method name) -> facts for this application (9.6, X-476).
    pub mixin_body_facts: BTreeMap<(String, String, String), MixinBodyFacts>,
    /// Ordinary lexical bodies' inferred effects, shared by this module's foreign mixin applications.
    effect_modules: EffectModules<'a>,
    /// (contract's module, its package, authority name) -> the authority's key, for contracts of other modules (D-2248)
    authority_keys: RefCell<HashMap<(String, String, String), String>>,
    effect_required: Rc<RefCell<BTreeSet<(usize, String)>>>,
    effect_worklist: Option<EffectWorklist>,
    effect_publish_enabled: bool,
    pub summary_evaluations: BTreeMap<(String, Unit), usize>,
    /// False only while seeding a lexical module's ordinary bodies, so mixin applications cannot recurse.
    pub check_mixin_applications: bool,
    /// the `as` binding of a `cases` table being typed, and the types the body expects of each row field (14, D-50.3)
    pub row_name: Option<String>,
    pub row_source_types: BTreeMap<String, Type>,
    pub row_uses: BTreeMap<String, Vec<Type>>,
    /// nodes that `or`, `catch` or `match` consume (14)
    pub consumed_ops: std::collections::HashSet<usize>,
    /// the name-token positions of the calls of a test body with an implied `or fail` (14); the IR builder reads them
    pub implied_fails: BTreeSet<(usize, usize)>,
    /// the first operator of each checked region a test body's arithmetic forms, with an implied `or fail` (14, 6.4)
    pub implied_regions: BTreeSet<(usize, usize)>,
}

impl<'a> Typer<'a> {
    pub fn new(dc: DeclChecker<'a>) -> Typer<'a> {
        let module = dc.module_name.clone();
        let package = dc.package.clone();
        Typer {
            dc,
            module,
            package,
            aliases: BTreeMap::new(),
            authority_scope: BTreeSet::new(),
            self_type: None,
            self_mode: "self".into(),
            ret_type: None,
            in_try: false,
            ctx: vec![],
            arm_types: vec![],
            loop_labels: vec![],
            give_seen: vec![],
            facts: Facts::default(),
            coll_path: None,
            array_counts: BTreeMap::new(),
            element_indexes: Default::default(),
            coll_element: None,
            coll_element_text: None,
            declaring: false,
            index_path: None,
            own: Owners::default(),
            depth: 0,
            arg_mode: None,
            receiver: None,
            in_marker: false,
            pending: None,
            copy_refused: Default::default(),
            res_stack: vec![],
            infer_capture_node: None,
            capture_probe_node: None,
            capture_uses: vec![],
            lambda_kind: vec![],
            in_flight: vec![],
            handing: vec![],
            temps_reported: BTreeSet::new(),
            lending: false,
            lending_place: false,
            linear_futures: BTreeSet::new(),
            call_sites: BTreeMap::new(),
            pool_calls: BTreeMap::new(),
            pool_facts: BTreeMap::new(),
            pool_launches: Vec::new(),
            pool_receivers: BTreeMap::new(),
            pool_lambda_depth: 0,
            pool_foreign_view: false,
            pattern_owner: (false, None),
            stmt_tag: 0,
            stmt_serial: 0,
            conversion_takes: false,
            stmt_records: HashMap::new(),
            fresh_receiver: false,
            chain_fresh: HashMap::new(),
            drops: None,
            drop_overflows: RefCell::new(Vec::new()),
            last_closure: None,
            kit_argument: None,
            map_place_refused: None,
            last_closure_eff: None,
            closures: BTreeMap::new(),
            discharges: vec![],
            eff: Summary::default(),
            fresh: BTreeSet::new(),
            editable_params: BTreeSet::new(),
            summaries: BTreeMap::new(),
            requested: RefCell::new(BTreeSet::new()),
            storage_substitution: BTreeMap::new(),
            storage_calls: BTreeSet::new(),
            storage_failed: false,
            storage_expected: None,
            web_session_heads: vec![],
            issuer_verifiers: BTreeSet::new(),
            test_block: None,
            current_label: String::new(),
            current_pure: false,
            call_decl: None,
            call_label: String::new(),
            extension_calls: HashMap::new(),
            used_extensions: BTreeSet::new(),
            final_pass: true,
            reported: BTreeSet::new(),
            schema: None,
            schema_unknown: false,
            aspect_bindings: BTreeMap::new(),
            current_aspects: vec![],
            caps_calls: 0,
            tparams_in_scope: BTreeSet::new(),
            mixin_hidden: BTreeSet::new(),
            where_in_scope: vec![],
            linear_in_scope: BTreeSet::new(),
            pending_owner_where: vec![],
            const_stack: BTreeSet::new(),
            elaborations: vec![],
            defer_depth: 0,
            class_pattern_uses: BTreeSet::new(),
            bare_variant_uses: BTreeMap::new(),
            compared_variants: BTreeSet::new(),
            coerced_args: BTreeSet::new(),
            node_types: None,
            branch_expected: Vec::new(),
            branch_target: false,
            record_types: false,
            closure_info: HashMap::new(),
            implicit_moves: BTreeSet::new(),
            redundant_markers: BTreeSet::new(),
            regions: Vec::new(),
            hole_depth: 0,
            const_string: false,
            const_depth: 0,
            chain_span: None,
            expected_value: None,
            punned: Default::default(),
            optional_left: None,
            checked_ops: BTreeSet::new(),
            region_types: BTreeMap::new(),
            refine_ops: BTreeMap::new(),
            nt_ivs: HashMap::new(),
            nt_result_iv: None,
            handled_as: BTreeSet::new(),
            p0_conversions: BTreeMap::new(),
            sharpened: RefCell::new(None),
            or_depth: 0,
            fine_iv: HashMap::new(),
            length_calls: BTreeMap::new(),
            last_fine: None,
            unresolved_args: 0,
            typed_order: HashMap::new(),
            typed_count: 0,
            migrations: Vec::new(),
            legacy_conversions: HashMap::new(),
            legacy_conversion_sources: HashMap::new(),
            inferred_conversion_target: false,
            int_calls: HashMap::new(),
            text_integer_parses: BTreeSet::new(),
            refined_integer_validations: BTreeSet::new(),
            guards: vec![],
            scope_depths: vec![],
            launch_loans: HashMap::new(),
            deferred: vec![],
            defer_bodies: vec![],
            defer_cancellations: BTreeMap::new(),
            exit_frames: vec![],
            give_captures: vec![],
            defer_captures: BTreeMap::new(),
            capture_tokens: BTreeMap::new(),
            body_exits: (vec![], vec![]),
            second_captures: BTreeSet::new(),
            break_frames: vec![],
            linear_loops: vec![],
            arm_loans: vec![],
            arm_owned: vec![],
            owned_parts: std::collections::HashSet::new(),
            part_owners: BTreeSet::new(),
            built_values: BTreeSet::new(),
            assigned_views: BTreeSet::new(),
            coalesced_places: HashMap::new(),
            block_rest: vec![],
            inval_log: vec![],
            catch_bound: vec![],
            carried: vec![],
            carried_temps: vec![],
            temporary_values: std::collections::HashSet::new(),
            temporary_borrows: Vec::new(),
            temporary_receiver: false,
            receiver_span: None,
            optional_arguments: false,
            optional_scopes: vec![],
            call_depth: 0,
            use_ok: true,
            pending_call_expected: None,
            result_expected: None,
            level_values: vec![],
            ir_out: vec![],
            head_toks: vec![],
            try_breaks: false,
            lambda_recovers_breaks: false,
            if_let_loans: HashMap::new(),
            head_body: None,
            head_noalloc: false,
            name_uses: BTreeMap::new(),
            name_uses_tree: None,
            upper_uses: BTreeSet::new(),
            module_last_tok: None,
            path_toks: Vec::new(),
            path_index: HashMap::new(),
            lambda_toks: vec![],
            hole_trees: vec![],
            architecture_enabled: false,
            architecture_calls: Vec::new(),
            call_sigs: HashMap::new(),
            config_targets: HashMap::new(),
            call_args_limit: None,
            test_body: false,
            in_test_code: false,
            snapshot_kinds: BTreeMap::new(),
            mixin_view: None,
            mixin_body_facts: BTreeMap::new(),
            effect_modules: Rc::new(RefCell::new(BTreeMap::new())),
            authority_keys: RefCell::new(HashMap::new()),
            effect_required: Rc::new(RefCell::new(BTreeSet::new())),
            effect_worklist: None,
            effect_publish_enabled: true,
            summary_evaluations: BTreeMap::new(),
            check_mixin_applications: true,
            row_name: None,
            row_source_types: BTreeMap::new(),
            row_uses: BTreeMap::new(),
            consumed_ops: std::collections::HashSet::new(),
            implied_fails: BTreeSet::new(),
            implied_regions: BTreeSet::new(),
        }
    }

    // ---- records ----------------------------------------------------------------------
    pub fn rec(&mut self, code: &str, msg: String, rule: &str, tok: &Token, fields: Json) {
        let msg = const_place_message(code, msg, &fields);
        self.dc.rec(code, msg, rule, Some(tok), fields, "violated");
    }

    pub fn typ(&mut self, code: &str, msg: String, tok: &Token, expected: &str, actual: &str, span: &str, rule: &str) {
        self.rec(code, msg, rule, tok, DeclChecker::typ_fields(expected, actual, span));
    }

    pub fn rec_c(&mut self, code: &str, msg: String, rule: &str, tok: &Token, fields: Json, corr: Option<Json>) {
        // no marker can be written on an associated constant, so its record has no correction (7.2; X-1333)
        let corr = if code == "E-OWN-001" && is_const_path(fields.get("place").and_then(|p| p.as_str())) { None } else { corr };
        let msg = const_place_message(code, msg, &fields);
        self.dc.rec_corr(code, msg, rule, Some(tok), fields, "violated", corr);
    }

    /// Insert text before a token: one edit of a correction.
    pub fn insert_before(&self, kind: &str, t: &Token, text: &str) -> Json {
        let f = self.dc.file.clone();
        crate::decls::correction(kind, vec![crate::decls::edit(&f, t.line, t.col, t.col, text)])
    }

    /// The marker a place argument or initialiser needs, as an edit: inserted before the place, or, for a tuple's
    /// element (`t.0`, a place spelt `t[0]` after a marker), the place rewritten so the marked form parses (D-1593).
    pub fn marker_edit(&self, e: N<'a>, tok: &Token, marker: &str, path: &str) -> Json {
        let ts = e.tokens();
        match (ts.first(), ts.last()) {
            (Some(first), Some(last)) if path.contains(".[") && first.line == last.line => {
                let f = self.dc.file.clone();
                // an element at a variable index keeps its index as written (D-2545)
                let place = if path.contains("[*]") { written_tokens(&ts) } else { path.replace(".[", "[") };
                let text = format!("{marker}{place}");
                crate::decls::correction("add the marker", vec![crate::decls::edit(&f, first.line, first.col, crate::decls::tok_end(last), &text)])
            }
            _ => self.insert_before("add the marker", tok, marker),
        }
    }

    /// A modifier inserted into the head of the function being typed, before the first of `before` it has.
    /// Whether making `sig` `try` would add a record elsewhere (10.1; D-2012): its result becomes an outcome at every
    /// call, function value and recursion, which the module names by writing the function's name again (in an
    /// interpolation hole too; D-2052); an exported
    /// function may be called from another module; and a method of a type that implements an interface, or one a mixin
    /// lends, may implement a method that is not `try` (E-TYP-080). The name is judged by spelling, so a same-named
    /// local only withholds the correction, never offers a wrong one (the Python checker's `try_breaks_a_use`).
    pub fn try_breaks_a_use(&self, sig: &crate::decls::Sig, owner: Option<&crate::decls::Decl>) -> bool {
        if sig.exported || self.mixin_view.is_some() || self.name_uses.get(&sig.name).copied().unwrap_or(0) > 1 {
            return true;
        }
        let Some(owner) = owner else { return false };
        !owner.implements.is_empty() || matches!(owner.kind.as_str(), "mixin" | "interface")
            || self.dc.table.implement_blocks.iter().any(|(_, tt, _, _)| self.decl_of(&Type::Named(tt.clone())).is_some_and(|d| d.name == owner.name && d.module == owner.module))
    }

    /// Whether `move` of the local `root` written at `tok` may leave a later use of it (7.5; D-2012), so that a `move `
    /// correction would add E-OWN-020: the name is written again after `tok` in the body being typed (in an
    /// interpolation hole too; D-2052), the argument is in
    /// a loop or a lambda (a later iteration, or a later call, reads it again), or a lambda captures it anywhere in the
    /// body. Judged by spelling over the body's tokens, so a same-named binding only withholds `move `; an argument
    /// outside the body (a woven hook) counts as reused (the Python checker's `moved_local_reused`).
    pub fn moved_local_reused(&self, root: &str, tok: &Token) -> bool {
        let Some(body) = self.head_body else { return true };
        let ts = body.tokens();
        let at = (tok.line, tok.col);
        let (Some(first), Some(last)) = (ts.first(), ts.last()) else { return true };
        if at < (first.line, first.col) || at > (last.line, last.col) {
            return true;
        }
        if crate::typer::expr::with_hole_tokens(ts.iter().copied()).iter().any(|t| t.kind == Kind::Lower && t.text == root && (t.line, t.col) > at) {
            return true;
        }
        for rule in ["forStmt", "whileStmt", "loopStmt", "lambda"] {
            for n in body.find_all(rule) {
                let nts = n.tokens();
                if let (Some(a), Some(b)) = (nts.first(), nts.last()) {
                    if (a.line, a.col) <= at && at <= (b.line, b.col) {
                        return true;
                    }
                }
                if rule == "lambda" && crate::typer::expr::with_hole_tokens(nts.iter().copied()).iter().any(|t| t.kind == Kind::Lower && t.text == root) {
                    return true;
                }
            }
        }
        false
    }

    /// The marker an owned position's correction inserts before a bare place (7.5; D-1895, D-2012): `move ` for a local
    /// not used again, else `copy ` where the type allows and the function is not `noalloc` (a copy of an
    /// ownership-bearing value allocates), else none; `prefer_copy` tries `copy ` first. A parameter (`loan_root`) holds
    /// a loan and owns nothing to move (the Python checker's `ownership_marker`).
    pub fn ownership_marker(&self, path: &str, t: &Type, tok: &Token, loan_root: bool, prefer_copy: bool) -> Option<&'static str> {
        let copy = (self.dc.is_copyable(strip(t)) && !self.head_noalloc).then_some("copy ");
        if prefer_copy && copy.is_some() {
            return copy;
        }
        if !loan_root && !self.moved_local_reused(&root_of(path), tok) {
            return Some("move ");
        }
        copy
    }

    pub fn insert_modifier(&self, kind: &str, word: &str, before: &[&str]) -> Option<Json> {
        let t = self.head_toks.iter().find(|t| before.contains(&t.text.as_str()))?;
        Some(self.insert_before(kind, t, &format!("{word} ")))
    }

    pub fn nam(name: &str, cands: Vec<String>) -> Json {
        Json::obj([("name", Json::str(name)), ("candidates", Json::strs(cands))])
    }

    pub fn nrecords(&self) -> usize {
        self.dc.records.len()
    }
    pub fn truncate_records(&mut self, n: usize) {
        self.dc.records.truncate(n);
    }

    /// The declaration of a named type. A type is known by its identity (package@version and module, LANG-04-04),
    /// computed in the module that declares it, not by a same-named declaration this module happens to import:
    /// `import acme.left.items as left` enters `left.Item`, whose values have type `Item`.
    pub fn decl_of(&self, t: &Type) -> Option<DeclRef<'a>> {
        let t = strip(t);
        match t {
            Type::Refined { .. } | Type::Named(_) => self.dc.resolve_type(t, None),
            _ => None,
        }
    }

    /// Remember an unannotated constant's initialiser type (`module\0name`) for later uses and the IR builder.
    pub fn note_inferred_const(&self, module: &str, name: &str, ty: &Type) {
        if known(ty) {
            self.dc.sess.inferred_consts.borrow_mut().insert(format!("{module}\0{name}"), ty.clone());
        }
    }

    pub fn inferred_const(&self, module: &str, name: &str) -> Option<Type> {
        self.dc.sess.inferred_consts.borrow().get(&format!("{module}\0{name}")).cloned()
    }

    pub fn foreign(&self, d: &Decl<'a>) -> bool {
        d.module != self.module
    }

    // ---- visibility (4.4) -------------------------------------------------------------
    pub fn member_visible(&self, d: &Decl<'a>, member: &str) -> bool {
        if let Some(f) = d.fields.get(member) {
            if f.1 {
                return true;
            }
        } else if let Some(m) = d.methods.get(member) {
            if m.exported {
                return true;
            }
        } else if d.constants.contains(member) && (d.kind == "class" || d.kind == "enum") {
            // an associated constant is private unless marked `export` (4.4; X-1318, D-2073)
            if d.exported_consts.contains(member) {
                return true;
            }
        } else {
            // A contributed method retains its visibility on the applying class. The absence of a method
            // in the class's own declarations does not make a private mixin implementation public (4.4, 9.6).
            let provided = d.mixins.iter().filter_map(|mx| self.dc.resolve_named(mx, None))
                .filter_map(|md| md.methods.get(member).cloned()).last();
            match provided {
                Some(m) if !m.exported => {},
                _ => return true,
            }
        }
        for iface in &d.implements {
            if let Some(id) = self.dc.resolve_named(iface, None) {
                if id.methods.contains(member) || id.constants.contains(member) {
                    return true;
                }
            }
            if iface.interface_key() == "Abandonable" && member == "abandon" {
                return true;
            }
        }
        // A requirement grants this mixin access to its applying class's method. It neither exports that
        // method to foreign callers nor grants another mixin access through a sibling's requirement (9.6).
        let owner = self.self_type.as_ref().and_then(|t| self.decl_of(t));
        if owner.as_ref().map_or(false, |o| o.name == d.name && o.type_identity() == d.type_identity()) {
            if let Some(md) = self.mixin_view.as_ref().and_then(|name| self.dc.table.get(name)) {
                if md.kind == "mixin" && md.module == self.module && md.methods.contains(&format!("requires:{member}")) {
                    return true;
                }
            }
        }
        false
    }

    pub fn check_member(&mut self, d: &Decl<'a>, member: &str, tok: &Token, what: &str) {
        // The public `where` overloads also have fortisData names. Only private
        // storage helpers require an authenticated generated call site (D-1235).
        if d.model_key.is_some() && member.starts_with("fortisData")
            && d.methods.get(member).is_some_and(|sig| !sig.exported)
            && !fortis_di::models::codec_line_allowed(&self.dc.file,tok)
            && self.dc.off_the_wire(&crate::decls::named_of_decl(d, vec![])).is_some() {
            self.typ("E-TYP-090", "a password model's storage codec is available only to generated storage operations".into(), tok,
                "a generated storage operation", "authored access", member, "LANG-06-10");
        }
        // a mixin body sees only the exported members of the class it is applied to, in the same module too (9.6)
        let through_mixin = self.mixin_view.is_some() && self.self_type.as_ref().and_then(|t| self.decl_of(t)).map_or(false, |owner| owner.name == d.name && owner.type_identity() == d.type_identity());
        if (self.foreign(d) || through_mixin) && !self.member_visible(d, member) && !fortis_syntax::blocks::privileged(tok, &d.module, &d.name, member) {
            let mut cands: Vec<String> = d.fields.iter().filter(|(_, v)| v.1).map(|(k, _)| k.clone()).collect();
            cands.sort();
            let mut ms: Vec<String> = d.methods.iter().filter(|(_, s)| s.exported).map(|(k, _)| k.clone()).collect();
            ms.sort();
            cands.extend(ms);
            cands.extend(d.exported_consts.iter().cloned());
            self.rec(
                "E-NAM-004",
                if through_mixin { format!("{what} `{member}` of {} is not exported; a mixin ({}) sees only the exported members of {} (9.6)", d.name, self.mixin_view.clone().unwrap_or_default(), d.name) } else { format!("{what} `{member}` of {} is not exported; {} is declared in {}", d.name, d.name, d.module) },
                if what != "field" { "LANG-04-09" } else { "LANG-09-02" },
                tok,
                Self::nam(member, cands),
            );
        }
    }

    // ---- the interval domain (6.3) ------------------------------------------------------
    pub fn path_of_place(&self, pl: N<'a>) -> String {
        let ts = pl.direct_tokens();
        let mut parts = vec![ts[0].text.clone()];
        for k in pl.kids().into_iter().skip(1) {
            match k {
                C::N(n) if n.name() == "memberName" => parts.push(n.tokens()[0].text.clone()),
                C::T(t) if t.kind == Kind::Int => parts.push(format!("[{}]", t.text)),
                // an element at a variable index may be any element of its list (7.2, 7.3; D-2545)
                C::T(t) if t.kind == Kind::Lower => parts.push("[*]".into()),
                _ => {}
            }
        }
        parts.join(".")
    }

    /// Is `e` exactly `move place`: a value its owner gives up, with no call after it (7.6, DQ4)?
    pub fn moved_place_expr(e: N<'a>) -> bool {
        const PASS: &[&str] = &[
            "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr",
        ];
        let mut e = e;
        loop {
            let kids = e.kids();
            if PASS.contains(&e.name()) && kids.len() == 1 {
                match kids[0] {
                    C::N(k) => e = k,
                    C::T(_) => return false,
                }
                continue;
            }
            if e.name() != "markerExpr" || kids.len() != 2 {
                return false;
            }
            return matches!(kids[0], C::N(m) if m.tokens().iter().map(|t| t.text.as_str()).collect::<Vec<_>>() == ["move"]);
        }
    }

    pub fn path_of_expr(&self, e: Option<N<'a>>) -> Option<String> {
        let e = e?;
        let n = e.name();
        let kids = e.kids();
        const PASS: &[&str] = &[
            "constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr",
            "exprStmt",
        ];
        if PASS.contains(&n) && kids.len() == 1 {
            return match kids[0] {
                C::N(k) => self.path_of_expr(Some(k)),
                C::T(_) => None,
            };
        }
        if n == "place" {
            return Some(self.path_of_place(e));
        }
        if n == "markerExpr" && kids.len() == 2 {
            return e.find("place").map(|p| self.path_of_place(p));
        }
        if n == "primaryExpr" {
            if kids.len() == 1 {
                if let C::T(t) = kids[0] {
                    if t.kind == Kind::Lower || t.text == "self" {
                        return Some(t.text.clone());
                    }
                }
            }
            if kids.len() == 3 && kids[0].text_is("(") {
                return self.path_of_expr(kids[1].node());
            }
            return self.assoc_const_path(e);
        }
        if n == "postfixExpr" {
            let mut root = self.path_of_expr(kids[0].node())?;
            for pf in &kids[1..] {
                let k = pf.node().map(|p| p.kids()).unwrap_or_default();
                if !k.is_empty() && k[0].text_is(".") && k.len() > 1 && k[1].is("memberName") {
                    root = format!("{root}.{}", k[1].node().unwrap().tokens()[0].text);
                } else if let (true, Some(C::T(t))) = (!k.is_empty() && k[0].text_is("."), k.get(1).copied()) {
                    if t.kind != Kind::Int {
                        return None;
                    }
                    // a tuple's element is a place, spelt as `place` spells `t[0]` (7.2; D-1593)
                    root = format!("{root}.[{}]", t.text);
                } else {
                    return None;
                }
            }
            return Some(root);
        }
        None
    }

    /// The place path of an element read, `ts[0]`, `grid[0][1]`, `ts[0].name`, `self.items[2]`, and at a variable index
    /// `ts[i]`, whose index is `[*]` (the owner's decision of 9 December; X-1380, D-2545): a place of 7.2 (X-711) that
    /// `path_of_expr`, which the loan and fact rules read, leaves out. The marker rule of 7.5 asks the same marker of it
    /// as of a field path or a tuple's element (D-2369; checker/typer.py `element_place`). None for any other
    /// expression: an element of a `ListView` or of a call's result is a value.
    pub fn element_place(&self, e: Option<N<'a>>) -> Option<String> {
        let e = e?;
        let n = e.name();
        let kids = e.kids();
        const PASS: &[&str] = &[
            "constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr",
            "exprStmt",
        ];
        if PASS.contains(&n) && kids.len() == 1 {
            return self.element_place(kids[0].node());
        }
        if n == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
            return self.element_place(kids[1].node());
        }
        if n != "postfixExpr" {
            return None;
        }
        let mut root = self.path_of_expr(kids[0].node())?;
        let mut indexed = false;
        for pf in &kids[1..] {
            let k = pf.node().map(|p| p.kids()).unwrap_or_default();
            if k.len() > 1 && k[0].text_is(".") && k[1].is("memberName") {
                root = format!("{root}.{}", k[1].node().unwrap().tokens()[0].text);
            } else if let (true, Some(C::T(t))) = (k.len() > 1 && k[0].text_is("."), k.get(1).copied()) {
                if t.kind != Kind::Int {
                    return None;
                }
                root = format!("{root}.[{}]", t.text);
            } else if let Some(C::T(open)) = k.first().copied().filter(|c| c.text_is("[")) {
                if !self.element_indexes.contains(&(open.line, open.col)) {
                    return None;
                }
                let ix = pf.node().and_then(|p| p.find("expr")).map(|x| x.tokens()).unwrap_or_default();
                // an element at a variable index is a place for a marker too (7.2; D-2545)
                let at = if ix.len() == 1 && ix[0].kind == Kind::Int { ix[0].text.clone() } else { "*".into() };
                root = format!("{root}.[{at}]");
                indexed = true;
            } else {
                return None;
            }
        }
        indexed.then_some(root)
    }

    /// The place path of `e` where it is an element at a literal index whose type asks a marker of an owned position
    /// (7.2, 7.5; D-2369), else None. A function, or an optional one, is not asked: every backend holds such an element
    /// bound without a marker as `alias` holds it, and its collection alone destroys it, so a loan of it and a copy are
    /// one value (7.9; D-2300, X-1380, for review). checker/typer.py's `unmarked_element`.
    pub fn unmarked_element(&self, e: Option<N<'a>>, t: &Type) -> Option<String> {
        if self.element_asks_marker(t) { self.element_place(e) } else { None }
    }

    /// Whether a list's element of type `t` asks a marker of an owned position: an ownership-bearing type other than a
    /// function or an optional one (D-2300; X-1380). checker/typer.py's `element_asks_marker`.
    pub fn element_asks_marker(&self, t: &Type) -> bool {
        if !self.is_bearing(t) || t.is_loan() {
            return false;
        }
        let mut s = strip(t);
        while let Type::Optional(inner) = s {
            s = strip(inner);
        }
        !matches!(s, Type::Fn { .. })
    }

    /// `epath` extended by one postfix of a chain, while the chain is a list's element or a path through one (7.2;
    /// D-2369): a member, a tuple's element, an index read (`[*]` at a variable index, D-2545); None for anything else.
    /// checker/typer.py's `element_step`.
    pub fn element_step(&self, epath: &str, pf: N<'a>) -> Option<String> {
        let k = pf.kids();
        if k.len() > 1 && k[0].text_is(".") && k[1].is("memberName") {
            return Some(format!("{epath}.{}", k[1].node()?.tokens()[0].text));
        }
        if let (true, Some(C::T(t))) = (k.len() > 1 && k[0].text_is("."), k.get(1).copied()) {
            return (t.kind == Kind::Int).then(|| format!("{epath}.[{}]", t.text));
        }
        if let Some(C::T(open)) = k.first().copied().filter(|c| c.text_is("[")) {
            if self.element_indexes.contains(&(open.line, open.col)) {
                let ix = pf.find("expr").map(|x| x.tokens()).unwrap_or_default();
                let at = if ix.len() == 1 && ix[0].kind == Kind::Int { ix[0].text.clone() } else { "*".into() }; // D-2545
                return Some(format!("{epath}.[{at}]"));
            }
        }
        None
    }

    /// E-OWN-001 for an ownership-bearing element at a literal index supplied without a marker to `what`, a position
    /// whose rule for a place asks one (7.5; D-2369). The list keeps its element, so `move` takes nothing out of it
    /// (E-OWN-040): the correction is `copy ` where the type is Copyable and the function is not `noalloc`, else
    /// `alias ` where the position keeps a loan (`loan` is "alias", a `let`), else none, and the message names the loan
    /// the position may take instead (`loan`, a `from` result's). checker/typer.py's `element_marker`.
    pub fn element_marker(&mut self, e: N<'a>, path: &str, t: &Type, what: &str, loan: &str) {
        let variable = path.contains("[*]");
        let shown = if variable { written_tokens(&e.tokens()) } else { path.replace(".[", "[") };
        let copyable = self.dc.is_copyable(strip(t));
        let mut ways: Vec<String> = vec![];
        if copyable {
            ways.push(format!("`copy {shown}`"));
        }
        if loan == "alias" {
            ways.push(format!("`alias {shown}`"));
        }
        if loan == "from" {
            ways.push(format!("a `from` signature with `alias {shown}`"));
        }
        let mut told = if ways.is_empty() {
            format!("{} is not Copyable, so only taking the element out of the list (`pop`) gives a value of its own", strip(t).show())
        } else {
            format!("write {}", ways.join(" or "))
        };
        let simple = !variable || simple_indexes(e);
        if !simple {
            told = format!("bind its index first (`let j = …`), then mark the element read through `j`: {told}"); // X-1380
        }
        let list = path[..path.find(".[").unwrap_or(path.len())].to_string();
        let t0 = ftok(e).clone();
        let corr = if !simple {
            None
        } else if copyable && !self.head_noalloc {
            Some(self.marker_edit(e, &t0, "copy ", path))
        } else if loan == "alias" {
            Some(self.marker_edit(e, &t0, "alias ", path))
        } else {
            None
        };
        self.rec_c(
            "E-OWN-001",
            format!("{what}: `{shown}` is an existing ownership-bearing place, kept by the list `{list}`: {told}"),
            "LANG-07-01",
            &t0,
            Json::obj([("place", Json::str(&shown)), ("conflict", Json::str("marker required")), ("spans", Json::str(&shown)), ("loan_region", Json::str(""))]),
            corr,
        );
    }

    /// `Type.name` naming an associated constant is an immutable place, as a module constant's name is (7.2, 9.3;
    /// X-1333): its path is the read as written (`Box.h`, `boxes.Box.h`), so a write through it, an `editable` receiver
    /// or loan and a transfer without a marker are E-OWN-001 as for `h` (checker/typer.py `assoc_const_path`). None for
    /// any other primary.
    pub fn assoc_const_path(&self, e: N<'a>) -> Option<String> {
        let kids = e.kids();
        if kids.len() != 3 || !kids[0].is("typeRef") || !kids[2].is("memberName") {
            return None;
        }
        let tr = kids[0].node()?;
        if tr.find("typeArgs").is_some() || tr.find("refinement").is_some() {
            return None;
        }
        let rts = tr.direct_tokens();
        let d = if rts[0].kind == Kind::Lower {
            if rts.len() == 3 { self.dc.table.get(&format!("{}.{}", rts[0].text, rts[2].text)) } else { None }
        } else if self.tparams_in_scope.contains(&rts[0].text) {
            None
        } else {
            self.dc.table.get(&rts[0].text)
        }?;
        let m = kids[2].node()?.tokens()[0].text.clone();
        if (d.kind != "class" && d.kind != "enum") || !d.constants.contains(&m) {
            return None;
        }
        let written: Vec<&str> = rts.iter().map(|t| t.text.as_str()).filter(|t| *t != ".").collect();
        Some(format!("{}.{m}", written.join(".")))
    }

    pub fn interval_of(&self, t: &Type) -> Option<Interval> {
        int_bounds(strip(t))
    }

    pub fn fact_type(&self, path: Option<&str>, mut t: Type) -> Type {
        let path = match path {
            Some(p) => p,
            None => return t,
        };
        for _ in 0..self.facts.present.get(path).copied().unwrap_or(0) {
            if let Type::Optional(i) = strip(&t) { t = (**i).clone(); }
        }
        let s = strip(&t).clone();
        if let Some(&(lo, hi)) = self.facts.ints.get(path) {
            if self.interval_of(&s).is_some() {
                let base = match &s {
                    Type::Refined { base, .. } => base.clone(),
                    Type::Named(n) => n.clone(),
                    _ => return t,
                };
                if let Some(log) = self.sharpened.borrow_mut().as_mut() {
                    log.entry(path.to_string()).or_insert_with(|| t.clone()); // the place's type before the facts (P0, X-1402)
                }
                return refined(base, Some(lo), Some(hi), "range");
            }
        }
        t
    }

    pub fn is_int(&self, t: &Type) -> bool {
        self.interval_of(t).is_some()
    }

    pub fn ref_(&mut self, code: &str, msg: String, tok: &Token, status: &'static str, required: &str, proved: &str, widening: &str) {
        self.rec(code, msg, "LANG-06-02", tok, Json::obj([("required_range", Json::str(required)), ("proved_interval", Json::str(proved)), ("widening_point", Json::str(widening))]));
        if let Some(r) = self.dc.records.last_mut() {
            r.status = status;
        }
    }

    pub fn show_iv(i: Option<Interval>) -> String {
        match i {
            None => "?".into(),
            Some((a, b)) => format!("[{a}, {b}]"),
        }
    }

    pub fn set_fact(&mut self, path: Option<&str>, t: &Type) {
        self.set_fact_of(path, t, None);
    }

    /// `set_fact`, with the first cut's interval of `node`, the assigned expression, where it is narrower (X-1402;
    /// D-2610). checker/typer.py's `set_fact`.
    pub fn set_fact_of(&mut self, path: Option<&str>, t: &Type, node: Option<N<'a>>) {
        let path = match path {
            Some(p) => p,
            None => return,
        };
        self.inval_log.push(path.to_string());
        self.facts.invalidate(path);
        if let Some(i) = self.interval_of(t) {
            self.facts.ints.insert(path.to_string(), i);
            if node.is_some() {
                let f = self.fine_of(node, t);
                self.facts.refine(path, f);
            }
        }
        if !path.contains('[') {
            self.part_facts(path, strip(t));
        }
    }

    /// `t`, the type of the place `path`, with each integer part narrowed to the interval its place's fact gives
    /// (`p.[0]`, `r.n`): what a binding that copies the value or takes it apart knows of its parts (6.3; D-2570).
    /// checker/typer.py's `with_part_facts`.
    pub fn with_part_facts(&self, path: Option<&str>, t: &Type) -> Type {
        // a list's element: no part of it is a place with facts
        let Some(path) = path.filter(|p| !p.contains('[')) else { return t.clone() };
        self.parts_with_facts(path, t)
    }

    fn parts_with_facts(&self, path: &str, t: &Type) -> Type {
        match strip(t) {
            Type::Tuple(items) => Type::Tuple(items.iter().enumerate().map(|(k, x)| self.parts_with_facts(&format!("{path}.[{k}]"), x)).collect()),
            Type::Record(fields) => Type::Record(fields.iter().map(|(k, x)| (k.clone(), self.parts_with_facts(&format!("{path}.{k}"), x))).collect()),
            _ if self.facts.ints.contains_key(path) => self.fact_type(Some(path), t.clone()),
            _ => t.clone(),
        }
    }

    /// The interval of each integer part of a tuple or record value assigned to a place is a fact of that part's place
    /// (`p.[0]`, `r.n`), as an integer place's is (6.3): `let r = { n: 1 }` binds a `{ n: Int }` whose `r.n` is 1
    /// until the place is written (D-2570). checker/typer.py's `part_facts`.
    fn part_facts(&mut self, path: &str, t: &Type) {
        let parts: Vec<(String, Type)> = match t {
            Type::Tuple(items) => items.iter().enumerate().map(|(k, x)| (format!("{path}.[{k}]"), x.clone())).collect(),
            Type::Record(fields) => fields.iter().map(|(k, x)| (format!("{path}.{k}"), x.clone())).collect(),
            _ => return,
        };
        for (sub, x) in parts {
            let x = strip(&x).clone();
            if matches!(&x, Type::Refined { kind, .. } if kind == "exact" || kind == "range") {
                if let Some(i) = self.interval_of(&x) {
                    self.facts.ints.insert(sub.clone(), i);
                }
            }
            self.part_facts(&sub, &x);
        }
    }

    /// The first cut's interval of the expression `node` of type `t` (X-1402; D-2610): its own where recorded (an
    /// arithmetic result, `fine_iv`), a place's first-cut fact, or a prelude length call's [0, LEN_MAX], always within the
    /// type's interval; else the type's. Types keep v1.0's intervals, so what is stored or inferred from a value is what
    /// v1.0 inferred, and these decide only the proofs the value meets. checker/typer.py's `fine_of`.
    pub fn fine_of(&self, node: Option<N<'a>>, t: &Type) -> Option<Interval> {
        let base = self.interval_of(t)?;
        let Some(node) = node else { return Some(base) };
        match self.fine_lookup(node) {
            Some(f) => Some(iv::meet(f, base).unwrap_or(base)),
            None => Some(base),
        }
    }

    /// The first cut's interval recorded for `node`, through parentheses and the grammar's single-child rules: an
    /// arithmetic result's, a place's fact, or a prelude length call's; None when there is none.
    pub fn fine_lookup(&self, node: N<'a>) -> Option<Interval> {
        let mut n = node;
        loop {
            if let Some(f) = self.fine_iv.get(&n.id()) {
                return Some(*f);
            }
            if let Some(path) = self.path_of_expr(Some(n)) {
                return self.facts.fine_at(&path);
            }
            let kids = n.kids();
            if n.name() == "postfixExpr" && kids.len() > 1 {
                let mn = kids.last().and_then(|k| k.node()).and_then(|k| k.find("methodCall")).and_then(|m| m.find("memberName"))?;
                let t = mn.tokens()[0];
                return self.length_calls.get(&(t.line, t.col)).copied();
            }
            if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                n = kids[1].node()?;
            } else if kids.len() == 1 {
                n = kids[0].node()?;
            } else {
                return None;
            }
        }
    }

    /// `t` narrowed to the first cut's interval of `node`, for a proof against a declared type only (X-1402): the
    /// refinement the value must meet (E-REF-001). It is never stored. checker/typer.py's `fine_type`.
    pub fn fine_type(&self, node: Option<N<'a>>, t: &Type) -> Type {
        let s = strip(t).clone();
        let (Some(i), Some(f)) = (self.interval_of(&s), self.fine_of(node, t)) else { return t.clone() };
        if f == i {
            return t.clone();
        }
        match &s {
            Type::Refined { base, kind, .. } if kind == "range" || kind == "exact" => refined(base.clone(), Some(f.0), Some(f.1), "range"),
            Type::Named(n) => refined(n.clone(), Some(f.0), Some(f.1), "range"),
            _ => t.clone(),
        }
    }

    /// R12 (X-1402): v1.0's state `plain`, where a `||` narrows nothing, with the first cut's facts of `narrowed`, the
    /// same state narrowed by the disjuncts, and the length facts `narrowed` holds: no type is inferred from them
    /// (D-2610). checker/typer.py's `overlay`.
    pub fn overlay(plain: &Facts, narrowed: &Facts) -> Facts {
        let mut out = plain.clone();
        let keys: BTreeSet<String> = narrowed.ints.keys().chain(narrowed.fine.keys()).cloned().collect();
        for k in keys {
            out.refine(&k, narrowed.fine_at(&k));
        }
        out.below = narrowed.below.clone();
        out
    }

    pub fn assigned_places(&self, block: N<'a>) -> BTreeSet<String> {
        self.writes_in(block).into_iter().filter(|o| !o.is_empty()).collect()
    }

    /// Every place the node assigns or loans exclusively, in order and with repeats. A lambda body is a separate
    /// activation and is not entered: the lambda writes outside itself only through its `editable` captures, which count
    /// as writes where it is made; a marked use of a closure binding counts its `editable` captures as written there; an
    /// interpolation hole is an expression evaluated where its string is (3.6), so its writes count there.
    pub fn writes_in(&self, node: N<'a>) -> Vec<String> {
        let mut out = Vec::new();
        for c in node.kids() {
            out.extend(self.writes_of(c));
        }
        out
    }

    /// The writes of one child: the node itself (see `writes_in`), then what it contains.
    pub fn writes_of(&self, c: C<'a>) -> Vec<String> {
        let mut out = Vec::new();
        let c = match c {
            C::T(tk) => {
                if tk.kind == Kind::Str && tk.text.contains("${") {
                    for (k, src) in expr::hole_sources(tk).into_iter().enumerate() {
                        if let Some(p) = expr::hole_tree_at(tk, k, &src) {
                            out.extend(self.writes_of(C::N(N::new(&p.root, &p.toks))));
                        }
                    }
                }
                return out;
            }
            C::N(n) => n,
        };
        {
            match c.name() {
                "lambda" => {
                    if let Some(cl) = c.find("captureList") {
                        for cap in cl.find_all("capture") {
                            if let Some(pl) = cap.find("place") {
                                if ftok(cap).text == "editable" {
                                    out.push(self.path_of_place(pl));
                                }
                            }
                        }
                    }
                    return out;
                }
                "assignStmt" => {
                    if let Some(p) = c.find("place") {
                        out.push(self.path_of_place(p));
                    }
                }
                "markerExpr" => {
                    if let Some(p) = self.marked_path(c) {
                        if let Some(info) = self.closures.get(&root_of(&p)) {
                            for (cp, cm) in &info.captures {
                                if cm == "editable" {
                                    out.push(cp.clone());
                                }
                            }
                        }
                        if c.tokens()[0].text == "editable" {
                            out.push(p);
                        }
                    }
                }
                _ => {}
            }
            out.extend(self.writes_in(c));
        }
        out
    }

    /// The place a marker loans: in `editable p.m(...)` the greedy place took the method name, so the loaned place is the
    /// receiver `p` (D-71: `editable xs.pop()` loans `xs`, not a place `xs.pop`).
    pub fn marked_path(&self, m: N<'a>) -> Option<String> {
        let pl = m.find("place")?;
        let kids = m.kids();
        let members: Vec<N<'a>> = pl.child_nodes("memberName");
        if kids.len() > 2 && kids[2].text_is("(") && !members.is_empty() {
            let mut parts = vec![pl.direct_tokens()[0].text.clone()];
            for k in &members[..members.len() - 1] {
                parts.push(k.tokens()[0].text.clone());
            }
            return Some(parts.join("."));
        }
        Some(self.path_of_place(pl))
    }

    /// Every `move` marker the node contains, in source order: the moved place and the marker's token. A lambda body
    /// is a separate activation and is not entered; an interpolation hole is an expression evaluated where its string
    /// is (3.6), so its markers count there; `match move p` moves `p` as a marker does (9.8). Bindings an arm's
    /// pattern makes are fresh on every evaluation, so moves of them do not count (the `skip` names).
    pub fn move_markers(&self, node: N<'a>) -> Vec<(String, Token)> {
        let mut out = Vec::new();
        for c in node.kids() {
            self.move_markers_of(c, &mut out, &BTreeSet::new());
        }
        out
    }

    fn move_markers_of(&self, c: C<'a>, out: &mut Vec<(String, Token)>, skip: &BTreeSet<String>) {
        let n = match c {
            C::T(tk) => {
                if tk.kind == Kind::Str && tk.text.contains("${") {
                    for (k, src) in expr::hole_sources(tk).into_iter().enumerate() {
                        if let Some(p) = expr::hole_tree_at(tk, k, &src) {
                            self.move_markers_of(C::N(N::new(&p.root, &p.toks)), out, skip);
                        }
                    }
                }
                return;
            }
            C::N(n) => n,
        };
        if n.name() == "lambda" {
            return;
        }
        if n.name() == "markerExpr" && n.tokens()[0].text == "move" {
            if let Some(p) = self.marked_path(n) {
                if !skip.contains(&root_of(&p)) {
                    out.push((p, n.tokens()[0].clone()));
                }
            }
            return;
        }
        if n.name() == "matchExpr" {
            let kids = n.kids();
            if let Some(mt) = kids.iter().find_map(|k| match *k {
                C::T(t) if t.text == "move" => Some((*t).clone()),
                _ => None,
            }) {
                let scrut = kids.iter().filter_map(|k| k.node()).find(|k| k.name() == "expr" || k.name() == "place");
                let sp = match scrut {
                    Some(s) if s.name() == "place" => Some(self.path_of_place(s)),
                    other => self.path_of_expr(other),
                };
                if let Some(p) = sp {
                    if !skip.contains(&root_of(&p)) {
                        out.push((p, mt));
                    }
                }
            }
            let mut inner = skip.clone();
            for arm in n.child_nodes("matchArm") {
                for pat in arm.child_nodes("pattern") {
                    for t in pat.tokens() {
                        if t.kind == Kind::Lower {
                            inner.insert(t.text.clone());
                        }
                    }
                }
            }
            for k in kids {
                self.move_markers_of(k, out, &inner);
            }
            return;
        }
        for k in n.kids() {
            self.move_markers_of(k, out, skip);
        }
    }

    /// A deferred body's effect on the facts where it runs (D-75): every place it assigns or loans exclusively loses its
    /// facts, except that a place written once in the body, by a top-level `place = <integer literal>` (or its negation)
    /// with no other write to it, a prefix of it or a field of it, holds the literal afterwards (the body has no exits,
    /// E-DEF-001).
    pub fn deferred_effects(&mut self, facts: &mut Facts, blk: N<'a>) {
        let writes: Vec<String> = self.writes_in(blk).into_iter().filter(|w| !w.is_empty()).collect();
        let places: BTreeSet<String> = writes.iter().cloned().collect();
        for p in &places {
            self.inval_log.push(p.clone());
            facts.invalidate(p);
        }
        for st in blk.child_nodes("statement") {
            let Some(C::N(inner)) = st.kid(0) else { continue };
            if inner.name() != "assignStmt" {
                continue;
            }
            let Some(pl) = inner.find("place") else { continue };
            let path = self.path_of_place(pl);
            let ets = inner.find("expr").map(|e| e.tokens()).unwrap_or_default();
            // the literal holds only if this is the body's one write to the place, a prefix of it or a field of it
            if path.is_empty() || writes.iter().filter(|q| iv::overlaps(q, &path)).count() != 1 || !inner.direct_tokens().iter().any(|t| t.text == "=") {
                continue;
            }
            let negated = ets.len() == 2 && ets[0].text == "-";
            let lit = if negated { &ets[1..] } else { &ets[..] };
            if lit.len() == 1 && lit[0].kind == fortis_syntax::lexer::Kind::Int {
                let mut i = self.interval_of(&crate::literals::literal_type(lit[0]));
                if negated {
                    i = i.and_then(|i| iv::arith("-", (0, 0), i, 64));
                }
                if let Some(i) = i {
                    facts.ints.insert(path, i);
                }
            }
        }
    }

    /// The state at an exit that leaves every block deeper than `depth`: their pending deferred bodies run (D-75).
    pub fn cleanup_state(&mut self, depth: i64) -> Facts {
        let mut s = self.facts.clone();
        let bodies: Vec<(i64, N<'a>)> = self.defer_bodies.iter().rev().cloned().collect();
        for (d, blk) in bodies {
            if d > depth {
                self.deferred_effects(&mut s, blk);
            }
        }
        s
    }

    /// Type a condition and return (true state, false state, exact): the condition's effects are applied once, from the
    /// state before it, and both states carry them (D-73).
    pub fn condition_states(&mut self, cond: N<'a>, env: &Env) -> (Facts, Facts, bool) {
        let pre = self.facts.clone();
        self.condition(cond, env);
        self.facts = pre;
        self.narrow(cond, env)
    }

    /// (facts when true, facts when false, whether the false side is the exact negation).
    pub fn narrow(&mut self, cond: N<'a>, env: &Env) -> (Facts, Facts, bool) {
        let base = self.facts.clone();
        let n = cond.name();
        let kids = cond.kids();
        const PASS: &[&str] = &[
            "constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr",
            "postfixExpr", "exprStmt",
        ];
        if PASS.contains(&n) && kids.len() == 1 {
            if let C::N(k) = kids[0] {
                return self.narrow(k, env);
            }
            return (base.clone(), base, false);
        }
        if n == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
            return self.narrow(kids[1].node().unwrap(), env);
        }
        if n == "orExpr" && kids.len() > 1 {
            return self.or_states(cond, base, env);
        }
        if n == "andExpr" && kids.len() > 1 {
            // each conjunct is narrowed in the state where the earlier ones held, with its own effects; the expression is
            // false when some conjunct is false, so the false state joins each conjunct's false state (D-73)
            let mut t = base.clone();
            let mut falses: Vec<Facts> = vec![];
            for k in kids.iter().step_by(2) {
                self.facts = t;
                let (y, f, _) = self.narrow(k.node().unwrap(), env);
                t = y;
                falses.push(f);
            }
            self.facts = base.clone();
            return (t, if iv::fault("and-restore") { base } else { Facts::join_all(&falses) }, false);
        }
        if (n == "equalityExpr" || n == "relationalExpr") && kids.len() == 3 {
            let op = kids[1].tok().unwrap().text.clone();
            let mut lp = self.path_of_expr(kids[0].node());
            let rp = self.path_of_expr(kids[2].node());
            let before = self.nrecords();
            let lt = self.infer_c(kids[0], env, None);
            let mark = self.inval_log.len();
            let want = self.enum_operand(&lt); // `s == Error` (9.7, X-345)
            let rt = self.infer_c(kids[2], env, want.as_ref());
            // the operands are typed again for the narrowing; their diagnostics were reported when the condition was
            // typed, so a second `move d` here is not a second move to report (D-448)
            self.truncate_records(before);
            // D-74, D-77: the left operand's value was read before the right operand ran; if the right operand discarded
            // the left place's facts (a write, an editable loan), the comparison says nothing about its current value
            if let Some(p) = &lp {
                if self.inval_log[mark..].iter().any(|q| iv::overlaps(q, p)) && !iv::fault("version-ignored") {
                    lp = None;
                }
            }
            let cur = self.facts.clone(); // the state after both operands' effects
            if n == "equalityExpr" {
                for (p, t, other) in [(lp.clone(), strip(&lt).clone(), rt.clone()), (rp.clone(), strip(&rt).clone(), lt.clone())] {
                    if let Some(p) = p {
                        if t.is_optional() && *strip(&other) == null_t() {
                            if self.or_depth > 0 {
                                return (cur.clone(), cur, false); // a null test inside `||` narrows nothing (6.8; X-1402)
                            }
                            let (mut yes, mut no) = (cur.clone(), cur.clone());
                            if op == "==" {
                                let depth = cur.present.get(&p).copied().unwrap_or(0) + 1;
                                no.present.insert(p, depth);
                            } else {
                                let depth = cur.present.get(&p).copied().unwrap_or(0) + 1;
                                yes.present.insert(p, depth);
                            }
                            return (yes, no, true);
                        }
                    }
                }
            }
            // length facts (6.7): the else branch of `i >= p.count()` gives `i < p`; the else branch of `i > p.count()`
            // gives only `i <= p`, which does not permit indexing (D-70)
            // a literal index has the fact under its value's key, `#2` for `2 < xs.count()`, so an index place (whose
            // index is a literal, 7.2) is proved as a variable index is (D-1674)
            let key = match &lp {
                Some(p) => Some(p.clone()),
                None => match int_bounds(strip(&lt)) {
                    Some((a, b)) if a == b && a >= 0 => Some(format!("#{a}")),
                    _ => None,
                },
            };
            if n == "relationalExpr" && key.is_some() && rp.is_none() && self.is_int(&lt) {
                if let Some(cp) = self.count_receiver(kids[2].node().unwrap()) {
                    let (mut yes, mut no) = (cur.clone(), cur.clone());
                    if op == "<" {
                        yes.add_below(key.as_ref().unwrap(), &cp);
                    } else if op == ">=" || (op == ">" && iv::fault("greater-else")) {
                        no.add_below(key.as_ref().unwrap(), &cp);
                    }
                    let fl = if lp.is_some() { self.fine_of(kids[0].node(), &lt) } else { None };
                    let fr = self.fine_of(kids[2].node(), &rt);
                    Self::length_interval(&op, lp.as_deref(), fl, fr, &mut yes, &mut no);
                    // an `Array[T, N]` always has N elements, so the fact is also `i < N`, kept under the index's own
                    // `.#below` key: no loan or write of the array discards it, a write of the index does, and it
                    // proves an index without narrowing the index's interval (D-1891). A later test against a longer
                    // array keeps the tighter bound still in force: the least N stands (D-2014)
                    if let (Some(n), Some(lp)) = (self.array_count(kids[2].node().unwrap()), &lp) {
                        let side = if op == "<" { Some(&mut yes) } else if op == ">=" { Some(&mut no) } else { None };
                        if let Some(side) = side {
                            let key = iv::below_key(lp);
                            let held = side.ints.get(&key).copied();
                            side.ints.insert(key, match held { Some(h) if h.1 <= n => h, _ => (n, n) });
                        }
                    }
                    return (yes, no, true);
                }
            }
            let (li, ri) = (self.interval_of(&lt), self.interval_of(&rt));
            let (li, ri) = match (li, ri) {
                (Some(a), Some(b)) => (a, b),
                // an arithmetic newtype's places (6.9, X-1404)
                _ => match self.newtype_narrowing(kids[0], kids[2], &lt, &rt) {
                    Some(nts) => nts,
                    None => return (cur.clone(), cur, false),
                },
            };
            let (mut yes, mut no) = (cur.clone(), cur.clone());
            let nop = iv::negate_op(&op);
            // the first cut's intervals of the two sides narrow its facts as v1.0's narrow v1.0's (X-1402)
            let (fl, fr) = (self.fine_of(kids[0].node(), &lt).unwrap_or(li), self.fine_of(kids[2].node(), &rt).unwrap_or(ri));
            if let Some(lp) = &lp {
                if let Some(a) = iv::narrow(&op, li, ri) {
                    yes.ints.insert(lp.clone(), a);
                }
                if let Some(b) = iv::narrow(nop, li, ri) {
                    no.ints.insert(lp.clone(), b);
                }
                yes.refine(lp, iv::narrow(&op, fl, fr));
                no.refine(lp, iv::narrow(nop, fl, fr));
            }
            if let Some(rp) = &rp {
                let fop = iv::flip_op(&op);
                if let Some(a) = iv::narrow(fop, ri, li) {
                    yes.ints.insert(rp.clone(), a);
                }
                if let Some(b) = iv::narrow(iv::negate_op(fop), ri, li) {
                    no.ints.insert(rp.clone(), b);
                }
                yes.refine(rp, iv::narrow(fop, fr, fl));
                no.refine(rp, iv::narrow(iv::negate_op(fop), fr, fl));
            }
            return (yes, no, lp.is_some() || rp.is_some());
        }
        // no narrowing form: the condition still runs, so both branches see its effects (D-73); its diagnostics were
        // reported when the condition was typed
        let before = self.nrecords();
        self.infer_c(C::N(cond), env, None);
        self.truncate_records(before);
        let cur = std::mem::replace(&mut self.facts, base);
        (cur.clone(), cur, false)
    }

    /// R5-i (6.3; X-1402): a comparison with a length narrows the place on its other side by the length's interval, as
    /// one with any integer expression does, beside the length fact: `i < xs.count()` gives `i <= LEN_MAX - 1`. A place
    /// a later operand changed (D-74) is not narrowed: the caller passes None for it. checker/typer.py's `length_interval`.
    pub fn length_interval(op: &str, lp: Option<&str>, li: Option<Interval>, ri: Option<Interval>, yes: &mut Facts, no: &mut Facts) {
        let (Some(lp), Some(li), Some(ri)) = (lp, li, ri) else { return };
        let strict = if iv::fault("le-strict") { "<" } else { "<=" };
        yes.refine(lp, iv::narrow(if op == "<=" { strict } else { op }, li, ri));
        no.refine(lp, iv::narrow(iv::negate_op(op), li, ri));
    }

    /// R12 (6.3; X-1402): `a || b` checks `b` from the state where `a` is false; the expression is false when every
    /// disjunct is, so the false state is the last disjunct's false state, with every disjunct's effects; it is true when
    /// one disjunct is true after the earlier ones were false, so the true state joins those states, and neither disjunct
    /// alone narrows it. A null test inside narrows nothing (`or_depth`). checker/typer.py's `or_states`.
    pub fn or_states(&mut self, cond: N<'a>, base: Facts, env: &Env) -> (Facts, Facts, bool) {
        let kids = cond.kids();
        let mut f = base.clone();
        let (mut trues, mut falses): (Vec<Facts>, Vec<Facts>) = (vec![], vec![]);
        self.or_depth += 1;
        for k in kids.iter().step_by(2) {
            self.facts = if iv::fault("or-true") && !trues.is_empty() { trues.last().cloned().unwrap() } else { f.clone() };
            let (t, ff, _) = self.narrow(k.node().unwrap(), env);
            f = ff;
            trues.push(t);
            falses.push(f.clone());
        }
        self.or_depth -= 1;
        let (yes, no) = if iv::fault("or-true") {
            (trues.pop().unwrap(), f)
        } else {
            (Facts::join_all(&trues), if iv::fault("or-effects-lost") { falses.swap_remove(0) } else { f })
        };
        // v1.0's state after the condition: its effects, with no narrowing; the narrowing is the first cut's alone (D-2610)
        self.facts = base.clone();
        let before = self.nrecords();
        self.infer_c(C::N(cond), env, None);
        self.truncate_records(before);
        let plain = std::mem::replace(&mut self.facts, base);
        (Self::overlay(&plain, &yes), Self::overlay(&plain, &no), false)
    }

    /// N, when `e` is `a.count()` of an `Array[T, N]` the typer has already typed (D-1891).
    pub fn array_count(&self, e: N<'a>) -> Option<Int> {
        self.count_receiver(e)?;
        let t = &e.find("methodCall")?.find("memberName")?.tokens()[0];
        self.array_counts.get(&(t.line, t.col)).copied()
    }

    /// The collection place of `p.count()`.
    pub fn count_receiver(&self, e: N<'a>) -> Option<String> {
        let pe = e.find("postfixExpr")?;
        if e.ntokens() != pe.ntokens() {
            return None;
        }
        let kids = pe.kids();
        if kids.len() < 2 {
            return None;
        }
        let last = kids.last().unwrap().node()?;
        let mc = last.find("methodCall")?;
        if mc.find("memberName")?.tokens()[0].text != "count" || mc.find("argList").is_some() {
            return None;
        }
        if kids.len() == 2 {
            return self.path_of_expr(kids[0].node());
        }
        let mut root = self.path_of_expr(kids[0].node())?;
        for pf in &kids[1..kids.len() - 1] {
            let k = pf.node().map(|p| p.kids()).unwrap_or_default();
            if !k.is_empty() && k[0].text_is(".") && k.len() > 1 && k[1].is("memberName") {
                root = format!("{root}.{}", k[1].node().unwrap().tokens()[0].text);
            } else {
                return None;
            }
        }
        Some(root)
    }

    // ---- ownership (7.2-7.6, 5.7) ----------------------------------------------------------
    pub fn own_err(&mut self, code: &str, msg: String, tok: &Token, place: &str, conflict: &str, rule: &str, region: &str) {
        // a tuple element's path `t.[0]` is shown as the place is written, `t[0]` (7.2; D-1593)
        let (msg, place) = (msg.replace(".[", "["), place.replace(".[", "["));
        self.rec(code, msg, rule, tok, Json::obj([("place", Json::str(&place)), ("conflict", Json::str(conflict)), ("spans", Json::str(&place)), ("loan_region", Json::str(region))]));
    }

    /// The origin of a `??` operand that is a place read through a loan, written bare: a read or `editable`
    /// parameter, an `alias` capture, a binding that holds a loan, or `self` in a method that borrows it.
    pub fn lent_operand(&self, node: Option<N<'a>>, env: &Env) -> Option<String> {
        let n = node?;
        let path = self.path_of_expr(Some(n))?;
        if n.find("markerExpr").is_some() {
            return None;
        }
        let root = root_of(&path);
        let kind = self.binding_kind(&path, env).unwrap_or_default();
        if ["param", "editable", "capture-alias"].contains(&kind.as_str()) || self.own.holders.contains(&root) {
            return Some(root);
        }
        if root == "self" && kind == "self" && (self.self_mode == "self" || self.self_mode == "editable self") {
            return Some(root);
        }
        None
    }

    /// The type of `a ?? b`: `a`'s present type, and a loan of it when the result can be a loan (D-341): `a` lends,
    /// the fallback is a loan (a nested lent `??`, at any depth), or either operand is a place read through a loan.
    /// An owned value is then made from it only by `copy`, wherever it meets an owned expectation.
    pub fn coalesce_result(&mut self, inner: &Type, right: &Type, left_node: Option<N<'a>>, right_node: Option<N<'a>>, env: &Env) -> Type {
        let merged = self.with_closure(inner, right);
        let inner = &merged;
        if inner.is_loan() || !self.is_bearing(inner) {
            return inner.clone();
        }
        if let Type::Loan { mode, origin, .. } = right {
            return Type::Loan { inner: Box::new(inner.clone()), mode: mode.clone(), origin: origin.clone() };
        }
        match self.lent_operand(left_node, env).or_else(|| self.lent_operand(right_node, env)) {
            Some(origin) => Type::Loan { inner: Box::new(inner.clone()), mode: "alias".into(), origin },
            None => inner.clone(),
        }
    }

    /// Whether `e`, of type `t`, is a bearing value of its own where it stands: not a loan, nor a place read through
    /// one (a fresh value, `move p`, `copy p`, a bare owned place). The part of a `??`, a tuple, an `if` or a `match`
    /// that makes its binding own something beside the loans it holds (7.9; D-366, D-369).
    pub fn owns_value(&self, e: Option<N<'a>>, t: &Type, env: &Env) -> bool {
        self.is_bearing(t) && Self::lent(t).is_none() && self.lent_operand(e, env).is_none()
    }

    /// Whether the value of `e` owns a bearing part beside a loan it holds (`owned_parts`), looking through the
    /// wrappers of one expression and parentheses.
    pub fn has_owned_part(&self, e: Option<N<'a>>) -> bool {
        let mut n = match e {
            Some(n) => n,
            None => return false,
        };
        loop {
            if self.owned_parts.contains(&n.id()) {
                return true;
            }
            let kids = n.kids();
            if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                match kids[1].node() {
                    Some(k) => n = k,
                    None => return false,
                }
            } else if kids.len() == 1 {
                match kids[0].node() {
                    Some(k) => n = k,
                    None => return false,
                }
            } else {
                return false;
            }
        }
    }

    /// Whether `e` is a tuple or record literal, looking through the wrappers of one expression and parentheses: a value
    /// the function builds, which a binding then holds as its own (7.6; D-2979). typer.py's `builds_aggregate`.
    pub fn builds_aggregate(&self, e: Option<N<'a>>) -> bool {
        let mut n = match e {
            Some(n) => n,
            None => return false,
        };
        loop {
            if matches!(n.name(), "tupleLit" | "recordLit") {
                return true;
            }
            let kids = n.kids();
            let next = if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                kids[1].node()
            } else if kids.len() == 1 {
                kids[0].node()
            } else {
                None
            };
            match next {
                Some(k) => n = k,
                None => return false,
            }
        }
    }

    /// Record that `node`'s value, of type `t`, owns a bearing part beside the loans it holds (7.9).
    pub fn note_owned_part(&mut self, node: N<'a>, t: &Type, owned: bool) {
        if owned && (t.is_loan() || self.holds_loan(t)) {
            self.owned_parts.insert(node.id());
        }
    }

    /// The live mutex guard `e` reads bare or with `alias`, not with `move` (12.7; D-1132). A guard owns its lock, so a
    /// value read from it so is a loan of the guard binding, which ends with it, not a second loan of the mutex:
    /// dropping the guard unlocks the mutex, and nothing read from it may outlive that. `move g` hands the guard on.
    pub fn guard_reads(&self, e: Option<N<'a>>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let Some(e) = e else { return out };
        if self.guards.is_empty() {
            return out;
        }
        let core = self.core_expr(e);
        if core.name() == "markerExpr" && core.tokens().first().is_some_and(|t| t.text != "alias") {
            return out;
        }
        if let Some(path) = self.path_of_expr(Some(core)) {
            if self.guards.iter().any(|g| g.0 == path) {
                out.insert(path);
            }
        }
        out
    }

    /// The loans a `give` or `recover` value carries to the expression it ends (7.3; D-355): those its calls carry,
    /// and those held by the bindings it reads (a pattern binding of the arm, a binding of the branch), as
    /// `keep_nested` passes them to a binding. They are handed to the expression's consumer when the expression ends.
    pub fn handed_on(&self, e: Option<N<'a>>, t: &Type) -> Vec<Loan> {
        let mut out = self.carried.clone();
        let e = match e {
            Some(e) => e,
            None => return out,
        };
        if t.is_loan() || self.holds_loan(t) {
            let names: BTreeSet<String> = e.tokens().iter().filter(|tk| tk.kind == Kind::Lower).map(|tk| tk.text.clone()).collect();
            let guards = self.guard_reads(Some(e));
            let line = e.tokens().first().map_or(0, |t| t.line);
            out.extend(self.loans_of_names(&names, &guards, line, true));
        }
        out
    }

    /// The loans held by the bindings `names` reads, as loans of their owners, and a loan of each binding among them
    /// that owns a part beside its loans or is a guard (`parts`): what a value read from those bindings carries
    /// (7.3; D-355, D-369, D-1132).
    pub fn loans_of_names(&self, names: &BTreeSet<String>, guards: &BTreeSet<String>, line: usize, parts: bool) -> Vec<Loan> {
        let mut out = Vec::new();
        for l in &self.own.loans {
            let ld = l.borrow();
            if let Some(h) = &ld.holder {
                if names.contains(h) && !guards.contains(h) && root_of(&ld.owner) != *h {
                    let via = ld.via.clone().or_else(|| if ld.mode == "alias" { Some(h.clone()) } else { None });
                    out.push(Rc::new(RefCell::new(LoanData { owner: ld.owner.clone(), mode: ld.mode.clone(), holder: None, depth: self.depth, line: ld.line, nested: true, via, parent: ld.parent.clone() })));
                }
            }
        }
        if parts {
            let owners: BTreeSet<String> = names.intersection(&self.part_owners).cloned().chain(guards.iter().cloned()).collect();
            for h in &owners {
                // a loan of what the binding owns (D-369, D-1132)
                out.push(Rc::new(RefCell::new(LoanData { owner: h.clone(), mode: "alias".into(), holder: None, depth: self.depth, line, nested: true, via: None, parent: None })));
            }
        }
        out
    }

    /// An async call's future holds the loans its receiver and arguments carry, whatever their shape: those held by
    /// the bindings each one reads, traced to their owners, beside those its calls carry already (12.3, 12.5; D-1593,
    /// D-1594, D-1595, D-1840). They are the future's environment, not loans inside its result type.
    pub fn retain_future_loans(&mut self, names: &BTreeSet<String>, guards: &BTreeSet<String>, line: usize, parts: bool) {
        let loans = self.loans_of_names(names, guards, line, parts);
        for loan in &loans {
            loan.borrow_mut().nested = false;
        }
        self.take_handed(loans);
    }

    /// The expression has ended: the loans its branches handed on are carried to its consumer (7.3; D-355).
    pub fn take_handed(&mut self, loans: Vec<Loan>) {
        for l in loans {
            if !self.own.has_loan(&l) {
                self.own.loans.push(l.clone());
            }
            if !self.carried.iter().any(|c| loan_eq(c, &l)) {
                self.carried.push(l);
            }
        }
    }

    /// The bare owned place `p` of a `p ?? v` whose result `e` is, through the wrappers of one expression, parentheses
    /// and `present(…)`; None otherwise. Where `e` is given to a position that takes ownership, `p` needs the marker
    /// `let x = p` would (7.5; D-357).
    pub fn coalesced_place(&self, e: Option<N<'a>>) -> Option<String> {
        let mut n = e?;
        loop {
            if let Some(p) = self.coalesced_places.get(&n.id()) {
                return Some(p.clone());
            }
            let kids = n.kids();
            if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                n = kids[1].node()?;
            } else if n.name() == "primaryExpr" && kids.len() == 4 && kids[0].text_is("present") {
                n = kids[2].node()?;
            } else if kids.len() == 1 {
                n = kids[0].node()?;
            } else {
                return None;
            }
        }
    }

    /// E-OWN-001 where a `p ?? v` whose value may be the owned place `p`'s is given to `what`, a position that takes
    /// ownership (7.5; D-357).
    pub fn coalesced_marker(&mut self, e: Option<N<'a>>, t: &Type, what: &str) {
        let Some(lp) = self.coalesced_place(e) else { return };
        if self.is_bearing(t) {
            let tok = ftok(e.unwrap()).clone();
            self.own_err(
                "E-OWN-001",
                format!("{what} `{lp} ?? …`: `{lp}` is an existing ownership-bearing place and the result is owned, so the value would have two owners: write `move {lp}` or `copy {lp}`"),
                &tok,
                &lp,
                "marker required",
                "LANG-07-01",
                "",
            );
        }
    }

    /// The function may drop an owned value of type `t` here (a binding's end, an `owned` parameter, a temporary, a
    /// discarded value): a class's `cleanup` contributes its effects to every function that may drop its type (11.3;
    /// D-393). A loan destroys nothing (7.9), so what is lent is not charged (D-400).
    pub fn charge_drop(&mut self, t: &Type, tok: &Token) {
        self.charge_drop_parts(t, tok, &mut Vec::new());
    }

    /// `charge_drop` of a value but its field (or tuple position) `skip`, which a projection takes and is not
    /// destroyed with it (D-937).
    pub fn charge_drop_skip(&mut self, t: &Type, tok: &Token, skip: Option<&str>) {
        self.charge_drop_parts_skip(t, tok, &mut Vec::new(), skip);
    }

    /// A type that holds itself at an ever larger type argument (`Chain[T]` holding `Chain[List[T]]`) has no last
    /// instantiation, so what destroying one runs cannot be known: E-LIM-001, naming the budget, where a function owns
    /// one, rather than an analysis without end (6.10, X-134; D-2562). checker/typer.py's `report_drop_overflow`.
    pub fn report_drop_overflow(&mut self, tok: Option<&Token>) {
        let hits = std::mem::take(&mut *self.drop_overflows.borrow_mut());
        let Some(tok) = tok else { return };
        for (name, doing) in hits {
            self.rec(
                "E-LIM-001",
                format!("`{name}` holds itself at an ever larger type argument, so it has no last instantiation, and {doing} a value of it follows them past the budget of {DROP_BUDGET}: hold the growing part behind a type that does not grow"),
                "PROG-SEC-01",
                tok,
                Json::obj([("budget", Json::str(&DROP_BUDGET.to_string())), ("operation", Json::str(&format!("{doing} a {name}")))]),
            );
        }
    }

    /// A fresh value (not a place) that a destructuring `let`, a `match` or a `for` takes apart or walks is destroyed
    /// by the function, what its bindings own included, as a place's drop is charged (7.9, 11.3; D-393, D-879, D-880).
    pub fn charge_fresh(&mut self, t: &Type, tok: &Token) {
        if !t.is_loan() {
            self.charge_drop(t, tok);
        }
    }

    /// Whether `e` makes a value of the statement's own: not a place (a binding, `self`, a member path, a marked
    /// place) and not a postfix chain that ends at a place or a loan (D-937).
    pub fn fresh_value(&self, e: N<'a>) -> bool {
        let core = self.core_expr(e);
        match self.chain_fresh.get(&core.id()) {
            Some(f) => *f,
            None => self.path_of_expr(Some(core)).is_none(),
        }
    }

    /// R28 (X-862): a value an expression makes is a statement temporary from here until it is handed to an owner
    /// (a binding, an `owned` parameter, a field, an item, a return, a `give`): one whose destruction runs code or that
    /// is linear is registered, so the statement's end and every exit that leaves the statement destroy it (7.9, 11.3).
    /// A never-polled future that may be dropped (12.3): its call is not marked `editable` or `move`, and took no
    /// linear value `owned`; the call is the one written outside the expression's argument lists (D-978). It comes
    /// straight from a direct call of an async function, method or function value: every call written outside the
    /// argument lists and lambdas is async and owns nothing linear. A future that a non-async function, a generic
    /// call or a lambda returns may own whatever its maker took, which the caller cannot see, so it is never cold
    /// (X-877; D-987).
    pub fn cold_future(&self, node: N<'a>, s: &Type) -> bool {
        if !s.is_named("Future") || node.find_all("markerExpr").iter().any(|m| ["editable", "move"].contains(&m.tokens()[0].text.as_str())) {
            return false;
        }
        let mut inner: BTreeSet<(usize, usize)> = node.find_all("argList").iter().flat_map(|a| a.tokens().into_iter().map(|t| (t.line, t.col))).collect();
        inner.extend(node.find_all("lambda").iter().flat_map(|a| a.tokens().into_iter().map(|t| (t.line, t.col))));
        let calls: Vec<(usize, usize)> = node.tokens().iter().map(|t| (t.line, t.col)).filter(|k| !inner.contains(k) && self.call_sites.contains_key(k)).collect();
        !calls.is_empty() && calls.iter().all(|k| self.call_sites[k] && !self.linear_futures.contains(k))
    }

    pub fn note_temporary(&mut self, node: N<'a>, t: &Type) {
        if t.is_loan() { return; }
        let core = self.core_expr(node);
        if ["block", "argList", "place", "lambda"].contains(&core.name()) { return; }
        let key = core.id();
        if self.in_flight.iter().any(|x| x.4 == key) { return; }
        let s = strip(t).clone();
        let linear = self.is_linear(t);
        let runs = linear || (known(&s) && !s.is_named("Void") && !s.is_named("Never") && self.drop_runs_code(t, &mut Vec::new()));
        if !self.drop_overflows.borrow().is_empty() {
            // the site is looked up only for a type past the budget: a site costs a flattening (D-2236, D-2562)
            let at = core.tokens().first().map(|t| (*t).clone());
            self.report_drop_overflow(at.as_ref());
        }
        if !runs { return; }
        if !self.fresh_value(core) { return; }
        let Some(tok) = core.tokens().first().map(|t| (*t).clone()) else { return };
        // a never-polled future is the one linear value that may be dropped (12.3), as `discard` allows
        let cold = self.cold_future(core, &s);
        self.in_flight.push((t.clone(), tok, self.depth, linear && !cold, key, self.stmt_tag));
    }

    /// The value of `e` is handed to an owner, or consumed: it is no longer a statement temporary (R28).
    pub fn hand_on(&mut self, e: Option<N<'a>>) {
        let Some(e) = e else { return };
        let key = self.core_expr(e).id();
        self.in_flight.retain(|x| x.4 != key);
    }

    /// An operand a call, constructor, tuple or record takes: a temporary until that value is made, so an exit in a
    /// later operand still destroys it (D-881, D-933, D-934, D-935).
    pub fn hand_later(&mut self, e: N<'a>) {
        let key = self.core_expr(e).id();
        self.handing.push(key);
    }

    /// The call, constructor, tuple or record is made: it takes the operands handed to it since `mark`.
    pub fn hand_over(&mut self, mark: usize) {
        let mark = mark.min(self.handing.len());
        let keys: BTreeSet<usize> = self.handing.drain(mark..).collect();
        if !keys.is_empty() { self.in_flight.retain(|x| !keys.contains(&x.4)); }
    }

    pub fn begin_statement(&mut self) -> u64 {
        let saved = self.stmt_tag;
        self.stmt_serial += 1;
        self.stmt_tag = self.stmt_serial;
        self.stmt_records.insert(self.stmt_tag, self.dc.records.len());
        saved
    }

    /// The statement already has a type error: a linear temporary in it is not reported lost as well (a cascade).
    pub fn typing_failed(&self, tag: u64) -> bool {
        self.stmt_records.get(&tag).is_some_and(|start| self.dc.records.iter().skip(*start).any(|r| r.code.starts_with("E-TYP") || r.code.starts_with("E-ERR")))
    }

    /// The statement ends: each temporary it still holds is destroyed, its drop charged, and a linear one is lost
    /// without a consumer, E-OBL-001 as for a binding dropped unconsumed (7.9, 10.1, 11.3; R28, X-862).
    pub fn end_statement(&mut self, saved: u64) {
        let tag = self.stmt_tag;
        self.stmt_tag = saved;
        if !self.in_flight.iter().any(|x| x.5 == tag) { return; }
        let ending: Vec<_> = self.in_flight.iter().filter(|x| x.5 == tag).cloned().collect();
        self.in_flight.retain(|x| x.5 != tag);
        for (t, tok, _d, linear, _key, _tag) in ending {
            self.charge_drop(&t, &tok);
            if linear && !self.typing_failed(tag) && self.temps_reported.insert((tok.line, tok.col)) {
                let origin = format!("{}:{}", tok.line, tok.col);
                self.obl_err("E-OBL-001", format!("the linear value {} made at {origin} is not handed to an owner, so it is destroyed at the end of its statement without being consumed: bind it and consume it (or fail, or recover, catch, match) (7.9, 10.1)", strip(&t).show()), &tok, &origin, "statement temporary", "LANG-10-01");
            }
        }
    }

    /// An exit destroys every statement temporary deeper than `depth` (all of them for a return or an unwind): its drop
    /// is charged, and a linear one has no consumer: E-OBL-005 at an unwind unless it is Abandonable, E-OBL-001 at a
    /// `return`, `break` or `continue`, as for a bound one (5.3, 10.1, 12.4; D-933, D-935).
    pub fn leave_flight(&mut self, tok: &Token, what: &str, depth: i64, unwind: bool) {
        for (t, tok1, d, linear, _key, tag) in self.in_flight.clone() {
            if d <= depth {
                continue;
            }
            self.charge_drop(&t, &tok1);
            if !linear || self.typing_failed(tag) {
                continue;
            }
            let s = strip(&t).clone();
            if unwind && known(&s) && self.dc.implements(&s, "Abandonable") {
                continue;
            }
            if !unwind && self.temps_reported.contains(&(tok1.line, tok1.col)) {
                continue; // its loss is reported already, once (X-862)
            }
            self.temps_reported.insert((tok1.line, tok1.col));
            let origin = format!("{}:{}", tok1.line, tok1.col);
            if unwind {
                self.obl_err("E-OBL-005", format!("the linear operand {} at {origin} is evaluated and not yet handed on at `{what}`, which may unwind the function, and its type is not Abandonable: bind it and consume it, or evaluate the `{what}` first (12.4)", s.show()), tok, &origin, "operand in flight", "LANG-06-09");
            } else {
                self.obl_err("E-OBL-001", format!("the linear operand {} at {origin} is evaluated and not yet handed on at this `{what}`, which drops it without consuming it: bind it and consume it before the `{what}` (10.1)", s.show()), tok, &origin, "operand in flight", "LANG-10-01");
            }
        }
    }

    fn charge_drop_parts(&mut self, t: &Type, tok: &Token, seen: &mut Vec<Type>) {
        self.charge_drop_parts_skip(t, tok, seen, None);
    }

    fn charge_drop_parts_skip(&mut self, t: &Type, tok: &Token, seen: &mut Vec<Type>, skip: Option<&str>) {
        if t.is_loan() { return; }
        let s = strip(t).clone();
        if matches!(s, Type::Named(_)) && !crate::future_effects::is_future(&s) {
            if let Some(info) = s.deferred() {
                self.eff.imports(&info.destroy, Some(tok), &[]);
                for ((tp, op), claims) in &info.destroy.terms { self.eff.term(tp, op, claims); }
                return;
            }
        }
        if crate::future_effects::is_future(&s) || matches!(s, Type::Fn { .. }) {
            let summary = self.future_operation(&s, "destroy");
            self.eff.imports(&summary, Some(tok), &[]);
            for ((parameter, operation), claims) in &summary.terms { self.eff.term(parameter, operation, claims); }
            return;
        }
        match &s {
            Type::Optional(inner) => { self.charge_drop_parts(inner, tok, seen); return; }
            Type::TypeParam(tp) => {
                self.eff.term(tp, "cleanup", &BTreeMap::new());
                return;
            }
            Type::Dynamic(_) => {
                // the class behind a `dynamic I` value is not known here: its cleanup is charged as a foreign one, which
                // may allocate, perform I/O, mutate and be nondeterministic (11.3; D-956). Its possible `block` is not
                // charged yet: it would refuse every `async` function that drops a dynamic value (X-862, D-970)
                self.eff.imports(&Summary { authority_exclusions: Some(BTreeSet::new()), ..Summary::default() }, Some(tok), &[]);
                for e in ["alloc", "io", "mutate", "nondet"] {
                    self.eff.add_uncertain(e, "proved", "possible", Some(tok));
                }
                return;
            }
            Type::Tuple(items) => {
                for (i, x) in items.iter().enumerate() {
                    if skip != Some(i.to_string().as_str()) { self.charge_drop_parts(x, tok, seen); }
                }
                return;
            }
            Type::Record(fields) => {
                for (k, x) in fields {
                    if skip != Some(k.as_str()) { self.charge_drop_parts(x, tok, seen); }
                }
                return;
            }
            _ => {}
        }
        if seen.contains(&s) { return; }
        if let Type::Named(n) = &s {
            if past_budget(&s, n, seen) {
                self.drop_overflows.borrow_mut().push((n.name.clone(), "destroying".into()));
                self.report_drop_overflow(Some(tok));
                return;
            }
        }
        seen.push(s.clone());
        if let Type::Named(n) = &s {
            if self.dc.is_core_type(&s) && ["List", "Array", "Set", "Map", "OrderedMap", "VariantMap", "FixedList", "FixedMap", "Shared", "Mutex", "Outcome"].contains(&n.name.as_str()) {
                // an ordered map destroys its keys and values; a variant map only its values (6.7, 6.9; X-1173, X-1174)
                let parts = if n.name == "VariantMap" { &n.args[1.min(n.args.len())..] } else { &n.args[..] };
                for x in parts { self.charge_drop_parts(x, tok, seen); }
            }
        }
        if let Some(cd) = self.decl_of(&s).filter(|_| known(&s)) {
            if cd.module == "fortis.host" && cd.name == "File" {
                self.eff.imports(&crate::effects::library_summary(Some(&cd.module), Some(&cd.name), "close", &[], false, Some("editable self"), &BTreeSet::new()), Some(tok), &[]);
            }
            if cd.has_cleanup {
                if cd.module == self.module {
                    let label = format!("cleanup {}", cd.name);
                    self.requested.borrow_mut().insert(label.clone());
                    let summary = self.read_summary(&label);
                    let needs_auth = self.eff.needs_auth;
                    let auth_paths = self.eff.auth_paths.clone();
                    self.eff.imports(&summary, Some(tok), &[]);
                    if !self.receiver_authorities(&s).is_empty() { self.eff.needs_auth = needs_auth; self.eff.auth_paths = auth_paths; }
                    self.instantiate_terms_seen(&summary, &self.dc.type_substitution(&cd, &s), tok, true, seen);
                } else {
                    self.eff.imports(&Summary { authority_exclusions: Some(BTreeSet::new()), ..Summary::default() }, Some(tok), &[]);
                    for e in ["alloc", "io", "mutate", "nondet", "block"] {
                        self.eff.add_uncertain(e, "proved", "possible", Some(tok));
                    }
                }
            }
            let sub = self.dc.type_substitution(&cd, &s);
            let mut parts: Vec<_> = cd.fields.iter().filter(|(fname, _)| skip != Some(fname.as_str())).map(|(_, f)| f.0.clone()).collect();
            parts.extend(cd.variants.values().flat_map(|fields| fields.iter().map(|f| f.1.clone())));
            if let Some(alias) = &cd.alias { parts.push(alias.clone()); }
            for ft in parts { self.charge_drop_parts(&self.dc.subst(&ft, &sub), tok, seen); }
        }
        seen.pop();
    }

    /// The type of a field read through a loan: a loan of the field, in the loan's mode and origin, since a field
    /// reached through a loan is lent too (7.9), where the receiver is a loan and the field bearing (D-356). A trivial
    /// field is its value.
    pub fn lent_member(&self, recv: &Type, r: Type) -> Type {
        let (mode, origin) = match recv {
            Type::Loan { mode, origin, .. } => (mode.clone(), origin.clone()),
            _ => return r,
        };
        if !known(&r) {
            return r;
        }
        let (core, opt) = match &r {
            Type::Optional(i) => ((**i).clone(), true),
            _ => (r.clone(), false),
        };
        if core.is_loan() || !self.is_bearing(&core) {
            return r;
        }
        let lent = Type::Loan { inner: Box::new(core), mode, origin };
        if opt { optional(lent) } else { lent }
    }

    /// Whether a method's result lends from its receiver: a loan `from self`, whole or inside an optional, a tuple or
    /// a record (`(alias T from self)?`, `ListCursor[T] from self`).
    pub fn lends_from_self(sig: &Sig<'a>) -> bool {
        if let Type::Loan { origin, .. } = &sig.ret {
            return origin == "self";
        }
        let mut origins = Vec::new();
        Self::nested_origins(&sig.ret, true, &mut origins);
        origins.iter().any(|(o, _)| o == "self")
    }

    /// Whether `t` is a standard cursor type (5.3), seen through any loan or optional around it. A binding that holds
    /// a cursor owns the value (7.7), so a `let mut` cursor binding may be reassigned; the loan the old cursor stored
    /// ends with it (7.9; D-401).
    pub fn cursor_type(t: &Type) -> bool {
        let mut s = strip(t);
        while let Type::Optional(i) = s {
            s = i;
        }
        s.is_named("ListCursor")
    }

    /// A loan-carrying value (7.7), the standard cursors included: it is owned by its binding, and what it lends is
    /// its origin's, so a loan drawn through it outlives the value itself (7.9).
    pub fn loan_carrying_or_cursor(&self, t: &Type) -> bool {
        self.loan_carrying(t) || Self::cursor_type(t)
    }

    /// Whether assigning the field path `pl` of the `let mut` binding `b` writes through a read loan: a step of the path
    /// before the field assigned reaches a lent value (`g.n = 9` on `let mut g = first(alias xs)`, or on a narrowed
    /// `let mut t = xs.get(0)`), which would change what its owner lends (7.3; D-356). Assigning a field that itself
    /// holds a loan (`rec.item = …` on a record the binding owns) replaces the loan and writes through none (7.9).
    pub fn writes_through_read_loan(&mut self, pl: N<'a>, b: &Binding) -> bool {
        let mut t = b.ty.clone();
        let n_records = self.nrecords();
        let mut out = false;
        for k in pl.kids().into_iter().skip(1) {
            let mut core = t.clone();
            while let Type::Optional(i) = core {
                core = (*i).clone();
            }
            if let Type::Loan { mode, .. } = &core {
                out = mode == "alias";
                break;
            }
            if k.is("memberName") {
                let mt = k.node().unwrap().tokens()[0];
                t = self.member_type(&core, mt);
            } else if let C::T(st) = k {
                if st.kind != Kind::Int {
                    continue;
                }
                match &core {
                    Type::Tuple(items) => {
                        let i: usize = st.text.parse().unwrap_or(usize::MAX);
                        if i >= items.len() {
                            break;
                        }
                        t = items[i].clone();
                    }
                    _ => break,
                }
            } else {
                continue;
            }
            if !known(&t) {
                break;
            }
        }
        self.truncate_records(n_records); // the place was typed already; this walk reports nothing
        out
    }

    /// A value of the function's own where the result is declared a loan (7.6; D-373, D-377, D-381). A `from` result
    /// is a loan, so the expression that produces it must lend: what does not would be held by the caller as a loan
    /// of what ends with the call, as a loan of a local or a temporary returned is: E-OWN-051.
    pub fn owned_into_lent(&mut self, have: &Type, ret: Option<&Type>, e: N<'a>, env: &Env) {
        let Some(owned) = ret.and_then(Self::lent) else { return };
        let Some(what) = self.unlent_in(e, ret.unwrap(), env, Some(have)) else { return };
        self.own_err(
            "E-OWN-051",
            format!("the result is declared as a loan, but `{what}` is a value of the function's own, which ends with the call: return an owned value from a function returning `{}` (bind the loan first, `let v = …`, then `return copy v ?? …`), or `match` the loan", owned.show()),
            ftok(e),
            &what,
            "owned value in a lent result",
            "LANG-07-06",
            "",
        );
    }

    /// The first part of `e` that is a value of the function's own where `want`, a result declared `from` a
    /// parameter, is a loan, as the source spells it; None when the expression lends (7.6; D-381). What lends: a
    /// place read through a loan (a parameter, `self`, a binding that holds a loan, a field or element path through
    /// one), `alias p`, a call whose result lends, a `??` both of whose sides lend, an `if` or `match` every one of
    /// whose results lends, an outcome expression whose value side and every `recover` lend (D-385), `present` of
    /// one (an optional holds nothing of its own), parentheses, and a string literal without interpolation where a
    /// view is declared, a view of static storage (6.6). What does not: an interpolated string, a literal where a
    /// `String` loan is declared (it converts by allocating; D-386), a tuple or record literal, a constructor,
    /// `move x`, `copy x`, a call whose result is owned, a lambda, an arithmetic or string result. A trivial value
    /// holds nothing and is exempt. `t` is `e`'s type where the caller has it; otherwise the type recorded while `e`
    /// was inferred says.
    fn unlent_in(&self, e: N<'a>, want: &Type, env: &Env, t: Option<&Type>) -> Option<String> {
        const WRAP: &[&str] = &[
            "constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "postfixExpr", "primaryExpr", "exprStmt",
        ];
        const OPS: &[&str] = &["orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr"];
        let mut w = want;
        while let Type::Optional(i) = w {
            w = i;
        }
        if !w.is_loan() {
            return None; // an owned result: a loan there is loan_into_owned's
        }
        let mut n = e;
        loop {
            let kids = n.kids();
            if WRAP.contains(&n.name()) && kids.len() == 1 && kids[0].node().is_some() {
                n = kids[0].node()?;
            } else if n.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                n = kids[1].node()?;
            } else {
                break;
            }
        }
        let kids = n.kids();
        match n.name() {
            "outcomeExpr" if kids.len() > 1 => {
                // an outcome expression produces its value side, or what its handler recovers, so both must lend;
                // `or fail`, and a handler that fails or returns, produce nothing (10.2; D-385)
                let hit = self.unlent_in(kids[0].node()?, want, env, None);
                if hit.is_some() {
                    return hit;
                }
                if kids.iter().any(|k| k.text_is("recover")) {
                    return self.unlent_in(kids.last()?.node()?, want, env, None);
                }
                if kids.iter().any(|k| k.text_is("catch")) {
                    return self.unlent_recovered(n.child_node("block")?, want, env);
                }
                return None;
            }
            "coalesceExpr" if kids.len() == 3 => {
                return self.unlent_in(kids[0].node()?, want, env, None).or_else(|| self.unlent_in(kids[2].node()?, want, env, None));
            }
            "primaryExpr" if kids.len() == 4 && kids[0].text_is("present") => return self.unlent_in(kids[2].node()?, want, env, None),
            "matchExpr" => {
                for arm in n.child_nodes("matchArm") {
                    let body = arm.kids().into_iter().filter_map(|c| c.node()).filter(|c| c.name() == "expr" || c.name() == "block").last()?;
                    let hit = if body.name() == "expr" { self.unlent_in(body, want, env, None) } else { self.unlent_given(body, want, env) };
                    if hit.is_some() {
                        return hit;
                    }
                }
                return None;
            }
            "ifExpr" => {
                for c in kids.iter().filter_map(|c| c.node()) {
                    // a condition decides nothing
                    let hit = match c.name() {
                        "block" => self.unlent_given(c, want, env),
                        "ifExpr" => self.unlent_in(c, want, env, None),
                        _ => None,
                    };
                    if hit.is_some() {
                        return hit;
                    }
                }
                return None;
            }
            _ => {}
        }
        let recorded;
        let t = match t {
            Some(t) => Some(t),
            None => {
                recorded = self.recorded_type(e);
                recorded.as_ref()
            }
        };
        // a `try` call produces its success value
        let t = t
            .and_then(|t| match strip(t) {
                Type::Named(nt) if nt.package.is_empty() && nt.name == "Outcome" && !nt.args.is_empty() => Some(&nt.args[0]),
                _ => None,
            })
            .or(t);
        if n.name() == "literal" {
            if let Some(tok) = kids.first().and_then(|k| k.tok()) {
                if matches!(tok.kind, Kind::Str | Kind::Raw | Kind::Bytes) {
                    // text: a literal without interpolation is a view of static storage, which lends where a view is
                    // declared (6.6); an interpolation allocates a fresh String, and a literal converts to one where
                    // a `String` loan is declared: the function's own (D-386)
                    let mut core = want;
                    loop {
                        match core {
                            Type::Optional(i) => core = i,
                            Type::Loan { inner, .. } => core = inner,
                            _ => break,
                        }
                    }
                    // "without interpolation" is decided by the lexer's recorded holes, as `lower_names` decides it:
                    // an escaped `\${` opens no hole and prints literally on every backend (D-412)
                    let is_static = tok.kind != Kind::Str || expr::hole_sources(tok).is_empty();
                    if is_static && matches!(strip(core), Type::Named(nt) if nt.package.is_empty() && ["StringView", "BytesView"].contains(&nt.name.as_str())) {
                        return None;
                    }
                    return Some(source_text(n));
                }
            }
        }
        if OPS.contains(&n.name()) && kids.len() > 1 {
            // computed here: a trivial result holds nothing, any other is the function's own
            return match t {
                Some(t) if !self.dc.is_trivial(strip(t)) => Some(source_text(n)),
                _ => None,
            };
        }
        if t.map_or(false, |t| !self.is_bearing(&Self::lent(t).unwrap_or_else(|| t.clone()))) {
            return None; // trivial, a literal or unknown: it holds nothing
        }
        if matches!(n.name(), "tupleLit" | "recordLit" | "lambda") {
            return Some(source_text(n)); // constructed here, whatever its parts
        }
        if let Some(path) = self.path_of_expr(Some(n)) {
            if self.part_owners.contains(&root_of(&path)) {
                // the binding owns a part of what it holds (a `??` fallback, a tuple's own element, a branch's own
                // value): its value is the function's own on that path, lent or not (7.9; D-369, D-388, D-389)
                return Some(source_text(n));
            }
            if self.built_values.contains(&path) {
                // the whole of a binding a tuple or record literal initialised: the aggregate is the function's own, as
                // the literal is, though each part lends (7.6; D-2979); one of its parts, `p.0`, is judged as itself
                return Some(source_text(n));
            }
        }
        let t = t?;
        if Self::lent(t).is_some() || self.lent_operand(Some(n), env).is_some() {
            return None;
        }
        Some(source_text(n))
    }

    /// `unlent_in` over every `recover` of the handler `node`, at any depth of its statements: not one of a nested
    /// `catch`, whose handler recovers its own value, nor one inside a lambda (10.2; D-385).
    fn unlent_recovered(&self, node: N<'a>, want: &Type, env: &Env) -> Option<String> {
        for c in node.kids().into_iter().filter_map(|c| c.node()) {
            let hit = if c.name() == "statement" && c.kid(0).map_or(false, |k| k.text_is("recover")) {
                c.child_node("expr").and_then(|e| self.unlent_in(e, want, env, None))
            } else if c.name() == "lambda" || (c.name() == "outcomeExpr" && c.kids().iter().any(|k| k.text_is("catch"))) {
                None
            } else {
                self.unlent_recovered(c, want, env)
            };
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    /// `unlent_in` over every `give` that ends the arm or branch `node` is in, not one nested in an inner `if` or
    /// `match` expression (5.5).
    fn unlent_given(&self, node: N<'a>, want: &Type, env: &Env) -> Option<String> {
        for c in node.kids().into_iter().filter_map(|c| c.node()) {
            let hit = if c.name() == "statement" && c.kid(0).map_or(false, |k| k.text_is("give")) {
                c.child_node("expr").and_then(|e| self.unlent_in(e, want, env, None))
            } else if !matches!(c.name(), "matchExpr" | "ifExpr" | "lambda") {
                self.unlent_given(c, want, env)
            } else {
                None
            };
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    /// Start recording the types of the expressions inferred next when the result they produce is declared a loan,
    /// for `unlent_in`; true when this call started it, so its caller stops it. A recording already running (a
    /// lowering's, or an enclosing result's) is kept.
    pub fn lends_result(&mut self, ret: Option<&Type>) -> bool {
        if self.node_types.is_some() || ret.and_then(Self::lent).is_none() {
            return false;
        }
        self.node_types = Some(HashMap::new());
        true
    }

    /// The type recorded for `e` while it was inferred, or for the one expression it wraps; None when none was.
    fn recorded_type(&self, e: N<'a>) -> Option<Type> {
        let recorded = self.node_types.as_ref()?;
        let mut n = e;
        loop {
            if let Some(t) = recorded.get(&n.id()) {
                return Some(t.clone());
            }
            let kids = n.kids();
            if kids.len() != 1 {
                return None;
            }
            n = kids[0].node()?;
        }
    }

    /// What a loan lends, as the owned value a copy of it is: `alias T` gives `T` and `(alias T)?` gives `T?`; None for
    /// a type that is not a loan.
    pub fn lent(t: &Type) -> Option<Type> {
        match t {
            Type::Loan { inner, .. } => Some((**inner).clone()),
            Type::Optional(i) => Self::lent(i).map(|x| Type::Optional(Box::new(x))),
            Type::Tuple(items) => {
                let ls: Vec<Option<Type>> = items.iter().map(Self::lent).collect();
                if ls.iter().all(|l| l.is_none()) {
                    return None;
                }
                Some(Type::Tuple(items.iter().zip(ls).map(|(x, l)| l.unwrap_or_else(|| x.clone())).collect()))
            }
            Type::Record(fs) => {
                let ls: Vec<Option<Type>> = fs.iter().map(|(_, x)| Self::lent(x)).collect();
                if ls.iter().all(|l| l.is_none()) {
                    return None;
                }
                Some(Type::Record(fs.iter().zip(ls).map(|((k, x), l)| (k.clone(), l.unwrap_or_else(|| x.clone()))).collect()))
            }
            _ => None,
        }
    }

    /// A loan where an owned value is expected (a return, an annotated binding, an assignment, an `owned` argument or
    /// field, a payload, a recovered value) stays a loan (X-95): an owned value is made from it only by
    /// `copy` (7.5, 7.6; D-341). A trivial value needs no marker. Without one, a copyable value is E-OWN-001 (write
    /// `copy`); a value that is not Copyable has no owned copy at all, E-OWN-002. `want` is the expected type, or None
    /// where the position itself is owned; a loan or a view expected is lent on.
    pub fn loan_into_owned(&mut self, have: &Type, want: Option<&Type>, tok: &Token, what: &str) {
        self.loan_into_owned_at(have, want, tok, what, false);
    }

    fn loan_into_owned_at(&mut self, have: &Type, want: Option<&Type>, tok: &Token, what: &str, aggregate: bool) {
        // Compare aggregate constituents without erasing a loan in an owned sibling (X-754).
        match (have, want) {
            (h, Some(Type::Optional(w))) => {
                let h = if let Type::Optional(i) = h { i.as_ref() } else { h };
                self.loan_into_owned_at(h, Some(w), tok, what, aggregate);
                return;
            }
            (Type::Tuple(hs), Some(Type::Tuple(ws))) if hs.len() == ws.len() => {
                for (h, w) in hs.iter().zip(ws) { self.loan_into_owned_at(h, Some(w), tok, what, true); }
                return;
            }
            (Type::Record(hs), Some(Type::Record(ws))) if hs.len() == ws.len() && hs.iter().all(|(k, _)| ws.iter().any(|(n, _)| n == k)) => {
                for (k, h) in hs {
                    let w = &ws.iter().find(|(n, _)| n == k).unwrap().1;
                    self.loan_into_owned_at(h, Some(w), tok, what, true);
                }
                return;
            }
            _ => {}
        }
        if aggregate && matches!(want, Some(Type::Loan { .. })) && Self::lent(have).is_none() && self.is_bearing(have) {
            self.own_err("E-OWN-051", format!("{what} contains an owned {} where a loan is declared: an aggregate cannot relabel its owned constituent as a loan (7.6)", have.show()), tok, &tok.text, "owned value in a lent result", "LANG-07-06", "");
            return;
        }
        let Some(lent) = Self::lent(have) else { return };
        if let Some(mut w) = want {
            while let Type::Optional(i) = w {
                w = i;
            }
            match w {
                Type::Loan { .. } | Type::Unknown(_) => return,
                Type::Named(n) if (n.package.is_empty() && ["StringView", "BytesView", "ListView", "ListCursor"].contains(&n.name.as_str())) => return,
                _ => {}
            }
        }
        let mut core = &lent;
        while let Type::Optional(i) = core {
            core = i;
        }
        if matches!(core, Type::Unknown(_)) || self.dc.is_trivial(&lent) || self.copy_refused.contains(&(tok.line, tok.col)) {
            return;
        }
        if matches!(core, Type::Named(n) if (n.package.is_empty() && ["StringView", "BytesView", "ListView", "ListCursor"].contains(&n.name.as_str()))) {
            return; // a view held whole is a stored loan (E-OWN-053, E-OWN-090), not a copy
        }
        let place = tok.text.clone();
        if self.dc.is_copyable(&lent) {
            self.own_err(
                "E-OWN-001",
                format!("{what} must be owned, but it is a loan of {}: write `copy` to make an owned copy (a call's result is bound first, `let v = …`, then `copy v`)", lent.show()),
                tok,
                &place,
                "copy required",
                "LANG-07-01",
                "",
            );
            return;
        }
        let dup = if matches!(core, Type::Named(n) if (n.package.is_empty() && n.name == "Shared") || (n.package.is_empty() && n.name == "Weak")) { " (a `Shared` or `Weak` is duplicated with `retain()`)" } else { "" };
        self.own_err(
            "E-OWN-002",
            format!("{what} must be owned, but it is a loan of {}, which is not Copyable (6.11), so no owned copy can be made{dup}: keep the loan (a read parameter or a `from` result), or take the value out of its owner", lent.show()),
            tok,
            &place,
            "loan where an owned value is required",
            "LANG-07-01",
            "",
        );
    }

    pub fn is_bearing(&self, t: &Type) -> bool {
        if t.is_loan() {
            return false;
        }
        let base = base_type(strip(t));
        let s = &base;
        if matches!(s, Type::TypeParam(_)) {
            return true; // a type parameter is never trivial: a loan of a `T` stays a loan (6.12, X-513; D-352)
        }
        if !known(s) || is_strlit(s) || is_interp(s) {
            return false;
        }
        if let Type::Named(n) = s {
            if n.package.is_empty() && ["StringView", "BytesView", "ListView"].contains(&n.name.as_str()) {
                return false;
            }
        }
        !self.dc.is_trivial(s)
    }

    /// Whether `editable p` may be written: `p` rooted in a `let mut` binding, an `editable` parameter, an `editable`
    /// or `move` capture, a binding that holds an exclusive loan, or the method's own `editable self`.
    pub fn editable_root(&self, path: &str, env: &Env) -> bool {
        let kind = self.binding_kind(path, env).unwrap_or_default();
        let holder = self.own.holders.get(&root_of(path)).cloned();
        ["mut", "editable", "capture-editable", "capture-move", "capture-probe"].contains(&kind.as_str())
            || holder.as_ref().map_or(false, |h| h.borrow().mode == "editable")
            || (root_of(path) == "self" && self.self_mode == "editable self")
    }

    pub fn binding_kind(&self, path: &str, env: &Env) -> Option<String> {
        let r = root_of(path);
        match env_lookup(env, &r) {
            Some(b) => Some(b.kind),
            None => {
                if r == "self" {
                    Some("self".into())
                } else {
                    None
                }
            }
        }
    }

    /// The status of the record just made (it was deduplicated away if the last record is another).
    pub fn set_last_status(&mut self, status: &'static str) {
        if let Some(r) = self.dc.records.last_mut() {
            if r.code.starts_with("E-EFF") {
                r.status = status;
            }
        }
    }

    pub fn eff_err(&mut self, code: &str, msg: String, tok: &Token, required: &str, effect: &str, witness: &str, rule: &str) {
        self.rec(code, msg, rule, tok, Json::obj([("required_contract", Json::str(required)), ("violating_effect", Json::str(effect)), ("witness_path", Json::str(witness)), ("evidence", Json::str(self.eff.effects.iter().find(|(e, _)| e == effect).map_or("proved", |(_, label)| label.as_str())))]));
    }

    pub fn provenance(&self, path: &str, env: &Env) -> String {
        let root = root_of(path);
        let binding = env_lookup(env, &root);
        if root == "self" && binding.as_ref().map_or(true, |b| !b.kind.starts_with("capture-")) {
            return if self.self_mode == "editable self" { "footprint:self".into() } else { "none".into() };
        }
        if let Some(h) = self.own.holders.get(&root) {
            let owner = h.borrow().owner.clone();
            if root_of(&owner) != root {
                return self.provenance(&owner, env);
            }
        }
        let b = match env_lookup(env, &root) {
            Some(b) => b,
            None => return "none".into(),
        };
        if b.kind == "editable" {
            return format!("footprint:{root}");
        }
        if b.kind == "capture-alias" || b.kind == "capture-editable" {
            return "mutate".into();
        }
        if b.kind == "capture-move" || b.kind == "capture-copy" {
            return if self.lambda_kind.last().map_or(false, |k| k == "fn once") { "fresh".into() } else { "mutate".into() }; // X-762
        }
        if self.fresh.contains(&root) || ["mut", "let", "owned", "for", "pattern", "pattern-loan"].contains(&b.kind.as_str()) {
            return "fresh".into();
        }
        "mutate".into()
    }

    pub fn invalidate_local_cleanup(&mut self, path: &str, tok: &Token, env: &Env) {
        let roots: BTreeSet<_> = [root_of(path), root_of(&self.own.owner_path(path))].into_iter().collect();
        for root in roots {
            if let Some(binding) = env_lookup(env, &root) {
                if crate::future_effects::has_local_cleanup(&binding.ty) {
                    let value = crate::future_effects::forget_local_cleanup(&binding.ty);
                    env_update(env, &root, |b| b.ty = value.clone());
                    self.charge_drop(&value, tok);
                }
            }
        }
    }

    pub fn note_write(&mut self, path: &str, tok: &Token, env: &Env) {
        self.invalidate_local_cleanup(path, tok, env);
        let prov = self.provenance(path, env);
        if let Some(p) = prov.strip_prefix("footprint:") {
            self.eff.footprint.insert(p.to_string());
        } else if prov == "mutate" {
            self.eff.add("mutate", "proved", Some(tok));
        }
    }

    pub fn import_call(&mut self, callee: &Summary, tok: &Token, receiver_path: Option<String>, arg_places: &[(String, String)], env: &Env, is_async_callee: bool) {
        let skip: &[&str] = if is_async_callee { &["suspend", "fail"] } else { &["fail"] };
        self.eff.imports(callee, Some(tok), skip);
        for fp in callee.footprint.clone() {
            let place = if fp == "self" { receiver_path.clone() } else { arg_places.iter().find(|(p, _)| *p == fp).map(|(_, pl)| pl.clone()) };
            if let Some(place) = place {
                self.note_write(&place, tok, env);
            }
        }
    }

    /// The summary label of a call of function `d`: `function f` for the module's own function, which a unit of the
    /// module may have summarised; qualified by its module for another module's, whose summary its modifiers give
    /// (SP-12: the labels of two modules never meet).
    pub fn function_label(&self, d: &DeclRef<'a>) -> String {
        if d.module == self.module || crate::decls::library_decl(&d) || d.kind == "unknown" {
            format!("function {}", d.name)
        } else {
            format!("function {}::{}", d.module, d.name)
        }
    }

    /// As `function_label`, for method `m` of type `d`.
    pub fn method_label(&self, d: &DeclRef<'a>, m: &str) -> String {
        if d.module == self.module || crate::decls::library_decl(&d) || d.kind == "unknown" {
            format!("method {}.{m}", d.name)
        } else {
            format!("method {}::{}.{m}", d.module, d.name)
        }
    }

    fn derived_conversion_summary(&self, d: &DeclRef<'a>, sig: &Sig<'a>, seen: &mut BTreeSet<String>) -> Summary {
        let mut out = Summary::default();
        if d.kind == "enum" { out.add("alloc", "proved", None); return out; }
        let key = format!("{}:{}:{}", d.module, d.name, sig.name);
        if !seen.insert(key) { return out; }
        let Some(source) = self.decl_of(&sig.params[0].1) else { return out };
        for (name, (ft, _, _)) in d.fields.iter() {
            let Some((st, _, _)) = source.fields.get(name) else { continue };
            let st = &self.dc.subst(st, &self.dc.type_substitution(&source, &sig.params[0].1));
            let ft = &self.dc.subst(ft, &self.dc.type_substitution(d, &sig.ret));
            if !self.dc.is_trivial(st) { out.add("alloc", "proved", None); }
            if st == ft { continue; }
            if let Some(owner) = self.decl_of(st).filter(|o| o.has_cleanup) {
                let label = format!("cleanup {}", owner.name);
                self.requested.borrow_mut().insert(label.clone());
                out.imports(&self.read_summary(&label), None, &[]);
            }
            if let (Some(sb), Some(tb)) = (crate::conversions::base_of(st), crate::conversions::base_of(ft)) {
                if self.dc.is_core_type(st) && self.dc.is_core_type(ft) {
                    if let Some(row) = crate::conversions::resolve(sb, tb) {
                        if row.allocates() { out.add("alloc", "proved", None); }
                        continue;
                    }
                }
            }
            for (t, direction, other) in [(st, "to", ft), (ft, "from", st)] {
                let Some(owner) = self.decl_of(t) else { continue };
                for member in self.dc.instantiated_conversions(&owner, t) {
                    if member.direction == direction && member.other == *other && (member.exported || owner.module == d.module) {
                        let sub = if member.derived { self.derived_conversion_summary(&owner, &member.sig, seen) } else { self.callee_summary(Some(&owner), &member.sig, &self.method_label(&owner, &member.sig.name)) };
                        out.imports(&sub, None, &[]);
                    }
                }
            }
        }
        out
    }

    pub fn callee_summary(&self, d: Option<&DeclRef<'a>>, sig: &Sig<'a>, label: &str) -> Summary {
        if let Some(d) = d.filter(|_| sig.name.starts_with("derive:from:")) {
            return self.derived_conversion_summary(d, sig, &mut BTreeSet::new());
        }
        if label == "closure" {
            self.requested.borrow_mut().insert("closure".into());
            return self.summaries.get("closure").cloned().unwrap_or_default();
        }
        if d.is_some_and(|d| d.kind == "interface") {
            return self.opaque_summary(sig);
        }
        if sig.body.is_none() && sig.node.is_some() && !sig.has_mod("trusted") && d.is_some_and(|d| !crate::decls::library_decl(&d)) {
            // X-812: signature-only boundaries promise only their written claims.
            return self.opaque_summary(sig);
        }
        if sig.body.is_none() || sig.has_mod("trusted") {
            // the declaration the effect data names the operation by: the owning type of a method or associated
            // function, else the free function itself (an alias call names it; otherwise its label does)
            let owner = d.filter(|d| d.kind != "func");
            let fd = d.filter(|d| d.kind == "func").cloned().or_else(|| {
                if owner.is_some() {
                    return None;
                }
                label.strip_prefix("function ").and_then(|n| self.dc.table.get(n)).cloned()
            });
            let home = owner.cloned().or(fd);
            let auth = owner.map_or(false, |d| self.dc.implements_core_authority(d) || (AUTHORITIES.contains(&d.name.as_str()) && crate::decls::library_decl(d)));
            let mut s = library_summary(home.as_ref().map(|h| h.module.as_str()), owner.map(|d| d.name.as_str()), &sig.name, &sig.modifiers, auth, sig.receiver.as_deref(), &self.authority_params(sig));
            if sig.has_mod("async") {
                crate::future_effects::declared_terms(sig, &mut s);
                s.constrain(&self.claim_constraints(sig));
            }
            // Callback effects follow the declared type, including pure callbacks' allocation (11.3, X-610). A variant's
            // payload is stored, never called by its constructor (9.7; D-1609).
            for p in sig.params.iter().filter(|p| p.2 != "payload") {
                if let Type::Fn { modifiers, .. } = strip(&p.1) {
                    if !modifiers.iter().any(|m| m == "pure") {
                        s.authority_exclusions = Some(BTreeSet::new());
                        for e in ["io", "mutate", "nondet"] {
                            s.add_uncertain(e, "proved", "possible", None);
                        }
                    }
                    if !modifiers.iter().any(|m| m == "noalloc") {
                        s.add_uncertain("alloc", "proved", "possible", None);
                    }
                    let pool = owner.is_some_and(|d| d.module == "fortis.prelude" && d.name == "Scope" && sig.name == "launchBlocking");
                    if !modifiers.iter().any(|m| m == "async") && !pool { s.cancel_params.insert(format!("$callable:{}", p.0)); }
                    if !modifiers.iter().any(|m| m == "pure" || m == "async") && !pool {
                        s.add_uncertain("block", "proved", "possible", None);
                    }
                }
            }
            // a foreign `trusted` function of the program (not the standard library, whose summaries are tabled):
            // what it does is behind a trust boundary except for the claims its signature writes (X-132)
            let user = |d: &DeclRef<'a>| !crate::decls::library_decl(&d) && d.kind != "unknown";
            let foreign = sig.has_mod("trusted")
                && match d {
                    Some(d) => user(d),
                    None => label.strip_prefix("function ").map(|n| n.rsplit("::").next().unwrap_or(n)).and_then(|n| self.dc.table.get(n)).map_or(false, |f| f.kind == "func" && user(f)),
                };
            if s.needs_auth {
                s.auth_paths = self.authority_keys(sig);
                if let Some(owner) = owner.filter(|_| sig.receiver.is_some()) {
                    s.auth_paths.extend(self.receiver_authority_keys(&crate::decls::named_of_decl(owner, vec![])));
                }
            }
            if foreign {
                if !sig.has_mod("pure") {
                    for e in ["io", "mutate", "nondet"] {
                        s.add_uncertain(e, "trusted", "unknown", None);
                    }
                }
                if !sig.has_mod("noalloc") {
                    s.add_uncertain("alloc", "trusted", "unknown", None);
                }
            }
            if let Some(generated) = home.as_ref().and_then(|h| crate::effects::cancellation_data().get(&(h.module.clone(), owner.map(|d| d.name.clone()), sig.name.clone()))) {
                s.cancels = generated.cancels;
                s.cancel_params = generated.cancel_params.clone();
                s.cancel_guards = generated.cancel_guards.clone();
            }
            s.failures = if foreign { if sig.has_mod("try") { FailureSet::open() } else { FailureSet::default() } } else { sig.failures.clone().unwrap_or_else(|| if sig.has_mod("try") { FailureSet::open() } else { FailureSet::default() }) };
            return s;
        }
        self.requested.borrow_mut().insert(label.to_string());
        if let Some(d) = d.filter(|d| d.module != self.module) {
            if self.dc.library().modules.contains_key(&d.module) {
                let lm = &self.dc.library().modules[&d.module];
                let key = (lm.library.unwrap_or(self.dc.lib), d.module.clone());
                if !self.effect_modules.borrow().contains_key(&key) {
                    let home = self.dc.body_context(d);
                    self.effect_modules.borrow_mut().insert(key.clone(), (home, BTreeMap::new()));
                }
                let home = self.effect_modules.borrow()[&key].0.clone();
                let generated = sig.node.and_then(|n| n.tokens().first().copied()).is_some_and(|tok| fortis_di::models::codec_line_allowed(&home.file, tok));
                let mut out = Typer::new(home).declared_summary(sig);
                if sig.receiver.is_some() && !self.expanded_mods(sig).contains("pure") {
                    let paths = self.receiver_authority_keys(&crate::decls::named_of_decl(d, vec![]));
                    out.needs_auth |= !paths.is_empty();
                    out.auth_paths.extend(paths);
                }
                let local = if d.kind == "func" { format!("function {}", d.name) } else { format!("method {}.{}", d.name, sig.name) };
                // Concrete declarations cannot export a free type-parameter term.
                // Their concrete effects still come solely from the public signature.
                self.effect_required.borrow_mut().insert(key.clone());
                if let Some(work) = &self.effect_worklist { work.borrow_mut().read((key.clone(), local.clone())); }
                if let Some(inferred) = self.effect_modules.borrow()[&key].1.get(&local) {
                    out.cancels = inferred.cancels;
                    out.cancel_params = inferred.cancel_params.clone();
                    out.cancel_guards = inferred.cancel_guards.clone();
                } else { out.cancels = false; }
                let carries_future = crate::future_effects::contains_future(&sig.ret) || sig.params.iter().any(|(_, pt, _)| crate::future_effects::contains_future(pt));
                if !generated && d.type_params.is_empty() && sig.type_params.is_empty() && !carries_future { return out; }
                if crate::effects::parametric_modules().contains(&d.module) && !carries_future {
                    let owner = if d.kind == "func" { None } else { Some(d.name.clone()) };
                    if let Some(terms) = crate::effects::parametric_data().get(&(d.module.clone(), owner, sig.name.clone())) {
                        for (tp, operation, claims) in terms { out.term(tp, operation, claims); }
                    }
                    return out;
                }
                // Body-derived operations cross the boundary; speculative poll
                // permissions of an opaque callable are not forwarding effects.
                out.terms.retain(|(parameter, _), _| !parameter.starts_with("$future:"));
                self.effect_required.borrow_mut().insert(key.clone());
                if let Some(work) = &self.effect_worklist { work.borrow_mut().read((key.clone(), local.clone())); }
                if generated { return self.effect_modules.borrow()[&key].1.get(&local).cloned().unwrap_or_default(); }
                if let Some(summary) = self.effect_modules.borrow()[&key].1.get(&local) {
                    for ((tp, operation), claims) in &summary.terms { out.term(tp, operation, claims); }
                    out.returned = summary.returned.clone();
                }
                return out;
            }
            return self.declared_summary(sig);
        }
        self.read_summary(label)
    }

    fn read_summary(&self, label: &str) -> Summary {
        if let Some(work) = &self.effect_worklist {
            if label != "closure" { work.borrow_mut().read(((self.dc.lib, self.module.clone()), label.into())); }
        }
        self.summaries.get(label).cloned().unwrap_or_default()
    }

    fn publish_summary(&mut self, label: String, summary: Summary) {
        if let Some(work) = self.effect_worklist.as_ref().filter(|_| self.effect_publish_enabled) {
            if label != "closure" {
                let changed = !self.summaries.get(&label).unwrap_or(&Summary::default()).same_facts(&summary);
                work.borrow_mut().publish(((self.dc.lib, self.module.clone()), label.clone()), changed);
            }
        }
        self.summaries.insert(label, summary);
    }

    /// The cleanup terms of the type parameters a value of `t` destroys, at any depth. A type that holds itself at an
    /// ever larger argument (`Grow[T]` holding `Grow[List[T]]`) stops at the instantiation budget: a larger instance
    /// names no parameter a smaller one did not (D-3110), as checker/typer.py's `charge_drop` stops there.
    fn dependent_cleanup(&self, t: &Type, out: &mut Summary, seen: &mut Vec<Type>) {
        if t.is_loan() || seen.contains(t) || matches!(t, Type::Named(n) if past_budget(t, n, seen)) { return; }
        seen.push(t.clone());
        match t {
            Type::TypeParam(tp) => out.term(tp, "cleanup", &BTreeMap::new()),
            Type::Optional(inner) => self.dependent_cleanup(inner, out, seen),
            Type::Tuple(items) => for t in items { self.dependent_cleanup(t, out, seen); },
            Type::Record(fields) => for (_, t) in fields { self.dependent_cleanup(t, out, seen); },
            Type::Named(n) => {
                if self.dc.is_core_type(t) && ["List", "Array", "Set", "Map", "OrderedMap", "VariantMap", "FixedList", "FixedMap", "Shared", "Mutex", "Outcome"].contains(&n.name.as_str()) {
                    let parts = if n.name == "VariantMap" { &n.args[1.min(n.args.len())..] } else { &n.args[..] };
                    for a in parts { self.dependent_cleanup(a, out, seen); }
                }
                if let Some(d) = self.decl_of(t) {
                    let sub = self.dc.type_substitution(&d, t);
                    let mut parts: Vec<_> = d.fields.values().map(|f| f.0.clone()).collect();
                    parts.extend(d.variants.values().flat_map(|fs| fs.iter().map(|f| f.1.clone())));
                    if let Some(alias) = &d.alias { parts.push(alias.clone()); }
                    for part in parts { self.dependent_cleanup(&self.subst(&part, &sub), out, seen); }
                }
            }
            _ => {}
        }
        seen.pop();
    }

    fn opaque_summary(&self, sig: &Sig<'a>) -> Summary {
        let mut summary = self.declared_summary(sig);
        let claims = self.claim_constraints(sig);
        for (parameter, interface) in &sig.where_ {
            let mut pending = vec![interface.clone()];
            let mut seen = BTreeSet::new();
            while let Some(bound) = pending.pop() {
                let Some(declaration) = self.decl_of(&bound.as_type()) else { continue };
                if !seen.insert((declaration.module.clone(), declaration.name.clone())) { continue; }
                if declaration.module == "fortis.prelude" && declaration.name == "Copyable" {
                    summary.term(parameter, "copy", &claims);
                    summary.term(parameter, "cleanup", &claims);
                }
                for (operation, member) in declaration.methods.iter() {
                    summary.term(parameter, operation, &claims);
                    let returned = self.subst(&member.ret, &BTreeMap::from([("Self".into(), Type::TypeParam(parameter.clone()))]));
                    let mut destruction = Summary::default();
                    self.dependent_cleanup(&returned, &mut destruction, &mut Vec::new());
                    for (tp, op) in destruction.terms.keys() { if tp == parameter { summary.term(tp, op, &claims); } }
                }
                pending.extend(declaration.requires.iter().cloned());
            }
        }
        summary
    }

    pub fn declared_summary(&self, sig: &Sig<'a>) -> Summary {
        let mut expanded = sig.clone();
        expanded.modifiers = self.expanded_mods(sig).into_iter().collect();
        let mut s = Self::summary_from_modifiers(&expanded);
        s.cancels = true;
        s.footprint = sig.params.iter().filter(|p| p.2.trim_start_matches('.') == "editable").map(|p| p.0.clone()).collect();
        if sig.receiver.as_deref() == Some("editable self") { s.footprint.insert("self".into()); }
        s.authorities = self.authority_params(sig);
        s.needs_auth = !s.authorities.is_empty() && !expanded.has_mod("pure");
        if s.needs_auth { s.auth_paths = self.authority_keys(sig); }
        for c in &sig.contracts {
            if let Some(d) = self.dc.table.get(c).filter(|d| d.kind == "contract") {
                if let Some(effects) = d.items.get("forbids") {
                    for e in effects { s.remove(e); }
                }
            }
        }
        if s.has("io") {
            s.authority_exclusions = Some(sig.contracts.iter().filter_map(|c| self.dc.table.get(c).filter(|d| d.kind == "contract"))
                .flat_map(|d| d.items.get("excludes").into_iter().flatten().map(|a| self.contract_authority_key(&d, a)).collect::<Vec<_>>()).collect());
        }
        for (_, pt, mode) in &sig.params {
            if mode.trim_start_matches('.') == "owned" && !Self::tparams_of(pt).is_empty() {
                self.dependent_cleanup(pt, &mut s, &mut Vec::new());
            }
        }
        crate::future_effects::declared_terms(sig, &mut s);
        s.constrain(&self.claim_constraints(sig));
        s
    }

    pub fn summary_from_modifiers(sig: &Sig<'a>) -> Summary {
        let mut s = Summary::default();
        if sig.has_mod("try") {
            s.fails_with(&sig.failures.clone().unwrap_or_else(FailureSet::open), None, "proved");
        }
        if sig.has_mod("async") {
            s.add("suspend", "proved", None);
        }
        if sig.has_mod("recovers") {
            s.add("recovers", "proved", None);
        }
        // a function value's effects are those its type permits: possible, not shown to happen (11.3; X-132)
        if !sig.has_mod("pure") {
            for e in ["io", "mutate", "nondet"] {
                s.add_uncertain(e, "proved", "possible", None);
            }
        }
        if !sig.has_mod("noalloc") {
            s.add_uncertain("alloc", "proved", "possible", None);
        }
        if !sig.has_mod("pure") && !sig.has_mod("async") {
            s.add_uncertain("block", "proved", "possible", None);
        }
        s
    }

    pub fn expanded_mods(&self, sig: &Sig<'a>) -> BTreeSet<String> {
        let mut mods: BTreeSet<String> = sig.modifiers.iter().cloned().collect();
        for c in &sig.contracts {
            if let Some(d) = self.dc.table.get(c) {
                if d.kind == "contract" {
                    if let Some(m) = d.items.get("modifiers") {
                        mods.extend(m.iter().cloned());
                    }
                }
            }
        }
        mods
    }

    /// A `Shared[A]` handle carries A's authority (11.6, X-137).
    pub fn unshared<'t>(t: &'t Type) -> &'t Type {
        match strip(t) {
            Type::Named(n) if (n.package.is_empty() && n.name == "Shared") && n.args.len() == 1 => strip(&n.args[0]),
            s => s,
        }
    }

    /// An Authority type (11.6), `Shared[A]` included, recognised by its declaration: a program's own class named like a
    /// capability is not one (review of D-145); a type whose declaration is unknown keeps the name rule.
    pub fn is_authority(&self, t: &Type) -> bool {
        let s = Self::unshared(t);
        match s {
            Type::TypeParam(_) => self.dc.proves_interface(s, "Authority"),
            Type::Named(n) => match self.decl_of(s) {
                Some(d) if d.kind != "unknown" => self.dc.implements_core_authority(&d),
                _ => AUTHORITIES.contains(&n.name.as_str()),
            },
            _ => false,
        }
    }

    /// The nominal or bounded-parameter identity of one authority (11.6; D-1206).
    fn authority_key(&self, t: &Type) -> Option<String> {
        let s = Self::unshared(t);
        if !self.is_authority(t) { return None; }
        match s {
            Type::Named(n) => Some(n.interface_key()),
            Type::TypeParam(n) => Some(n.clone()),
            _ => None,
        }
    }

    pub fn authority_params(&self, sig: &Sig<'a>) -> BTreeSet<String> {
        sig.params.iter().filter_map(|p| self.authority_key(&p.1)).collect()
    }

    /// The receiver's own authority, else its direct authority fields (11.6; D-173).
    /// Shared authority fields and bounded parameters count; ordinary aggregates do not.
    pub fn receiver_authorities(&self, t: &Type) -> BTreeSet<String> {
        match self.authority_key(t) {
            Some(key) => BTreeSet::from([key]),
            None => self.receiver_authority_keys(t),
        }
    }

    pub fn authority_keys(&self, sig: &Sig<'a>) -> BTreeSet<String> {
        sig.params.iter().filter(|p| self.is_authority(&p.1)).flat_map(|p| self.receiver_authority_keys(&p.1)).collect()
    }

    pub fn receiver_authority_keys(&self, t: &Type) -> BTreeSet<String> {
        let s = Self::unshared(t);
        let mut own: BTreeSet<_> = self.authority_key(t).into_iter().collect();
        if let Some(d) = self.decl_of(s).filter(|d| d.kind == "class") {
            own.extend(d.fields.values().filter_map(|f| self.authority_key(&f.0)));
        }
        own
    }

    /// The closed data-adapter chain, allowed by its source authority (11.6; X-964, X-972).
    fn data_minted_keys(&self, t: &Type) -> BTreeSet<String> {
        let s = Self::unshared(t);
        let d = self.decl_of(s);
        let mut candidates = vec![s.clone()];
        if let Some(d) = d.filter(|d| d.kind == "class") {
            candidates.extend(d.fields.values().filter(|f| self.is_authority(&f.0)).map(|f| f.0.clone()));
        }
        let mut out = BTreeSet::new();
        for candidate in &candidates {
            let Some(source) = self.decl_of(Self::unshared(candidate)) else { continue };
            if !self.dc.std_module_name(&source.module) { continue; }
            // Sqlite.open mints a Database from FileSystem, Postgres.open from Network (X-972, X-1407)
            let minted: &[&str] = match (source.module.as_str(), source.name.as_str()) {
                ("fortis.host", "FileSystem") | ("fortis.host", "Network") => &["Database", "Db", "Tx"],
                ("fortis.data", "Database") => &["Db", "Tx"],
                ("fortis.data", "Db") => &["Tx"],
                _ => &[],
            };
            out.extend(minted.iter().map(|s| s.to_string()));
        }
        out
    }

    fn data_signature_keys(&self, sig: &Sig<'a>, self_t: Option<&Type>) -> BTreeSet<String> {
        let mut out: BTreeSet<_> = sig.params.iter().filter(|p| self.is_authority(&p.1)).flat_map(|p| self.data_minted_keys(&p.1)).collect();
        if sig.receiver.is_some() {
            if let Some(st) = self_t { out.extend(self.data_minted_keys(st)); }
        }
        out
    }

    pub fn is_entry_main(&self, label: &str) -> bool {
        label == "function main" && self.dc.entry_module.as_deref() == Some(self.module.as_str())
    }

    pub fn is_entry_main_decl(&self, d: &Decl<'a>) -> bool {
        d.kind == "func" && d.name == "main" && self.dc.entry_module.as_deref() == Some(d.module.as_str())
    }

    /// The entry `main` is never referenced from Fortis code: only the runtime calls it, once, so the capabilities it
    /// creates are created once (11.6, LANG-11-07).
    pub fn entry_main_ref(&mut self, d: &Decl<'a>, tok: &Token) {
        if self.is_entry_main_decl(d) {
            let w = if self.current_label.is_empty() { "a declaration".to_string() } else { self.current_label.clone() };
            self.eff_err(
                "E-EFF-010",
                "the entry `main` is referenced from Fortis code: only the runtime calls it, once, so the capabilities it creates are created once (11.6)".into(),
                tok,
                "no reference to the entry main",
                "io",
                &w,
                "LANG-11-07",
            );
        }
    }

    /// The `load` token of `Config.load(...)` initialising an annotated binding, alone or as the left operand of
    /// `or fail` or `or recover` (Platform 10.1, X-905): the annotation is its type argument.
    pub fn config_site(e: Option<N<'a>>) -> Option<(usize, usize)> {
        let mut n = e?;
        while n.nkids() == 1 && n.name() != "postfixExpr" && n.name() != "markerExpr" {
            match n.kid(0).and_then(|k| k.node()) {
                Some(k) => n = k,
                None => return None,
            }
        }
        if n.name() == "outcomeExpr" {
            let kids = n.kids();
            let words: Vec<&str> = kids.iter().filter_map(|k| k.tok()).map(|t| t.text.as_str()).collect();
            let recover = words.len() >= 2 && words[0] == "or" && words[1] == "recover";
            let fail = words.len() >= 2 && words[0] == "or" && words[1] == "fail" && kids.len() == 3;
            if recover || fail {
                n = kids[0].node()?;
            }
        }
        let tok = fortis_names::reading::call_name_token(n)?;
        Some((tok.line, tok.col))
    }

    /// `Config.load`'s type argument (Platform 10.1, X-905): the annotation of the binding the call initialises,
    /// which must be a configuration class; anywhere else the call has none to take (E-TYP-160).
    pub fn config_load_target(&mut self, tok: &Token, called: bool) -> Type {
        let target = if called { self.config_targets.get(&(tok.line, tok.col)).cloned() } else { None };
        let Some(target) = target else {
            self.typ(
                "E-TYP-160",
                "the type argument of `Config.load` is fixed by the binding it initialises: write `let config: AppConfig = Config.load(environment, files, args) or fail` (Platform 10.1)".into(),
                tok,
                "an annotated binding",
                "uninferred type arguments",
                &tok.text,
                "LANG-06-11",
            );
            return Type::Unknown("config".into());
        };
        if known(&target) {
            if let Some(why) = self.config_class_problem(&target, "", &[]) {
                self.typ("E-TYP-040", format!("`Config.load` needs a configuration class: {why} (Platform 10.1)"), tok, "a configuration class", &strip(&target).show(), &tok.text, "LANG-06-10");
            }
        }
        target
    }

    /// `t` is one of the standard library's types `names` (not a program's own type of that name).
    fn library_named(&self, t: &NamedT, names: &[&str]) -> bool {
        if !names.contains(&t.name.as_str()) {
            return false;
        }
        match self.dc.resolve_named(t, None) {
            None => true,
            Some(d) => crate::decls::library_decl(&d),
        }
    }

    /// Why `t` is not a configuration class (Platform 10.1, X-905), or None: a class without type parameters whose
    /// every field is Bool, an integer type, String (a range or `scalars:` refinement allowed), Secret[String], an
    /// optional of these, or a configuration class not already on its own path.
    pub fn config_class_problem(&self, t: &Type, path: &str, seen: &[String]) -> Option<String> {
        let s = strip(t);
        let d = match s {
            Type::Named(_) => self.dc.resolve_type(s, None),
            _ => None,
        };
        if path.is_empty() {
            match &d {
                Some(d) if d.kind == "class" && !crate::decls::library_decl(&d) => {
                    if !d.type_params.is_empty() {
                        return Some(format!("{} has type parameters", s.show()));
                    }
                }
                _ => return Some(format!("{} is not a class", s.show())),
            }
        }
        let d = d?;
        let mut keys: Vec<(String, String)> = Vec::new();
        for (fname, _) in d.fields.iter() {
            // one key per field in every layer: `aB` and `a_b` are both `a_b`, `APP__A_B` and `--a-b` (D-1137)
            let key = crate::literals::snake_case(fname);
            if let Some((_, first)) = keys.iter().find(|(k, _)| *k == key) {
                let at = if path.is_empty() { String::new() } else { format!("{path}.") };
                return Some(format!("fields `{at}{first}` and `{at}{fname}` are both the key `{key}`, so a layer that sets one would set the other"));
            }
            keys.push((key, fname.to_string()));
        }
        for (fname, (ft, _, _)) in d.fields.iter() {
            let where_ = if path.is_empty() { fname.to_string() } else { format!("{path}.{fname}") };
            let f = strip(ft);
            let leaf = match f {
                Type::Optional(inner) => &**inner,
                other => other,
            };
            let (base, kind): (Option<&NamedT>, Option<&str>) = match leaf {
                Type::Refined { base, kind, .. } => (Some(base), Some(kind.as_str())),
                Type::Named(n) => (Some(n), None),
                _ => (None, None),
            };
            if let Some(base) = base {
                let secret_text = kind.is_none()
                    && self.library_named(base, &["Secret"])
                    && base.args.len() == 1
                    && matches!(strip(&base.args[0]), Type::Named(a) if self.library_named(a, &["String"]));
                if (self.library_named(base, &["Bool"]) && kind.is_none())
                    || (self.library_named(base, INT_TYPE_NAMES) && matches!(kind, None | Some("range")))
                    || (self.library_named(base, &["String"]) && matches!(kind, None | Some("scalars")))
                    || secret_text
                {
                    continue;
                }
            }
            let nd = match f {
                Type::Named(_) => self.dc.resolve_type(f, None),
                _ => None,
            };
            if let Some(nd) = nd {
                if nd.kind == "class" && nd.type_params.is_empty() && !crate::decls::library_decl(&nd) {
                    if seen.iter().any(|x| *x == nd.name) || nd.name == d.name {
                        return Some(format!("field `{where_}` contains {} again", nd.name));
                    }
                    let mut deeper: Vec<String> = seen.to_vec();
                    deeper.push(d.name.clone());
                    if let Some(why) = self.config_class_problem(f, &where_, &deeper) {
                        return Some(why);
                    }
                    continue;
                }
            }
            return Some(format!(
                "field `{where_}` has type {}; a configuration field is Bool, an integer, String, Secret[String], an optional of these, or a configuration class",
                f.show()
            ));
        }
        None
    }

    /// `Host` of `fortis.host`, not a program's own class of that name.
    /// The class applies the JSON format's mixin `mixin` of `fortis.codec.json`, by declaration (6.10; X-903).
    pub fn applies_json(&self, d: &Decl<'a>, mixin: &str) -> bool {
        d.kind == "class"
            && d.mixins.iter().any(|mx| {
                self.dc.resolve_type(&Type::Named(mx.clone()), None).map_or(false, |md| md.kind == "mixin" && md.name == mixin && md.module == "fortis.codec.json")
            })
    }

    pub fn is_host(d: &Decl<'a>) -> bool {
        d.name == "Host" && d.kind == "class" && d.module == "fortis.host"
    }

    /// `Host.capabilities` (11.6, LANG-11-07): only a direct call in the entry `main`'s own body, at most once, outside
    /// every loop (its condition included), lambda and aspect hook; never taken as a value.
    pub fn capabilities_use(&mut self, tok: &Token, called: bool) {
        let w = if self.current_label.is_empty() { "a declaration".to_string() } else { self.current_label.clone() };
        if !called {
            self.eff_err("E-EFF-010", "`Host.capabilities` is taken as a value: the capabilities are created only by a direct call in the entry `main` (11.6)".into(), tok, "a direct call in the entry main", "io", &w, "LANG-11-07");
            return;
        }
        if !self.is_entry_main(&w) {
            self.eff_err("E-EFF-010", "`Host.capabilities()` is called outside the entry `main` (11.6)".into(), tok, "the entry main only", "io", &w, "LANG-11-07");
            return;
        }
        let caps_params = self.dc.table.get("main").and_then(|d| d.sig.as_ref().map(|sig| {
            sig.params.iter().any(|(_, t, _)| matches!(t, Type::Named(n) if n.package.is_empty() && fortis_names::reading::CAPABILITY_TYPES.contains(&n.name.as_str())))
        }));
        if caps_params == Some(true) {
            self.eff_err(
                "E-EFF-010",
                "`Host.capabilities()` is called in a `main` that takes capability parameters: the runtime has already created the capabilities, once (4.6, 11.6)".into(),
                tok,
                "no Host.capabilities() beside capability parameters",
                "io",
                &w,
                "LANG-11-07",
            );
            return;
        }
        let has = |c: &str| self.ctx.iter().any(|x| x == c);
        let inside = if has("lambda") {
            Some("a lambda")
        } else if has("hook") {
            Some("an aspect's hook")
        } else if has("loop") || has("whilecond") {
            Some("a loop")
        } else {
            None
        };
        if let Some(inside) = inside {
            self.eff_err(
                "E-EFF-010",
                format!("`Host.capabilities()` is called inside {inside}: the capabilities are created once, by a direct call in the entry `main`'s own body (11.6)"),
                tok,
                "a direct call in the entry main",
                "io",
                &w,
                "LANG-11-07",
            );
            return;
        }
        self.caps_calls += 1;
    }

    fn contract_authority_key(&self, contract: &DeclRef<'a>, name: &str) -> String {
        // A contract of another module is read in that module's context, which `module_context` loads afresh: for a
        // standard module, its whole declaration table with the prelude's, once per authority of every claimed contract
        // (D-2248). The answer depends only on that module, so this typer keeps it; `module_context`'s two effects
        // (this module's table published to the session, the other module's tree authorised) happen on every call.
        if contract.module != self.dc.module_name {
            if let Some(lm) = self.dc.library().modules.get(&contract.module) {
                self.dc.sess.loaded.borrow_mut().insert((self.dc.lib, self.dc.module_name.clone()), Rc::new(self.dc.table.clone()));
                fortis_di::models::authorize_tree(&lm.path, lm.tree());
                let key = (contract.module.clone(), contract.package.clone(), name.to_string());
                if let Some(k) = self.authority_keys.borrow().get(&key) {
                    return k.clone();
                }
                let k = self.contract_authority_key_in(contract, name);
                self.authority_keys.borrow_mut().insert(key, k.clone());
                return k;
            }
        }
        self.contract_authority_key_in(contract, name)
    }

    fn contract_authority_key_in(&self, contract: &DeclRef<'a>, name: &str) -> String {
        let home = self.dc.body_context(contract);
        home.table.get(name).filter(|d| d.kind != "unknown").map(|d| match crate::decls::named_of_decl(d, vec![]) {
            Type::Named(n) => n.interface_key(), _ => name.into()
        }).unwrap_or_else(|| name.into())
    }

    pub fn check_contracts(&mut self, sig: &Sig<'a>, head_tok: &Token, label: &str) {
        let params = self.authority_params(sig);
        for c in sig.contracts.clone() {
            let d = match self.dc.table.get(&c) {
                Some(d) if d.kind == "contract" => d.clone(),
                _ => {
                    let mut cands: Vec<String> = self.dc.table.decls.iter().filter(|(_, v)| v.kind == "contract").map(|(k, _)| k.clone()).collect();
                    cands.sort();
                    self.rec("E-NAM-001", format!("`{c}` is not a declared contract"), "LANG-11-06", head_tok, Self::nam(&c, cands));
                    continue;
                }
            };
            for f in d.items.get("forbids").cloned().unwrap_or_default() {
                if self.eff.has(&f) {
                    let site = self.eff.sites.get(&f).cloned().unwrap_or_else(|| head_tok.clone());
                    self.eff_err("E-EFF-001", format!("{label} carries contract {c}, which forbids `{f}`, but its body has that effect"), &site, &c, &f, label, "LANG-11-06");
                }
            }
            for a in d.items.get("requires").cloned().unwrap_or_default() {
                if !params.contains(&self.contract_authority_key(&d, &a)) {
                    self.eff_err("E-EFF-001", format!("{label} carries contract {c}, which requires capability {a}, but takes no parameter of that type"), head_tok, &c, "io", label, "LANG-11-06");
                }
            }
            for a in d.items.get("excludes").cloned().unwrap_or_default() {
                if params.contains(&self.contract_authority_key(&d, &a)) {
                    self.eff_err("E-EFF-001", format!("{label} carries contract {c}, which excludes capability {a}, but takes a parameter of that type"), head_tok, &c, "io", label, "LANG-11-06");
                } else if self.eff.may_use_authority(&self.contract_authority_key(&d, &a)) {
                    self.eff_err("E-EFF-001", format!("{label} carries contract {c}, which excludes capability {a}, but calls a function that requires it"), head_tok, &c, "io", label, "LANG-11-06");
                }
            }
        }
    }

    /// A declaration's written modifiers and the contracts it carries must agree, two by two (11.5, E-EFF-050): `pure`
    /// beside a required capability, a modifier beside `forbids` of the effect it permits, an authority both required
    /// and excluded. A contract's own contradiction is reported at the contract.
    pub fn check_contradictions(&mut self, sig: &Sig<'a>, head_tok: &Token, label: &str) {
        let mut parts: Vec<(String, BTreeMap<String, BTreeSet<String>>)> = vec![(String::new(), [("modifiers".to_string(), sig.modifiers.iter().cloned().collect())].into_iter().collect())];
        for c in &sig.contracts {
            if let Some(cd) = self.dc.table.get(c).filter(|cd| cd.kind == "contract") {
                let mut items = cd.items.clone();
                for clause in ["requires", "excludes"] {
                    let keys = items.get(clause).cloned().unwrap_or_default().iter().map(|a| self.contract_authority_key(cd, a)).collect();
                    items.insert(clause.into(), keys);
                }
                parts.push((c.clone(), items));
            }
        }
        let side = |o: &str| if o.is_empty() { "its own modifiers".to_string() } else { format!("contract {o}") };
        for c in crate::effects::contract_contradictions(&parts, true) {
            let msg = match c.kind {
                "pure" => format!("{label} is `pure` (by {}) and requires capability {} (by {}): a pure function receives no authority, so the declaration contradicts itself (11.5)", side(&c.first), c.claim, side(&c.second)),
                "forbids" => format!("{label} is `{}` (by {}), which permits `{}`, and forbids `{}` (by {}): the declaration contradicts itself (11.5)", c.claim, side(&c.first), c.effect, c.effect, side(&c.second)),
                _ => format!("{label} requires capability {} (by {}) and excludes it (by {}): the declaration contradicts itself (11.5)", c.claim, side(&c.first), side(&c.second)),
            };
            self.eff_err("E-EFF-050", msg, head_tok, &c.second, &c.effect, label, "LANG-11-06");
        }
    }

    pub fn claim_constraints(&self, sig: &Sig<'a>) -> BTreeMap<String, String> {
        let mods = self.expanded_mods(sig);
        let mut claims = BTreeMap::new();
        if mods.contains("pure") {
            for e in ["io", "mutate", "nondet", "block", "suspend"] { claims.insert(e.into(), "pure".into()); }
        }
        if mods.contains("noalloc") { claims.insert("alloc".into(), "noalloc".into()); }
        if mods.contains("async") { claims.insert("block".into(), "async".into()); }
        for contract in &sig.contracts {
            if let Some(d) = self.dc.table.get(contract).filter(|d| d.kind == "contract") {
                for effect in d.items.get("forbids").into_iter().flatten() { claims.insert(effect.clone(), contract.clone()); }
                for authority in d.items.get("excludes").into_iter().flatten() { claims.insert(format!("$authority:{}", self.contract_authority_key(d, authority)), contract.clone()); }
            }
        }
        claims
    }

    pub fn check_interface_terms(&mut self, d: &DeclRef<'a>, actual: &Type, tok: &Token) {
        let substitution = self.recv_subst(actual, d);
        for interface in &d.implements {
            let instantiated = self.subst(&Type::Named(interface.clone()), &substitution);
            let Some(definition) = self.decl_of(&instantiated) else { continue };
            let mut mapping = self.recv_subst(&instantiated, &definition);
            mapping.insert("Self".into(), actual.clone());
            for (member, signature) in definition.methods.iter() {
                let mut summary = self.declared_summary(signature);
                summary.terms.retain(|(tp, _), _| mapping.contains_key(tp));
                self.instantiate_terms(&summary, &mapping, tok, false);
                if let Some(implementation) = d.methods.get(member) {
                    let mut summary = self.callee_summary(Some(d), implementation, &self.method_label(d, member));
                    summary.terms.retain(|(tp, _), _| substitution.contains_key(tp));
                    self.instantiate_terms(&summary, &substitution, tok, false);
                }
            }
        }
    }

    pub fn effect_member(&self, declaration: &DeclRef<'a>, member: &str, seen: &mut BTreeSet<(String, String)>) -> Option<DeclRef<'a>> {
        if !seen.insert((declaration.module.clone(), declaration.name.clone())) { return None; }
        if declaration.methods.contains(member) { return Some(declaration.clone()); }
        for parent in &declaration.requires {
            if let Some(d) = self.dc.resolve_named(parent, None) {
                if let Some(found) = self.effect_member(&d, member, seen) { return Some(found); }
            }
        }
        None
    }

    pub fn operation_summary(&mut self, actual: &Type, operation: &str, tok: &Token, seen: &mut Vec<Type>) -> Summary {
        let saved = std::mem::take(&mut self.eff);
        let t = strip(actual);
        if matches!(operation, "poll" | "destroy") && (crate::future_effects::is_future(t) || matches!(t, Type::Fn { .. })) {
            self.eff = self.future_operation(t, operation);
        } else if operation == "cleanup" || operation == "dynamic" && !matches!(t, Type::TypeParam(_)) {
            // `dynamic`: the drop a conversion to `dynamic I` defers (X-875)
            self.charge_drop_parts(actual, tok, seen);
        } else if let Type::TypeParam(tp) = t {
            self.eff.term(tp, operation, &BTreeMap::new());
        } else if operation == "copy" {
            if known(t) && self.dc.copy_allocates(t) { self.eff.add("alloc", "proved", Some(tok)); }
        } else if !seen.contains(t) {
            let declaration = self.decl_of(t);
            if let Some((d, sig)) = declaration.as_ref().and_then(|d| d.methods.get(operation).map(|sig| (d, sig))) {
                let mut summary = self.callee_summary(Some(d), sig, &self.method_label(d, operation));
                self.eff.imports(&summary, Some(tok), &["fail", "suspend"]);
                // Method-own terms were substituted from the opaque signature at the originating call.
                summary.terms.retain(|(parameter, _), _| !sig.type_params.contains(parameter));
                self.instantiate_terms_seen(&summary, &self.recv_subst(t, d), tok, true, seen);
            } else if let Some((n, doing)) = match t {
                Type::Named(n) if past_budget(t, n, seen) => derived_doing(operation).map(|doing| (n, doing)),
                _ => None,
            } {
                // a derived operation on a type that holds itself at an ever larger argument follows its instantiations
                // no further than the drop analyses do: E-LIM-001, and what it runs is unknown (6.10, X-134; D-3051)
                self.drop_overflows.borrow_mut().push((n.name.clone(), doing.into()));
                self.report_drop_overflow(Some(tok));
                for e in ["alloc", "io", "mutate", "nondet"] {
                    self.eff.add_uncertain(e, "proved", "possible", Some(tok));
                }
            } else {
                let mut parts = Vec::new();
                if matches!(operation, "equals" | "compare" | "hash" | "display") {
                    match t {
                        Type::Optional(inner) => parts.push((**inner).clone()),
                        Type::Tuple(items) => parts.extend(items.iter().cloned()),
                        Type::Record(fields) => parts.extend(fields.iter().map(|f| f.1.clone())),
                        Type::Named(n) if self.dc.is_core_type(t) && ["List", "Array", "Set", "Map", "FixedList", "FixedMap", "Outcome", "Shared"].contains(&n.name.as_str()) => parts.extend(n.args.iter().cloned()),
                        _ => if let Some(d) = &declaration {
                            let interface = match operation { "equals" => "Equatable", "compare" => "Comparable", "hash" => "Hashable", _ => "Displayable" };
                            if d.derives.iter().any(|(name, _)| name == interface) {
                                parts.extend(d.fields.values().map(|f| f.0.clone()));
                                parts.extend(d.variants.values().flat_map(|fs| fs.iter().map(|f| f.1.clone())));
                            }
                            if let Some(alias) = &d.alias { parts.push(alias.clone()); }
                            let sub = self.dc.type_substitution(d, t);
                            parts = parts.iter().map(|part| self.subst(part, &sub)).collect();
                        },
                    }
                }
                seen.push(t.clone());
                for part in parts {
                    let summary = self.operation_summary(&part, operation, tok, seen);
                    self.eff.imports(&summary, Some(tok), &[]);
                    for ((parameter, member), claims) in &summary.terms { self.eff.term(parameter, member, claims); }
                }
                seen.pop();
            }
        }
        if self.dc.is_core_type(t) && crate::effects::lowering_allocates(&format!("{}.{}", core_name(t).unwrap_or(""), operation)) { self.eff.add("alloc", "proved", Some(tok)); }
        std::mem::replace(&mut self.eff, saved)
    }

    pub fn instantiate_terms(&mut self, summary: &Summary, substitution: &BTreeMap<String, Type>, tok: &Token, execute: bool) {
        self.instantiate_terms_seen(summary, substitution, tok, execute, &mut Vec::new());
    }

    fn instantiate_terms_seen(&mut self, summary: &Summary, substitution: &BTreeMap<String, Type>, tok: &Token, execute: bool, seen: &mut Vec<Type>) {
        for ((parameter, operation), claims) in &summary.terms {
            if !execute && (parameter.starts_with("$future:") || parameter.starts_with("$callable:")) && !substitution.contains_key(parameter) { continue; }
            let actual = self.subst(&Type::TypeParam(parameter.clone()), substitution);
            let resolved = self.operation_summary(&actual, operation, tok, seen);
            for (effect, claim) in claims {
                if operation == "dynamic" && effect != "block" {
                    continue; // a conversion to `dynamic` destroys nothing here (X-875)
                }
                if let Some(authority) = effect.strip_prefix("$authority:") {
                    if resolved.may_use_authority(authority) {
                        self.eff_err("E-EFF-001", format!("type argument {}: {operation} may use excluded capability {authority}, breaking `{claim}`; drop the claim, or use a type whose operation does not use that authority (11.3)", actual.show()), tok, claim, "io", &actual.show(), "LANG-11-06");
                        if let Some(r) = self.dc.records.last_mut() {
                            r.fields.insert("evidence".into(), Json::str(resolved.effects.iter().find(|(e, _)| e == "io").map(|(_, v)| v.as_str()).unwrap_or("proved")));
                        }
                        self.set_last_status(resolved.status("io"));
                    }
                } else if resolved.has(effect) && (operation == "dynamic" || claim == "dynamic") {
                    self.eff_err("E-EFF-020", format!("type argument {}: it becomes a `dynamic` value, but destroying it may block (its cleanup, or a field's, has `block`), and a `dynamic` value's destruction is charged without `block`: destroy the value in synchronous code, or keep the concrete type (11.3, X-875)", actual.show()), tok, "dynamic", "block", &actual.show(), "LANG-11-01");
                    if let Some(r) = self.dc.records.last_mut() {
                        r.fields.insert("evidence".into(), Json::str(resolved.effects.iter().find(|(e, _)| e == effect).unwrap().1.clone()));
                    }
                    self.set_last_status(resolved.status(effect));
                } else if resolved.has(effect) {
                    let blocking = claim == "async" && effect == "block";
                    let correction = if blocking { "route the blocking work through a pool, or use a type whose operation does not block".into() } else { format!("drop the claim, or use a type whose {operation} has no such effect") };
                    self.eff_err(if blocking { "E-EFF-020" } else { "E-EFF-001" }, format!("type argument {}: {operation} has effect `{effect}`, breaking `{claim}`; {correction} (11.3)", actual.show()), tok, claim, effect, &actual.show(), "LANG-11-01");
                    if let Some(r) = self.dc.records.last_mut() {
                        r.fields.insert("evidence".into(), Json::str(resolved.effects.iter().find(|(e, _)| e == effect).unwrap().1.clone()));
                    }
                    self.set_last_status(resolved.status(effect));
                }
            }
            for ((tp, op), inherited) in &resolved.terms {
                let op = if operation == "dynamic" && (op == "cleanup" || op == "destroy") { "dynamic" } else { op.as_str() };
                self.eff.term(tp, op, inherited);
                self.eff.term(tp, op, claims);
            }
            if execute && operation != "dynamic" {
                self.eff.imports(&resolved, Some(tok), &[]);
                if matches!(operation.as_str(), "poll" | "destroy") { self.eff.footprint.extend(resolved.footprint.iter().cloned()); }
            }
        }
    }

    pub fn check_claims(&mut self, sig: &Sig<'a>, head_tok: &Token, label: &str) {
        // Dependent operations remain parametric until their actual types are known (X-757).
        self.check_claims_inner(sig, head_tok, label);
    }

    /// E-EFF-060's repair for an open failure set under a closed `fails`, in a form that checks as written: the caught
    /// failure must be consumed before the new `fail` replaces it (E-OBL-005), by `report` or, in a `pure` function,
    /// which cannot `report`, by matching it (10.4, 10.5; D-926).
    fn open_failure_repair(mods: &BTreeSet<String>) -> &'static str {
        if mods.contains("pure") {
            "omit `fails`, or `catch e` and, as a `pure` function cannot `report e`, consume it with `match move e { otherwise => fail ... }`, failing with a declared error, and declare the function `recovers` (the arm discharges `e`; D-979)"
        } else {
            "omit `fails`, or `catch e`, `report e`, then `fail` with a declared error"
        }
    }

    /// The correction for a caught failure still live at `what` (E-OBL-005). A `pure` function cannot `report` (io,
    /// 11.2), and a chained `annotate` keeps the caught failure's identities, which a closed `fails` may not list
    /// (E-EFF-060), so there the failure is consumed by matching it, the new `fail` in the arm (10.5; D-926).
    fn consume_caught(&self, p: &str, what: &str) -> String {
        if self.current_pure && (what == "fail" || what == "or fail") {
            return format!("a `pure` function cannot `report {p}`, so consume it with `match move {p} {{ otherwise => ... }}` and write the `{what}` in that arm, in a function declared `recovers` (the arm discharges it; D-979)");
        }
        format!("write `report {p}` before the `{what}`, or chain it with `fail annotate(move {p}, \"...\")`")
    }

    fn check_claims_inner(&mut self, sig: &Sig<'a>, head_tok: &Token, label: &str) {
        let mods = self.expanded_mods(sig);
        if let Some(bound) = &sig.failures {
            if !self.eff.failures.subset(bound) {
                let tok = self.eff.site_outside(bound).cloned().unwrap_or_else(|| head_tok.clone());
                // an open part has no writable name, so the repair is to omit `fails` or catch it (D-915)
                let unwritable = if self.eff.failures.open && !bound.open { format!(": `...` stands for failures with no writable name, such as a decoder's (`Entry.fromJson(text)`), which no `fails` clause can list; {} (10.1; D-915)", Self::open_failure_repair(&mods)) } else { String::new() };
                self.eff_err("E-EFF-060", format!("{label} may escape failures {}, outside its written bound {}{unwritable}", self.eff.failures.show(), bound.show()), &tok, &format!("fails {}", bound.show()), "fail", label, "LANG-10-01");
            }
        }
        if label != "lambda" {
            if let Some(owner) = self.self_type.as_ref().and_then(|t| self.decl_of(t)) {
                let mut interfaces = owner.implements.clone();
                interfaces.extend(self.dc.table.implement_blocks.iter().filter(|(_, target, _, _)| target.interface_key() == crate::decls::named_of_decl(&owner, vec![]).named_ref().unwrap().interface_key()).map(|(i,_,_,_)| i.clone()));
                for interface in interfaces {
                    let idecl = self.dc.resolve_type(&interface.as_type(), None);
                    let promised = idecl.as_ref().and_then(|d| d.methods.get(&sig.name));
                    if let Some(bound) = promised.and_then(|s| s.failures.as_ref()) {
                        if sig.failures.is_none() && !self.eff.failures.subset(bound) {
                            self.typ("E-TYP-080", format!("{}.{} failure set exceeds {}.{}", owner.name, sig.name, interface.name, sig.name), head_tok, &bound.show(), &self.eff.failures.show(), &sig.name, "LANG-09-03");
                        }
                    }
                }
            }
        }
        self.check_contracts(sig, head_tok, label);
        self.check_contradictions(sig, head_tok, label);
        let site = |s: &Self, e: &str| s.eff.sites.get(e).cloned().unwrap_or_else(|| head_tok.clone());
        // the authority must be in this function's own signature (11.6): one a callee takes, reached through a value that
        // is not an Authority (`caps.clock` of a Capabilities), does not count; a lambda acts under its enclosing
        // function's (D-144)
        let mut own = if label == "lambda" { self.eff.authorities.clone() } else { self.authority_params(sig) };
        if label != "lambda" && sig.receiver.is_some() {
            if let Some(st) = self.self_type.clone() {
                own.extend(self.receiver_authorities(&st));
            }
        }
        let mut paths = self.authority_keys(sig);
        if label == "lambda" { paths.extend(self.authority_scope.iter().cloned()); }
        else if sig.receiver.is_some() {
            if let Some(st) = &self.self_type { paths.extend(self.receiver_authority_keys(st)); }
        }
        paths.extend(self.data_signature_keys(sig, self.self_type.as_ref()));
        let missing: Vec<_> = self.eff.auth_paths.difference(&paths).cloned().collect();
        if ((self.eff.needs_auth && own.is_empty()) || !missing.is_empty()) && !self.is_entry_main(label) {
            let t = site(self, "io");
            let detail = if missing.is_empty() { "an Authority value".into() } else { missing.join(", ") };
            self.eff_err("E-EFF-010", format!("{label} performs I/O requiring {detail}, which its signature does not name (11.6)"), &t,
                "an explicit Authority parameter", "io", label, "LANG-11-07");
        }
        if self.is_entry_main(label) && self.caps_calls > 1 {
            self.eff_err("E-EFF-010", "`Host.capabilities()` is called more than once in main: the capabilities are created once (11.6)".into(), head_tok, "one Host.capabilities() call", "io", label, "LANG-11-07");
        }
        if mods.contains("pure") && label != "lambda" {
            // a `pure` function may not take a capability parameter at all (11.5): the claim rules out the I/O it is for (D-145)
            for a in self.authority_params(sig) {
                self.eff_err("E-EFF-001", format!("{label} is declared `pure` but takes the capability {a}: a pure function receives no authority (11.5)"), head_tok, "pure", "io", label, "LANG-11-06");
            }
        }
        // the record's status says how certain the effect is (PROG-DIA-02, X-132)
        let why = |status: &str| match status {
            "unproved" => ": the declared boundary permits it, so its absence is not proved",
            "unknown" => ": it comes through a foreign `trusted` function that does not claim its absence, so it is behind a trust boundary",
            _ => "",
        };
        for effect in crate::effects::PURE_FORBIDS {
            if mods.contains("pure") && self.eff.has(effect) {
                let t = site(self, effect);
                let status = self.eff.status(effect);
                let verb = if status == "violated" { "has" } else { "may have" };
                self.eff_err("E-EFF-001", format!("{label} is declared `pure` but its body {verb} the `{effect}` effect{}", why(status)), &t, "pure", effect, label, if *effect == "mutate" { "LANG-11-02" } else { "LANG-11-01" });
                self.set_last_status(status);
            }
        }
        if mods.contains("noalloc") && self.eff.has("alloc") {
            let t = site(self, "alloc");
            let status = self.eff.status("alloc");
            let verb = if status == "violated" { "allocates" } else { "may allocate" };
            let call = if status == "unproved" { format!(" at call `{}`", t.text) } else { String::new() };
            self.eff_err("E-EFF-001", format!("{label} is declared `noalloc` but its body {verb}{call}{}", why(status)), &t, "noalloc", "alloc", label, "LANG-11-03");
            self.set_last_status(status);
        }
        let evidence = self.eff.effects.clone();
        let ef = |req: &str, eff: &str| Json::obj([("required_contract", Json::str(req)), ("violating_effect", Json::str(eff)), ("witness_path", Json::str(label)), ("evidence", Json::str(evidence.iter().find(|(e, _)| e == eff).map_or("proved", |(_, label)| label.as_str())))]);
        let failure_site = site(self, "fail");
        let reported_failure = self.dc.records.iter().any(|r| r.code == "E-ERR-001" && r.line == failure_site.line);
        if self.eff.has("fail") && !mods.contains("try") && !reported_failure {
            let t = site(self, "fail");
            self.eff_err("E-EFF-001", format!("{label} returns a failure but is not declared `try`"), &t, "try", "fail", label, "LANG-11-01");
        }
        // a modifier that changes the function's type is withheld where another use of it would then break (D-2012)
        if self.eff.has("suspend") && !mods.contains("async") {
            let t = site(self, "suspend");
            let c = if label != "lambda" && !self.try_breaks { self.insert_modifier("declare the effect", "async", &["try", "recovers", "coercion", "func"]) } else { None };
            self.rec_c("E-EFF-001", format!("{label} suspends (`await`) but is not declared `async`"), "LANG-11-05", &t, ef("async", "suspend"), c);
        }
        // a lambda writes `recovers` too (8.4; D-51.7): the correction puts it before the lambda's `fn`
        if self.eff.has("recovers") && !mods.contains("recovers") {
            let t = site(self, "recovers");
            let c = if label == "lambda" {
                // a lambda whose expected function type is not `recovers` would be refused there (D-2012)
                if self.lambda_recovers_breaks { None } else { self.lambda_toks.last().map(|(fnt, _)| self.insert_before("declare the effect", fnt, "recovers ")) }
            } else if self.try_breaks {
                None
            } else {
                self.insert_modifier("declare the effect", "recovers", &["coercion", "func"])
            };
            self.rec_c("E-EFF-001", format!("{label} discharges a failure without reporting it but is not declared `recovers`"), "LANG-10-05", &t, ef("recovers", "recovers"), c);
        }
        if self.eff.has("block") && mods.contains("async") {
            let t = site(self, "block");
            self.eff_err("E-EFF-020", format!("{label} is `async` but its body may block the executor's thread"), &t, "async", "block", label, "LANG-11-01");
            self.set_last_status(self.eff.status("block"));
        }
    }

    // ---- obligations (10) -----------------------------------------------------------------
    pub fn obl_err(&mut self, code: &str, msg: String, tok: &Token, origin: &str, path: &str, rule: &str) {
        self.rec(code, msg, rule, tok, Json::obj([("obligation_origin", Json::str(origin)), ("unconsumed_path", Json::str(path))]));
    }

    /// D-2980 (6.11): `List.at` hands back an owned copy of an element it only reads, as `Array.filled` copies its
    /// value, so the element type is Copyable: never linear, never `dynamic I`, never a type parameter without
    /// `T implements Copyable`. Reading by loan is `get(i)`, or an index proved in range (6.7).
    pub fn check_list_at_copy(&mut self, elem: &Type, tok: &Token) {
        if self.is_linear(elem) || !self.dc.is_copyable(strip(elem)) {
            let shown = diagnostic_types(&[elem]).remove(0);
            self.typ("E-TYP-090", format!("List.at hands back a copy of the element, so the element type must be Copyable; {shown} is not (6.11): read the element by loan with `get(i)`, or with an index `xs[i]` proved in range (6.7)"), tok, "Copyable", &shown, "List.at", "LANG-06-10");
        }
    }

    pub fn is_linear(&self, t: &Type) -> bool {
        if t.is_loan() {
            return false;
        }
        let s = strip(t);
        if let Type::TypeParam(n) = s {
            // the body's own `T: linear` (6.12, 10.7): that parameter is a linear type inside its body
            return self.linear_in_scope.contains(n);
        }
        self.dc.is_linear_with(s, &self.linear_in_scope)
    }

    /// Whether a type holds `tp` by value in the sense that needs `T: linear` (6.12, X-519): the parameter itself, or
    /// a structure whose linearity depends on `tp` (`T?`, `List[T]`). A lent `T` or an `(alias T from x)?` leaves the
    /// value with the caller, and a type that is linear whatever `tp` is (`Future[tp]`, `Task[tp]`, `fn once`) is one
    /// the obligation machinery holds at every instantiation, so neither needs the bound. The declaration's own
    /// linearity is judged with every type parameter non-linear (`dc.is_linear` never consults a body's bounds), so a
    /// caller's own `T: linear` never masks it. Results (including callback results) do not get the always-linear
    /// wrapper exemption: Outcome<List<T>> must not hide a call that drops T on a failure path (D-596).
    pub fn holds_by_value(&self, t: &Type, tp: &str, result: bool) -> bool {
        if t.is_loan() { return false; }
        match strip(t) {
            Type::Loan { .. } => false,
            Type::TypeParam(n) => n == tp,
            s if !result && known(s) && self.dc.is_linear(s) => false,
            Type::Optional(i) => self.holds_by_value(i, tp, result),
            s => Self::tparams_of(s).iter().any(|x| x == tp),
        }
    }

    /// E-OBL-003 where an instantiation fixes a linear type for a type parameter the signature holds by value without
    /// declaring it `T: linear` (6.12, 10.7): a call, and a generic function used as a value, alike (D-1890). A member's
    /// generic owner's type parameters are judged as the member's own (D-2010), explicit (`Wiper[Outcome[Int]].wipe(…)`)
    /// or inferred (`Wiper.wipe(…)`), against the owner's own `T: linear`.
    pub fn linear_holders(&mut self, sig: &crate::decls::Sig, m: &BTreeMap<String, Type>, where_: &str, tok: &Token, owner: Option<&crate::decls::Decl>) {
        self.owner_linear_holders(sig, m, tok, owner);
        for tp in &sig.type_params {
            if sig.linear.contains(tp) {
                continue;
            }
            let a = match m.get(tp) {
                Some(a) => strip(a).clone(),
                None => continue,
            };
            if !self.is_linear(&a) {
                continue;
            }
            match self.held_by(sig, tp).as_deref() {
                Some("") => self.obl_err("E-OBL-003", format!("{where_} cannot be instantiated with the linear type {} for `{tp}`: it holds `{tp}` by value and does not declare `{tp}: linear` (6.12)", a.show()), tok, &format!("{}:{}", tok.line, tok.col), tp, "LANG-10-02"),
                Some(held) => self.obl_err("E-OBL-003", format!("{where_} cannot be instantiated with the linear type {} for `{tp}`: its editable parameter `{held}` holds `{tp}` by value, so its body may drop one, and it does not declare `{tp}: linear` (10.7)", a.show()), tok, &format!("{}:{}", tok.line, tok.col), tp, "LANG-10-02"),
                None => {}
            }
        }
    }

    /// The owner's half of `linear_holders` (6.12, 10.7; D-2010): a type parameter of the generic class, enum or type that
    /// declares the member, which the member holds by value (a by-value result, as a constructor's or a variant's is, an
    /// `owned` parameter, a callback's result, an `editable` holder), fixed at a linear type the owner does not declare
    /// `T: linear`, refuses the owner's instantiation, with 6.12's record. A member that only lends `T`, or never names
    /// it, leaves the owner's instantiation to the value that holds one.
    fn owner_linear_holders(&mut self, sig: &crate::decls::Sig, m: &BTreeMap<String, Type>, tok: &Token, owner: Option<&crate::decls::Decl>) {
        let Some(owner) = owner else { return };
        if owner.type_params.is_empty() || !crate::decls::DeclChecker::judges_linear_arguments(owner) {
            return;
        }
        for tp in &owner.type_params {
            if owner.linear.contains(tp) || sig.type_params.contains(tp) {
                continue;
            }
            let a = match m.get(tp) {
                Some(a) => strip(a).clone(),
                None => continue,
            };
            if !self.is_linear(&a) {
                continue;
            }
            let Some(held) = self.held_by(sig, tp) else { continue };
            let args: Vec<Type> = owner.type_params.iter().map(|p| m.get(p).cloned().unwrap_or_else(|| Type::TypeParam(p.clone()))).collect();
            let instance = crate::decls::named_of_decl(owner, args).show();
            if held.is_empty() {
                self.dc.linear_instantiation_record(&instance, tp, &a.show(), tok);
            } else {
                self.obl_err("E-OBL-003", format!("{instance}.{} cannot be instantiated with the linear type {} for `{tp}`: its editable parameter `{held}` holds `{tp}` by value, so its body may drop one, and {} does not declare `{tp}: linear` (10.7)", sig.name, a.show(), owner.name), tok, &format!("{}:{}", tok.line, tok.col), tp, "LANG-10-02");
            }
        }
    }

    /// Where a generic signature holds its own type parameter `tp` by value, so that instantiating it at a linear type
    /// needs `tp: linear` (6.12, 10.7): `Some("")` for a by-value result, an `owned` parameter or a callback's result
    /// (X-519, D-596), the parameter's name for an `editable` one (D-1890), `None` when it holds none. An `editable`
    /// parameter holding `tp` (`editable List[T]`, `editable OrderedMap[K, V]`, a class field, `List[List[T]]`) lets
    /// the body drop an element by `clear`, an index write, `set` or a discarded `pop` while `tp` is unconstrained, so
    /// the judgement is made at the instantiation, for every shape alike. A bare `editable T` (or `T?`) is not such a
    /// holder: a parameter is never reassigned (7.2), so the body can change the value only through its own methods,
    /// which judge their own contents.
    pub fn held_by(&self, sig: &crate::decls::Sig, tp: &str) -> Option<String> {
        let by_value = self.holds_by_value(&sig.ret, tp, true) || sig.params.iter().any(|p|
            (p.2.trim_start_matches('.').starts_with("owned") && self.holds_by_value(&p.1, tp, false)) ||
            matches!(strip(&p.1), Type::Fn { ret, .. } if self.holds_by_value(ret, tp, true)));
        if by_value {
            return Some(String::new());
        }
        fn bare(t: &Type) -> bool {
            match strip(t) {
                Type::TypeParam(_) => true,
                Type::Optional(i) => bare(i),
                _ => false,
            }
        }
        sig.params.iter()
            .find(|p| p.2.trim_start_matches('.').starts_with("editable") && !bare(&p.1) && self.holds_by_value(&p.1, tp, false))
            .map(|p| p.0.clone())
    }

    pub fn obligate(&mut self, path: &str, tok: &Token) {
        let d = self.depth;
        self.own.open_obligation(path, tok.clone(), d);
    }

    pub fn optional_consume(&mut self, path: &str) {
        for (obligations, tok) in self.optional_scopes.clone() {
            if let Some((origin, depth)) = obligations.get(path) {
                if self.own.obligations.get(path).is_some_and(|(current, d)| current.line == origin.line && current.col == origin.col && d == depth) {
                    self.obl_err("E-OBL-001", "an argument of `?.` must not consume an existing obligation: test the receiver for null (`if c != null` or `if let present(x) = c`) and call in the present branch".into(), &tok, &format!("{}:{}", origin.line, origin.col), path, "LANG-10-01");
                }
            }
        }
    }

    pub fn consume(&mut self, path: Option<String>, line: usize, how: &str) {
        if let Some(p) = path {
            self.optional_consume(&p);
            self.own.close_obligation(&p, line, how);
        }
    }

    /// An owned binding of the function body: its cleanup is charged at the end of the function, and only when an
    /// exit, an unwind or a statement that may run code or unwind is reached while it may still be owned (X-822).
    /// Bindings of lambdas, deferred blocks, hooks and every other activation are charged where they are made.
    pub fn defer_drop(&mut self, name: &str, t: &Type, tok: &Token, depth: i64) {
        if self.drops.is_none() || !self.lambda_kind.is_empty() || self.defer_depth > 0 || self.ctx.iter().any(|c| c == "hook") {
            self.charge_drop(t, tok);
            return;
        }
        let key = format!("{name}@{}:{}", tok.line, tok.col);
        let runs = self.drop_runs_code(t, &mut Vec::new());
        self.report_drop_overflow(Some(tok));
        let drops = self.drops.as_mut().unwrap();
        if runs {
            drops.runs.insert(key.clone());
        }
        if let Some(entry) = drops.pending.iter_mut().find(|e| e.0 == key) {
            *entry = (key.clone(), t.clone(), tok.clone());
        } else {
            drops.pending.push((key.clone(), t.clone(), tok.clone()));
        }
        self.own.cleanups.insert(name, (key, depth));
    }

    /// Every binding that may still be owned here may be dropped here, and so may every value an enclosing
    /// statement has moved into a temporary it has not handed on yet.
    pub fn drop_risk(&mut self) {
        if let Some(drops) = self.drops.as_mut() {
            for (_, (key, _)) in &self.own.cleanups.items {
                drops.hit.insert(key.clone());
            }
            let flight: Vec<String> = drops.stack.iter().flat_map(|keys| keys.iter().cloned()).collect();
            drops.hit.extend(flight);
        }
    }

    /// An exit drops the bindings of the blocks it leaves that may still be owned. A destroyed value's cleanup is
    /// code too: when one may run, every other owned binding and value in flight may be dropped by an unwind.
    pub fn drop_exit(&mut self, min_depth: i64) {
        let Some(drops) = self.drops.as_mut() else { return };
        let mut runs = false;
        for (p, (key, d)) in self.own.cleanups.items.clone() {
            if d >= min_depth {
                runs = runs || drops.runs.contains(&key);
                drops.hit.insert(key);
                self.own.cleanups.remove(&p);
            }
        }
        if runs {
            self.drop_risk();
        }
    }

    /// Whether destroying a value of type `t` may run code: a cleanup, an environment or a future of its own, or a
    /// type the analysis cannot see into.
    pub fn drop_runs_code(&self, t: &Type, seen: &mut Vec<Type>) -> bool {
        if t.is_loan() {
            return false;
        }
        let s = strip(t).clone();
        if matches!(s, Type::TypeParam(_) | Type::Fn { .. } | Type::Dynamic(_)) || crate::future_effects::is_future(&s) || !known(&s) {
            return true;
        }
        match &s {
            Type::Optional(inner) => return self.drop_runs_code(inner, seen),
            Type::Tuple(items) => return items.iter().any(|x| self.drop_runs_code(x, seen)),
            Type::Record(fields) => return fields.iter().any(|(_, x)| self.drop_runs_code(x, seen)),
            Type::Named(_) => {}
            _ => return false,
        }
        if seen.contains(&s) {
            return false;
        }
        if let Type::Named(n) = &s {
            if past_budget(&s, n, seen) {
                self.drop_overflows.borrow_mut().push((n.name.clone(), "destroying".into())); // reported where a token is (D-2562); it may run code, unseen
                return true;
            }
        }
        seen.push(s.clone());
        if let Type::Named(n) = &s {
            if n.args.iter().any(|x| self.drop_runs_code(x, seen)) {
                return true;
            }
        }
        let Some(cd) = self.decl_of(&s) else { return false };
        if cd.has_cleanup || (cd.module == "fortis.host" && cd.name == "File") {
            return true;
        }
        let sub = self.dc.type_substitution(&cd, &s);
        let mut parts: Vec<Type> = cd.fields.values().map(|f| f.0.clone()).collect();
        parts.extend(cd.variants.values().flat_map(|fields| fields.iter().map(|f| f.1.clone())));
        if let Some(alias) = &cd.alias {
            parts.push(alias.clone());
        }
        parts.iter().any(|ft| self.drop_runs_code(&self.dc.subst(ft, &sub), seen))
    }

    /// Charge, in registration order, the cleanup of every binding some exit may have dropped (X-822).
    pub fn settle_drops(&mut self) {
        let Some(mut drops) = self.drops.take() else { return };
        for (_, (key, _)) in &self.own.cleanups.items {
            drops.hit.insert(key.clone());
        }
        for (key, t, tok) in &drops.pending {
            if drops.hit.contains(key) {
                self.charge_drop(t, tok);
            }
        }
    }

    /// The tokens run no code and cannot unwind: local names, plain literals, `move`, `if`, `return`, simple `let`
    /// statements and constructors of classes whose construction runs nothing but the given values (X-822). Anything
    /// else (a call, an operator, a member, an interpolation, a pattern) may run user code, which may reach
    /// `checkpoint()` and unwind (12.4), or may bind parts its owner was charged for.
    pub fn inert_tokens(&self, ts: &[&Token]) -> bool {
        const WORDS: [&str; 11] = ["let", "mut", "return", "move", "if", "else", "give", "null", "present", "true", "false"];
        const PUNCT: [&str; 7] = ["(", ")", ",", ":", "{", "}", "="];
        for (i, t) in ts.iter().enumerate() {
            match t.kind {
                Kind::Newline | Kind::Nl | Kind::Int | Kind::Float => continue,
                Kind::Lower => {
                    if self.dc.table.get(&t.text).is_some() {
                        return false; // a module-level name, not a local binding
                    }
                }
                Kind::Upper => {}
                Kind::Str => {
                    if t.text.contains("${") || !t.interps.is_empty() {
                        return false;
                    }
                }
                Kind::Kw => {
                    if !WORDS.contains(&t.text.as_str()) {
                        return false;
                    }
                    if t.text == "let" && i > 0 && !matches!(ts[i - 1].kind, Kind::Newline | Kind::Nl) && ts[i - 1].text != "{" {
                        return false; // `if let`: a pattern binding, not a statement of its own
                    }
                }
                Kind::Punct if PUNCT.contains(&t.text.as_str()) => {
                    if t.text == "(" && i > 0 {
                        let prev = ts[i - 1];
                        let ok = (prev.kind == Kind::Kw && matches!(prev.text.as_str(), "present" | "return" | "give" | "move" | "if"))
                            || (prev.kind == Kind::Upper && !(i > 1 && ts[i - 2].text == ".") && self.inert_constructor(&prev.text))
                            || (prev.kind == Kind::Punct && matches!(prev.text.as_str(), "(" | "," | "=" | ":"));
                        if !ok {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
        true
    }

    fn inert_constructor(&self, name: &str) -> bool {
        match self.dc.table.get(name) {
            Some(d) if d.kind == "class" && d.requires.is_empty() && !d.methods.contains("validate") => !d.fields.iter().any(|(_, (_, _, has_default))| *has_default),
            _ => false,
        }
    }

    pub fn inert_statement(&self, st: N<'a>) -> bool {
        let ts = st.tokens();
        let words: Vec<&Token> = ts.iter().copied().filter(|t| !matches!(t.kind, Kind::Newline | Kind::Nl)).collect();
        let Some(head) = words.first() else { return true };
        match head.text.as_str() {
            "let" => {
                let rest = if words.len() > 1 && words[1].text == "mut" { &words[2..] } else { &words[1..] };
                if rest.len() < 2 || rest[0].kind != Kind::Lower || !matches!(rest[1].text.as_str(), "=" | ":") {
                    return false; // a pattern binds parts whose cleanup its owner was charged for
                }
            }
            "if" => {
                if words.len() > 1 && words[1].text == "let" {
                    return false;
                }
            }
            "return" | "give" => {}
            _ => return false,
        }
        self.inert_tokens(&ts)
    }

    pub fn report_open(&mut self, min_depth: i64, where_: &str) {
        self.drop_exit(min_depth);
        for (p, (tok, d)) in self.own.obligations.items.clone() {
            if self.catch_bound.contains(&p) && min_depth == 0 {
                self.discharges.push((tok.line, "catch left by return/fail/Never".into()));
                self.eff.add("recovers", "proved", Some(&tok));
                self.own.close_obligation(&p, tok.line, "discharged");
                continue;
            }
            if d >= min_depth {
                self.obl_err(
                    "E-OBL-001",
                    format!("the linear value in `{p}` is dropped {where_} without being consumed (or fail, or recover, catch, match, report, move)"),
                    &tok,
                    &format!("{}:{}", tok.line, tok.col),
                    &p,
                    "LANG-10-01",
                );
                self.own.forget(&p);
            }
        }
    }

    pub fn linear_loop_exit(&mut self, min_depth: i64, tok: &Token, what: &str, unwind: bool) {
        for (depth, item) in self.linear_loops.clone() {
            if depth >= min_depth {
                self.obl_err(
                    if unwind { "E-OBL-005" } else { "E-OBL-001" },
                    format!("`{what}` may leave unvisited linear elements in the consuming loop binding `{}`; finish the loop and consume every item (5.3)", item.text),
                    tok, &format!("{}:{}", item.line, item.col), &format!("remainder of {}", item.text),
                    if unwind { "LANG-06-09" } else { "LANG-10-01" },
                );
            }
        }
    }

    pub fn cancellation(&mut self, mut cancels: bool, parameters: &BTreeSet<String>, mapping: &BTreeMap<String, Type>, tok: &Token) -> (bool, BTreeSet<String>) {
        let mut pending = BTreeSet::new();
        for parameter in parameters {
            if let Some(method) = parameter.strip_prefix("$method:") {
                let (owner, method) = method.split_once(':').unwrap();
                match mapping.get(&format!("$argument:{owner}")) {
                    None => { pending.insert(parameter.clone()); }
                    Some(Type::Dynamic(_) | Type::TypeParam(_)) => cancels = true,
                    Some(actual) => {
                        let operation = self.operation_summary(actual, method, tok, &mut vec![]);
                        cancels |= operation.cancels;
                        pending.extend(operation.cancel_params);
                    }
                }
                continue;
            }
            match mapping.get(parameter) {
                Some(actual @ Type::Fn { .. }) if actual.deferred().is_some() => {
                    let info = actual.deferred().unwrap();
                    cancels |= info.poll.cancels;
                    pending.extend(info.poll.cancel_params.iter().cloned());
                }
                None => { pending.insert(parameter.clone()); }
                _ => cancels = true,
            }
        }
        (cancels, pending)
    }

    pub fn check_cancellation_guards(&mut self, guards: &[(Type, bool, BTreeSet<String>)], mapping: &BTreeMap<String, Type>, tok: &Token) -> Vec<(Type, bool, BTreeSet<String>)> {
        let mut pending = Vec::new();
        for (live, definite, callbacks) in guards {
            let (definite, callbacks) = self.cancellation(*definite, callbacks, mapping, tok);
            let live = self.subst(live, mapping);
            if !(definite || !callbacks.is_empty()) || !self.is_linear(&live) || (!has_free(&live) && self.dc.implements(strip(&live), "Abandonable")) { continue; }
            if has_free(&live) {
                pending.push((live, definite, callbacks));
            } else {
                self.obl_err("E-OBL-005", format!("the callee may hold a linear {} across a cancellation point, and its type is not Abandonable (12.4)", live.show()), tok, &format!("{}:{}", tok.line, tok.col), "callee obligation", "LANG-06-09");
            }
        }
        pending
    }

    /// A value owned by the enclosing activation while a defer or hook runs.
    pub fn live_at_cancellation(&mut self, t: &Type, origin: &Token, path: &str, tok: &Token, what: &str, definite: bool, parameters: &BTreeSet<String>) {
        if !(definite || !parameters.is_empty()) || !self.is_linear(t) { return; }
        if has_free(t) {
            let guard = (t.clone(), definite, parameters.clone());
            if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
        } else if !self.dc.implements(&strip(t), "Abandonable") {
            self.obl_err("E-OBL-005", format!("the linear value in `{path}` is live across `{what}`, which may unwind the function, and its type is not Abandonable"), tok, &format!("{}:{}", origin.line, origin.col), path, "LANG-06-09");
        }
    }

    /// Judge each registered defer against the exit state, including the outgoing value.
    pub fn deferred_cancellation(&mut self, min_depth: i64, tok: &Token, env: &Env, result: Option<&Type>) {
        for (depth, blk) in self.defer_bodies.clone().into_iter().rev() {
            if depth < min_depth { continue; }
            let site = ftok(blk);
            let (definite, parameters) = self.defer_cancellations.get(&(site.line, site.col)).cloned().unwrap_or_default();
            if !definite && parameters.is_empty() { continue; }
            for (path, (origin, _)) in self.own.obligations.items.clone() {
                if let Some(t) = env_get(env, &path) {
                    self.live_at_cancellation(&t, &origin, &path, tok, "defer", definite, &parameters);
                }
            }
            if let Some(t) = result { self.live_at_cancellation(t, tok, "exit value", tok, "defer", definite, &parameters); }
        }
    }

    pub fn cancel_point(&mut self, tok: &Token, what: &str, env: &Env, definite: bool, parameters: &BTreeSet<String>) {
        for (t, _, _, linear, _, tag) in self.in_flight.clone() {
            if linear && has_free(&t) && !self.typing_failed(tag) {
                let guard = (t, definite, parameters.clone());
                if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
            }
        }
        let mut deferred = Vec::new();
        for (path, obligation) in self.own.obligations.items.iter() {
            if let Some(b) = env_lookup(env, path).filter(|b| has_free(&b.ty)) {
                let guard = (b.ty.clone(), definite, parameters.clone());
                if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
                deferred.push((path.clone(), obligation.clone()));
            }
        }
        for (path, _) in &deferred { self.own.obligations.remove(path); }
        let loops = std::mem::take(&mut self.linear_loops);
        for (depth, item) in &loops {
            if let Some(t) = env_get(env, &item.text).filter(has_free) {
                let guard = (named_args("List", vec![t]), definite, parameters.clone());
                if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
            } else { self.linear_loops.push((*depth, item.clone())); }
        }
        self.unwind_point(tok, what, env, None);
        self.linear_loops = loops;
        for (path, obligation) in deferred { self.own.obligations.insert(&path, obligation); }
    }

    pub fn unwind_point(&mut self, tok: &Token, what: &str, env: &Env, keep: Option<&str>) {
        self.linear_loop_exit(0, tok, what, true);
        self.drop_risk(); // unwinding drops every owned binding (X-822)
        if what == "await" {
            for (t, _, _, linear, _, tag) in self.in_flight.clone() {
                if linear && has_free(&t) && !self.typing_failed(tag) {
                    let guard = (t, true, BTreeSet::new());
                    if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
                }
            }
        }
        self.leave_flight(tok, what, -1, true); // and every fresh operand not handed on yet (11.3; D-881, D-933)
        for (p, (tok0, _)) in self.own.obligations.items.clone() {
            if Some(p.as_str()) == keep {
                continue;
            }
            if self.catch_bound.contains(&p) {
                // a caught failure is consumed by `report`, `fail`, `move` or `match` (10.4): leaving the handler by
                // another failure would lose it, as a match arm's failure binding would (12.4, D-904)
                let origin = format!("{}:{}", tok0.line, tok0.col);
                let repair = self.consume_caught(&p, what);
                self.obl_err("E-OBL-005", format!("the failure caught in `{p}` is live at `{what}`, which may leave the handler without consuming it: {repair} (10.4)"), tok, &origin, &p, "LANG-06-09");
                continue;
            }
            let t = if p.contains('.') { None } else { env_get(env, &p) };
            if let Some(t) = &t {
                if what == "await" && has_free(t) {
                    let guard = (t.clone(), true, BTreeSet::new());
                    if !self.eff.cancel_guards.contains(&guard) { self.eff.cancel_guards.push(guard); }
                    continue;
                }
                if known(strip(t)) && self.dc.implements(strip(t), "Abandonable") {
                    continue;
                }
            }
            let origin = format!("{}:{}", tok0.line, tok0.col);
            if what == "await" {
                self.obl_err("E-OBL-005", format!("the linear value in `{p}` is live across `await`, a cancellation point, and its type is not Abandonable"), tok, &origin, &p, "LANG-06-09");
            } else {
                self.obl_err("E-OBL-005", format!("the linear value in `{p}` is live across `{what}`, which may unwind the function, and its type is not Abandonable"), tok, &origin, &p, "LANG-06-09");
            }
        }
    }

    pub fn report_half(&mut self) {
        for (p, tok) in std::mem::take(&mut self.own.half) {
            self.obl_err("E-OBL-001", format!("the linear value in `{p}` is consumed on one path only; every path must consume it"), &tok, &format!("{}:{}", tok.line, tok.col), &p, "LANG-10-01");
        }
    }

    /// A conditional operand may not run: the right of `&&` / `||` / `??`, or an `or recover` / `catch`
    /// handler (LR 5.7, 10.2). Join its ownership with the path that skips it and report a consume that
    /// happened on only one of them (LR 7.4, 10.1). Reservations belong to the call being typed.
    /// Reports immediately: `Owners::join` drops an earlier half, and a later `if` or `match` must not
    /// be the only report or a second one.
    pub fn join_conditional(&mut self, skip: &Owners) {
        let reservations = self.own.reservations.clone();
        self.own = skip.join(&self.own);
        self.own.reservations = reservations;
        self.report_half();
    }

    pub fn holder_chain(&self, path: &str) -> BTreeSet<String> {
        let mut chain = BTreeSet::new();
        let mut cur = Some(root_of(path));
        while let Some(c) = cur {
            if c.is_empty() || chain.contains(&c) {
                break;
            }
            chain.insert(c.clone());
            cur = match self.own.holders.get(&c) {
                Some(h) => {
                    let h = h.borrow();
                    let r = h.parent.clone().unwrap_or_else(|| root_of(&h.owner));
                    if r != c {
                        Some(r)
                    } else {
                        None
                    }
                }
                None => None,
            };
        }
        chain
    }

    /// The active loans of `path`'s owner held by other bindings. A loan drawn through a read path (an item a cursor's
    /// `next()` lent, 7.6) is the owner's, not the path's: using the path itself leaves it alone (D-348).
    pub fn foreign_loans(&self, path: &str) -> Vec<Loan> {
        let chain = self.holder_chain(path);
        self.own
            .active(path)
            .into_iter()
            .filter(|l| {
                let l = l.borrow();
                l.holder.as_ref().map_or(false, |h| !chain.contains(h)) && !l.via.as_ref().map_or(false, |v| chain.contains(v))
            })
            .collect()
    }

    fn mutation_receiver(&self, typ: &Type) -> Type {
        // Resolve every optional/loan layer, including a substituted field's layers (X-992).
        let mut t = self.subst(typ, &self.storage_substitution);
        let mut seen = BTreeSet::new();
        loop {
            t = match t {
                Type::Optional(inner) | Type::Loan { inner, .. } => *inner,
                Type::Refined { base, .. } => Type::Named(base),
                Type::Named(ref n) if n.package.is_empty() && n.name == "Shared" && !n.args.is_empty() => n.args[0].clone(),
                _ => {
                    let Some(d) = self.decl_of(&t).filter(|d| d.kind == "type" && d.alias.is_some()) else { return t; };
                    if !seen.insert((d.type_identity(), d.name.clone())) { return t; }
                    self.subst(d.alias.as_ref().unwrap(), &self.recv_subst(&t, &d))
                }
            };
        }
    }

    fn field_write_forbidden(&mut self, typ: &Type, member: &str, tok: &Token) -> bool {
        let decl = self.decl_of(typ);
        let (model, message) = if let Some(d) = decl.as_ref().filter(|d| d.model_key.as_deref() == Some(member)) {
            (d.name.clone(), format!("model {} key `{member}` is fixed at construction and cannot be assigned, lent editable or moved out", d.name))
        } else if decl.as_ref().is_none_or(|d| !d.fields.contains(member)) {
            (typ.show(), format!("field `{member}` of {} is not proved writable: an abstract or unresolved receiver may hold a model key; use a bound's method with a checked implementation", typ.show()))
        } else { return false; };
        self.rec("E-DATA-007", message, "PLAT-05-01", tok,
            Json::obj([("model", Json::str(model)), ("entry", Json::str(member)), ("candidates", Json::Arr(vec![]))]));
        true
    }

    fn model_key_write(&mut self, path: &str, tok: &Token, env: &Env) -> bool {
        // Every field on a mutating place is checked on its resolved receiver (X-992).
        let mut parts = path.split('.');
        let root = parts.next().unwrap_or("");
        let mut typ = if root == "self" { self.self_type.clone() } else { env_lookup(env, root).map(|b| b.ty) };
        for part in parts {
            let Some(t) = typ else { return false; }; // an earlier name/type diagnostic owns this invalid path
            let t = self.mutation_receiver(&t);
            if part.starts_with('[') {
                typ = Some(match &t {
                    Type::Tuple(items) => part.trim_start_matches('[').trim_end_matches(']').parse::<usize>().ok().and_then(|i| items.get(i)).cloned().unwrap_or_else(|| Type::Unknown("element".into())),
                    Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "List" | "Array" | "FixedList" | "ListView") => n.args.first().cloned().unwrap_or_else(|| Type::Unknown("element".into())),
                    Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Map" | "OrderedMap" | "FixedMap") => n.args.get(1).cloned().unwrap_or_else(|| Type::Unknown("element".into())),
                    _ => Type::Unknown("element".into()),
                });
                continue;
            }
            if let Type::Record(fields) = &t {
                typ = fields.iter().find(|(name, _)| name == part).map(|(_, t)| t.clone());
                continue;
            }
            if self.field_write_forbidden(&t, part, tok) { return true; }
            let Some(decl) = self.decl_of(&t) else { return false; };
            typ = decl.fields.get(part).map(|(ft, _, _)| self.subst(ft, &self.recv_subst(&t, &decl)));
        }
        false
    }

    /// A use of a place: how in read | write | move | alias | editable | copy. Sets use_ok.
    pub fn use_place(&mut self, path: Option<&str>, tok: &Token, how: &str, env: &Env) {
        self.use_ok = true;
        let path = match path {
            Some(p) => p.to_string(),
            None => return,
        };
        if how == "move" {
            if let Some(binding) = env_lookup(env, &root_of(&path)).filter(|b| b.hook_borrow_only) {
                self.asp_err("an aspect hook cannot consume its target parameter".into(), tok,
                    "a loan of the target parameter", "consumption", binding.hook_place.as_deref().unwrap_or(""));
                self.use_ok = false;
                return;
            }
        }
        if matches!(how, "write" | "editable" | "move") && self.model_key_write(&path, tok, env) {
            self.use_ok = false;
            return;
        }
        if self.own.is_moved(&path) && !(how == "write" && !path.contains('.')) {
            self.own_err("E-OWN-020", format!("`{path}` was moved and is used again ({how})"), tok, &path, "use after move", "LANG-07-04", "");
            self.use_ok = false;
            return;
        }
        if how == "move" {
            self.optional_consume(&path);
        }
        let kind = self.binding_kind(&path, env);
        let kind_s = kind.clone().unwrap_or_default();
        if kind_s == "capture-probe" {
            self.capture_uses.push((path.clone(), how.into(), tok.clone()));
        }
        let lhold = |l: &Loan| -> (String, String, String) {
            let d = l.borrow();
            (d.holder.clone().unwrap_or_default(), d.owner.clone(), d.mode.clone())
        };
        if how == "read" || how == "copy" {
            if let Some(l) = self.foreign_loans(&path).into_iter().find(|x| x.borrow().mode == "editable") {
                let (h, o, _) = lhold(&l);
                self.own_err("E-OWN-011", format!("`{path}` is suspended while `{h}` holds an exclusive loan of `{o}`"), tok, &path, &format!("exclusive loan held by {h}"), "LANG-07-05", &format!("until the end of {h}'s block"));
                self.use_ok = false;
            }
            return;
        }
        if how == "alias" {
            if let Some(l) = self.foreign_loans(&path).into_iter().find(|x| x.borrow().mode == "editable") {
                let (h, o, _) = lhold(&l);
                self.own_err(
                    "E-OWN-010",
                    format!("read loan of `{path}` while `{h}` holds an exclusive loan of `{o}`, which freezes the owner"),
                    tok,
                    &path,
                    &format!("exclusive loan held by {h}"),
                    "LANG-07-05",
                    &format!("until the end of {h}'s block"),
                );
                self.use_ok = false;
            }
            return;
        }
        if how == "editable" {
            if !self.editable_root(&path, env) {
                self.own_err("E-OWN-001", format!("`editable {path}` needs a root that is a `let mut`, an `editable` parameter or an exclusive loan"), tok, &path, "editable on an immutable root", "LANG-07-01", "");
                self.use_ok = false;
                return;
            }
            if let Some(l) = self.foreign_loans(&path).into_iter().next() {
                let (h, o, m) = lhold(&l);
                self.own_err("E-OWN-010", format!("exclusive loan of `{path}` while `{h}` holds a {m} loan of `{o}`"), tok, &path, &format!("{m} loan held by {h}"), "LANG-07-05", &format!("until the end of {h}'s block"));
                self.use_ok = false;
            }
            return;
        }
        if how == "write" {
            // a view binding that an assignment gave its loan is given another view: what it lends is its owner's, so
            // the write replaces the binding's value and writes nothing it lends (D-3070)
            let replaced = !path.contains('.') && self.assigned_views.contains(&root_of(&path)) && self.own.holders.contains(&root_of(&path));
            if let Some(l) = if replaced { None } else { self.foreign_loans(&path).into_iter().next() } {
                let (h, o, m) = lhold(&l);
                self.own_err("E-OWN-011", format!("`{path}` is assigned while `{h}` holds a {m} loan of `{o}`"), tok, &path, &format!("{m} loan held by {h}"), "LANG-07-05", &format!("until the end of {h}'s block"));
                self.use_ok = false;
                return;
            }
            if self.own.holders.contains(&root_of(&path)) && !path.contains('.') && !["param", "editable", "owned"].contains(&kind_s.as_str()) {
                // a binding that holds a standard cursor owns the cursor value (7.7), so it may be reassigned: the
                // old cursor's stored loan ends on this path (7.9) and the assignment attaches the new value's loan
                // to the binding (D-401)
                // so may a view binding whose loan an assignment gave it (D-3070): it held no loan before, and assigning
                // it again was accepted then
                if !env_get(env, &root_of(&path)).as_ref().map_or(false, Self::cursor_type) && !self.assigned_views.contains(&root_of(&path)) {
                    self.own_err("E-OWN-011", format!("`{path}` holds a loan and cannot be reassigned"), tok, &path, "loan-holding binding", "LANG-07-05", "");
                    self.use_ok = false;
                }
            }
            return;
        }
        if how == "move" {
            for (d_depth, roots, dtok) in self.deferred.clone() {
                if roots.contains(&root_of(&path)) && d_depth <= self.depth {
                    self.def_err(
                        "E-DEF-002",
                        format!("`{path}` is moved out after the defer at line {} names it; a deferred block's places must be initialised at every exit (12.1)", dtok.line),
                        tok,
                        &format!("move {path}"),
                        "LANG-12-01",
                    );
                }
            }
            if path.contains('.') && !self.own.holders.contains(&root_of(&path)) && kind.is_some() {
                self.own_err(
                    "E-OWN-040",
                    format!("partial move of `{path}` out of `{}`, which still owns the rest; move the whole binding or restructure", root_of(&path)),
                    tok,
                    &path,
                    "partial move",
                    "LANG-07-01",
                    "",
                );
                self.use_ok = false;
                return;
            }
            // a field of the loan too: the parameter owns nothing, so nothing in it can be moved out (D-33)
            if (kind_s == "param" || kind_s == "editable") && self.own.holders.contains(&root_of(&path)) {
                self.own_err("E-OWN-001", format!("`move {path}`: a plain or editable parameter holds a loan and owns nothing to move; take it `owned`"), tok, &path, "move of a loan-holding parameter", "LANG-07-06", "");
                self.use_ok = false;
                return;
            }
            if kind_s == "capture-move" && self.lambda_kind.last().map_or(false, |k| k != "fn once") {
                let lk = self.lambda_kind.last().unwrap().clone();
                let corr = self.lambda_toks.last().map(|(fnt, mutt)| {
                    let f = self.dc.file.clone();
                    let e = match mutt {
                        Some(m) => crate::decls::edit(&f, m.line, m.col, crate::decls::tok_end(m), "once"),
                        None => crate::decls::edit(&f, fnt.line, fnt.col, crate::decls::tok_end(fnt), "fn once"),
                    };
                    crate::decls::correction("strengthen the closure kind", vec![e])
                });
                self.rec_c(
                    "E-FUN-010",
                    format!("this `{lk}` lambda moves its capture `{}` out: declare it `fn once`", root_of(&path)),
                    "LANG-08-02",
                    tok,
                    Json::obj([("violation", Json::str("move out of a capture")), ("capture_span", Json::str(root_of(&path))), ("use_span", Json::str(&path))]),
                    corr,
                );
                self.use_ok = false;
                return;
            }
            if kind_s == "capture-alias" || kind_s == "capture-editable" {
                self.own_err("E-OWN-001", format!("`move {path}`: an `{}` capture is a loan and owns nothing to move", &kind_s[8..]), tok, &path, "move of a loan capture", "LANG-08-02", "");
                self.use_ok = false;
                return;
            }
            if (kind_s == "pattern-loan" || kind_s == "for") && self.own.holders.contains(&root_of(&path)) {
                let written = if kind_s == "pattern-loan" { self.if_let_loans.get(&root_of(&path)).cloned() } else { None };
                let message = match written {
                    Some((form, x, place)) => format!("`move {path}`: a binding of `{form} present({x}) = {place}` is a read loan; use `{form} present({x}) = move {place}` to own it (5.2)"),
                    None => format!("`move {path}`: a binding of `match p` or `for x in p` is a read loan; use `match move p` / `for x in move p` to own it (9.8)"),
                };
                self.own_err(
                    "E-OWN-001",
                    message,
                    tok,
                    &path,
                    "move of a loaned binding",
                    "LANG-09-06",
                    "",
                );
                self.use_ok = false;
                return;
            }
            if let Some(l) = self.foreign_loans(&path).into_iter().next() {
                let (h, o, m) = lhold(&l);
                self.own_err("E-OWN-011", format!("`{path}` is moved while `{h}` holds a {m} loan of `{o}`"), tok, &path, &format!("{m} loan held by {h}"), "LANG-07-05", &format!("until the end of {h}'s block"));
                self.use_ok = false;
            }
        }
    }

    pub fn reserve(&mut self, path: &str, mode: &str, tok: &Token) {
        let owner = self.own.owner_path(path);
        if mode == "move" || mode == "editable" {
            let mut all = self.own.reservations.clone();
            for level in &self.res_stack {
                all.extend(level.iter().cloned());
            }
            for (rp, rm) in all {
                let reserved_owner = self.own.owner_path(&rp);
                if overlaps(&reserved_owner, &owner) || overlaps(&owner, &reserved_owner) {
                    self.own_err("E-OWN-012", format!("argument `{mode} {path}` breaks the reservation of `{rp}` ({rm}) taken by an earlier argument of this call"), tok, path, &format!("reservation of {rp}"), "LANG-07-04", "");
                    return;
                }
            }
        }
        // Activation retains the holder: moving a loan-bearing value does not
        // move its owner, and a cursor's editable loan is of the cursor.
        self.own.reservations.push((path.to_string(), mode.to_string()));
    }

    /// 5.7 step 2: reservations become loans at once; conflicts among them or with active loans are reported. Step 4:
    /// the loans end when the call returns unless the result carries them. A result that holds a loan inside an
    /// optional, a tuple or a record (`(alias T from self)?`) keeps, for each reservation `keep` names (the argument it
    /// is `from`), a loan of the mode it declares, carried `nested` to the binding that receives it (D-348).
    pub fn activate(&mut self, tok: &Token, carries: bool, env: &Env, keep: &BTreeMap<usize, String>) {
        let res = std::mem::take(&mut self.own.reservations);
        let mut added = Vec::new();
        let mut kept: Vec<(String, String)> = Vec::new();
        for (i, (path, mode)) in res.iter().enumerate() {
            if mode == "move" {
                self.own.move_(path);
                continue;
            }
            let lmode = if mode == "editable" { "editable" } else { "alias" };
            for (j, (other, omode)) in res.iter().enumerate() {
                if j != i && (overlaps(other, path) || overlaps(path, other)) && (lmode == "editable" || omode == "editable" || omode == "move") {
                    self.own_err("E-OWN-010", format!("the call takes a {lmode} loan of `{path}` and a {omode} of `{other}` at once"), tok, path, &format!("{omode} of {other}"), "LANG-07-05", "");
                }
            }
            let d = self.depth;
            added.push(self.own.add_loan(path, lmode, None, d, tok.line));
            if let Some(km) = keep.get(&i) {
                kept.push((path.clone(), km.clone()));
            }
        }
        if carries {
            self.carried.extend(added);
            return;
        }
        for l in &added {
            self.own.remove_loan(l);
        }
        for (path, mode) in kept {
            // the kept loan has the mode the result declares (7.6): `editable cursor.next()` lends a read loan, drawn
            // from what the cursor lends, so advancing the cursor leaves it alone; so does any use of a read path
            let root = root_of(&path);
            let cursor = env_get(env, &root).map_or(false, |rt| {
                let rt = match &rt {
                    Type::Loan { inner, .. } => (**inner).clone(),
                    _ => rt.clone(),
                };
                matches!(strip(&rt), Type::Named(n) if (n.package.is_empty() && ["StringView", "BytesView", "ListView", "ListCursor"].contains(&n.name.as_str())))
            });
            let via = cursor || self.own.holders.get(&root).map_or(false, |h| h.borrow().mode == "alias");
            let d = self.depth;
            let l = self.own.add_loan(&path, &mode, None, d, tok.line);
            {
                let mut ld = l.borrow_mut();
                ld.nested = true;
                ld.via = if via { Some(root) } else { None };
            }
            self.carried.push(l);
        }
    }

    /// The origins of the loans a result holds inside an optional, a tuple or a record, with the mode each declares:
    /// `(alias T from self)?` gives self, alias (D-348). A result that is itself a loan carries its loan whole
    /// (`result_carries`), so it gives none.
    pub fn nested_origins(t: &Type, top: bool, out: &mut Vec<(String, String)>) {
        let put = |o: &str, m: &str, out: &mut Vec<(String, String)>| match out.iter_mut().find(|(k, _)| k == o) {
            Some(e) => e.1 = m.to_string(),
            None => out.push((o.to_string(), m.to_string())),
        };
        match t {
            Type::Fn { origin, capture_origins, .. } => {
                if !origin.is_empty() { put(origin, "alias", out); }
                for (o, m) in capture_origins { put(o, m, out); }
            }
            Type::Loan { mode, origin, .. } => {
                if !top {
                    put(origin, mode, out);
                }
            }
            Type::Optional(i) => Self::nested_origins(i, false, out),
            Type::Tuple(items) => {
                for x in items {
                    Self::nested_origins(x, false, out);
                }
            }
            Type::Record(fs) => {
                for (_, x) in fs {
                    Self::nested_origins(x, false, out);
                }
            }
            _ => {}
        }
    }

    /// Value provenance only: a signature's formal from regions are resolved by the call's loan state.
    pub fn captured_loans(t: &Type, out: &mut Vec<(String, String)>) {
        match t {
            Type::Fn { capture_origins, .. } => out.extend(capture_origins.iter().cloned()),
            Type::Loan { inner, .. } | Type::Optional(inner) => Self::captured_loans(inner, out),
            Type::Named(n) => for x in &n.args { Self::captured_loans(x, out); },
            Type::Tuple(xs) => for x in xs { Self::captured_loans(x, out); },
            Type::Record(fs) => for (_, x) in fs { Self::captured_loans(x, out); },
            _ => {}
        }
    }

    /// Whether the value holds an ownership-bearing loan, directly or in an aggregate (D-348).
    /// Does a value of type `t` hold a `MutexGuard`, itself or at any depth: inside an optional, a tuple, a record, an
    /// outcome or a collection (12.3; D-1157)? Such a value holds the lock as the guard does, so it may not be live across
    /// an `await` either. A future or a task does not hold it yet: its lock is taken when it completes. A port of
    /// checker/typer.py `holds_guard`.
    pub fn holds_guard(&self, t: &Type) -> bool {
        match strip(t) {
            Type::Optional(i) => self.holds_guard(i),
            Type::Tuple(xs) => xs.iter().any(|x| self.holds_guard(x)),
            Type::Record(fs) => fs.iter().any(|(_, x)| self.holds_guard(x)),
            Type::Named(n) if n.package.is_empty() && n.name == "MutexGuard" => true,
            Type::Named(n) if n.package.is_empty() && (n.name == "Future" || n.name == "Task") => false,
            Type::Named(n) => n.args.iter().any(|a| self.holds_guard(a)),
            _ => false,
        }
    }

    /// Register as guards the bindings among `names` that hold a `MutexGuard` (12.3; D-1157): a pattern that takes a guard
    /// out of a tuple, a record or an outcome binds one. Returns the entries added. A port of checker/typer.py
    /// `note_guards`.
    pub fn note_guards(&mut self, names: &[String], env: &Env, tok: &Token) -> Vec<(String, i64, Token)> {
        let added: Vec<(String, i64, Token)> = names.iter().filter(|b| env_get(env, b).is_some_and(|bt| self.holds_guard(&bt))).map(|b| (b.clone(), self.depth, tok.clone())).collect();
        self.guards.extend(added.iter().cloned());
        added
    }

    pub fn holds_loan(&self, t: &Type) -> bool {
        match t {
            Type::Loan { inner, .. } => self.is_bearing(inner) || self.holds_loan(inner),
            Type::Optional(i) => self.holds_loan(i),
            Type::Tuple(items) => items.iter().any(|x| self.holds_loan(x)),
            Type::Record(fs) => fs.iter().any(|(_, x)| self.holds_loan(x)),
            // a `try` call's result holds what its success value holds (D-394)
            Type::Named(n) if (n.package.is_empty() && n.name == "Outcome") && !n.args.is_empty() => self.holds_loan(&n.args[0]),
            _ => self.loan_carrying_or_cursor(t), // a view carries a loan despite its trivial representation (D-606)
        }
    }

    /// A binding receives a value of type `t` from expression `e` (D-348). When `t` holds a loan of an
    /// ownership-bearing value, the binding holds, until the end of its block, the loans the value carries inside it:
    /// those of the calls in `e` (`xs.get(0)`, `(xs.get(0), 1)`, `xs.get(0) ?? alias d`) and those of the bindings `e`
    /// reads (`move t`, `t ?? u`). Otherwise those loans end with the statement. Returns the loans it holds.
    pub fn keep_nested(&mut self, holder: &str, depth: i64, t: &Type, e: Option<N<'a>>) -> Vec<Loan> {
        let keep = self.holds_loan(t);
        let mut rest = Vec::new();
        let mut held = Vec::new();
        for l in std::mem::take(&mut self.carried) {
            if keep && (matches!(t, Type::Optional(_) | Type::Tuple(_) | Type::Record(_)) || matches!(t, Type::Named(n) if n.package.is_empty() && n.name == "Outcome")) {
                l.borrow_mut().nested = true; // optional injection keeps the call's loan (D-606)
            }
            if !l.borrow().nested {
                rest.push(l);
            } else if keep {
                {
                    let mut ld = l.borrow_mut();
                    crate::journal::kept(&ld.owner, &ld.mode, ld.line, holder, depth);
                    ld.holder = Some(holder.to_string());
                    ld.depth = depth;
                }
                held.push(l);
            } else {
                self.own.remove_loan(&l);
            }
        }
        self.carried = rest;
        if let (true, Some(e)) = (keep, e) {
            let names: BTreeSet<String> = e.tokens().iter().filter(|tk| tk.kind == Kind::Lower).map(|tk| tk.text.clone()).collect();
            let guards = self.guard_reads(Some(e));
            for l in self.own.loans.clone() {
                let ld = l.borrow().clone();
                let Some(h) = ld.holder.clone() else { continue };
                // a parameter's loan of its own argument is the caller's and outlives the function: not passed on
                if names.contains(&h) && !guards.contains(&h) && h != holder && root_of(&ld.owner) != h {
                    let via = ld.via.clone().or_else(|| if ld.mode == "alias" { Some(h.clone()) } else { None });
                    crate::journal::loan(&ld.owner, &ld.mode, Some(holder), depth, ld.line);
                    let c = Rc::new(RefCell::new(LoanData { owner: ld.owner, mode: ld.mode, holder: Some(holder.to_string()), depth, line: ld.line, nested: true, via, parent: ld.parent.clone() }));
                    self.own.loans.push(c.clone());
                    held.push(c);
                }
            }
            let line = e.tokens().first().map_or(0, |t| t.line);
            let owners: BTreeSet<String> = names.intersection(&self.part_owners).cloned().chain(guards.iter().cloned()).collect();
            for h in &owners {
                if h != holder {
                    // the binding read owns a part of what it holds (a `??` fallback, a tuple's own element), or is a
                    // guard, which owns its lock: a loan drawn from it is a loan of that binding, and ends with it
                    // (7.9, 12.7; D-369, D-388, D-1132)
                    crate::journal::loan(h, "alias", Some(holder), depth, line);
                    let c = Rc::new(RefCell::new(LoanData { owner: h.clone(), mode: "alias".into(), holder: Some(holder.to_string()), depth, line, nested: true, via: None, parent: None }));
                    self.own.loans.push(c.clone());
                    held.push(c);
                }
            }
        }
        held
    }

    pub fn result_carries(sig: &Sig<'a>) -> bool {
        if sig.ret.is_loan() {
            return true;
        }
        if let Type::Named(n) = strip(&sig.ret) {
            if n.package.is_empty() && ["StringView", "BytesView", "ListView", "Future"].contains(&n.name.as_str()) {
                return true;
            }
        }
        sig.has_mod("async")
    }

    /// An argument that is a temporary of a type a read parameter lends (not a place, not a trivial value, not a
    /// literal string, which is static): a future keeps the loan (12.3; D-31).
    pub fn lends_temporary(&self, e: N<'a>, t: &Type) -> bool {
        // a grouped `copy` is still a copy
        let copied = e.find("markerExpr").is_some() && e.tokens().into_iter().find(|t| t.text != "(").map_or(false, |t| t.text == "copy");
        if self.path_of_expr(Some(e)).is_some() && !copied {
            return false;
        }
        self.is_bearing(t) || is_interp(strip(t))
    }

    /// The core of `e`, seen through the wrappers of one expression and parentheses (D-447): `(move d)` is marked
    /// exactly as `move d`, since parentheses group an expression and change nothing else (5.6).
    pub fn core_expr(&self, e: N<'a>) -> N<'a> {
        let mut e = e;
        loop {
            let kids = e.kids();
            let next = if e.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                kids[1].node()
            } else if kids.len() == 1 {
                kids[0].node()
            } else {
                None
            };
            match next {
                Some(k) => e = k,
                None => return e,
            }
        }
    }

    pub fn check_arg_marker(&mut self, e: N<'a>, p_name: &str, mode: &str, t: &Type, tok: &Token, env: &Env) {
        let core = self.core_expr(e);
        let lent_marked = core.name() == "markerExpr" && ["alias", "editable"].contains(&core.tokens()[0].text.as_str());
        if ["owned", "payload"].contains(&mode.trim_start_matches('.')) && !lent_marked {
            // a written `alias` is E-OWN-001 at its marker
            self.loan_into_owned(t, None, tok, &format!("`{p_name}`"));
        }
        if e.find("markerExpr").is_none() && self.path_of_expr(Some(e)).is_none() {
            if let Some(ep) = self.element_place(Some(e)) {
                // a list's element at a literal index is a place (7.2): an `owned` or `editable` parameter asks the marker
                // of it that it asks of a field path (7.5; D-2369)
                let m = mode.strip_prefix("...").unwrap_or(mode);
                if (m == "owned" || m == "payload") && self.unmarked_element(Some(e), t).is_some() {
                    self.element_marker(e, &ep, t, &format!("argument `{p_name}` is an `owned` parameter"), "");
                    return;
                }
                if m == "editable" {
                    let shown = if ep.contains("[*]") { written_tokens(&e.tokens()) } else { ep.replace(".[", "[") };
                    let c = (self.editable_root(&ep, env) && (!ep.contains("[*]") || simple_indexes(e))).then(|| self.marker_edit(e, tok, "editable ", &ep));
                    let fields = Json::obj([("place", Json::str(&shown)), ("conflict", Json::str("editable marker required")), ("spans", Json::str(&shown)), ("loan_region", Json::str(""))]);
                    self.rec_c("E-OWN-001", format!("argument `{p_name}` is an `editable` parameter: write `editable {shown}`"), "LANG-07-01", tok, fields, c);
                    return;
                }
            }
        }
        let path = match self.path_of_expr(Some(e)) {
            Some(p) => p,
            None => {
                let lit = core.tokens();
                let static_literal = lit.len() == 1 && lit[0].kind == Kind::Str && !lit[0].text.contains("${");
                if mode == "from" && e.find("markerExpr").is_none() && !static_literal {
                    self.own_err("E-OWN-051", format!("the result borrows from `{p_name}`, so its argument must be a place, not a temporary (7.6)"), tok, p_name, "loan of a temporary", "LANG-07-06", "");
                }
                let m = mode.trim_start_matches('.');
                // a temporary lent for the call stays a statement temporary, destroyed with the statement (7.9, 11.3; D-393, R28)
                if m == "owned" || m == "payload" {
                    self.coalesced_marker(Some(e), t, &format!("`{p_name}:`")); // an owned argument or field of `p ?? v` (D-357)
                    self.hand_later(e);
                }
                return;
            }
        };
        let mode = mode.strip_prefix("...").unwrap_or(mode);
        if mode.is_empty() && matches!(strip(t), Type::Fn { kind, .. } if kind == "fn mut") {
            let alias = e.find("markerExpr").is_some_and(|n| n.tokens().first().is_some_and(|t| t.text == "alias"));
            let marked = e.find("markerExpr").is_some_and(|n| n.tokens().first().is_some_and(|t| t.text == "editable"));
            if !self.editable_root(&path, env) || alias {
                self.own_err("E-OWN-001", format!("callback `{p_name}` needs an exclusive loan of `{path}` (8.4)"), tok, &path, "mutable callback required", "LANG-08-04", "");
            } else if !marked { self.reserve(&path, "editable", tok); }
            return;
        }
        if !self.is_bearing(t) {
            if mode == "editable" && e.find("markerExpr").is_none() {
                self.own_err("E-OWN-001", format!("argument `{p_name}` is an `editable` parameter: write `editable {path}`"), tok, &path, "editable marker required", "LANG-07-01", "");
            }
            return;
        }
        if core.name() == "markerExpr" && ["copy", "alias", "move", "editable"].contains(&core.tokens()[0].text.as_str()) {
            return;
        }
        let shown = path.replace(".[", "["); // a tuple element's path is shown as the place is written (D-1593)
        let fields = |c: &str| Json::obj([("place", Json::str(&shown)), ("conflict", Json::str(c)), ("spans", Json::str(&shown)), ("loan_region", Json::str(""))]);
        match mode {
            "owned" => {
                // a plain or editable parameter holds a loan and owns nothing to move: copy it, when the type allows
                let kind = self.binding_kind(&path, env).unwrap_or_default();
                let loan_root = (kind == "param" || kind == "editable") && !path.contains('.');
                let c = self.ownership_marker(&path, t, tok, loan_root, false).map(|m| self.marker_edit(e, tok, m, &path));
                let choice = format!("`move {shown}`") + &if self.dc.is_copyable(strip(t)) { format!(" or `copy {shown}`") } else { String::new() };
                self.rec_c("E-OWN-001", format!("argument `{p_name}` is an `owned` parameter: write {choice}"), "LANG-07-01", tok, fields("move or copy required"), c)
            }
            "editable" => {
                // on an immutable root `editable` is E-OWN-001 again (D-2012)
                let c = self.editable_root(&path, env).then(|| self.marker_edit(e, tok, "editable ", &path));
                self.rec_c("E-OWN-001", format!("argument `{p_name}` is an `editable` parameter: write `editable {shown}`"), "LANG-07-01", tok, fields("editable marker required"), c)
            }
            "from" => {
                let c = self.marker_edit(e, tok, "alias ", &path);
                self.rec_c("E-OWN-001", format!("the result borrows from `{p_name}`: write `alias {shown}` (or `editable {shown}`) so the kept loan shows at the call"), "LANG-07-06", tok, fields("alias marker required"), Some(c))
            }
            "loan" => {
                let c = self.marker_edit(e, tok, "alias ", &path);
                self.rec_c("E-OWN-001", format!("`{p_name}` stores a loan: write `alias {shown}` or `editable {shown}`"), "LANG-07-06", tok, fields("alias marker required"), Some(c))
            }
            _ => self.reserve(&path, "alias", tok),
        }
    }

    // ---- generics ---------------------------------------------------------------------
    pub fn recv_subst(&self, recv: &Type, d: &Decl<'a>) -> BTreeMap<String, Type> {
        let mut recv = strip(recv).clone();
        if let Type::Refined { base, .. } = &recv {
            recv = Type::Named(base.clone());
        }
        let mut m = BTreeMap::new();
        m.insert("Self".to_string(), recv.clone());
        if let Type::Named(n) = &recv {
            for (p, a) in d.type_params.iter().zip(n.args.iter()) {
                m.insert(p.clone(), a.clone());
            }
        }
        m
    }

    pub fn unify(&self, pattern: &Type, actual: &Type, m: &mut BTreeMap<String, Type>) {
        self.unify_pin(pattern, actual, m, true);
    }

    /// DQ2 (X-889, X-894; D-1004) for a type argument fixed by several values: a class that converts to a later value's
    /// `dynamic I`, or a `dynamic J` whose J requires it, widens to that `dynamic I`; each value then converts where it is
    /// passed. None when nothing widens.
    pub fn dynamic_widening(&self, bound: &Type, actual: &Type) -> Option<Type> {
        let (b, a) = (strip(bound), strip(actual));
        let Type::Dynamic(ai) = a else { return None };
        if b == a {
            return None;
        }
        match b {
            Type::Dynamic(bi) => (self.grants(bi, ai, &[]) && !self.grants(ai, bi, &[])).then(|| a.clone()),
            Type::Named(_) | Type::Refined { .. } if self.converts(b, a) => Some(a.clone()),
            _ => None,
        }
    }

    /// `pin_empty` is false when a pending lambda can constrain this type parameter: a declared function
    /// (empty identity) must not pin it, so the lambda does (8.4). A lambda on a concrete `fn` parameter
    /// does not. Optional and loan wrappers peel at this binding only. Recursion keeps the flag, so
    /// `List[T]` against `List[fn]` refuses the same pin.
    pub fn unify_pin(&self, pattern: &Type, actual: &Type, m: &mut BTreeMap<String, Type>, pin_empty: bool) {
        let value = crate::future_effects::forget_local_cleanup(actual);
        let actual = &value;
        if let Type::TypeParam(n) = pattern {
            if let Some(widened) = m.get(n).and_then(|bound| self.dynamic_widening(bound, actual)) {
                m.insert(n.clone(), widened); // DQ2: `List.of(Plain(...), dyn())` is a `List[dynamic I]` in any order
                return;
            }
            if let Some(want) = m.get(n) { m.insert(n.clone(), carry_failures(&self.with_closure(want, actual), actual, true, false, false)); }
            // an argument of the body's own type parameter fixes the callee's: `label(x)` with `x: U` binds T to U, whose
            // bounds are then the body's (D-171)
            // An unresolved parameter cannot fix itself. Distinct parameters still substitute when lowering
            // reads an already checked generic call without a source-body scope.
            let in_scope = matches!(actual, Type::TypeParam(a) if self.tparams_in_scope.contains(a));
            if !m.contains_key(n) && ((known(actual) && actual != pattern) || in_scope) {
                let mut a = if matches!(actual, Type::Loan { origin, .. } if origin == "static") { actual.clone() } else { crate::literals::concrete_parts(strip(actual)) };
                if !matches!(&a, Type::Loan { origin, .. } if origin == "static") {
                    if let Some(lent) = Self::lent(&a) {
                        if self.dc.is_trivial(&lent) { a = lent; } // a trivial loan is its value (7.6), including optional wrappers
                    }
                }
                if let Type::Refined { base, kind, .. } = &a {
                    if kind == "exact" {
                        a = Type::Named(base.clone());
                    }
                }
                if a == never() {
                    return; // `null` (the absent case of any `T?`) fixes nothing (6.8, 6.10, X-513; D-52.3)
                }
                if !pin_empty && Self::empty_declared_fn(&a) {
                    return;
                }
                m.insert(n.clone(), a);
            }
            return;
        }
        if let Type::Named(p) = pattern {
            if m.contains_key(&p.name) && p.args.is_empty() {
                return;
            }
        }
        let actual = strip(actual);
        if let Type::Refined { base, .. } = pattern {
            let actual = match actual { Type::Refined { base, .. } => base.as_type(), other => other.clone() };
            return self.unify_pin(&base.as_type(), &actual, m, pin_empty);
        }
        if let Type::Dynamic(want) = pattern {
            let mut pending = Vec::new();
            match actual {
                Type::Dynamic(n) => pending.push(n.clone()),
                Type::TypeParam(n) => pending.extend(self.where_in_scope.iter().filter(|(tp, _)| tp == n).map(|(_, b)| b.clone())),
                Type::Named(n) => {
                    let d = self.decl_of(actual);
                    let sub: BTreeMap<_, _> = d.as_ref().map(|d| d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect()).unwrap_or_default();
                    if let Some(d) = d {
                        for iface in &d.implements {
                            if let Type::Named(i) = self.subst(&iface.as_type(), &sub) { pending.push(i); }
                        }
                    }
                    for (iface, target, _, _) in &self.dc.table.implement_blocks {
                        if (target.name.as_str(), target.package.as_str(), target.origin.as_str()) == (n.name.as_str(), n.package.as_str(), n.origin.as_str()) {
                            if let Type::Named(i) = self.subst(&iface.as_type(), &sub) { pending.push(i); }
                        }
                    }
                }
                _ => {},
            }
            let mut seen = Vec::new();
            let mut candidates = Vec::new();
            while let Some(iface) = pending.pop() {
                // Complete instantiated identities keep two implementations of I distinct (X-1137).
                if seen.contains(&iface) { continue; }
                seen.push(iface.clone());
                if (iface.name.as_str(), iface.package.as_str(), iface.origin.as_str()) == (want.name.as_str(), want.package.as_str(), want.origin.as_str()) {
                    let mut trial = m.clone();
                    self.unify_pin(&want.as_type(), &iface.as_type(), &mut trial, pin_empty);
                    if self.subst(&want.as_type(), &trial) == iface.as_type() { candidates.push(trial); }
                } else if let Some(d) = self.dc.resolve_named(&iface, None).filter(|d| d.kind == "interface") {
                    let sub: BTreeMap<_, _> = d.type_params.iter().cloned().zip(iface.args.iter().cloned()).collect();
                    for required in &d.requires {
                        if let Type::Named(i) = self.subst(&required.as_type(), &sub) { pending.push(i); }
                    }
                }
            }
            if let Some(first) = candidates.first() {
                for tp in Self::tparams_of(pattern) {
                    if let Some(value) = first.get(&tp).filter(|value| candidates.iter().all(|candidate| candidate.get(&tp) == Some(value))) {
                        m.insert(tp.clone(), value.clone());
                    } else if !m.contains_key(&tp) {
                        m.insert(format!("$ambiguous:{tp}"), Type::Unknown("dynamic instantiations".into()));
                    }
                }
            }
            return;
        }
        if let (Type::Named(_), Type::Refined { base, .. }) = (pattern, actual) {
            // A value's refinement leaves its base's type arguments intact (LR 6.3).
            return self.unify_pin(pattern, &base.as_type(), m, pin_empty);
        }
        match (pattern, actual) {
            // an owned value fixes the parameters of the view taken of it: `List[Int]` fixes `ListView[T]` (6.6, 6.7; D-52.8)
            (Type::Named(p), Type::Named(a)) if (p.name == a.name && p.package == a.package && p.origin == a.origin) || (a.package.is_empty() && p.package.is_empty() && crate::literals::view_of(&a.name, &p.name)) => {
                for (pa, aa) in p.args.iter().zip(a.args.iter()) {
                    self.unify_pin(pa, aa, m, pin_empty);
                }
            }
            (Type::Optional(p), Type::Optional(a)) => self.unify_pin(p, a, m, pin_empty),
            (Type::Optional(p), a) => self.unify_pin(p, a, m, pin_empty),
            (Type::Loan { inner, .. }, _) => self.unify_pin(inner, actual, m, pin_empty),
            (Type::Fn { params: pp, ret: pr, .. }, Type::Fn { params: ap, ret: ar, .. }) => {
                for (x, y) in pp.iter().zip(ap.iter()) {
                    self.unify_pin(x, y, m, pin_empty);
                }
                self.unify_pin(pr, ar, m, pin_empty);
            }
            (Type::Tuple(pi), Type::Tuple(ai)) => {
                for (x, y) in pi.iter().zip(ai.iter()) {
                    self.unify_pin(x, y, m, pin_empty);
                }
            }
            (Type::Record(ps), Type::Record(xs)) => {
                for (key, p) in ps {
                    if let Some((_, x)) = xs.iter().find(|(k, _)| k == key) {
                        self.unify_pin(p, x, m, pin_empty);
                    }
                }
            }
            _ => {}
        }
    }

    fn empty_declared_fn(t: &Type) -> bool {
        let mut cur = strip(t);
        loop {
            match cur {
                Type::Optional(inner) | Type::Loan { inner, .. } => cur = strip(inner),
                Type::Fn { dynamic: false, identity, .. } if identity.is_empty() => return true,
                _ => return false,
            }
        }
    }

    pub fn tparams_of(t: &Type) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        match t {
            Type::TypeParam(n) => {
                out.insert(n.clone());
            }
            Type::Named(n) | Type::Dynamic(n) => n.args.iter().for_each(|a| out.extend(Self::tparams_of(a))),
            Type::Optional(i) => out.extend(Self::tparams_of(i)),
            Type::Loan { inner, .. } => out.extend(Self::tparams_of(inner)),
            Type::Refined { base, .. } => base.args.iter().for_each(|a| out.extend(Self::tparams_of(a))),
            Type::Tuple(xs) => xs.iter().for_each(|x| out.extend(Self::tparams_of(x))),
            Type::Fn { params, ret, .. } => {
                params.iter().for_each(|x| out.extend(Self::tparams_of(x)));
                out.extend(Self::tparams_of(ret));
            }
            Type::Record(fs) => fs.iter().for_each(|(_, x)| out.extend(Self::tparams_of(x))),
            _ => {}
        }
        out
    }

    /// Does the bound `implements have` grant `implements want`: the same interface with the same arguments, or one it
    /// requires (6.10).
    pub fn grants(&self, have: &NamedT, want: &NamedT, seen: &[String]) -> bool {
        if have.name == want.name && have.package == want.package && have.origin == want.origin {
            return want.args.is_empty() || have.args == want.args;
        }
        if seen.contains(&have.interface_key()) {
            return false;
        }
        let mut seen2 = seen.to_vec();
        seen2.push(have.interface_key());
        match self.dc.resolve_named(have, None) {
            Some(hd) if hd.kind == "interface" => {
                // `J[Int] requires I[T]` grants I[Int]
                let sub: BTreeMap<String, Type> = hd.type_params.iter().cloned().zip(have.args.iter().cloned()).collect();
                hd.requires.iter().any(|r| match self.subst(&Type::Named(r.clone()), &sub) {
                    Type::Named(rs) => self.grants(&rs, want, &seen2),
                    _ => false,
                })
            }
            _ => false,
        }
    }

    /// Does `a` satisfy `implements want` (6.10)? None while a type variable of the call is unsolved. A type parameter of
    /// the body being typed satisfies only what its `where` bounds grant; an applied interface needs a declared
    /// implementation with the same arguments, and its own bounds hold for them (D-171).
    pub fn bound_holds(&self, a: &Type, want: &NamedT) -> Option<bool> {
        let wt = Type::Named(want.clone());
        let mut free = Self::tparams_of(a);
        free.extend(Self::tparams_of(&wt));
        if matches!(a, Type::Unknown(_)) || free.iter().any(|p| !self.tparams_in_scope.contains(p)) {
            return None;
        }
        // Structural values support copying by 6.11, but satisfy no interface bound (6.9; X-802).
        if matches!(a, Type::Tuple(_) | Type::Record(_)) {
            return Some(false);
        }
        if want.package.is_empty() && (want.name == "Copyable" || want.name == "Shareable") {
            return Some(self.dc.implements(a, &want.interface_key()));
        }
        if let Type::TypeParam(n) = a {
            return Some(self.where_in_scope.iter().any(|(tp, b)| tp == n && self.grants(b, want, &[])));
        }
        // Connection is the data kit's nominal authority marker, not an Authority bundle.
        // Preserve its origin here too: ordinary interface keys omit core module origins.
        if want.name == "Connection" && want.origin == "fortis.data" && want.package.is_empty() {
            let declared=self.decl_of(a).is_some_and(|d|d.implements.iter().any(|i|self.grants(i,want,&[])));
            let blocks=if let Type::Named(an)=a {self.dc.table.implement_blocks.iter().any(|(i,t,_,_)|t.name==an.name&&t.package==an.package&&t.origin==an.origin&&self.grants(i,want,&[]))}else{false};
            return Some(declared||blocks);
        }
        if !self.dc.proves_interface(a, &want.interface_key()) {
            return Some(false);
        }
        if !want.args.is_empty() {
            if let Some(idecl) = self.dc.resolve_named(want, None) {
                let sub: BTreeMap<String, Type> = idecl.type_params.iter().cloned().zip(want.args.iter().cloned()).collect();
                for (tp2, b2) in idecl.where_.iter() {
                    if let Some(x) = sub.get(tp2) {
                        if let Type::Named(b2s) = self.subst(&Type::Named(b2.clone()), &sub) {
                            if self.bound_holds(strip(x), &b2s) == Some(false) {
                                return Some(false);
                            }
                        }
                    }
                }
            }
            if let Type::Named(an) = a {
                let d = self.decl_of(a);
                let mut declared: Vec<NamedT> = d.as_ref().map(|d| d.implements.clone()).unwrap_or_default();
                declared.extend(self.dc.table.implement_blocks.iter().filter(|(_, tt, _, _)| tt.name == an.name && tt.package == an.package && tt.origin == an.origin).map(|(i, _, _, _)| i.clone()));
                let same: Vec<&NamedT> = declared.iter().filter(|i| i.name == want.name && i.package == want.package && i.origin == want.origin).collect();
                if !same.is_empty() {
                    let sub: BTreeMap<String, Type> = d.as_ref().map(|d| d.type_params.iter().cloned().zip(an.args.iter().cloned()).collect()).unwrap_or_default();
                    return Some(same.iter().any(|i| match self.subst(&Type::Named((*i).clone()), &sub) {
                        Type::Named(s) => s.args == want.args,
                        _ => false,
                    }));
                }
            }
        }
        Some(true)
    }

    pub fn subst(&self, t: &Type, m: &BTreeMap<String, Type>) -> Type {
        self.dc.subst(t, m)
    }

    pub fn result_of(&self, sig: &Sig<'a>, m: &BTreeMap<String, Type>) -> Type {
        self.result_of_call(sig, m, false)
    }

    /// The result type of a call. An uninferred type argument is one the call leaves unbound; a parameter bound to
    /// an enclosing generic's own parameter (a generic body) is not one, and neither is one an unknown argument
    /// left unbound.
    pub fn result_of_call(&self, sig: &Sig<'a>, m: &BTreeMap<String, Type>, unknown_args: bool) -> Type {
        let mut r = self.subst(&sig.ret, m);
        let mut in_result = BTreeSet::new();
        free_names(&r, &mut in_result);
        // a result that names only the body's own parameters is typed by them, so a loan of `T` stays a loan (6.12; D-352)
        if has_free(&r) && !in_result.iter().all(|n| self.tparams_in_scope.contains(n)) {
            let mut names = BTreeSet::new();
            free_names(&sig.ret, &mut names);
            let unbound = names.iter().any(|n| !m.contains_key(n));
            return unknown(if unbound && !unknown_args { "generic result" } else { "generic body" });
        }
        if sig.has_mod("try") {
            r = with_failures(named_args("Outcome", vec![r]), sig.failures.clone().unwrap_or_else(FailureSet::open));
        }
        if sig.has_mod("async") {
            r = named_args("Future", vec![r]);
        }
        r
    }

    /// Whether a value of type `t` can carry a loan onward: a future, a task or a loan, also inside an optional, an
    /// outcome or a tuple (D-31).
    pub fn carries_onward(&self, t: &Type) -> bool {
        if self.loan_carrying(t) {
            return true;
        }
        match strip(t) {
            Type::Unknown(_) | Type::TypeParam(_) => true, // unresolved results cannot end a loan
            Type::Optional(i) => self.carries_onward(i),
            Type::Named(n) if (n.package.is_empty() && n.name == "Future") || (n.package.is_empty() && n.name == "Task") => true,
            Type::Named(n) => n.args.iter().any(|x| self.carries_onward(x)),
            Type::Tuple(ts) => ts.iter().any(|x| self.carries_onward(x)),
            Type::Record(fs) => fs.iter().any(|(_, x)| self.carries_onward(x)),
            _ => false,
        }
    }

    pub fn loan_carrying(&self, t: &Type) -> bool {
        if t.is_loan() || self.dc.view_newtype(t) {
            return true;
        }
        match strip(t) {
            Type::Fn { origin, capture_origins, .. } => !origin.is_empty() || !capture_origins.is_empty(),
            Type::Refined { base, .. } => self.loan_carrying(&base.as_type()),
            Type::Optional(i) => self.loan_carrying(i),
            Type::Named(n) => {
                if n.package.is_empty() && ["StringView", "BytesView", "ListView"].contains(&n.name.as_str()) {
                    return true;
                }
                self.decl_of(&Type::Named(n.clone())).map_or(false, |d| d.kind == "class" && d.lifetime.is_some())
            }
            _ => false,
        }
    }

    pub fn check_result_origin(&mut self, sig: &Sig<'a>, label: &str, tok: &Token) {
        if sig.has_mod("trusted") || sig.body.is_none() {
            return;
        }
        let mut r = &sig.ret;
        while let Type::Optional(i) = r {
            if matches!(**i, Type::Loan { .. } | Type::Optional(_)) {
                r = i;
            } else {
                break;
            }
        }
        if r.is_loan() || matches!(r, Type::Fn { origin, .. } if !origin.is_empty()) {
            return;
        }
        if self.loan_carrying(r) {
            let rs = r.show();
            self.own_err("E-OWN-053", format!("{label} returns the loan-carrying type {rs} without naming its origin: write `{rs} from <parameter>`"), tok, label, "result without an origin", "LANG-07-06", "");
            return;
        }
        // a tuple, record, optional or outcome whose part carries a loan is a loan-carrying result too: without an
        // origin, nothing ties the loan to what it borrows, so it could outlive it (7.7; D-2978)
        if let Some(part) = self.unnamed_loan_part(r) {
            let (rs, ps) = (r.show(), part.show());
            self.own_err("E-OWN-053", format!("{label} returns {rs}, whose part {ps} carries a loan without naming its origin: write `{rs} from <parameter>`, or return owned values (`String` for `StringView`)"), tok, label, "result without an origin", "LANG-07-06", "");
        }
    }

    /// The first part of a tuple, record, optional or outcome type `t` that carries a loan and names no origin (a part
    /// written `T from p` names its own), or `None` (7.7; D-2978). typer.py's `unnamed_loan_part`.
    pub fn unnamed_loan_part(&self, t: &Type) -> Option<Type> {
        if t.is_loan() || matches!(t, Type::Fn { origin, .. } if !origin.is_empty()) {
            return None;
        }
        let parts: Vec<Type> = match strip(t) {
            Type::Tuple(items) => items.clone(),
            Type::Record(fs) => fs.iter().map(|(_, x)| x.clone()).collect(),
            Type::Optional(i) => vec![(**i).clone()],
            Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && !n.args.is_empty() => vec![n.args[0].clone()],
            _ => return if self.loan_carrying(t) { Some(t.clone()) } else { None },
        };
        parts.iter().find_map(|x| self.unnamed_loan_part(x))
    }

    pub fn check_exported_sig(&mut self, sig: &Sig<'a>, label: &str, tok: &Token) {
        let core = self.dc.package == "fortis";
        for (pn, pt, _) in &sig.params {
            self.check_type_exported(pt, &format!("{label}({pn})"), tok, core);
        }
        self.check_type_exported(&sig.ret, &format!("{label} result"), tok, core);
    }

    pub fn check_type_exported(&mut self, t: &Type, label: &str, tok: &Token, allow_structural: bool) {
        match t {
            Type::Tuple(_) | Type::Record(_) if !allow_structural => {
                self.rec("E-TYP-030", format!("exported signature {label} uses a structural type {}", t.show()), "LANG-04-09", tok, DeclChecker::typ_fields("a nominal exported type", &t.show(), label));
            }
            Type::Named(n) => {
                if (n.package.is_empty() && n.name == "VariantMap") && !allow_structural {
                    self.rec("E-TYP-030", format!("exported signature {label} uses a structural type {}", t.show()), "LANG-04-09", tok, DeclChecker::typ_fields("a nominal exported type", &t.show(), label));
                    return;
                }
                if let Some(d) = self.dc.resolve_named(n, None) {
                    if d.module == self.module && !d.exported && ["class", "enum", "type", "interface", "error"].contains(&d.kind.as_str()) {
                        self.rec("E-TYP-030", format!("exported signature {label} names non-exported type {}", n.name), "LANG-04-09", tok, DeclChecker::typ_fields("an exported type", &n.name, label));
                    }
                }
                for a in &n.args {
                    self.check_type_exported(a, label, tok, allow_structural);
                }
            }
            Type::Optional(i) => self.check_type_exported(i, label, tok, allow_structural),
            Type::Loan { inner, .. } => self.check_type_exported(inner, label, tok, allow_structural),
            Type::Refined { base, .. } => self.check_type_exported(&base.as_type(), label, tok, allow_structural),
            Type::Fn { params, ret, .. } => {
                for p in params {
                    self.check_type_exported(p, label, tok, allow_structural);
                }
                self.check_type_exported(ret, label, tok, allow_structural);
            }
            Type::Dynamic(i) => self.check_type_exported(&i.as_type(), label, tok, allow_structural),
            _ => {}
        }
    }

    pub fn def_err(&mut self, code: &str, msg: String, tok: &Token, statement: &str, rule: &str) {
        self.rec(code, msg, rule, tok, Json::obj([("offending_statement", Json::str(statement)), ("rule_reference", Json::str("12.1"))]));
    }
}

/// The type parameters a type mentions.
pub fn free_names(t: &Type, out: &mut BTreeSet<String>) {
    match t {
        Type::TypeParam(n) => {
            out.insert(n.clone());
        }
        Type::Named(n) => n.args.iter().for_each(|a| free_names(a, out)),
        Type::Optional(i) => free_names(i, out),
        Type::Loan { inner, .. } => free_names(inner, out),
        Type::Tuple(items) => items.iter().for_each(|x| free_names(x, out)),
        Type::Fn { params, ret, .. } => {
            params.iter().for_each(|x| free_names(x, out));
            free_names(ret, out);
        }
        Type::Record(fs) => fs.iter().for_each(|(_, x)| free_names(x, out)),
        _ => {}
    }
}

pub fn has_free(t: &Type) -> bool {
    match t {
        Type::TypeParam(_) => true,
        Type::Named(n) => n.args.iter().any(has_free),
        Type::Optional(i) => has_free(i),
        Type::Loan { inner, .. } => has_free(inner),
        Type::Tuple(items) => items.iter().any(has_free),
        Type::Fn { params, ret, .. } => params.iter().any(has_free) || has_free(ret),
        Type::Record(fs) => fs.iter().any(|(_, x)| has_free(x)),
        _ => false,
    }
}



mod futures;

/// Whether a place path is rooted in an associated constant (`Box.h`, `boxes.Box.h.n`), which no marker can be
/// written on: a marker takes a place rooted in a binding or `self` (7.2; X-1333; checker/typer.py `is_const_path`).
pub fn is_const_path(path: Option<&str>) -> bool {
    match path {
        Some(p) => {
            let segs: Vec<&str> = p.split('.').collect();
            segs[..segs.len() - 1].iter().any(|s| s.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
        }
        None => false,
    }
}

/// Whether every index of an element read is a literal or a binding's name, as a marked place needs (X-1380).
pub fn simple_indexes(e: N) -> bool {
    e.find_all("postfix").into_iter().all(|pf| {
        let k = pf.kids();
        if !k.first().is_some_and(|c| c.text_is("[")) {
            return true;
        }
        let ts = pf.find("expr").map(|x| x.tokens()).unwrap_or_default();
        ts.len() == 1 && matches!(ts[0].kind, Kind::Int | Kind::Lower)
    })
}

/// An element read (`ts[i + 1].name`, `pairs[i].0`) as a marked place spells it: its source text, a tuple's element
/// `.0` written `[0]` (7.2; D-1593, D-2545). checker/typer.py's `written_tokens`.
pub fn written_tokens(ts: &[&Token]) -> String {
    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    let mut k = 0;
    while k < ts.len() {
        let t = ts[k];
        if let Some(end) = prev_end {
            out.push_str(&" ".repeat(t.col.saturating_sub(end)));
        }
        if t.text == "." && k + 1 < ts.len() && ts[k + 1].kind == Kind::Int {
            out.push_str(&format!("[{}]", ts[k + 1].text));
            prev_end = Some(crate::decls::tok_end(ts[k + 1]));
            k += 2;
            continue;
        }
        out.push_str(&t.text);
        prev_end = Some(crate::decls::tok_end(t));
        k += 1;
    }
    out
}

/// E-OWN-001's message where the place is an associated constant or a part of one (`Box.h`, `Box.h.items`): no code
/// changes it and no binding takes it over, and since a marker takes a place rooted in a binding or `self`, an owned
/// copy is made through a module constant (7.2, 9.3; X-1333; checker/typer.py `const_place_message`). Any other
/// record keeps its message.
pub fn const_place_message(code: &str, msg: String, fields: &Json) -> String {
    let place = match fields.get("place").and_then(|p| p.as_str()) {
        Some(p) if code == "E-OWN-001" && is_const_path(Some(p)) => p.to_string(),
        _ => return msg,
    };
    let segs: Vec<&str> = place.split('.').collect();
    let i = (0..segs.len() - 1).filter(|&k| segs[k].chars().next().is_some_and(|c| c.is_ascii_uppercase())).max().unwrap_or(0);
    let konst = segs[..i + 2].join(".");
    let nm = segs[i + 1].split('[').next().unwrap_or("");
    let rest = &place[konst.len()..];
    let part = if rest.is_empty() { "" } else { " or a part of one" };
    format!(
        "`{place}` is an associated constant{part}, which no code changes and no binding takes over (9.3): read it where a loan is taken, or name it in a module constant (`const {nm} = {konst}`) and write `copy {nm}{rest}`, since a marker takes a place rooted in a binding or `self` (7.2; X-1333)"
    )
}

/// The instantiation-depth budget (6.10, X-134; 32, as the copyability judgement's, X-1381): the drop analyses follow a
/// type's growing instantiations no further along one path than this many of one declaration (D-2562, D-3051).
/// checker/typer.py's `DROP_BUDGET`.
pub const DROP_BUDGET: usize = INSTANTIATION_BUDGET; // one budget with the declaration walks (types.rs `past_budget`)

/// What a derived operation does to a value, for the record of a type past the budget (D-3051). checker/typer.py's
/// `DERIVED_DOING`.
pub fn derived_doing(operation: &str) -> Option<&'static str> {
    match operation {
        "equals" => Some("comparing"),
        "compare" => Some("ordering"),
        "hash" => Some("hashing"),
        "display" => Some("displaying"),
        _ => None,
    }
}

