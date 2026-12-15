//! Type representations (Language Reference 6.1-6.3, 6.8, 6.9, 6.11): a port of checker/types.py. Integer bounds are
//! `i128`; interval arithmetic saturates far beyond every integer type, which keeps every containment decision.

use std::fmt;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

pub type Int = i128;

/// Escaping error identities, joined by the existing summary worklist (X-805).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FailureSet {
    pub identities: BTreeSet<String>,
    pub open: bool,
}
impl FailureSet {
    pub fn open() -> Self { Self { identities: BTreeSet::new(), open: true } }
    pub fn singleton(identity: String) -> Self { Self { identities: [identity].into_iter().collect(), open: false } }
    pub fn join(&self, other: &Self) -> Self {
        Self { identities: self.identities.union(&other.identities).cloned().collect(), open: self.open || other.open }
    }
    pub fn subset(&self, bound: &Self) -> bool { bound.open || !self.open && self.identities.is_subset(&bound.identities) }
    pub fn show(&self) -> String {
        let mut names: Vec<_> = self.identities.iter().cloned().collect();
        if self.open { names.push("...".into()); }
        format!("{{{}}}", names.join(", "))
    }
}

/// `origin` is the declaring module of a core type whose package identity is empty (`fortis.host`).
/// It is not part of equality: nominal identity stays `package` (LANG-04-04). Prelude types leave it empty.
#[derive(Clone)]
pub struct NamedT {
    pub name: String,
    pub args: Vec<Type>,
    /// nominal identity includes the declaring package@version (LANG-04-04)
    pub package: String,
    pub origin: String,
    pub failures: Option<FailureSet>,
    pub deferred: Option<Box<crate::effects::Deferred>>,
}

impl fmt::Debug for NamedT {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Value-carried effects are analysis facts, not nominal representation.
        // In particular, native record names encode this existing type shape.
        f.debug_struct("NamedT").field("name", &self.name).field("args", &self.args)
            .field("package", &self.package).field("origin", &self.origin).field("failures", &self.failures).finish()
    }
}

impl PartialEq for NamedT {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.args == other.args && self.package == other.package
    }
}
impl Eq for NamedT {}
impl Hash for NamedT {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.args.hash(state);
        self.package.hash(state);
    }
}

/// Carried value facts do not participate in type identity or representation.
#[derive(Clone, Default)]
pub struct ValueEffects(pub Option<Box<crate::effects::Deferred>>);
impl PartialEq for ValueEffects { fn eq(&self, _: &Self) -> bool { true } }
impl Eq for ValueEffects {}
impl Hash for ValueEffects { fn hash<H: Hasher>(&self, _: &mut H) {} }

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Named(NamedT),
    Refined { base: NamedT, lo: Option<Int>, hi: Option<Int>, kind: String },
    Optional(Box<Type>),
    Tuple(Vec<Type>),
    Record(Vec<(String, Type)>),
    Fn { params: Vec<Type>, ret: Box<Type>, kind: String, modifiers: Vec<String>, origin: String, dynamic: bool, identity: String, capture_origins: Vec<(String, String)>, param_modes: Vec<String>, failures: Option<FailureSet>, deferred: ValueEffects },
    Loan { inner: Box<Type>, mode: String, origin: String },
    Dynamic(NamedT),
    TypeParam(String),
    Unknown(String),
}

impl fmt::Debug for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(n) => f.debug_tuple("Named").field(n).finish(),
            Self::Refined { base, lo, hi, kind } => f.debug_struct("Refined").field("base", base).field("lo", lo).field("hi", hi).field("kind", kind).finish(),
            Self::Optional(t) => f.debug_tuple("Optional").field(t).finish(),
            Self::Tuple(t) => f.debug_tuple("Tuple").field(t).finish(),
            Self::Record(t) => f.debug_tuple("Record").field(t).finish(),
            Self::Fn { params, ret, kind, modifiers, origin, dynamic, identity, capture_origins, param_modes, failures, .. } => f.debug_struct("Fn").field("params", params).field("ret", ret).field("kind", kind).field("modifiers", modifiers).field("origin", origin).field("dynamic", dynamic).field("identity", identity).field("capture_origins", capture_origins).field("param_modes", param_modes).field("failures", failures).finish(),
            Self::Loan { inner, mode, origin } => f.debug_struct("Loan").field("inner", inner).field("mode", mode).field("origin", origin).finish(),
            Self::Dynamic(t) => f.debug_tuple("Dynamic").field(t).finish(),
            Self::TypeParam(t) => f.debug_tuple("TypeParam").field(t).finish(),
            Self::Unknown(t) => f.debug_tuple("Unknown").field(t).finish(),
        }
    }
}

