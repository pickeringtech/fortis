//! Failures (Language Reference 10): a code, a payload of named values, the origin function, a message, a cause
//! chain and annotations. The checker and the IR validator prove linearity statically (no live Failure is ever
//! dropped); the runtime carries no dynamic backstop that could abort a correct program.

use std::fmt;

use fortis_runtime::Decimal;

use crate::show::Show;

/// A payload value, kept with its type for pattern matching and with its display form for reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Dyn {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Dec(Decimal),
    Str(String),
    Other(String),
    /// A payload-free enum: `variant` is the discriminant and `shown` is its display text. The two are
    /// independent, so a `display` that does not name the variant still matches (D-55).
    Tag { variant: &'static str, shown: String },
}

impl Show for Dyn {
    fn show(&self) -> String {
        match self {
            Dyn::Null => "null".into(),
            Dyn::Bool(b) => b.show(),
            Dyn::Int(n) => n.show(),
            Dyn::Float(x) => x.show(),
            Dyn::Dec(d) => d.show(),
            Dyn::Str(s) | Dyn::Other(s) => s.clone(),
            Dyn::Tag { shown, .. } => shown.clone(),
        }
    }
}

/// Conversion of a payload field into a `Dyn` (and back, for a pattern binding its typed field).
pub trait IntoDyn {
    fn into_dyn(self) -> Dyn;
}
macro_rules! dyn_int {
    ($($t:ty),*) => {$(
        impl IntoDyn for $t { fn into_dyn(self) -> Dyn { Dyn::Int(self as i128) } }
    )*};
}
dyn_int!(i8, i16, i32, i64, u8, u16, u32, u64);
impl IntoDyn for bool {
    fn into_dyn(self) -> Dyn {
        Dyn::Bool(self)
    }
}
impl IntoDyn for f64 {
    fn into_dyn(self) -> Dyn {
        Dyn::Float(self)
    }
}
impl IntoDyn for Decimal {
    fn into_dyn(self) -> Dyn {
        Dyn::Dec(self)
    }
}
impl IntoDyn for String {
    fn into_dyn(self) -> Dyn {
        Dyn::Str(self)
    }
}
impl IntoDyn for &str {
    fn into_dyn(self) -> Dyn {
        Dyn::Str(self.to_string())
    }
}
impl<T: IntoDyn> IntoDyn for Option<T> {
    fn into_dyn(self) -> Dyn {
        match self {
            Some(v) => v.into_dyn(),
            None => Dyn::Null,
        }
    }
}