impl Type {
    pub fn deferred(&self) -> Option<&crate::effects::Deferred> {
        match self { Self::Named(n) => n.deferred.as_deref(), Self::Fn { deferred, .. } => deferred.0.as_deref(), _ => None }
    }
    pub fn set_deferred(&mut self, facts: Option<Box<crate::effects::Deferred>>) {
        match self { Self::Named(n) => n.deferred = facts, Self::Fn { deferred, .. } => deferred.0 = facts, _ => () }
    }
}

pub fn named(name: &str) -> Type {
    Type::Named(NamedT { deferred: None, failures: None, name: name.to_string(), args: vec![], package: String::new(), origin: String::new() })
}
pub fn named_args(name: &str, args: Vec<Type>) -> Type {
    Type::Named(NamedT { deferred: None, failures: None, name: name.to_string(), args, package: String::new(), origin: String::new() })
}
pub fn named_pkg(name: &str, args: Vec<Type>, package: &str) -> Type {
    Type::Named(NamedT { deferred: None, failures: None, name: name.to_string(), args, package: package.to_string(), origin: String::new() })
}
pub fn nt(name: &str) -> NamedT {
    NamedT { deferred: None, failures: None, name: name.to_string(), args: vec![], package: String::new(), origin: String::new() }
}
pub fn unknown(why: &str) -> Type {
    Type::Unknown(why.to_string())
}
pub fn optional(t: Type) -> Type {
    Type::Optional(Box::new(t))
}
pub fn refined(base: NamedT, lo: Option<Int>, hi: Option<Int>, kind: &str) -> Type {
    Type::Refined { base, lo, hi, kind: kind.to_string() }
}

pub fn void() -> Type { named("Void") }
pub fn never() -> Type { named("Never") }
pub fn boolean() -> Type { named("Bool") }
pub fn int() -> Type { named("Int") }
pub fn string() -> Type { named("String") }
pub fn string_view() -> Type { named("StringView") }
pub fn null_t() -> Type { optional(never()) }

impl NamedT {
    /// Identity of an interface bound, independent of its type arguments.
    pub fn interface_key(&self) -> String {
        if self.package.is_empty() { self.name.clone() } else { format!("{}@{}", self.name, self.package) }
    }
    pub fn show(&self) -> String {
        if self.args.is_empty() {
            self.name.clone()
        } else {
            format!("{}[{}]", self.name, self.args.iter().map(|a| a.show()).collect::<Vec<_>>().join(", "))
        }
    }
    pub fn as_type(&self) -> Type {
        Type::Named(self.clone())
    }
}

impl Type {
    pub fn show(&self) -> String {
        match self {
            Type::Named(n) => n.show(),
            Type::Refined { base, lo, hi, kind } => {
                let lo = lo.map_or(String::new(), |v| v.to_string());
                let hi = hi.map_or(String::new(), |v| v.to_string());
                let prefix = if kind == "range" { String::new() } else { format!("{kind}: ") };
                format!("{}<{}{}..{}>", base.show(), prefix, lo, hi)
            }
            Type::Optional(i) => format!("{}?", i.show()),
            Type::Tuple(items) => format!("({})", items.iter().map(|t| t.show()).collect::<Vec<_>>().join(", ")),
            Type::Record(fields) => format!("{{ {} }}", fields.iter().map(|(k, t)| format!("{k}: {}", t.show())).collect::<Vec<_>>().join(", ")),
            Type::Fn { params, ret, kind, modifiers, origin, dynamic, param_modes, failures, .. } => {
                let m = if modifiers.is_empty() { String::new() } else { format!("{} ", modifiers.join(" ")) };
                let o = if origin.is_empty() { String::new() } else { format!(" from {origin}") };
                let d = if *dynamic { "dynamic " } else { "" };
                let fs = failures.as_ref().filter(|s| !s.open && !s.identities.is_empty()).map_or(String::new(), |s| format!(" fails {}", s.identities.iter().cloned().collect::<Vec<_>>().join(", ")));
                format!("{d}{m}{kind}({}) {}{o}{fs}", params.iter().enumerate().map(|(i, p)| { let mode = param_modes.get(i).map(String::as_str).unwrap_or(""); if mode.is_empty() { p.show() } else { format!("{mode} {}", p.show()) } }).collect::<Vec<_>>().join(", "), ret.show())
            }
            Type::Loan { inner, mode, origin } => format!("{mode} {} from {origin}", inner.show()),
            Type::Dynamic(i) => format!("dynamic {}", i.show()),
            Type::TypeParam(n) => n.clone(),
            Type::Unknown(_) => "<unknown>".into(),
        }
    }
    pub fn is_named(&self, name: &str) -> bool {
        matches!(self, Type::Named(n) if n.name == name && n.package.is_empty())
    }
    pub fn named_ref(&self) -> Option<&NamedT> {
        match self {
            Type::Named(n) => Some(n),
            _ => None,
        }
    }
    pub fn is_optional(&self) -> bool {
        matches!(self, Type::Optional(_))
    }
    pub fn opt_inner(&self) -> Option<&Type> {
        match self {
            Type::Optional(i) => Some(i),
            _ => None,
        }
    }
    pub fn is_loan(&self) -> bool {
        matches!(self, Type::Loan { .. })
    }
    pub fn is_unknown(&self) -> bool {
        matches!(self, Type::Unknown(_))
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.show())
    }
}

pub fn int_types(name: &str) -> Option<(Int, Int)> {
    Some(match name {
        "Int" | "Int64" => (-(1i128 << 63), (1i128 << 63) - 1),
        "Int32" => (-(1i128 << 31), (1i128 << 31) - 1),
        "Int16" => (-(1i128 << 15), (1i128 << 15) - 1),
        "Int8" => (-128, 127),
        "UInt" | "UInt64" => (0, (1i128 << 64) - 1),
        "UInt32" => (0, (1i128 << 32) - 1),
        "UInt16" => (0, 65535),
        "UInt8" | "Byte" => (0, 255),
        _ => return None,
    })
}
pub const INT_TYPE_NAMES: &[&str] = &["Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte"];
pub fn is_int_type(name: &str) -> bool {
    int_types(name).is_some()
}
/// The integer types that declare the checked, wrapping and saturating families, whose operators a checked region
/// makes the checked operation (6.4; X-345, X-1377). `Byte`, which names `UInt8` (6.2), declares none (X-1377, for
/// review). The Python checker's `FAMILY_TYPES`.
pub const FAMILY_TYPES: &[&str] = &["Int", "Int8", "Int16", "Int32", "Int64", "UInt8", "UInt16", "UInt32", "UInt64", "UInt"];
pub fn has_families(name: &str) -> bool {
    FAMILY_TYPES.contains(&name)
}
pub const FLOAT_TYPES: &[&str] = &["Float", "Float32"];
pub fn is_trivial_builtin(name: &str) -> bool {
    matches!(name, "Void" | "Never" | "Bool" | "Float32" | "Float" | "Decimal" | "Byte" | "Duration" | "Instant" | "Timestamp" | "Scalar" | "Ordering") || is_int_type(name)
}
pub const COPYABLE_HEAP: &[&str] = &["String", "Bytes", "BigInt"];
pub const COPYABLE_CONTAINERS: &[&str] = &["List", "Array", "Map", "OrderedMap", "Set", "FixedList", "FixedMap"];
/// The library's single-owner handles: each holds a resource outside the program that its end releases (a file it
/// closes, a task set it joins, a server or a test issuer it stops), so a copy's end would release what the original
/// still uses, and none is copyable whatever its signature declares (6.11; D-2984, D-3078, D-3113). Every other library
/// handle is shared, and a copy is another owner of the same value on every backend: `Client` and `Mailer` (their
/// settings; the connection pool and the transport are the runtime's), `Outbox`, `Issuer` and `OpenIdProvider`
/// (reference-counted registries), `Tls` (one immutable server context), `Path`, `Secret` and `Html` (values); native
/// code has `Clone` for each. `Authenticator` is not copyable by its own fields (a closure). One table for both
/// copyability judgements, kept with checker/types.py's `SINGLE_OWNER_HANDLES`; a program's own class of the same name
/// is judged as itself.
pub const SINGLE_OWNER_HANDLES: &[(&str, &str)] = &[("fortis.host", "File"), ("fortis.prelude", "Scope"), ("fortis.runtime", "RunningServer"), ("fortis.security.testing", "TestIssuer")];
pub const NOT_COPYABLE: &[&str] = &["Shared", "Weak", "Mutex", "MutexGuard", "AtomicInt", "AtomicBool", "Future", "Task", "Outcome", "Failure", "Must", "StringView", "BytesView", "ListView"];
/// The sharing types: they never hand their value back to be consumed, so they cannot hold a linear one (X-868).
pub const SHARING_TYPES: &[&str] = &["Shared", "Weak", "Mutex", "MutexGuard"];
pub const LINEAR_BUILTINS: &[&str] = &["Outcome", "Failure", "Future", "Task", "Must"];
/// A generic class, enum or newtype is copyable or shareable at its type arguments (6.11, 12.7; X-1381, D-2556). The
/// two answers the owner may still change, each kept here and in checker/types.py.
/// Q2.1: a type that reaches the same instantiation again through its own fields (`enum Tree { Leaf, Node(left: Tree,
/// right: Tree) }`) is not copyable, as v1.0 judged it; `true` would judge it co-inductively.
pub const SELF_HOLDING_COPYABLE: bool = false;
/// Q2.2: `Shareable` is judged at the type arguments too; `false` keeps generic types unshareable, a declaration's own
/// parameter in a field never shareable, which still closes D-2556's capture.
pub const SHAREABLE_AT_ARGUMENTS: bool = true;
/// The deepest chain of instantiations a judgement follows (6.10's instantiation budget, X-134): a type that holds
/// itself at an ever larger argument (`Chain[T]` holding `Chain[List[T]]`) is not copyable or shareable.
pub const INSTANTIATION_BUDGET: usize = 32;