/// `Clone` serves the bounds of the generated generic library functions (`List` methods over any element,
/// D-55): a `Failure` itself is linear, and the lowering never clones one the checker did not copy.
#[derive(Clone)]
pub struct Failure {
    pub code: &'static str,
    pub identity: &'static str,
    pub payload: Vec<(&'static str, Dyn)>,
    pub inline_payload: Option<(&'static str, Dyn)>,
    pub origin: &'static str,
    /// where the failure first appeared in the program (LR 10.3; D-57.3): the module of `origin`'s function and the
    /// line of the expression; empty and 0 until a program expression yields it (`placed`)
    pub module: &'static str,
    pub line: u32,
    pub message: String,
    pub cause: Option<Box<Failure>>,
    pub annotations: Vec<String>,
}

impl Failure {
    pub fn new(code: &'static str, origin: &'static str) -> Failure {
        Failure { code, identity: "", payload: vec![], inline_payload: None, origin, module: "", line: 0, message: String::new(), cause: None, annotations: vec![] }
    }
    /// The failure placed where it first appears as the value of an expression written in the program (LR 10.3;
    /// D-57.3, X-1218): that expression's function, module and line. One already placed keeps its place, so a
    /// failure a library body passes on is placed at the program's expression that received it.
    #[inline]
    pub fn placed(mut self, function: &'static str, module: &'static str, line: u32) -> Failure {
        if self.line == 0 && line > 0 {
            self.origin = function;
            self.module = module;
            self.line = line;
        }
        self
    }
    pub fn identity(mut self, identity: &'static str) -> Self { self.identity = identity; self }
    pub fn matches(&self, code: &str, identity: &str) -> bool { self.code == code && self.identity == identity }
    pub fn with_inline(mut self, field: &'static str, value: Dyn) -> Self {
        self.inline_payload = Some((field, value)); self
    }
    pub fn fields(&self) -> impl Iterator<Item = &(&'static str, Dyn)> {
        self.inline_payload.iter().chain(self.payload.iter())
    }
    pub fn with(mut self, field: &'static str, v: Dyn) -> Failure {
        self.payload.push((field, v));
        self
    }
    pub fn message(mut self, m: &str) -> Failure {
        self.message = m.to_string();
        self
    }
    pub fn code(&self) -> String {
        self.code.to_string()
    }
    pub fn field(&self, name: &str) -> Dyn {
        self.fields().find(|(k, _)| *k == name).map(|(_, v)| v.clone()).unwrap_or(Dyn::Null)
    }
    pub fn int(&self, name: &str) -> i64 {
        match self.field(name) {
            Dyn::Int(n) => n as i64,
            _ => 0,
        }
    }
    pub fn text(&self, name: &str) -> String {
        match self.field(name) {
            Dyn::Str(s) => s,
            Dyn::Tag { shown, .. } => shown,
            other => other.show(),
        }
    }
    /// The variant name of a payload-free enum, or the stored text of any other payload (D-55).
    pub fn tag(&self, name: &str) -> String {
        match self.field(name) {
            Dyn::Tag { variant, .. } => variant.to_string(),
            Dyn::Str(s) | Dyn::Other(s) => s,
            other => other.show(),
        }
    }
    pub fn boolean(&self, name: &str) -> bool {
        matches!(self.field(name), Dyn::Bool(true))
    }
    pub fn decimal(&self, name: &str) -> Decimal {
        match self.field(name) {
            Dyn::Dec(d) => d,
            _ => Decimal::zero(),
        }
    }
    /// `annotate(f, note)` (10.6)
    pub fn annotate(mut self, note: String) -> Failure {
        self.annotations.push(note);
        self
    }
}

/// Two failures are equal when their codes and payloads are (a class holding an outcome derives equality).
impl PartialEq for Failure {
    fn eq(&self, o: &Failure) -> bool {
        self.code == o.code && self.fields().eq(o.fields())
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Failure({})", self.code)
    }
}

impl Show for Failure {
    fn show(&self) -> String {
        format!("Failure({})", self.code)
    }
}

/// `report f [as r]`: the failure's report (10.4).
pub struct Report {
    pub code: String,
}

impl Show for Report {
    fn show(&self) -> String {
        format!("Report(code='{}')", self.code)
    }
}

pub type Outcome<T> = Result<T, Failure>;

/// An outcome whose failure is placed at a program expression (`Failure::placed`; D-57.3).
#[inline]
pub fn placed<T>(o: Outcome<T>, function: &'static str, module: &'static str, line: u32) -> Outcome<T> {
    match o {
        Ok(v) => Ok(v),
        Err(f) => Err(f.placed(function, module, line)),
    }
}

/// The error of an outcome. The result is destroyed here, before the caller runs block-exit drops. An inlined
/// match would keep the result's destructor in the caller, and a guard's borrow would then outlive an explicit
/// drop of the mutex it borrowed (E0505).
pub fn outcome_err<T, E>(r: Result<T, E>) -> E {
    match r {
        Err(e) => e,
        Ok(_) => unreachable!("outcome_err called on a success"),
    }
}

/// `Failures.aggregate(fs)`: one failure whose cause chain is the given failures, in order (10.6).
pub fn aggregate(fs: Vec<Failure>, origin: &'static str) -> Failure {
    let n = fs.len();
    let mut chain: Option<Box<Failure>> = None;
    for mut f in fs.into_iter().rev() {
        f.cause = chain;
        chain = Some(Box::new(f));
    }
    let mut agg = Failure::new("failure.aggregate", origin).with("count", Dyn::Int(n as i128));
    agg.cause = chain;
    agg
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn error_identity_is_distinct_from_the_public_code() {
        let a = Failure::new("shared.code", "test").identity("one.Error");
        let b = Failure::new("shared.code", "test").identity("two.Error");
        assert!(a.matches("shared.code", "one.Error"));
        assert!(!a.matches("shared.code", b.identity));
        assert!(a.clone().matches("shared.code", "one.Error"));
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    /// D-57.3: the first program expression that yields a failure places it; later ones leave it where it is.
    #[test]
    fn a_failure_is_placed_once() {
        let f = Failure::new("o.bad", "").placed("read", "main", 7).placed("main", "main", 12);
        assert_eq!((f.origin, f.module, f.line), ("read", "main", 7));
        let made = Failure::new("o.bad", "half");
        assert_eq!((made.module, made.line), ("", 0));
        let kept = made.placed("half", "pkg.util", 0);
        assert_eq!((kept.origin, kept.module, kept.line), ("half", "", 0), "a generated expression has no line to give");
    }

    #[test]
    fn an_outcome_places_only_its_failure() {
        assert_eq!(placed(Ok::<i64, Failure>(3), "f", "main", 2).ok(), Some(3));
        let f = placed(Err::<i64, Failure>(Failure::new("o.bad", "")), "f", "pkg.mod", 2).err().unwrap();
        assert_eq!((f.origin, f.module, f.line), ("f", "pkg.mod", 2));
    }
}