pub fn base_name(t: &Type) -> Option<&str> {
    match t {
        Type::Named(n) => Some(&n.name),
        Type::Refined { base, .. } => Some(&base.name),
        _ => None,
    }
}

/// A built-in representation name; a program declaration of that spelling has no built-in semantics.
pub fn core_name(t: &Type) -> Option<&str> {
    match t {
        Type::Named(n) if n.package.is_empty() => Some(&n.name),
        Type::Refined { base, .. } if base.package.is_empty() => Some(&base.name),
        _ => None,
    }
}

/// The declared interval of an integer type (None for non-integers).
pub fn int_bounds(t: &Type) -> Option<(Int, Int)> {
    match t {
        Type::Refined { base, lo, hi, kind } if (kind == "range" || kind == "exact") && base.package.is_empty() && is_int_type(&base.name) => {
            let (l, h) = int_types(&base.name).unwrap();
            Some((lo.unwrap_or(l), hi.unwrap_or(h)))
        }
        Type::Named(n) if n.package.is_empty() => int_types(&n.name),
        _ => None,
    }
}

/// How many types a type is built of (`Int` 1, `List[Int]` 2, `Chain[Int?]` 3): an instantiation that holds a larger
/// argument is larger, through an optional and a refinement too. checker/typer.py's `type_size`.
pub fn type_size(t: &Type) -> usize {
    match strip(t) {
        Type::Optional(inner) => 1 + type_size(inner),
        Type::Refined { base, .. } => 1 + type_size(&Type::Named(base.clone())),
        Type::Named(n) => 1 + n.args.iter().map(type_size).sum::<usize>(),
        Type::Tuple(items) => 1 + items.iter().map(type_size).sum::<usize>(),
        Type::Record(fields) => 1 + fields.iter().map(|(_, v)| type_size(v)).sum::<usize>(),
        Type::Fn { params, ret, .. } => 1 + params.iter().chain(std::iter::once(ret.as_ref())).map(type_size).sum::<usize>(),
        _ => 1,
    }
}

/// Whether a walk of a type's parts at its type arguments, following one path, has met INSTANTIATION_BUDGET smaller
/// instantiations of `n`'s declaration on the way to `s`: a type that holds itself at an ever larger argument (`Chain[T]`
/// holding `Chain[List[T]]`, `Chain[T?]` or `Chain[List[T]<length: 0..10>]`) meets them, and a written type never does,
/// however deep it nests, since each instantiation inside it is smaller than the one that holds it (6.10, X-134; D-2562,
/// D-3051). `path` holds the types the walk has entered. The one guard every such walk takes, the drop analyses' and the
/// declaration walks' alike (D-3110). checker/types.py's `past_budget`.
pub fn past_budget(s: &Type, n: &NamedT, path: &[Type]) -> bool {
    let same: Vec<&Type> = path.iter().filter(|x| matches!(x, Type::Named(m) if m.name == n.name && m.package == n.package)).collect();
    if same.len() < INSTANTIATION_BUDGET {
        return false; // sizes are compared only on a path that long
    }
    let size = type_size(s);
    same.iter().filter(|x| type_size(x) < size).count() >= INSTANTIATION_BUDGET
}

pub fn strip(t: &Type) -> &Type {
    match t {
        Type::Loan { inner, .. } => inner,
        _ => t,
    }
}
/// Erase only an outer refinement for a nominal capability match; preserve every type argument.
pub fn unrefined(t: &Type) -> Type {
    match strip(t) {
        Type::Refined { base, .. } => base.as_type(),
        t => t.clone(),
    }
}

pub fn strip_owned(t: &Type) -> Type {
    strip(t).clone()
}

pub fn known(t: &Type) -> bool {
    !matches!(t, Type::Unknown(_))
}

pub fn base_type(t: &Type) -> Type {
    let mut t = strip(t).clone();
    while let Type::Refined { base, .. } = t {
        t = Type::Named(base);
    }
    t
}

/// An insertion-ordered map with Python dict semantics: assigning to an existing key keeps its position.
#[derive(Clone, Debug)]
pub struct OMap<V> {
    keys: Vec<String>,
    vals: Vec<V>,
    index: std::collections::HashMap<String, usize>,
}

impl<V> Default for OMap<V> {
    fn default() -> Self {
        OMap { keys: Vec::new(), vals: Vec::new(), index: std::collections::HashMap::new() }
    }
}

impl<V> OMap<V> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, k: &str) -> Option<&V> {
        self.index.get(k).map(|&i| &self.vals[i])
    }
    pub fn get_mut(&mut self, k: &str) -> Option<&mut V> {
        match self.index.get(k) {
            Some(&i) => Some(&mut self.vals[i]),
            None => None,
        }
    }
    pub fn contains(&self, k: &str) -> bool {
        self.index.contains_key(k)
    }
    pub fn insert(&mut self, k: &str, v: V) {
        if let Some(&i) = self.index.get(k) {
            self.vals[i] = v;
        } else {
            self.index.insert(k.to_string(), self.keys.len());
            self.keys.push(k.to_string());
            self.vals.push(v);
        }
    }
    pub fn set_default(&mut self, k: &str, v: V) {
        if !self.contains(k) {
            self.insert(k, v);
        }
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.keys.iter()
    }
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.vals.iter()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.keys.iter().zip(self.vals.iter())
    }
    pub fn sorted_keys(&self) -> Vec<String> {
        let mut k = self.keys.clone();
        k.sort();
        k
    }
}


/// Qualify only nominal names that denote distinct declarations in this diagnostic (D-665).
/// A record's text with each integer type argument shown as its integer (`FixedList[Int, #2]` reads
/// `FixedList[Int, 2]`; D-1668): a `#` before a digit at the start, after `[`, `(`, `,` or a space. `show()` keeps the
/// `#`, which the runtime's facts are keyed by. checker/types.py's `shown_capacities`.
pub fn shown_capacities(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, c) in chars.iter().enumerate() {
        if *c == '#' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit()) && (i == 0 || "[(, ".contains(chars[i - 1])) {
            continue;
        }
        out.push(*c);
    }
    out
}

pub fn diagnostic_types(types: &[&Type]) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
    fn map(t: &Type, f: &mut impl FnMut(&mut NamedT)) -> Type {
        let mut t = t.clone();
        fn named(n: &mut NamedT, f: &mut impl FnMut(&mut NamedT)) {
            n.args = n.args.iter().map(|a| map(a, f)).collect();
            f(n);
        }
        match &mut t {
            Type::Named(n) | Type::Refined { base: n, .. } | Type::Dynamic(n) => named(n, f),
            Type::Optional(inner) | Type::Loan { inner, .. } => **inner = map(inner, f),
            Type::Tuple(items) => *items = items.iter().map(|a| map(a, f)).collect(),
            Type::Record(fields) => for (_, t) in fields { *t = map(t, f); },
            Type::Fn { params, ret, .. } => {
                *params = params.iter().map(|a| map(a, f)).collect();
                **ret = map(ret, f);
            }
            _ => {}
        }
        t
    }
    fn identity(n: &NamedT) -> &str {
        if !n.package.is_empty() { &n.package } else if !n.origin.is_empty() { &n.origin } else { "fortis.prelude" }
    }
    fn module(id: &str) -> &str { id.rsplit('/').next().unwrap_or(id).strip_prefix("fortis.").unwrap_or(id.rsplit('/').next().unwrap_or(id)) }
    let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for t in types { map(t, &mut |n| { names.entry(n.name.clone()).or_default().insert(identity(n).into()); }); }
    types.iter().map(|t| map(t, &mut |n| {
        let ids = &names[&n.name];
        if ids.len() > 1 {
            let id = identity(n);
            let label = module(id);
            let label = if ids.iter().filter(|i| module(i) == label).count() > 1 { id } else { label };
            n.name = format!("{label}.{}", n.name);
        }
    }).show()).collect()
}


pub fn failure_set(t: &Type) -> FailureSet {
    match strip(t) {
        Type::Named(n) => n.failures.clone().unwrap_or_else(FailureSet::open),
        Type::Fn { failures: Some(fs), .. } => fs.clone(),
        Type::Fn { modifiers, .. } if !modifiers.iter().any(|m| m == "try") => FailureSet::default(),
        _ => FailureSet::open(),
    }
}
pub fn with_failures(mut t: Type, fs: FailureSet) -> Type {
    match &mut t {
        Type::Named(n) => n.failures = Some(fs),
        Type::Fn { failures, .. } => *failures = Some(fs),
        _ => (),
    }
    t
}
/// Preserve immutable value provenance, join alternatives, or erase mutable data provenance.
pub fn carry_failures(want: &Type, have: &Type, join: bool, erase: bool, inferred: bool) -> Type {
    let hs = strip(have);
    match (want, hs) {
        (Type::Loan { inner, mode, origin }, _) => Type::Loan { inner: Box::new(carry_failures(inner, hs, join, erase, inferred)), mode: mode.clone(), origin: origin.clone() },
        (Type::Named(w), Type::Named(h)) if w.name == h.name && w.package == h.package => {
            let mut n = w.clone();
            n.failures = if erase { None } else if join { Some(failure_set(want).join(&failure_set(hs))) } else { h.failures.clone() };
            n.args = w.args.iter().zip(&h.args).map(|(a,b)| carry_failures(a,b,join,erase,inferred)).collect();
            Type::Named(n)
        }
        (Type::Optional(w), Type::Optional(h)) => optional(carry_failures(w,h,join,erase,inferred)),
        (Type::Optional(w), h) => optional(carry_failures(w,h,join,erase,inferred)),
        (Type::Tuple(w), Type::Tuple(h)) => Type::Tuple(w.iter().zip(h).map(|(a,b)| carry_failures(a,b,join,erase,inferred)).collect()),
        (Type::Record(w), Type::Record(h)) => Type::Record(w.iter().map(|(k,v)| (k.clone(), carry_failures(v, h.iter().find(|(q,_)|q==k).map_or(v,|(_,t)|t), join, erase, inferred))).collect()),
        (Type::Fn { .. }, _) if erase && inferred => {
            let mut out = want.clone();
            if let Type::Fn { failures, .. } = &mut out { *failures = None; }
            out
        }
        (Type::Fn { .. }, Type::Fn { .. }) if join => with_failures(want.clone(), failure_set(want).join(&failure_set(hs))),
        _ => want.clone(),
    }
}
