//! Expressions, calls and members (Language Reference 5.8, 6, 7.5, 8): the expression half of checker/typer.py.

use crate::future_effects as future;
use crate::effects::Deferred;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};
use fortis_syntax::{parse_from, Parsed};

use super::*;

#[cfg(test)]
#[path = "test_loan_origins.rs"]
mod test_loan_origins;
use crate::conversions::{self as cv, Conversion};
use crate::decls::{core_origin_of, named_of_decl, Convert, DeclChecker, DeclRef, Sig};
use crate::effects::{Summary, PURE_FORBIDS};
use crate::intervals::{self as iv, Facts};
use crate::literals::{assignable, boxes_callable, callable_boxings, closure_conflict, concrete, contains_dynamic_fn, converted, declared_vs_lambda, dynamic_positions, dynamic_covers, interp, is_interp, is_strlit, literal_type, negate, CLOSURE_WHY};
use crate::owners::{root_of, Owners};
use crate::types::*;

thread_local! {
    static HOLES_AT: RefCell<HashMap<(usize, usize, String, usize, usize), Option<&'static Parsed>>> = RefCell::new(HashMap::new());
    /// How many expressions, and how many lambda bodies, this thread's typers have typed, capture probes included
    /// (`typing_counts`): the work grows with the square of the depth of lambdas nested in one another, as each
    /// level's capture probe types the levels inside it once, not twice as much for each level (D-2387).
    static TYPED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// (expressions, lambda bodies) this thread's typers have typed so far, probes included (D-2387): tests read the
/// difference across one check, which depends on the program alone, never on the machine.
pub fn typing_counts() -> (usize, usize) {
    TYPED.with(|c| c.get())
}

/// The type parameters a prelude operation's signature may drop a value of (10.7): instantiating one at a linear type
/// for such a parameter is E-OBL-003 (X-621, X-1177, X-1181; D-1660). checker/typer.py's DROPPING_TYPE_PARAMS is the
/// same table, and tests/cases/obligations/dropping_operations.json checks both.
pub fn dropping_type_params(operation: &str) -> &'static [&'static str] {
    match operation {
        "Outcome.map" | "Outcome.collect" | "List.set" | "Array.set" | "Set.add" | "Set.remove" | "FixedList.push" | "FixedList.set" => &["T"],
        "Map.set" | "OrderedMap.set" | "FixedMap.set" => &["K", "V"],
        "Map.remove" | "OrderedMap.remove" | "FixedMap.remove" | "Map.replace" | "OrderedMap.replace" | "Map.add" | "OrderedMap.add" => &["K"],
        _ => &[],
    }
}

/// The E-OBL-003 message for a dropping prelude operation instantiated at a linear type (10.7): where an operation
/// hands back what this one drops, the message names it (X-1160, D-1677), with no correction, since how the old value
/// is handled is the program's choice. checker/typer.py's HANDS_BACK is the same table.
pub fn dropping_message(operation: &str, tp: &str, shown: &str) -> String {
    let how = match (operation, tp) {
        ("Map.set" | "OrderedMap.set", "V") => Some("it drops the value it replaces; `replace` hands it back, as in `match m.replace(k, v) { present(old) => ..., null => {} }`"),
        ("Set.remove", "T") => Some("it drops the member it removes; `take` hands it back, as in `match s.take(x) { present(old) => ..., null => {} }`"),
        ("Set.add", "T") => Some("it drops the item when an equal member is present; `replace` puts it in and hands the member back, as in `match s.replace(x) { present(old) => ..., null => {} }`"),
        _ => None,
    };
    match how {
        Some(how) => format!("{operation} cannot be instantiated with the linear type {shown} for `{tp}`: {how} (10.7)"),
        None => format!("{operation} cannot be instantiated with the linear type {shown} for `{tp}`: its signature may drop that value; use a consuming loop and handle every item (10.7)"),
    }
}

impl<'a> Typer<'a> {
    /// `Map.of` and `OrderedMap.of` judged at the call (6.7; X-1160, X-1400): a key the checker can see written twice
    /// is E-TYP-070 at the second, naming the first; at a linear value every entry is a tuple written in the call whose
    /// key the checker can see, else E-OBL-003 at that argument, since one entry could displace another. A computed key
    /// at any other value may repeat, and the last value wins. checker/typer.py `known_key_rule` is the same rule.
    fn known_key_rule(&mut self, where_: &str, m: &BTreeMap<String, Type>, arg_types: &[(Param, Type, Option<N<'a>>)], tok: &Token) {
        let Some(entries) = crate::known_keys::builder(where_) else { return };
        let tp = if entries { "V" } else { "T" };
        let value = m.get(tp).cloned();
        let linear = value.as_ref().is_some_and(|v| self.is_linear(v));
        if !entries && linear {
            let shown = value.as_ref().map(|v| v.show()).unwrap_or_default();
            self.obl_err("E-OBL-003", format!("{where_} cannot be instantiated with the linear type {shown} for `{tp}`: a linear member's equality is the program's own `equals`, which the checker does not run, so one member could displace another: build the set with `replace`, which hands a displaced member back (6.7, 10.7)"), tok, &format!("{}:{}", tok.line, tok.col), tp, "LANG-10-02");
            return;
        }
        let noun = if entries { "key" } else { "item" };
        let mut first: Vec<(String, Token)> = Vec::new();
        for (p, _, e) in arg_types {
            let Some(e) = *e else { continue };
            if !p.2.starts_with("...") {
                continue;
            }
            let node = if entries { crate::known_keys::entry_key(e) } else { Some(e) };
            let key_type = m.get(if entries { "K" } else { "T" }).cloned();
            let key = node.and_then(|n| {
                let konst = |name: &str| self.known_key_const(name);
                let variant = |parts: &[&str]| self.known_key_variant(parts, key_type.as_ref());
                crate::known_keys::key_of_tokens(&n.tokens(), &konst, &variant, &[])
            });
            let at = node.map(|n| ftok(n).clone()).unwrap_or_else(|| ftok(e).clone());
            let Some(key) = key else {
                if linear {
                    let start = ftok(e).clone();
                    let shown = value.as_ref().map(|v| v.show()).unwrap_or_default();
                    self.obl_err("E-OBL-003", format!("{where_} at the linear type {shown} for `{tp}` takes only entries written as a tuple whose key the checker can see (a literal, a `const` of one or an enum variant without a payload), so that no entry displaces another: put an entry under a computed key with `add` or `replace` (6.7, 10.7)"), &start, &format!("{}:{}", start.line, start.col), tp, "LANG-10-02");
                }
                continue;
            };
            if let Some((_, was)) = first.iter().find(|(k, _)| *k == key) {
                let was = was.clone();
                let written: String = node.map(|n| n.tokens().iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).map(|t| t.text.as_str()).collect()).unwrap_or_default();
                self.typ("E-TYP-070", format!("the {noun} `{written}` is written twice in this {where_}, first at {}:{}: each {noun} is given once (6.7)", was.line, was.col), &at, "distinct keys", &written, where_, "LANG-06-06");
            } else {
                first.push((key, at));
            }
        }
    }

    /// A map's `add` (6.7; X-1160, X-1400) fails `collection.duplicate_key` for a key already present, and a failure
    /// carries no value back (10.3), so the value is disposed of by its type's rule: destroyed when it is not linear,
    /// abandoned when it is linear and Abandonable, and an outcome of a value that is not linear gives its failure as
    /// the cause (10.6). Any other linear value type has no such rule: E-OBL-003, naming `replace`.
    /// checker/typer.py `add_value_rule` is the same rule.
    fn add_value_rule(&mut self, where_: &str, m: &BTreeMap<String, Type>, tok: &Token) {
        let Some(v) = m.get("V").cloned() else { return };
        if !self.is_linear(&v) || self.disposed_on_failure(&v) {
            return;
        }
        let shown = v.show();
        self.obl_err("E-OBL-003", format!("{where_} cannot be instantiated with the linear type {shown} for `V`: a key already present fails `collection.duplicate_key`, which cannot hand the value back, and {shown} has no rule to dispose of it (it is neither Abandonable nor an outcome of a value that is not linear); `replace` hands a displaced value back, as in `match m.replace(k, v) {{ present(old) => ..., null => {{}} }}` (6.7, 10.7)"), tok, &format!("{}:{}", tok.line, tok.col), "V", "LANG-10-02");
    }

    /// Whether a linear value of type `v` has a rule for a failed `add` (6.7): it is Abandonable, or it is an
    /// `Outcome[T]` whose `T` is not linear, whose failure becomes the cause of `collection.duplicate_key`.
    fn disposed_on_failure(&self, v: &Type) -> bool {
        let s = strip(v);
        if let Type::Named(n) = &s {
            if n.package.is_empty() && n.name == "Outcome" && n.args.len() == 1 {
                return known(&strip(&n.args[0])) && !self.is_linear(&n.args[0]);
            }
        }
        known(&s) && !has_free(&s) && self.dc.implements(&s, "Abandonable")
    }

    /// The initialiser tokens of the `const` named `key` (this module's, or `alias.name` of an import), or None.
    fn known_key_const(&self, key: &str) -> Option<Vec<Token>> {
        let d = self.dc.table.get(key).cloned().or_else(|| self.dc.pending_heads.get(key).cloned())?;
        if d.kind != "const" {
            return None;
        }
        let ce = d.node?.child_node("constExpr")?;
        Some(ce.tokens().into_iter().cloned().collect())
    }

    /// The canonical name of the payload-free variant `Type.Variant` (or `alias.Type.Variant`), or of a bare `Variant`
    /// of the key type when that is an enum (9.7; D-2584), or None.
    fn known_key_variant(&self, parts: &[&str], key_type: Option<&Type>) -> Option<String> {
        let (variant, owner) = parts.split_last()?;
        let d = if owner.is_empty() {
            let kt = key_type.filter(|t| known(&strip(t)))?;
            self.dc.named_decl(&strip(kt))?
        } else {
            let owner = owner.join(".");
            self.dc.table.get(&owner).cloned().or_else(|| self.dc.pending_heads.get(&owner).cloned())?
        };
        if d.kind != "enum" || !d.variants.get(variant).is_some_and(|fields| fields.is_empty()) {
            return None;
        }
        Some(format!("{}.{}.{}", d.module, d.name, variant))
    }
}

/// What `x as T` resolves to for a pair of known types (6.13, X-475): shared by the typer's judgement and the IR
/// builder's lowering, so both name the same row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// a row of the built-in table
    Builtin(Conversion),
    /// a base type into a refinement of it: the spelled `validate` (6.3), fallible
    Refine,
    /// nothing to convert, with the sections that say so (E-TYP-181)
    Identity(&'static str),
    /// no conversion for the pair (E-TYP-180)
    None,
}

/// The declared conversion a pair resolves to through the members of its types (6.13, X-551).
pub enum MemberConv<'a> {
    /// the pair has no declared conversion
    None,
    /// one member converts the pair: the declaring type and the member
    One(DeclRef<'a>, Convert<'a>),
    /// the source declares `convert to` and the target declares `convert from`: an `as` would have to choose
    /// (E-TYP-182)
    Two,
}

/// A concrete nominal type as a key, peeling a refinement to its base. None when an argument is not nominal
/// (a type parameter, a loan, an unknown), so those are not reported as a constructor mismatch.
fn nominal_key(t: &Type) -> Option<String> {
    match strip(t) {
        Type::Refined { base, .. } => nominal_key(&base.as_type()),
        Type::Named(n) => {
            let mut s = n.name.clone();
            for a in &n.args {
                s.push('<');
                s.push_str(&nominal_key(a)?);
                s.push('>');
            }
            Some(s)
        }
        _ => None,
    }
}

/// The parse of one interpolation hole at its place in the file: its tokens carry their file positions, so
/// two holes with the same text are distinct trees (node types, closure labels and failure lines are per
/// occurrence). `line`/`col` locate the hole's first character (the lexer records them in `Token::interps`).
pub fn hole_tree_at<'t>(tk: &'t Token, k: usize, src: &str) -> Option<&'t Parsed> {
    let (line, col) = hole_position(tk, k, src);
    // a lexed string token owns a slot per hole: the parse lives as long as the token (defect D-32: the cache below
    // leaked a tree for every hole of every check, so a long-running process grew without bound)
    if let (Some(slot), Some((s, _, _))) = (tk.holes.0.get(k), tk.interps.get(k)) {
        if s == src {
            return slot.get_or_init(|| parse_hole(src, line, col, tk.generated).map(Box::new)).as_deref();
        }
    }
    // a token without slots (synthesised): the old cache, which keeps its trees for the process's life
    HOLES_AT.with(|h| {
        let mut h = h.borrow_mut();
        // the token's identity separates files checked in one process; text and position guard against reuse
        let key = (tk as *const Token as usize, k, src.to_string(), line, col);
        if let Some(p) = h.get(&key) {
            return *p;
        }
        let p = parse_hole(src, line, col, tk.generated).map(|p| &*Box::leak(Box::new(p)));
        h.insert(key, p);
        p
    })
}

/// A hole's parse, its tokens moved to the hole's place in the file.
fn parse_hole(src: &str, line: usize, col: usize, generated: Option<&'static str>) -> Option<Parsed> {
    parse_from(src, "expr").ok().map(|mut p| {
        for t in &mut p.toks {
            t.generated = generated;
            if t.line == 1 {
                t.col += col - 1;
                for x in &mut t.interps {
                    if x.1 == 1 {
                        x.2 += col - 1;
                    }
                    x.1 += line - 1;
                }
            }
            t.line += line - 1;
        }
        p
    })
}

/// The position of the `k`th hole of a string token (its first character), or the token's own position.
pub fn hole_position(tk: &Token, k: usize, src: &str) -> (usize, usize) {
    match tk.interps.get(k) {
        Some((s, l, c)) if s == src => (*l, *c),
        _ => (tk.line, tk.col),
    }
}


/// The source of each `${…}` hole of a string token, in order: the lexer's record, which skips strings nested in a hole
/// (D-161), else (a synthesised token) a scan of its text.
pub fn hole_sources(tk: &Token) -> Vec<String> {
    if tk.interps.is_empty() {
        holes_of(&tk.text)
    } else {
        tk.interps.iter().map(|(s, _, _)| s.clone()).collect()
    }
}

/// `toks`, each string token followed by the tokens of its `${…}` holes at their places in the file, a hole's own
/// holes included: a hole is an expression evaluated where its string is (3.6), so a name written only in
/// `"v ${helper()}"` is written, and after the tokens before its string (D-2052; the Python checker's
/// `with_hole_tokens`).
pub fn with_hole_tokens<'t>(toks: impl IntoIterator<Item = &'t Token>) -> Vec<&'t Token> {
    let mut out = Vec::new();
    for t in toks {
        out.push(t);
        if t.kind == Kind::Str && t.text.contains("${") {
            for (k, src) in hole_sources(t).into_iter().enumerate() {
                if let Some(p) = hole_tree_at(t, k, &src) {
                    out.extend(with_hole_tokens(p.toks.iter()));
                }
            }
        }
    }
    out
}

/// The source of each `${…}` hole of a string literal's text, in order (braces only; see `hole_sources`).
pub fn holes_of(text: &str) -> Vec<String> {
    let cs: Vec<char> = text.chars().collect();
    let body: Vec<char> = cs[1..cs.len() - 1].to_vec();
    let (mut i, mut out) = (0usize, Vec::new());
    while i < body.len() {
        if body[i] == '\\' {
            i += 2;
            continue;
        }
        if body[i] == '$' && i + 1 < body.len() && body[i + 1] == '{' {
            let (mut depth, mut j) = (1i32, i + 2);
            while j < body.len() && depth > 0 {
                if body[j] == '{' {
                    depth += 1;
                } else if body[j] == '}' {
                    depth -= 1;
                }
                j += 1;
            }
            out.push(body[i + 2..j.max(i + 3) - 1].iter().collect());
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

type Param = (String, Type, String);

/// Whether a parameter's default makes a new value at each call (anything but a literal string, 5.8; D-31).
fn default_is_temporary(decl: N, pname: &str) -> bool {
    for p in decl.find_all("param") {
        let first = p.direct_tokens().into_iter().find(|t| t.kind == Kind::Lower);
        if first.map_or(false, |t| t.text == pname) {
            return match p.find("constExpr") {
                None => false,
                Some(d) => {
                    // `null` and a literal string lend nothing that expires, grouped or not
                    let dts: Vec<&Token> = d.tokens().into_iter().filter(|t| t.text != "(" && t.text != ")").collect();
                    !(dts.len() == 1 && (dts[0].text == "null" || (dts[0].kind == Kind::Str && !dts[0].text.contains("${"))))
                }
            };
        }
    }
    false
}

/// The source of a node with canonical spacing (as the CFG renders statements).
/// Tokens of one line as the source spells them, each gap the columns between two tokens, for a correction's
/// replacement (the Python checker's `spelled`).
pub(crate) fn spelled(toks: &[&Token]) -> String {
    let mut s = String::new();
    for (k, t) in toks.iter().enumerate() {
        if k > 0 {
            s.push_str(&" ".repeat(t.col.saturating_sub(crate::decls::tok_end(toks[k - 1]))));
        }
        s.push_str(&t.text);
    }
    s
}

/// What an operand is below its single-child wrappers, when `as` can follow it unparenthesised (5.6): a token, a
/// postfix expression (a call, a field, an index) or a parenthesised expression; None for anything looser (the Python
/// checker's `postfix_shape`).
pub(crate) fn postfix_shape(mut c: C) -> Option<&'static str> {
    loop {
        let Some(n) = c.node() else { return Some("token") };
        let kids = n.kids();
        if kids.len() == 1 {
            c = kids[0];
            continue;
        }
        return match n.name() {
            "postfixExpr" => Some("postfix"),
            "primaryExpr" if kids.len() == 3 && kids[0].tok().is_some_and(|t| t.text == "(") => Some("parenthesised"),
            _ => None,
        };
    }
}

/// A node's source as written, spliced from its tokens' columns (`spelled`), when it lies on one line; None when it
/// spans lines. An edit's replacement is built from this, never from re-joined tokens, which rewrite the text inside a
/// string literal (D-2013).
pub fn spliced(c: C) -> Option<String> {
    let toks: Vec<&Token> = c.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
    let (first, last) = (toks.first()?, toks.last()?);
    (first.line == last.line).then(|| spelled(&toks))
}

/// A node's source as its tokens spell it, for a message only: an edit splices (`spliced`).
pub fn source_text(c: C) -> String {
    let toks = c.tokens();
    let mut s = toks.iter().filter(|t| t.kind != Kind::Nl).map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ");
    for (a, b) in [(" ( ", "("), ("( ", "("), (" )", ")"), (" ,", ","), (" .", "."), (". ", "."), (" [", "["), ("[ ", "["), (" ]", "]")] {
        s = s.replace(a, b);
    }
    s
}

/// The expected type with every present-injection optional removed (6.8).
/// A lambda's body: its `funcBody`, or, for an expression body written without a return type (8.2, X-345), the lambda
/// itself, whose first `expr` is that body (its parameters, captures and modifiers hold none), so `body` reads both
/// forms alike.
pub fn lambda_body<'a>(node: N<'a>) -> Option<N<'a>> {
    node.child_node("funcBody").or_else(|| node.child_node("lambdaBlock")).or_else(|| node.direct_tokens().iter().any(|t| t.text == "=>").then_some(node))
}

/// The operators with a checked `Int` operation (6.4, X-345).
pub const CHECKED_OPS: &[&str] = &["+", "-", "*", "/", "%", "<<", ">>"];



/// The methods a `T?` receiver has without a null test: the prelude's `Optional` class holds them (6.8, X-479).
pub const OPTIONAL_HELPERS: &[&str] = &["map"];

/// The operators of a checked region (6.4, X-345): the integer arithmetic an outcome operator's left operand is made
/// of, through `+ - * / % << >>`, unary `-` and parentheses, and nothing else (not into a call's arguments, an index, a
/// lambda or another operator). Empty when the left operand is not arithmetic. Positions are (line, column).
pub fn region_operators(c: C) -> BTreeSet<(usize, usize)> {
    fn walk(c: C, out: &mut BTreeSet<(usize, usize)>) {
        let Some(n) = c.node() else { return };
        let kids = n.kids();
        let nm = n.name();
        if matches!(nm, "additiveExpr" | "multiplicativeExpr" | "shiftExpr") && kids.len() > 1 {
            for k in kids {
                match k.tok() {
                    Some(t) => {
                        out.insert((t.line, t.col));
                    }
                    None => walk(k, out),
                }
            }
            return;
        }
        if nm == "unaryExpr" && kids.len() == 2 && kids[0].tok().map_or(false, |t| t.text == "-") {
            let t = kids[0].tok().unwrap();
            out.insert((t.line, t.col));
            walk(kids[1], out);
            return;
        }
        if nm == "primaryExpr" && kids.len() == 3 && kids[0].tok().map_or(false, |t| t.text == "(") {
            walk(kids[1], out);
            return;
        }
        const WRAPPERS: &[&str] = &[
            "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "postfixExpr",
        ];
        if WRAPPERS.contains(&nm) && kids.len() == 1 {
            walk(kids[0], out);
        }
    }
    let mut out = BTreeSet::new();
    walk(c, &mut out);
    out
}

/// The name of an argument written as a bare local name (`wanted`), which a call reads as `wanted: wanted` where a
/// positional argument cannot stand: after a named argument, and in a class's generated constructor (5.8, X-345).
/// Whether the first token's `(` is closed by the last token's `)`, so the two enclose the whole expression.
pub fn outer_parens(ts: &[&Token]) -> bool {
    let mut depth = 0i64;
    for (i, t) in ts.iter().enumerate() {
        if t.text == "(" {
            depth += 1;
        } else if t.text == ")" {
            depth -= 1;
            if depth == 0 && i != ts.len() - 1 {
                return false;
            }
        }
    }
    depth == 0
}

/// The value of an operand that is an unsuffixed integer literal, negated or in parentheses or not: the operand an
/// arithmetic newtype's table reads as the newtype or as its base (6.9, X-1404). None for any other operand. The
/// reference checker's `int_literal`.
pub fn int_literal(c: Option<C>) -> Option<Int> {
    let all: Vec<&Token> = c?.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
    let mut ts: &[&Token] = &all;
    while ts.len() >= 3 && ts[0].text == "(" && ts[ts.len() - 1].text == ")" && outer_parens(ts) {
        ts = &ts[1..ts.len() - 1];
    }
    let negated = ts.len() == 2 && ts[0].text == "-";
    if negated {
        ts = &ts[1..];
    }
    if ts.len() != 1 || ts[0].kind != Kind::Int {
        return None;
    }
    let v = crate::literals::parse_int(&ts[0].text);
    Some(if negated { -v } else { v })
}

/// Whether an operand is a literal of a number representation's own kind, negated or in parentheses or not: a
/// `Decimal` literal (`2d`) for `Decimal`, a float literal of its type (`2.0`, `2.0f32`) for `Float` and `Float32`
/// (6.9, X-1404). The reference checker's `number_literal`.
pub fn number_literal(c: Option<C>, base: &str) -> bool {
    let Some(c) = c else { return false };
    let all: Vec<&Token> = c.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
    let mut ts: &[&Token] = &all;
    while ts.len() >= 3 && ts[0].text == "(" && ts[ts.len() - 1].text == ")" && outer_parens(ts) {
        ts = &ts[1..ts.len() - 1];
    }
    if ts.len() == 2 && ts[0].text == "-" {
        ts = &ts[1..];
    }
    if ts.len() != 1 {
        return false;
    }
    if ts[0].kind == Kind::Float {
        return (base == "Float" || base == "Float32") && ts[0].text.ends_with("f32") == (base == "Float32");
    }
    ts[0].kind == Kind::Dec && base == "Decimal"
}

pub fn pun_name<'a>(arg: N<'a>) -> Option<&'a Token> {
    let ks = arg.kids();
    if ks.len() != 1 {
        return None;
    }
    let e = ks[0].node().filter(|n| n.name() == "expr" || n.name() == "constExpr")?;
    let ts = e.tokens();
    (ts.len() == 1 && ts[0].kind == Kind::Lower).then(|| ts[0])
}

/// The value of a named argument written `x: x`, unmarked: what a pun would write (5.8, X-345).
pub fn pun_value<'a>(arg: N<'a>) -> Option<&'a Token> {
    let ts = arg.direct_tokens();
    if ts.len() < 2 || ts[0].kind != Kind::Lower || ts[1].text != ":" {
        return None;
    }
    let e = arg.child_node("expr").or_else(|| arg.child_node("constExpr"))?;
    let vt = e.tokens();
    (vt.len() == 1 && vt[0].kind == Kind::Lower && vt[0].text == ts[0].text).then(|| vt[0])
}

/// What a map literal's E-TYP-040 adds where an `OrderedMap` or a `VariantMap` is expected (6.2; X-1415 rule 5): the
/// literal always builds the standard `Map`, so the record names the form that builds the type wanted.
/// checker/typer.py's `map_literal_hint` is the same.
fn map_literal_hint(have: &Type, want: &Type, tok: &Token) -> &'static str {
    if tok.text != fortis_diag::STANDARD_ALIAS {
        return "";
    }
    match (strip(have), strip(peel_optional(want))) {
        (Type::Named(h), Type::Named(w)) if h.name == "Map" && h.package.is_empty() && w.package.is_empty() => match w.name.as_str() {
            "OrderedMap" => "; a map literal builds a `Map`: write `OrderedMap.of(…)` for an ordered map (6.2)",
            "VariantMap" => "; a map literal builds a `Map`: a variant map is written with braces, `{ Variant: value }` (6.9)",
            _ => "",
        },
        _ => "",
    }
}

fn peel_optional(t: &Type) -> &Type {
    let mut cur = strip(t);
    while let Type::Optional(inner) = cur {
        cur = strip(inner);
    }
    cur
}

impl<'a> Typer<'a> {
    /// A core literal names the standard type. `10ms` is `Duration` of `fortis.time`, the origin a signature parsed
    /// against the prelude's copy carries. An unstamped name would be a different type.
    /// The enum a comparison's left operand has (an optional one's present type), which the right operand is expected
    /// to have, so a bare variant there is read as that enum's (9.7, X-345); None for any other type.
    pub(crate) fn enum_operand(&self, t: &Type) -> Option<Type> {
        let mut s = strip(t).clone();
        if let Type::Optional(i) = &s {
            s = strip(i).clone();
        }
        if !known(&s) {
            return None;
        }
        match self.decl_of(&s) {
            Some(d) if d.kind == "enum" => Some(s),
            _ => None,
        }
    }

    /// The type an unannotated binding takes from its initialiser (5.1): a computed integer interval or a literal's
    /// exact value widens to its base type, which stays a fact; an inferred lambda result takes the same (8.2, X-345).
    pub(crate) fn widened(&self, t: &Type) -> Type {
        let c = concrete(t);
        if let Type::Refined { base, kind, .. } = &c {
            if (kind == "exact" || kind == "range") && self.is_int(&c) {
                return Type::Named(base.clone());
            }
        }
        c
    }

    pub(crate) fn stamp_literal(&self, t: Type) -> Type {
        if let Type::Named(n) = &t {
            if n.origin.is_empty() && n.package.is_empty() {
                let origin = self.dc.core_module(&n.name);
                if !origin.is_empty() {
                    return Type::Named(NamedT { deferred: None, failures: n.failures.clone(), name: n.name.clone(), args: n.args.clone(), package: String::new(), origin });
                }
            }
        }
        t
    }

    /// A callback parameter whose result is an outcome (`tryMap`, `tryEach`, `tryFold`, 6.7) given a function that returns
    /// something else: the mismatch is named, with the outcome the callback must return, rather than left to an unfixed
    /// type argument (`E-TYP-160`; D-536). The argument then types as unknown, so nothing else is said of it.
    fn outcome_callback(&mut self, p: &Param, t: Type, e: Option<N<'a>>, m: &mut BTreeMap<String, Type>, where_: &str) -> Type {
        let (want_ret, have_ret) = match (strip(&p.1), strip(&t)) {
            (Type::Fn { ret: w, .. }, Type::Fn { ret: h, .. }) => ((**w).clone(), strip(h).clone()),
            _ => return t,
        };
        let is_outcome = |x: &Type| matches!(strip(x), Type::Named(n) if (n.package.is_empty() && n.name == "Outcome"));
        if !is_outcome(&want_ret) || !known(&have_ret) || is_outcome(&have_ret) || have_ret == never() {
            return t;
        }
        let e = match e {
            Some(e) => e,
            None => return t,
        };
        let displays = diagnostic_types(&[&self.subst(&want_ret, m), &have_ret]);
        let shown = &displays[0];
        self.typ(
            "E-TYP-040",
            format!("argument `{}` of {where_} must return an outcome, {shown}; the callback returns {} (a `try` method stops at the first failure, 6.7)", p.0, displays[1]),
            ftok(e),
            &shown,
            &displays[1],
            &format!("argument `{}`", p.0),
            "LANG-06-16",
        );
        for tp in Self::tparams_of(&want_ret) {
            m.entry(tp).or_insert_with(|| unknown("callback"));
        }
        unknown("callback")
    }

    // ---- calls (5.8) --------------------------------------------------------------------
    pub fn check_call(&mut self, sig: &Sig<'a>, al: Option<N<'a>>, env: &Env, m: &mut BTreeMap<String, Type>, where_: &str, tok: &Token) -> Type {
        let saved_optional = self.optional_arguments;
        let expected = self.pending_call_expected.take();
        let mut receiver_borrows = std::mem::take(&mut self.temporary_borrows);
        self.call_depth += 1;
        let t = self.check_call_at(sig, al, env, m, where_, tok, expected.as_ref());
        self.optional_arguments = saved_optional;
        self.call_depth -= 1;
        if Self::lends_from_self(sig) {
            receiver_borrows.append(&mut self.temporary_borrows);
            self.temporary_borrows = receiver_borrows;
        }
        // the callee at its name token, for `@ignorable` statements (5.5) and a test body's implied `or fail` (14)
        self.call_sigs.insert((tok.line, tok.col), (sig.has_mod("try"), sig.ignorable.is_some()));
        t
    }

    /// Retain an argument's loans in the future environment, whatever its shape (D-1591, D-1594, D-1840): a place
    /// read unmarked is lent to the future, and the loans held by every binding the argument reads go with it, a
    /// `move`d aggregate's included. A `copy` is owned and holds none (7.5).
    fn retain_async_argument(&mut self, e: N<'a>, t: &Type) {
        if !self.holds_loan(t) { return; }
        let core = self.core_expr(e);
        let path = self.path_of_expr(Some(e));
        let marker = if core.name() == "markerExpr" { core.tokens().first().map(|t| t.text.clone()) } else { None };
        if path.is_some() {
            if !self.is_bearing(t) && marker.is_none() {
                self.reserve(path.as_deref().unwrap(), "alias", ftok(e));
            }
        } else {
            match t {
                Type::Tuple(items) if core.name() == "tupleLit" => {
                    for (value, item) in core.child_nodes("expr").into_iter().zip(items) {
                        self.retain_async_argument(value, item);
                    }
                }
                Type::Record(fields) if core.name() == "recordLit" => {
                    for (value, (_, item)) in core.child_nodes("expr").into_iter().zip(fields) {
                        self.retain_async_argument(value, item);
                    }
                }
                _ => {}
            }
        }
        let names: BTreeSet<String> = e.tokens().iter().filter(|tk| tk.kind == Kind::Lower).map(|tk| tk.text.clone()).collect();
        let line = e.tokens().first().map_or(0, |t| t.line);
        let guards = self.guard_reads(Some(e));
        // a moved value takes the parts it owns with it: only what it lends stays the owner's
        self.retain_future_loans(&names, &guards, line, marker.as_deref() != Some("move"));
    }

    /// An async method's future holds the loans its receiver carries, whatever the receiver expression is: a place,
    /// a tuple's element, a chain on a bound loan (`v.lent().show()`), a call's result (12.3, 12.5; D-1593, D-1595).
    /// A `copy` receiver is owned and holds none; a `move`d one takes the parts it owns with it.
    fn retain_receiver_loans(&mut self, rp: Option<&str>, span: Option<BTreeSet<String>>, tok: &Token) {
        let rmk = self.receiver.as_ref().map(|r| r.1.clone());
        if rmk.as_deref() == Some("copy") {
            return;
        }
        let rpath = self.receiver.as_ref().map(|r| r.0.clone()).or_else(|| rp.map(String::from));
        let names: BTreeSet<String> = match &rpath {
            Some(p) => [root_of(p)].into_iter().collect(),
            None => span.unwrap_or_default(),
        };
        let live: BTreeSet<String> = self.guards.iter().map(|g| g.0.clone()).collect();
        let guards: BTreeSet<String> = match &rpath {
            Some(p) if *p == root_of(p) && rmk.as_deref() != Some("move") => names.intersection(&live).cloned().collect(),
            _ => BTreeSet::new(),
        };
        self.retain_future_loans(&names, &guards, tok.line, rmk.as_deref() != Some("move"));
    }

    fn check_call_at(&mut self, sig: &Sig<'a>, al: Option<N<'a>>, env: &Env, m: &mut BTreeMap<String, Type>, where_: &str, tok: &Token, expected: Option<&Type>) -> Type {
        let call_loans = self.carried.len();
        for value in m.values_mut() { *value = crate::future_effects::forget_local_cleanup(value); }
        let optional = std::mem::take(&mut self.optional_arguments);
        let (call_decl, call_label) = (self.call_decl.clone(), self.call_label.clone());
        let entry_coll_path = self.coll_path.clone(); // the receiver's place, before an argument's chain resets it
        let mut args = Self::arg_nodes(al);
        if let Some(limit) = self.call_args_limit.take() {
            args.truncate(limit); // a `Logger` call's message only (X-907)
        }
        let has_lambda = args.iter().any(|a| self.is_lambda(Self::arg_expr(*a)));
        let mut fn_seeds: BTreeMap<String, Type> = BTreeMap::new();
        if let Some(expected) = expected {
            // the expected result fixes type arguments before the arguments are typed (6.10). A function binding
            // is dropped only when a lambda is pending, so the lambda can pin the closure (8.4); `seed_dynamic_fn`
            // then puts a `dynamic fn` back.
            fn_seeds = self.seed_expected_result(&sig.ret, expected, m, has_lambda);
            self.seed_dynamic_fn(&sig.ret, expected, m);
        }
        // a declared `fn` type that fixed a parameter before the call (the receiver's, or `List.of`'s expected type)
        for (k, v) in m.iter() {
            if !fn_seeds.contains_key(k) && declared_fn_in(v) {
                fn_seeds.insert(k.clone(), v.clone());
            }
        }
        // fixed before the arguments by the receiver or the expected type: the arguments are checked against them
        let fixed: BTreeSet<String> = m.keys().cloned().collect();
        let params = sig.params.clone();
        let mut bound: BTreeSet<String> = BTreeSet::new();
        let mut seen_named = false;
        let mut out_named = false;
        let mut unknown_named = false;
        let mut pairs: Vec<(Param, Option<N<'a>>)> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let ts = a.direct_tokens();
            let e = Self::arg_expr(*a);
            if ts.first().map_or(false, |t| t.text == "...") {
                continue;
            }
            // the formatter's pun (5.8, X-345): `x: x` is written `x` after a named argument, or where `x` is the
            // parameter in that position and every argument before it is positional
            if ts.len() > 1 && ts[0].kind == Kind::Lower && ts[1].text == ":" {
                let positional_same = !out_named && params.get(i).map_or(false, |p| p.0 == ts[0].text && !p.2.starts_with("..."));
                if pun_value(*a).is_some() && (out_named || positional_same) {
                    if self.final_pass {
                        let v = pun_value(*a).unwrap();
                        self.migrations.push(crate::migrate::Edit { from: (ts[0].line, ts[0].col), to: (v.line, v.col), text: String::new(), rule: "R9" });
                    }
                } else {
                    out_named = true;
                }
            } else if seen_named {
                out_named = true;
            }
            let p: Param;
            // `wanted` after a named argument is `wanted: wanted` (5.8, X-345)
            let pun = if seen_named { pun_name(*a) } else { None };
            if let Some(pt) = pun {
                self.punned.insert((pt.line, pt.col));
            }
            let ts: Vec<&Token> = match pun {
                Some(pt) => vec![pt, pt],
                None => ts,
            };
            if !ts.is_empty() && ts[0].kind == Kind::Lower && ts.len() > 1 && (ts[1].text == ":" || pun.is_some()) {
                seen_named = true;
                match params.iter().find(|p| p.0 == ts[0].text) {
                    None => {
                        let names = params.iter().map(|p| p.0.clone()).collect::<Vec<_>>().join(", ");
                        let why = if pun.is_some() { format!(" (`{0}` after a named argument stands for `{0}: {0}`)", ts[0].text) } else { String::new() };
                        self.typ("E-TYP-130", format!("{where_} has no parameter `{}`{why}", ts[0].text), ts[0], &names, &ts[0].text, &ts[0].text, "LANG-05-09");
                        self.infer(e, env, None);
                        unknown_named = true; // the misnamed argument is the record; the parameter it leaves unbound is not a second one
                        continue;
                    }
                    Some(pp) => {
                        if bound.contains(&pp.0) {
                            self.typ("E-TYP-130", format!("parameter `{}` of {where_} is bound twice", pp.0), ts[0], "each parameter once", &pp.0, &pp.0, "LANG-05-09");
                            continue;
                        }
                        p = pp.clone();
                    }
                }
            } else {
                if seen_named {
                    self.typ("E-TYP-130", format!("positional argument after a named argument in {where_}"), ftok(*a), "named arguments last", "positional", where_, "LANG-05-09");
                    self.infer(e, env, None);
                    continue;
                }
                if !params.is_empty() && params.last().unwrap().2.starts_with("...") && i + 1 >= params.len() {
                    p = params.last().unwrap().clone();
                } else if i < params.len() {
                    p = params[i].clone();
                } else {
                    let s = if params.len() != 1 { "s" } else { "" };
                    self.typ(
                        "E-TYP-130",
                        format!("{where_} takes {} argument{s}, {} given", params.len(), args.len()),
                        ftok(*a),
                        &format!("{} arguments", params.len()),
                        &args.len().to_string(),
                        where_,
                        "LANG-05-09",
                    );
                    self.infer(e, env, None);
                    continue;
                }
            }
            if !p.2.starts_with("...") {
                bound.insert(p.0.clone());
            }
            pairs.push((p, e));
        }
        self.note_coerced_args(sig, &pairs, &bound, tok);
        let mut arg_types: Vec<(Param, Type, Option<N<'a>>)> = Vec::new();
        let mut deferred: Vec<(Param, Option<N<'a>>)> = Vec::new();
        let saved_res = std::mem::take(&mut self.own.reservations);
        self.res_stack.push(saved_res.clone());
        let recv = self.receiver.take();
        // the reservations each argument made, by parameter (D-348)
        let mut spans: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        if let Some((rp, rm)) = &recv {
            self.reserve(rp, if rm != "alias" { rm } else { "alias" }, tok);
            spans.insert("self".into(), (0, self.own.reservations.len()));
        }
        let origin = if let Type::Loan { origin, .. } = &sig.ret { Some(origin.clone()) } else { None };
        let mut temps: Vec<Token> = Vec::new();
        // A pending lambda suppresses an empty-function pin only for a type parameter it can
        // constrain. `foo(move id, fn ...)` passes the lambda to a concrete `fn`; `id` still fixes `T` (8.4).
        let pending_names: BTreeSet<String> = pairs
            .iter()
            .filter(|(_, e)| self.is_lambda(*e))
            .flat_map(|(p, _)| Self::tparams_of(&p.1))
            .collect();
        let n_hand = self.handing.len();
        for (p, e) in pairs {
            if self.is_lambda(e) {
                deferred.push((p, e));
                continue;
            }
            let pmode = if origin.as_deref() == Some(p.0.as_str()) {
                "from".to_string()
            } else if p.1.is_loan() {
                "loan".to_string()
            } else {
                p.2.clone()
            };
            self.arg_mode = Some(pmode.clone());
            let want = self.expected_of(&p.1, m);
            let n0 = self.own.reservations.len();
            let saved_inferred_target = self.inferred_conversion_target;
            self.inferred_conversion_target = !Self::tparams_of(&p.1).is_empty();
            let previous_borrows = self.temporary_borrows.len();
            if optional {
                if let Some(e) = e { self.optional_scopes.push((self.own.obligations.items.iter().cloned().collect(), ftok(e).clone())); }
            }
            let t = self.infer(e, env, Some(&want));
            let mut result_origins = Vec::new();
            Self::nested_origins(&sig.ret, true, &mut result_origins);
            if origin.as_deref() != Some(p.0.as_str()) && !result_origins.iter().any(|(o, _)| o == &p.0) && !sig.has_mod("async") {
                self.temporary_borrows.truncate(previous_borrows);
            }
            self.inferred_conversion_target = saved_inferred_target;
            // String.from accepts an owned String through its read-only StringView parameter. It copies that
            // String; `as String` would be identity, so the formatter retains the copy explicitly (X-553).
            if self.final_pass && sig.name == "from" && call_decl.as_ref().map_or(false, |d| d.name == "String" && crate::decls::library_decl(&d)) {
                let mut source = strip(&t);
                while let Type::Loan { inner, .. } = source { source = strip(inner); }
                if self.decl_of(source).map_or(false, |d| d.name == "String" && crate::decls::library_decl(&d)) {
                    let kind = if self.path_of_expr(e).is_some() { "string-copy" } else if t.is_loan() { "string-borrowed" } else { "string-owned" };
                    self.legacy_conversions.insert((tok.line, tok.col), crate::migrate::LegacyConversion { target: Some(string()), kind });
                }
            }
            self.arg_mode = None;
            if let Some(e) = e {
                self.check_arg_marker(e, &p.0, &pmode, &t, ftok(e), env);
                if sig.has_mod("async") {
                    self.retain_async_argument(e, &t);
                }
                if sig.has_mod("async") && (pmode.is_empty() || pmode == "loan") && self.lends_temporary(e, &t) {
                    temps.push(ftok(e).clone());
                }
            }
            if optional && e.is_some() { self.optional_scopes.pop(); }
            spans.insert(p.0.clone(), (n0, self.own.reservations.len()));
            let shares = Self::tparams_of(&p.1).iter().any(|tp| pending_names.contains(tp) && !m.contains_key(tp));
            self.join_pin(&p.1, &t, m, &fixed);
            self.unify_pin(&p.1, &t, m, !shares);
            let t = self.outcome_callback(&p, t, e, m, where_);
            arg_types.push((p, t, e));
        }
        self.hand_over(n_hand); // the call takes its owned operands (D-881)
        // an omitted parameter's default that is evaluated afresh (not a literal string) is a temporary too (D-31)
        if sig.has_mod("async") {
            if let Some(node) = sig.node {
                for (pn, pt, pm) in &sig.params {
                    if !bound.contains(pn) && pm.is_empty() && self.is_bearing(pt) && default_is_temporary(node, pn) {
                        temps.push(tok.clone());
                    }
                }
            }
        }
        let depth = self.call_depth;
        self.carried_temps.extend(temps.into_iter().map(|tk| (tk, depth)));
        let carries = Self::result_carries(sig);
        // Another callback may supply the ambiguous type; type it before a callback that needs it.
        deferred.sort_by_key(|(p, e)| {
            let want = self.subst(&p.1, m);
            if let (Type::Fn { params, .. }, Some(lp)) = (strip(&want), e.and_then(|n| n.find("lambda")).and_then(|n| n.child_node("lambdaParams"))) {
                lp.find_all("lambdaParam").iter().enumerate().any(|(i, part)|
                    part.find("paramType").is_none() && params.get(i).map_or(false, |pt|
                        Self::tparams_of(pt).iter().any(|tp| !m.contains_key(tp) && m.contains_key(&format!("$ambiguous:{tp}")))))
            } else { false }
        });
        for (p, e) in deferred {
            // Report the call's ambiguous contextual parameter, without invented lambda-body errors.
            let want = self.subst(&p.1, m);
            let blocked = if let (Type::Fn { params, .. }, Some(lp)) = (strip(&want), e.and_then(|n| n.find("lambda")).and_then(|n| n.child_node("lambdaParams"))) {
                lp.find_all("lambdaParam").iter().enumerate().any(|(i, part)|
                    part.find("paramType").is_none() && params.get(i).map_or(false, |pt|
                        Self::tparams_of(pt).iter().any(|tp| !m.contains_key(tp) && m.contains_key(&format!("$ambiguous:{tp}")))))
            } else { false };
            if blocked {
                arg_types.push((p, Type::Unknown("ambiguous inference".into()), e));
                continue;
            }
            let mut result_origins = vec![];
            Self::nested_origins(&sig.ret, true, &mut result_origins);
            if result_origins.iter().any(|(o, _)| o == &p.0) && p.2.trim_start_matches('.') != "owned" {
                if let Some(e) = e {
                    self.own_err("E-OWN-051", format!("the result borrows from callback `{}`, a temporary that ends with the call: bind the closure first (8.3)", p.0), ftok(e), &p.0, "loan of a temporary callback", "LANG-07-06", "");
                }
            }
            let want = self.subst(&p.1, m);
            let n_carried = self.carried.len();
            let previous_infer = self.infer_capture_node;
            self.infer_capture_node = if p.2.trim_start_matches('.') != "owned" && matches!(strip(&want), Type::Fn { .. }) { e.and_then(|n| n.find("lambda")).map(|n| n.id()) } else { None };
            if optional {
                if let Some(e) = e { self.optional_scopes.push((self.own.obligations.items.iter().cloned().collect(), ftok(e).clone())); }
            }
            let t = self.infer(e, env, Some(&want));
            self.infer_capture_node = previous_infer;
            if ["owned", "payload"].contains(&p.2.trim_start_matches('.')) {
                self.hand_on(e); // an `owned` callback parameter takes the closure (R28)
            }
            if optional && e.is_some() { self.optional_scopes.pop(); }
            if !carries && p.2.trim_start_matches('.') != "owned" {
                // a lambda lent to a plain callback parameter: the callee holds a read loan of the closure for the call, so
                // the loans its captures hold end with the call, as the call's own do (8.3)
                for l in self.carried.split_off(n_carried) {
                    self.own.remove_loan(&l);
                }
            }
            self.unify(&p.1, &t, m);
            let t = self.outcome_callback(&p, t, e, m, where_);
            arg_types.push((p, t, e));
        }
        let mut keep: BTreeMap<usize, String> = BTreeMap::new();
        if !carries {
            let mut origins = Vec::new();
            Self::nested_origins(&sig.ret, true, &mut origins);
            for (o, mode) in origins {
                let (lo, hi) = spans.get(&o).copied().unwrap_or((0, 0));
                for i in lo..hi {
                    keep.insert(i, mode.clone());
                }
            }
        }
        self.activate(tok, carries, env, &keep);
        self.res_stack.pop();
        self.own.reservations = saved_res;
        self.call_decl = call_decl.clone();
        self.call_label = call_label.clone();
        let mut callee = self.callee_summary(call_decl.as_ref(), sig, &call_label);
        // A blocking launch executes this literal, so its authority permissions need not be erased.
        if call_decl.as_ref().is_some_and(|d| d.module == "fortis.prelude" && d.name == "Scope") && sig.name == "launchBlocking" {
            for (_, t, e) in &arg_types {
                if let (Type::Fn { dynamic: false, identity, .. }, Some(lam)) = (strip(t), e.and_then(|e| e.find("lambda"))) {
                    let expected = lam.direct_tokens().into_iter().find(|t| t.text == "fn").map(|t| format!("{}:{}:{}", self.module, t.line, t.col));
                    if expected.as_ref() == Some(identity) {
                        if let Some(body) = self.closure_info.get(&lam.id()).and_then(|c| c.eff.as_ref()) {
                            let mut authority = body.clone();
                            authority.imports(&self.future_operation(strip(t), "destroy"), None, &[]);
                            callee.authorities = authority.authorities;
                            callee.authority_exclusions = authority.authority_exclusions;
                        }
                    }
                }
            }
        }
        if let Some(Type::TypeParam(tp)) = m.get("$effect_receiver") {
            let mut dependent = Summary { footprint: callee.footprint.clone(), terms: callee.terms.clone(), authorities: callee.authorities.clone(), authority_exclusions: callee.authority_exclusions.clone(), ..Summary::default() };
            for effect in ["fail", "suspend", "recovers"] {
                if callee.has(effect) { dependent.add(effect, "proved", None); }
            }
            dependent.cancels = callee.cancels;
            dependent.failures = callee.failures.clone();
            dependent.term(tp, &sig.name, &BTreeMap::new());
            callee = dependent;
        }
        let arg_places: Vec<(String, String)> = arg_types
            .iter()
            .filter(|(p, _, e)| self.path_of_expr(*e).is_some() && p.2.trim_start_matches('.') == "editable")
            .map(|(p, _, e)| (p.0.clone(), self.path_of_expr(*e).unwrap()))
            .collect();
        let rp = recv.as_ref().map(|r| r.0.clone()).or_else(|| self.coll_path.clone());
        let mut future_mapping = m.clone();
        for (p, t, _) in &arg_types { future_mapping.insert(format!("$argument:{}", p.0), t.clone()); future::bind_parameters(&self.with_closure(&self.subst(&p.1, m), t), &p.0, &mut future_mapping); }
        if call_decl.as_ref().is_some_and(|d| d.kind == "interface") {
            if let Some(path) = &rp {
                if env_lookup(env, path).is_some_and(|b| ["param", "editable", "owned"].contains(&b.kind.as_str())) {
                    callee.cancels = false;
                    callee.cancel_params = BTreeSet::from([format!("$method:{path}:{}", sig.name)]);
                }
            }
        }
        let (cancels, parameters) = self.cancellation(callee.cancels, &callee.cancel_params, &future_mapping, tok);
        let guards = self.check_cancellation_guards(&callee.cancel_guards, &future_mapping, tok);
        callee.cancels = cancels;
        callee.cancel_params = parameters.clone();
        self.eff.cancel_guards.extend(guards.iter().cloned()); // static requirements survive cold construction
        callee.cancel_guards = guards;
        let mut deferred = None;
        self.call_sites.insert((tok.line, tok.col), sig.has_mod("async")); // what made a future that is dropped (D-987)
        self.pool_note_call(call_decl.as_ref(), sig, &arg_types, tok, m);
        if sig.has_mod("async") {
            let poll = self.resolve_future_summary(&callee, &future_mapping, tok, rp.clone(), &arg_places, env);
            let saved = std::mem::take(&mut self.eff);
            for (p, t, _) in &arg_types { if p.2.trim_start_matches('.') == "owned" { self.charge_drop(t, tok); } }
            if sig.receiver.as_deref() == Some("owned self") {
                if let Some(d) = &call_decl {
                    let ty = named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect());
                    self.charge_drop(&self.subst(&ty, m), tok);
                }
            }
            deferred = Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: self.carried[call_loans..].is_empty() && arg_types.iter().all(|(_, t, _)| self.pool_value(strip(t))) && call_decl.as_ref().filter(|_| sig.receiver.is_some()).is_none_or(|d| self.pool_value(&self.subst(&named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect()), m))), poll, destroy: std::mem::replace(&mut self.eff, saved) }));
            // the future owns what its call took `owned`: a linear one makes it a future that may not be dropped
            // unpolled (12.3; D-978)
            // a cold future handed on is itself droppable unpolled, so it does not stop this one being cold
            let owns_linear = arg_types.iter().any(|(p, t, e)| p.2.trim_start_matches('.') == "owned" && self.is_linear(t) && !e.is_some_and(|e| self.cold_future(e, strip(t))))
                || (sig.receiver.as_deref() == Some("owned self") && call_decl.as_ref().is_some_and(|d| {
                    let ty = named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect());
                    self.is_linear(&self.subst(&ty, m))
                }));
            if owns_linear {
                self.linear_futures.insert((tok.line, tok.col));
            }
        } else {
            let prior_cancels = std::mem::replace(&mut self.eff.cancels, false);
            self.import_call(&callee, tok, rp.clone(), &arg_places, env, false);
            self.instantiate_terms(&callee, &future_mapping, tok, true);
            let reached = self.eff.cancels;
            self.eff.cancels |= prior_cancels;
            if reached || !parameters.is_empty() { self.cancel_point(tok, &sig.name, env, reached, &parameters); }
        }
        let scope = call_decl.as_ref().is_some_and(|d| d.module == "fortis.prelude" && d.name == "Scope");
        let mut launched = if scope && sig.name == "launchBlocking" {
            Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: future::flat(&callee), destroy: Summary::default() }))
        } else { None };
        if scope && sig.name == "launchBlocking" {
            self.check_blocking_work(&arg_types);
        }
        if scope && matches!(sig.name.as_str(), "launch" | "launchParallel") {
            for (p, t, _) in &arg_types {
                if p.0 == "work" && future::is_future(strip(t)) {
                    self.import_future(strip(t), tok, sig.name == "launchParallel");
                    let mut poll = self.future_operation(strip(t), "poll");
                    if sig.name == "launchParallel" { poll.remove("block"); }
                    let pool_safe = t.deferred().is_some_and(|d| d.pool_safe && d.pool_params.is_empty());
                    if sig.name == "launchParallel" && !pool_safe {
                        self.asy_err("the future's environment is not proved Shareable without loans: loans never cross a pool launch (12.5)".into(), tok, &sig.name);
                    }
                    launched = Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe, poll, destroy: self.future_operation(strip(t), "destroy") }));
                }
            }
        }
        // the library's `Shared` and `Mutex`, by identity: a program's own class of either name is checked as any other (D-3024)
        if (self.call_label == "method Shared.create" || self.call_label == "method Mutex.create") && call_decl.as_ref().is_some_and(|d| crate::decls::library_decl(d)) {
            let what = self.call_label.split('.').next().unwrap().split_whitespace().last().unwrap().to_string();
            let at: Vec<(Type, N<'a>)> = arg_types.iter().filter_map(|(_, t, e)| e.map(|e| (t.clone(), e))).collect();
            self.check_shared_shape(&at, &what);
        }
        if self.call_label == "method Array.filled" && call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            // D-1007 (X-894): `filled` makes N copies of a value it only reads, so the element type is Copyable (6.11),
            // which no linear type and no `dynamic I` is; a linear one is E-OBL-001 already
            if let Some(elem) = m.get("T").filter(|t| known(t)).cloned() {
                if !self.is_linear(&elem) && !self.dc.is_copyable(strip(&elem)) {
                    let shown = diagnostic_types(&[&elem]).remove(0);
                    self.typ("E-TYP-090", format!("Array.filled copies its value into every element, so the element type must be Copyable; {shown} is not (6.11)"), tok, "Copyable", &shown, "Array.filled", "LANG-06-10");
                }
            }
        }
        if self.call_label == "method List.at" && call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            if let Some(elem) = m.get("T").filter(|t| known(t)).cloned() {
                self.check_list_at_copy(&elem, tok);
            }
        }
        if self.call_label == "function reveal" && call_decl.as_ref().map_or(false, |d| d.module == "fortis.host") {
            // D-2984: `reveal` hands back a copy of a secret it only reads, as `List.at` does (6.11)
            if let Some(elem) = m.get("T").filter(|t| known(t)).cloned() {
                if self.is_linear(&elem) || !self.dc.is_copyable(strip(&elem)) {
                    let shown = diagnostic_types(&[&elem]).remove(0);
                    self.typ("E-TYP-090", format!("reveal hands back a copy of the secret's value, so its type must be Copyable; {shown} is not (6.11): keep a Copyable value in the secret, or add `where T implements Copyable`"), tok, "Copyable", &shown, "reveal", "LANG-06-10");
                }
            }
        }
        self.check_web_session_call(call_decl.as_ref(), where_, tok, m, &arg_types);
        if call_decl.as_ref().is_some_and(|d| crate::decls::library_decl(d) && d.module == "fortis.prelude" && (d.name == "List" || d.name == "Map")) {
            // 8.4 lets a `List` or `Map` of a declared `fn` element type hold different lambdas, `List.of(f, g)` and
            // `[f, g]` among them; another generic call's parameter still takes one closure (D-2572)
            self.declared_fn_join(&fn_seeds, &arg_types, m);
        }
        self.check_test_kit_call(call_decl.as_ref(), &sig.name, tok);
        for (p, t, e) in &arg_types {
            let want = self.subst(&p.1, m);
            let e = match e {
                Some(e) => *e,
                None => continue,
            };
            let moved = Self::moved_place_expr(e);
            if self.judged_now(&p.1, m, &want) {
                // a declared function against a lambda-pinned parameter is the same clash as two lambdas (8.4).
                // `expect` would accept it: an empty identity is not a `closure_conflict`. One record, not both.
                if declared_vs_lambda(t, &want) {
                    let names = diagnostic_types(&[t, &want]);
                    let (shown, ws) = (&names[0], &names[1]);
                    let what = format!("argument `{}`", p.0);
                    self.typ("E-TYP-040", format!("{what} has type {shown}, expected {ws}: {CLOSURE_WHY}"), ftok(e), &ws, &shown, &what, "LANG-08-04");
                } else {
                    // a loan (X-883); a value moved into a read or `editable` parameter is not lent but given up, so it is a
                    // temporary of the statement and every conversion check applies to it (7.6, DQ4; X-894)
                    self.lending = p.2 != "payload" && !p.2.trim_start_matches('.').starts_with("owned") && !moved;
                    self.lending_place = self.lending && self.path_of_expr(Some(e)).is_some();
                    let tf = self.fine_type(Some(e), t);
                    self.expect_value(&tf, &want, e, &format!("argument `{}`", p.0), false);
                    self.lending = false;
                    self.lending_place = false;
                }
            } else {
                self.charge_boxing(t, &want, ftok(e)); // D-1102
                let lent = p.2 != "payload" && !p.2.trim_start_matches('.').starts_with("owned") && !moved;
                self.free_dynamic_checks(t, &want, ftok(e), &format!("argument `{}`", p.0), lent); // D-1135
            }
            let judged = if dynamic_positions(t, &want).is_empty() { t.clone() } else { converted(t, &want) };
            let reads = p.2 != "payload" && !p.2.trim_start_matches('.').starts_with("owned");
            // the conversion has judged a moved value that becomes `dynamic`: a linear value never does (E-OBL-003)
            let temporary = ((self.path_of_expr(Some(e)).is_none() && e.find("markerExpr").is_none()) || moved) && !(moved && !dynamic_positions(t, &want).is_empty());
            if self.is_linear(t) && temporary && reads && assignable(&judged, &want).0 != Some(false) {
                let ft = ftok(e);
                self.obl_err(
                    "E-OBL-001",
                    format!("the linear value passed to `{}` is only loaned for the call and dropped afterwards; the parameter must be `owned`", p.0),
                    ft,
                    &format!("{}:{}", ft.line, ft.col),
                    &format!("argument {}", p.0),
                    "LANG-10-01",
                );
                self.temps_reported.insert((ft.line, ft.col)); // the temporary's loss, reported once (X-862)
            }
        }
        // the callee's `where` bounds, and a generic owner's, hold for the type arguments the call fixes (6.10):
        // `MutexGuard[T].get` needs a Copyable T (D-171)
        let mut bounds = std::mem::take(&mut self.pending_owner_where);
        bounds.extend(sig.where_.iter().cloned());
        for (tp, iface) in bounds {
            let a = match m.get(&tp) {
                Some(a) => strip(a).clone(),
                None => continue,
            };
            let want = match self.subst(&Type::Named(iface.clone()), m) {
                Type::Named(w) => w,
                _ => iface.clone(),
            };
            if self.bound_holds(&a, &want) == Some(false) {
                let displays = diagnostic_types(&[&Type::Named(want.clone()), &a]);
                self.typ("E-TYP-090", format!("{where_} needs `{tp}` to implement {}; {} does not (6.10)", displays[0], displays[1]), tok, &displays[0], &displays[1], where_, "LANG-06-10");
            }
        }
        // `Array.set` replaces in place and cannot fail, so its index needs the proof `a[i] = v` needs (6.7; D-1891)
        if where_ == "Array.set" && call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            if let Some(n) = m.get("N").cloned() {
                if let Some((_, it, e)) = arg_types.iter().find(|(p, _, _)| p.0 == "index").cloned() {
                    let array = crate::types::NamedT { args: vec![m.get("T").cloned().unwrap_or_else(|| unknown("")), n], ..crate::types::nt("Array") };
                    let saved = std::mem::replace(&mut self.coll_path, recv.as_ref().map(|r| r.0.clone()).or(entry_coll_path.clone()));
                    let at = e.map(|e| ftok(e).clone()).unwrap_or_else(|| tok.clone());
                    self.array_set_proof(&array, &it, e, &at);
                    self.coll_path = saved;
                }
            }
        }
        // Prelude signatures with a dropping/short-circuit path cannot discharge a linear payload (10.7). Every
        // collection operation that replaces or removes an element is here (X-1177, X-1181; D-1660): `set` drops the
        // value it replaces and the key it does not keep, `remove` drops the stored key (or member), `add` drops a
        // member already present, and a failed `push` or `set` drops what it was given.
        let limited: &[&str] = if call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            dropping_type_params(where_)
        } else { &[] };
        for &tp in limited {
            if let Some(a) = m.get(tp) {
                if self.is_linear(a) {
                    self.obl_err("E-OBL-003", dropping_message(where_, tp, &a.show()), tok, &format!("{}:{}", tok.line, tok.col), tp, "LANG-10-02");
                }
            }
        }
        if crate::known_keys::builder(where_).is_some() && call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            self.known_key_rule(where_, m, &arg_types, tok);
        }
        if matches!(where_, "Map.add" | "OrderedMap.add") && call_decl.as_ref().map_or(false, |d| d.module == "fortis.prelude") {
            self.add_value_rule(where_, m, tok);
        }
        // a callee holding one of its own type parameters by value (an `owned` argument that is the parameter or a
        // structure whose linearity depends on it) cannot be instantiated at a linear type unless it declares that
        // parameter `T: linear` (6.12, 10.7; X-519); a generic owner's type parameters are judged as the callee's own,
        // against the owner's `T: linear` (D-2010). A by-value result or callback result also holds the parameter, even
        // inside Outcome (D-596), and so does an `editable` parameter that holds it by value, whose body may drop one (D-1890).
        self.linear_holders(sig, m, where_, tok, call_decl.as_deref());
        for p in &params {
            if !bound.contains(&p.0) && !p.2.starts_with("...") && !Self::has_default(sig, &p.0) && !unknown_named {
                self.typ("E-TYP-050", format!("{where_} needs argument `{}`", p.0), tok, &p.0, "absent", where_, "LANG-05-09");
            }
        }
        for tp in &sig.type_params {
            if !m.contains_key(tp) && m.contains_key(&format!("$ambiguous:{tp}")) {
                self.typ("E-TYP-160", format!("type argument `{tp}` of {where_} is ambiguous between dynamic interface instantiations: annotate an argument or the receiving binding (6.10)"), tok, "one interface instantiation", "ambiguous interface instantiations", &tok.text, "LANG-06-11");
                m.insert(tp.clone(), Type::Unknown("ambiguous inference".into()));
            }
        }
        let unknown_args = arg_types.iter().any(|(_, t, _)| !known(&strip(t)));
        if !unknown_args && !has_free(&self.subst(&sig.ret, m)) {
            // a type parameter the result does not name is fixed by the arguments alone: `null` fixes nothing, so
            // `label(null, …)` leaves `T` unfixed (6.10, X-513); one the result names is reported where the result is used
            if let Some(tp) = sig.type_params.iter().find(|tp| !m.contains_key(*tp)) {
                self.typ("E-TYP-160", format!("type argument `{tp}` of {where_} is fixed by none of the arguments (`null` fixes nothing): pass a value of a typed optional (6.10)"), tok, "an argument that fixes it", "an unfixed type argument", &tok.text, "LANG-06-11");
            }
        }
        for (p, t, e) in &arg_types {
            let Some(e) = *e else { continue };
            let want = self.subst(&p.1, m);
            let core = call_decl.as_ref().map_or(false, |d| crate::decls::library_decl(&d));
            if call_decl.as_ref().map_or(false, |d| matches!(d.kind.as_str(), "enum" | "type") && !self.dc.view_newtype(&named_of_decl(d, vec![]))) && !core {
                self.check_stored_type(&self.with_closure(&want, t), ftok(e), true);
            }
            if p.2.trim_start_matches('.') == "owned" && !core {
                let mut callables = Vec::new();
                Self::closure_values(t, &want, &mut callables);
                for (ho, capture_origins, wo) in callables {
                    let mut roots: Vec<String> = capture_origins.iter().map(|(o, _)| o.clone()).collect();
                    if !ho.is_empty() && roots.is_empty() {
                        let path = self.path_of_expr(Some(e));
                        roots = self.own.loans.iter().filter_map(|l| {
                            let l = l.borrow();
                            if path.as_ref().map_or(false, |p| l.holder.as_ref() == Some(&root_of(p))) { Some(l.owner.clone()) } else { None }
                        }).collect();
                        if roots.is_empty() { roots.push(ho.to_string()); }
                    }
                    if roots.iter().any(|r| r != "static") {
                        if wo.is_empty() {
                            self.own_err("E-OWN-053", format!("owned callback `{}` holds captured loans but its parameter type names no region (8.3)", p.0), ftok(e), &p.0, "loan-carrying callback without an origin", "LANG-07-06", "");
                        } else {
                            let source = arg_types.iter().find(|(ap, _, _)| ap.0 == wo).and_then(|(_, _, ae)| self.path_of_expr(*ae))
                                .or_else(|| if wo == "self" { recv.as_ref().map(|r| r.0.clone()) } else { None });
                            let allowed = source.as_ref().map(|p| root_of(&self.own.owner_path(p))).unwrap_or_else(|| wo.to_string());
                            if roots.iter().any(|r| r != "static" && root_of(r) != allowed) {
                                self.own_err("E-OWN-050", format!("owned callback `{}` borrows outside its declared region `{wo}` (8.3)", p.0), ftok(e), &p.0, "callback capture from a different origin", "LANG-07-06", "");
                            }
                        }
                    }
                }
            }
        }
        let mut storage = m.clone();
        for (p, t, _) in &arg_types {
            if matches!(p.2.trim_start_matches('.'), "owned" | "payload") {
                self.storage_bind(&p.1, t, &mut storage);
            } else if let (Type::Fn { ret: pr, .. }, Type::Fn { ret: ar, .. }) = (&p.1, strip(t)) {
                self.storage_bind(pr, ar, &mut storage);
            }
        }
        let storage_result = self.subst(&sig.ret, &storage);
        self.check_stored_type(&storage_result, tok, false);
        if let Some(d) = call_decl.as_ref().filter(|d| d.kind == "class" || d.kind == "enum") {
            self.check_stored_type(&named_of_decl(d, d.type_params.iter().map(|p| storage.get(p).cloned().unwrap_or_else(|| Type::TypeParam(p.clone()))).collect()), tok, false);
        }
        self.check_storage_call(sig, &storage, call_decl.as_ref(), where_, tok);
        let built = self.widened_args(&sig.ret, m, &fixed);
        let mut result_sig = sig.clone();
        result_sig.failures = Some(callee.failures.clone());
        let mut result = self.result_of_call(&result_sig, built.as_ref().unwrap_or(m), unknown_args);
        if let Some(d) = call_decl.as_ref().filter(|d| d.module == "fortis.prelude") {
            if d.kind == "func" && d.name == "annotate" {
                let fs = arg_types.iter().find(|(p,_,_)| p.0 == sig.params[0].0).map_or_else(FailureSet::open, |(_,t,_)| failure_set(t));
                result = with_failures(result, fs);
            } else if d.name == "Outcome" && matches!(sig.name.as_str(), "success" | "failure") {
                let fs = if sig.name == "success" { FailureSet::default() } else { arg_types.iter().find(|(p,_,_)| p.0 == sig.params[0].0).map_or_else(FailureSet::open, |(_,t,_)| failure_set(t)) };
                result = with_failures(result, fs);

            } else if d.kind == "class" && crate::types::has_families(&d.name) && matches!(sig.name.as_str(), "abs" | "min" | "max" | "clamp") {
                let owner = d.name.clone();
                result = self.integer_function(&owner, sig, &arg_types, result, tok);
            } else if let Some(fs) = crate::effects::result_failures(&format!("{}.{}", d.name, sig.name)).filter(|_| d.kind == "class") {
                // the failure it returns has the kind the data names, `FailureAggregate` (10.6; X-1401)
                result = with_failures(result, fs);
            }
        }
        let known_body = call_decl.as_ref().map_or(false, |d| d.module == self.module || self.dc.library().modules.contains_key(&d.module));
        if callee.returned.is_none() && sig.body.is_some() && !sig.has_mod("trusted") && known_body {
            result = future::map_values(result, "", &mut |mut n, _| {
                if n.deferred().is_none() { n.set_deferred(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() }))); }
                n
            });
        }
        if let Some(returned) = &callee.returned {
            let returned = self.subst(returned, m);
            let mut returned = self.resolve_future_type(returned, &future_mapping, tok, rp.clone(), &arg_places, env);
            if sig.has_mod("try") { returned = named_args("Outcome", vec![returned]); }
            if sig.has_mod("async") { returned = named_args("Future", vec![returned]); }
            result = self.with_closure(&result, &returned);
        }
        if let Type::Named(n) = &mut result {
            if n.package.is_empty() && matches!(n.name.as_str(), "Future" | "Task") {
                if deferred.is_some() { n.deferred = deferred; }
                if launched.is_some() { n.deferred = launched; }
            }
        }
        self.check_stored_type(&result, tok, false);
        if self.final_pass && self.architecture_enabled && !m.is_empty() {
            if let Some(decl) = &call_decl { self.architecture_calls.push(crate::architecture::call_fact(self,decl,sig,m,tok)); }
        }
        result
    }

    /// The type arguments the result is built with (6.10, X-513): one that only the arguments fixed and that the result
    /// names inside a type argument (`List.of`'s `List[T]`) takes an integer argument's base type, as an unannotated
    /// binding does (5.1), the interval staying a fact of the argument, so `List.of(i)` with `i: Int` known to be 4 is a
    /// `List[Int]` and not a `List[Int<4..4>]` that type arguments' invariance (6.3) would set apart from `List[Int]`. A
    /// result that is the parameter itself (`same(x)`) keeps the argument's interval, the value passing through. None
    /// when nothing widens.
    fn widened_args(&self, ret: &Type, m: &BTreeMap<String, Type>, fixed: &BTreeSet<String>) -> Option<BTreeMap<String, Type>> {
        let inner: Vec<String> = Self::nested_tparams(ret).into_iter().filter(|tp| !fixed.contains(tp)).collect();
        let narrowed = |t: &Type| matches!(strip(t), Type::Refined { .. }) && self.is_int(strip(t));
        if !inner.iter().any(|tp| m.get(tp).map_or(false, |t| narrowed(t))) {
            return None;
        }
        let mut out = m.clone();
        for tp in &inner {
            if let Some(t) = out.get(tp).cloned() {
                if narrowed(&t) {
                    out.insert(tp.clone(), self.widened(strip(&t)));
                }
            }
        }
        Some(out)
    }

    /// The type parameters a type names inside a type argument (`T` in `List[T]` and `Box[T]?`, not in `T?`).
    fn nested_tparams(t: &Type) -> BTreeSet<String> {
        match t {
            Type::Named(n) => n.args.iter().flat_map(|a| Self::tparams_of(a)).collect(),
            Type::Optional(i) => Self::nested_tparams(i),
            Type::Loan { inner, .. } => Self::nested_tparams(inner),
            Type::Tuple(xs) => xs.iter().flat_map(|x| Self::nested_tparams(x)).collect(),
            _ => BTreeSet::new(),
        }
    }

    /// A constant expression's arithmetic (grammar constExpr: terms and operators in one flat list): `*`, `/` and `%`
    /// bind tighter than `+` and `-`, so each product is typed first, then the sum; every term is typed (D-149).
    pub fn const_arith(&mut self, kids: &[C<'a>], env: &Env) -> Type {
        let mut groups: Vec<Vec<C<'a>>> = vec![vec![kids[0]]];
        let mut ops: Vec<Token> = vec![];
        let mut i = 1;
        while i + 1 < kids.len() {
            let op = ctok(kids[i]).clone();
            if op.text == "+" || op.text == "-" {
                ops.push(op);
                groups.push(vec![kids[i + 1]]);
            } else {
                let g = groups.last_mut().unwrap();
                g.push(kids[i]);
                g.push(kids[i + 1]);
            }
            i += 2;
        }
        let mut total: Option<Type> = None;
        for (gi, g) in groups.iter().enumerate() {
            let mut t = self.infer_c(g[0], env, None);
            let mut j = 1;
            while j + 1 < g.len() {
                let r = self.infer_c(g[j + 1], env, None);
                let op = ctok(g[j]).clone();
                t = self.arith(&op, &t, &r);
                j += 2;
            }
            total = Some(match total {
                None => t,
                Some(acc) => {
                    let op = ops[gi - 1].clone();
                    self.arith(&op, &acc, &t)
                }
            });
        }
        total.unwrap()
    }

    /// The type of a constant at a use: a known declared type, else the initialiser's type stored for this check,
    /// else (in the declaring module) the initialiser inferred now (D-54.4).
    fn const_use_type(&mut self, module: &str, name: &str, alias: Option<&Type>) -> Type {
        if let Some(a) = alias {
            if known(a) {
                return a.clone();
            }
        }
        if let Some(t) = self.inferred_const(module, name) {
            return t;
        }
        if module == self.module {
            if let Some(t) = self.const_value_type(name) {
                return t;
            }
        }
        alias.cloned().unwrap_or_else(|| unknown("const"))
    }

    /// Inside a constant expression a constant stands for its value (4.2: constants are built at load, before any code
    /// runs), so arithmetic over it is proved on the value: the type its initialiser gives, when that fits the declared
    /// type. Its initialiser's own records are reported where it is declared (D-149).
    pub fn const_value_type(&mut self, nm: &str) -> Option<Type> {
        let d = self.dc.table.get(nm).cloned()?;
        if d.kind != "const" || d.module != self.module || self.const_stack.contains(nm) {
            return None;
        }
        let node = d.node?;
        let ce = node.child_node("constExpr")?;
        self.const_stack.insert(nm.to_string());
        let before = self.nrecords();
        let t = self.infer(Some(ce), &env_new(None), None);
        self.dc.records.truncate(before);
        self.const_stack.remove(nm);
        if !known(strip(&t)) {
            return None;
        }
        if node.child_node("type").is_some() {
            let want = d.alias.clone()?;
            if crate::literals::assignable(&t, &want).0 != Some(true) {
                return None;
            }
        } else {
            // an unannotated constant's type is its initialiser's (4.2; D-54.4)
            self.note_inferred_const(&d.module, nm, &t);
        }
        Some(t)
    }

    /// `Type.name` in a constant expression of the module that declares `Type`: the associated constant stands for its
    /// value, as a module constant does (4.2, 9.3; X-1317). None leaves the term to `type_primary`.
    pub fn assoc_const_term(&mut self, node: N<'a>) -> Option<Type> {
        let m = node.child_node("memberName")?;
        let tr = node.child_node("typeRef")?;
        if node.direct_tokens().iter().any(|t| t.text == "(") {
            return None;
        }
        let rts = tr.direct_tokens();
        let mut d = if tr.find("typeArgs").is_none() && tr.find("refinement").is_none() {
            // an owner's unwritten type arguments are left to the read, as in a body (6.10, X-1319; X-1335)
            let key = if rts[0].kind == Kind::Lower && rts.len() > 2 { format!("{}.{}", rts[0].text, rts[2].text) } else { rts[0].text.clone() };
            self.dc.table.get(&key).cloned()
        } else {
            let t = self.dc.type_of_ref(tr);
            self.decl_of(&t)
        };
        if rts[0].kind == Kind::Lower && rts.len() > 2 {
            // `alias.Type`, as type_primary reads it
            if let Some(dq) = self.dc.table.get(&format!("{}.{}", rts[0].text, rts[2].text)) {
                d = Some(dq.clone());
            }
        }
        let d = d?;
        let mt = m.tokens()[0].text.clone();
        if (d.kind != "class" && d.kind != "enum") || !d.constants.contains(&mt) || d.module != self.module {
            return None;
        }
        self.assoc_const_value_type(&d, &mt)
    }

    /// The `constDecl` of the associated constant `m` of the class or enum `d` (an enum's member is the class member
    /// `enumMember` wraps, D-1874), or None.
    pub fn assoc_const_node(d: &Decl<'a>, m: &str) -> Option<N<'a>> {
        let node = d.node?;
        for c in node.kids().into_iter().filter_map(|c| c.node()) {
            if c.name() != "classMember" && c.name() != "enumMember" {
                continue;
            }
            let member = if c.name() == "enumMember" { c.child_node("classMember") } else { Some(c) };
            let Some(cd) = member.and_then(|n| n.child_node("constDecl")) else { continue };
            if cd.direct_tokens().iter().find(|t| t.kind == Kind::Lower).is_some_and(|t| t.text == m) {
                return Some(cd);
            }
        }
        None
    }

    /// The type of `Type.m` at a use: its declared type, else its initialiser's, kept for every module of the check,
    /// exactly as a module constant's (4.2, 9.3; D-54.4, X-1317). Before, an unannotated one was Unknown and accepted
    /// anywhere (D-2070).
    pub fn assoc_const_type(&mut self, d: &Decl<'a>, m: &str) -> Type {
        let t = d.constants.get(m).cloned().unwrap_or_else(|| unknown("untyped const"));
        if known(strip(&t)) {
            return t;
        }
        if let Some(stored) = self.inferred_const(&d.module, &format!("{}.{m}", d.name)) {
            return stored;
        }
        if d.module == self.module {
            if let Some(value) = self.assoc_const_value_type(d, m) {
                return value;
            }
        }
        t
    }

    /// An associated constant's value type, as `const_value_type` gives a module constant's (4.2, 9.3; X-1317): the type
    /// its initialiser gives when that fits the declared type; an unannotated one's type is its initialiser's, noted for
    /// the check. Its initialiser's own records are reported where it is declared.
    pub fn assoc_const_value_type(&mut self, d: &Decl<'a>, m: &str) -> Option<Type> {
        let key = format!("{}.{m}", d.name);
        if d.module != self.module || self.const_stack.contains(&key) {
            return None;
        }
        let cd = Self::assoc_const_node(d, m)?;
        let ce = cd.child_node("constExpr")?;
        self.const_stack.insert(key.clone());
        let before = self.nrecords();
        let t = self.infer(Some(ce), &env_new(None), None);
        self.dc.records.truncate(before);
        self.const_stack.remove(&key);
        if !known(strip(&t)) {
            return None;
        }
        if cd.child_node("type").is_some() {
            let want = d.constants.get(m).cloned()?;
            return if crate::literals::assignable(&t, &want).0 == Some(true) { Some(t) } else { None };
        }
        self.note_inferred_const(&d.module, &key, &t);
        Some(t)
    }

    fn const_key_shown(key: &ConstKey) -> String {
        match key.0.as_str() {
            "const" => key.2.clone(),
            "default" => format!("{}.default()", key.2),
            _ => format!("{}.{}", key.2, key.3),
        }
    }

    /// The constants a constant's initialiser reaches back to it through, from it to itself, or None (4.2, 9.3; X-1317).
    /// A constant is built once at load from the constants its initialiser names (`name`, `module.name`, `Type.name`)
    /// and the field defaults a constructor or a derived `default()` it calls evaluates, so one that reaches itself has
    /// no value: the interpreter and the VM recursed until the stack ran out and native code hung (D-2072). The walk
    /// follows each name in the module that declares the initialiser (the Python checker's `const_cycle`).
    pub fn const_cycle(&self, start: &ConstKey) -> Option<Vec<String>> {
        let mut seen: BTreeSet<ConstKey> = BTreeSet::new();
        let mut stack: Vec<(ConstKey, Vec<String>)> = vec![(start.clone(), vec![Self::const_key_shown(start)])];
        while let Some((key, path)) = stack.pop() {
            for nxt in self.const_refs(&key) {
                if &nxt == start {
                    let mut p = path.clone();
                    p.push(Self::const_key_shown(start));
                    return Some(p);
                }
                if seen.insert(nxt.clone()) {
                    let mut p = path.clone();
                    p.push(Self::const_key_shown(&nxt));
                    stack.push((nxt, p));
                }
            }
        }
        None
    }

    /// The constants the initialiser of `key` names, and the field defaults a constructor or a derived `default()` it
    /// calls evaluates: ("const", module, name, ""), ("assoc", module, Type, name) or ("field", module, Type, field).
    /// Each is resolved in the table of the module that declares the initialiser: this module's, or one the check loaded.
    pub fn const_refs(&self, key: &ConstKey) -> Vec<ConstKey> {
        let owned: Rc<crate::decls::Table<'a>>;
        let table: &crate::decls::Table<'a> = if key.1 == self.module {
            &self.dc.table
        } else {
            let found = self.dc.sess.loaded.borrow().iter().find(|((_, path), _)| *path == key.1).map(|(_, t)| t.clone());
            match found {
                Some(t) => {
                    owned = t;
                    &owned
                }
                None => return vec![],
            }
        };
        let Some(d) = table.get(&key.2).cloned() else { return vec![] };
        if d.module != key.1 {
            return vec![];
        }
        if key.0 == "default" {
            return Self::derived_default_refs(table, &d);
        }
        let ce = match key.0.as_str() {
            "const" if d.kind == "const" => d.node.and_then(|n| n.child_node("constExpr")),
            "assoc" if d.kind == "class" || d.kind == "enum" => Self::assoc_const_node(&d, &key.3).and_then(|cd| cd.child_node("constExpr")),
            "field" if d.kind == "class" => Self::field_default_node(&d, &key.3),
            _ => None,
        };
        let mut out = vec![];
        let Some(ce) = ce else { return out };
        for term in ce.find_all("constTerm") {
            let kids = term.kids();
            match kids.first() {
                Some(C::T(first)) if first.kind == Kind::Lower => {
                    let ms: Vec<String> = kids.iter().filter_map(|k| k.node()).filter(|k| k.name() == "memberName").map(|k| k.tokens()[0].text.clone()).collect();
                    let mut c = ms.first().and_then(|m0| table.get(&format!("{}.{m0}", first.text)).cloned());
                    if c.as_ref().map_or(true, |c| c.kind != "const") {
                        c = table.get(&first.text).cloned();
                    }
                    if let Some(c) = c {
                        if c.kind == "const" && c.node.is_some() {
                            out.push(("const".to_string(), c.module.clone(), c.name.clone(), String::new()));
                        }
                    }
                }
                Some(C::N(tr)) if tr.name() == "typeRef" => {
                    let ts: Vec<String> = tr.tokens().iter().filter(|t| matches!(t.kind, Kind::Lower | Kind::Upper)).map(|t| t.text.clone()).collect();
                    let Some(upper) = ts.iter().find(|t| t.chars().next().is_some_and(|c| c.is_uppercase())).cloned() else { continue };
                    let owner = if ts[0] != upper { table.get(&format!("{}.{upper}", ts[0])).cloned() } else { table.get(&upper).cloned() };
                    let Some(o) = owner else { continue };
                    let member = term.child_node("memberName").map(|mn| mn.tokens()[0].text.clone());
                    if !term.direct_tokens().iter().any(|t| t.text == "(") {
                        // read from the declaration's own text: a module of an import cycle may be seen as its heads (D-38)
                        if let Some(m) = member {
                            if (o.kind == "class" || o.kind == "enum") && Self::assoc_const_node(&o, &m).is_some() {
                                out.push(("assoc".to_string(), o.module.clone(), o.name.clone(), m));
                            }
                        }
                        continue;
                    }
                    // a constructor evaluates the defaults of the fields it is not given, a derived `default()` all of them
                    if o.kind != "class" {
                        continue;
                    }
                    let named: BTreeSet<String> = match member.as_deref() {
                        Some("default") => {
                            out.push(("default".to_string(), o.module.clone(), o.name.clone(), String::new()));
                            continue;
                        }
                        Some(_) => continue,
                        None if kids[1..].iter().any(|k| matches!(k, C::T(t) if t.kind == Kind::Upper)) => continue,
                        None => Self::constructor_fields(term),
                    };
                    for f in Self::field_defaults(&o) {
                        if !named.contains(&f) {
                            out.push(("field".to_string(), o.module.clone(), o.name.clone(), f));
                        }
                    }
                }
                _ => {}
            }
        }
        out.extend(Self::hole_const_refs(table, ce));
        out
    }

    /// What a derived `Type.default()` evaluates: each field's written default, and for a field written without one its
    /// type's own derived `default()` (6.10), recursively and in the module that declares the type, so
    /// `const root: A = A.default()` with `A { b: B }` and `B { back: A? = root }` reaches itself (X-1335; the Python
    /// checker's `derived_default_refs`).
    fn derived_default_refs(table: &crate::decls::Table<'a>, d: &Decl<'a>) -> Vec<ConstKey> {
        let mut out = vec![];
        if d.kind != "class" {
            return out;
        }
        let written = Self::field_defaults(d);
        for (f, (ft, _, _)) in d.fields.iter() {
            if written.contains(f) {
                out.push(("field".to_string(), d.module.clone(), d.name.clone(), f.clone()));
                continue;
            }
            if let Type::Named(n) = strip(ft) {
                if let Some(fd) = table.get(&n.name) {
                    if fd.kind == "class" && fd.derives.iter().any(|(n, _)| n == "Default") {
                        out.push(("default".to_string(), fd.module.clone(), fd.name.clone(), String::new()));
                    }
                }
            }
        }
        out
    }

    /// The constants named in the `${…}` holes of a constant expression's strings (`const a: String = "${b}"`): a hole
    /// is evaluated where its string is built (3.6), so a constant reaches what its holes read (X-1335; the Python
    /// checker's `hole_const_refs`).
    fn hole_const_refs(table: &crate::decls::Table<'a>, ce: N<'a>) -> Vec<ConstKey> {
        let own_toks = ce.tokens();
        let own: BTreeSet<*const Token> = own_toks.iter().map(|t| *t as *const Token).collect();
        let hole: Vec<&Token> = with_hole_tokens(own_toks.iter().copied()).into_iter().filter(|t| !own.contains(&(*t as *const Token))).collect();
        let at = |i: isize| -> Option<&Token> { if i >= 0 { hole.get(i as usize).copied() } else { None } };
        let mut out = vec![];
        for i in 0..hole.len() as isize {
            let t = hole[i as usize];
            if at(i - 1).is_some_and(|p| p.text == ".") {
                continue;
            }
            let (dot, nxt, third) = (at(i + 1), at(i + 2), at(i + 3));
            let is_dot = dot.is_some_and(|d| d.text == ".");
            let (owner, member) = if t.kind == Kind::Lower && is_dot && nxt.is_some_and(|n| n.kind == Kind::Upper) && third.is_some_and(|x| x.text == ".") && at(i + 4).is_some() {
                (table.get(&format!("{}.{}", t.text, nxt.unwrap().text)).cloned(), Some(at(i + 4).unwrap().text.clone())) // `alias.Type.name`
            } else if t.kind == Kind::Upper && is_dot && nxt.is_some_and(|n| n.kind == Kind::Lower) {
                (table.get(&t.text).cloned(), Some(nxt.unwrap().text.clone())) // `Type.name`
            } else if t.kind == Kind::Lower {
                let mut c = if is_dot && nxt.is_some_and(|n| n.kind == Kind::Lower) { table.get(&format!("{}.{}", t.text, nxt.unwrap().text)).cloned() } else { None };
                if c.as_ref().map_or(true, |c| c.kind != "const") {
                    c = table.get(&t.text).cloned();
                }
                if let Some(c) = c {
                    if c.kind == "const" && c.node.is_some() {
                        out.push(("const".to_string(), c.module.clone(), c.name.clone(), String::new()));
                    }
                }
                continue;
            } else {
                (None, None)
            };
            if let (Some(o), Some(m)) = (owner, member) {
                if (o.kind == "class" || o.kind == "enum") && Self::assoc_const_node(&o, &m).is_some() {
                    out.push(("assoc".to_string(), o.module.clone(), o.name.clone(), m));
                }
            }
        }
        out
    }

    /// The fields of a class whose declarations give a default, in declaration order.
    fn field_defaults(d: &Decl<'a>) -> Vec<String> {
        let Some(node) = d.node else { return vec![] };
        node.child_nodes("classMember")
            .into_iter()
            .filter_map(|m| m.child_node("fieldDecl"))
            .filter(|fd| fd.child_node("constExpr").is_some())
            .map(|fd| fd.direct_tokens()[0].text.clone())
            .collect()
    }

    /// The default of the field `f` of the class `d`, or None.
    fn field_default_node(d: &Decl<'a>, f: &str) -> Option<N<'a>> {
        d.node?.child_nodes("classMember").into_iter().filter_map(|m| m.child_node("fieldDecl")).find(|fd| fd.direct_tokens()[0].text == f).and_then(|fd| fd.child_node("constExpr"))
    }

    /// The fields a constructor term names: each labelled argument's label, and each argument that is a bare name (a
    /// pun, `P(k)` for `P(k: k)`).
    fn constructor_fields(term: N<'a>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for a in term.child_node("constArgList").map(|al| al.child_nodes("constArg")).unwrap_or_default() {
            let dts = a.direct_tokens();
            if dts.len() >= 2 && dts[0].kind == Kind::Lower && dts[1].text == ":" {
                out.insert(dts[0].text.clone());
            } else if let Some(ce) = a.child_node("constExpr") {
                let ts = ce.tokens();
                if ts.len() == 1 && ts[0].kind == Kind::Lower {
                    out.insert(ts[0].text.clone());
                }
            }
        }
        out
    }

    /// E-TYP-040 at a constant whose initialiser reaches back to it (4.2; X-1317, D-2072); true when reported.
    pub fn report_const_cycle(&mut self, key: &ConstKey, tok: &Token) -> bool {
        let Some(cycle) = self.const_cycle(key) else { return false };
        let chain = cycle.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(" -> ");
        self.typ(
            "E-TYP-040",
            format!("constant `{}` is built from itself ({chain}): a constant's initialiser names only constants that are built without it (4.2)", cycle[0]),
            tok,
            "a constant built from other constants",
            &cycle.join(" -> "),
            &cycle[0],
            "LANG-04-02",
        );
        true
    }

    /// An associated constant belongs to its type, not to a value: `value.limit` is E-NAM-001 asking for `Box.limit`
    /// (4.5, 9.3; X-1318, D-2071). Before, it was Unknown and accepted anywhere, and the backends disagreed on it. The
    /// correction rewrites a receiver that is a name or a path of names, which evaluates nothing, and only where the
    /// type's own name reaches the declaration here.
    /// A constant not visible at the read is E-NAM-004, as `Type.name` there is, with no correction, since `Type.name`
    /// would not fix it (4.4; X-1335).
    pub fn const_through_value(&mut self, d: &Decl<'a>, m: &str, mtok: &Token) {
        if self.foreign(d) && !self.member_visible(d, m) {
            self.check_member(d, m, mtok, "associated constant");
            return;
        }
        // a mixin body is typed once for each class it is applied to, so its text names none of them (9.6)
        let here = self.mixin_view.is_none() && self.dc.table.get(&d.name).is_some_and(|h| h.name == d.name && h.module == d.module);
        let file = self.dc.file.clone();
        let corr = match self.name_path_start(mtok) {
            Some(first) if here => Some(crate::decls::correction(
                "read the constant through its type",
                vec![crate::decls::edit(&file, first.line, first.col, crate::decls::tok_end(mtok), &format!("{}.{m}", d.name))],
            )),
            _ => None,
        };
        self.rec_c(
            "E-NAM-001",
            format!("`{m}` is an associated constant of {}, read as `{}.{m}`, never through a value (9.3)", d.name, d.name),
            "LANG-04-08",
            mtok,
            Self::nam(m, vec![format!("{}.{m}", d.name)]),
            corr,
        );
    }

    /// The first token of the receiver of the member `mtok` when that receiver is a path of names (`b`, `self`,
    /// `self.inner`) written on one line without spaces, which evaluates nothing; otherwise None (X-1318). The module's
    /// tokens are read with its interpolation holes' (the Python checker's `name_path_start`).
    pub fn name_path_start(&self, mtok: &Token) -> Option<Token> {
        let mut i = *self.path_index.get(&(mtok.line, mtok.col, mtok.text.clone()))?;
        let toks = &self.path_toks;
        let mut first: Option<&Token> = None;
        while i >= 2 && toks[i - 1].text == "." && toks[i - 1].line == toks[i].line && toks[i - 1].col + 1 == toks[i].col {
            let nt = &toks[i - 2];
            if !(nt.kind == Kind::Lower || nt.text == "self") || nt.line != toks[i - 1].line || nt.col + nt.text.chars().count() != toks[i - 1].col {
                return None;
            }
            first = Some(nt);
            i -= 2;
        }
        let first = first?;
        if i >= 1 && matches!(toks[i - 1].text.as_str(), "." | "?." | "move" | "copy" | "editable") {
            return None;
        }
        Some(first.clone())
    }

    /// Whether `d.default()` is a constant expression (5.1; D-3023, D-3022): the library's, or a derived one that runs no
    /// `default()` a program wrote by hand for a field written without an initialiser, at any depth.
    fn constant_default(&self, d: &crate::decls::Decl<'a>) -> bool {
        crate::decls::library_decl(d) || (d.derives.iter().any(|(n, _)| n == "Default") && self.dc.hand_default(&crate::decls::named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect()), &mut Vec::new(), None).is_none())
    }

    /// For a constant term `name.member…` that reads a field of a constant (`origin.x`, `alias.origin.x`), (the field's
    /// token, the path written, the constant's name), else None (5.1; X-1317, D-2074). checker/typer.py `const_part_read`.
    fn const_part_read(&self, node: N<'_>) -> Option<(Token, String, String)> {
        let kids = node.kids();
        let first = kids.first()?.tok().filter(|t| t.kind == Kind::Lower)?;
        let ms: Vec<&Token> = kids.iter().filter_map(|k| k.node()).filter(|k| k.name() == "memberName").map(|k| k.tokens()[0]).collect();
        if ms.is_empty() {
            return None;
        }
        let (c, field) = if self.aliases.contains_key(&first.text) {
            (self.dc.table.get(&format!("{}.{}", first.text, ms[0].text)), ms.get(1).copied())
        } else {
            (self.dc.table.get(&first.text), ms.first().copied())
        };
        let (c, field) = (c.filter(|c| c.kind == "const")?, field?);
        let path = std::iter::once(first.text.as_str()).chain(ms.iter().map(|m| m.text.as_str())).collect::<Vec<_>>().join(".");
        Some((field.clone(), path, c.name.clone()))
    }

    /// The first `${…}` hole of a constant expression's strings that is not a constant expression itself, at any depth,
    /// as (its string's token, its source, why), or None (5.1; D-3022, D-3111). A hole is evaluated where its string is
    /// built, so it is held to the rule of any constant expression, read on its syntax tree (grammar constExpr): a call
    /// it makes is a constructor's, a variant's, the library's `Type.of` or a constant `Type.default()`, and no
    /// function, method, lambda or call of a value runs. checker/typer.py `const_hole_problem`.
    fn const_hole_problem(&mut self, node: N<'_>) -> Option<(Token, String, String)> {
        for tk in node.tokens() {
            if tk.kind != Kind::Str || !tk.text.contains("${") {
                continue;
            }
            for src in hole_sources(tk) {
                let Ok(parsed) = parse_from(&src, "constExpr") else {
                    return Some((tk.clone(), src, "calls only a constructor, an enum variant, the library's `Type.of` or a derived `Type.default()`, and reads only constants and literals".to_string()));
                };
                let ce = N::new(&parsed.root, &parsed.toks);
                for term in ce.find_all("constTerm") {
                    if let Some((_, what)) = self.nonconstant_term(term) {
                        return Some((tk.clone(), src, format!("calls `{what}(…)`, which is no constructor, the library's `Type.of` or a derived `Type.default()`")));
                    }
                    if let Some((_, path, c)) = self.const_part_read(term) {
                        return Some((tk.clone(), src, format!("reads `{path}`, a part of the constant `{c}`, where it names only a constant, never a field of one")));
                    }
                }
                if let Some((_, _, why)) = self.const_hole_problem(ce) {
                    return Some((tk.clone(), src, why));
                }
            }
        }
        None
    }

    /// A constant term `Type.member(args)` that is not a constant expression (4.2): only a constructor, an enum variant,
    /// a `Type.of` constructor of the `fortis` package and a derived `Type.default()` are (D-149). The owner is read
    /// as `assoc_const_term` reads it, by its declaration: a `typeRef` is no `type` node, so reading it as one found
    /// none and let every type's `of` and `default` run program code in a constant (D-3023); a library type is known
    /// by its identity, never by its module's spelling (D-3020).
    pub fn nonconstant_term(&mut self, node: N<'_>) -> Option<(Token, String)> {
        let m = node.child_node("memberName")?;
        let tr = node.child_node("typeRef")?;
        if !node.direct_tokens().iter().any(|t| t.text == "(") {
            return None;
        }
        let mt = m.tokens()[0].clone();
        let rts = tr.direct_tokens();
        let key = if rts[0].kind == Kind::Lower && rts.len() > 2 { format!("{}.{}", rts[0].text, rts[2].text) } else { rts[0].text.clone() };
        let d = self.dc.table.get(&key).cloned();
        let ok = match mt.text.as_str() {
            "of" => d.map_or(true, |d| d.kind == "unknown" || crate::decls::library_decl(&d)),
            "default" => d.map_or(true, |d| d.kind == "unknown" || self.constant_default(&d)),
            _ => false,
        };
        if ok {
            return None;
        }
        let what = format!("{}.{}", tr.tokens().iter().map(|t| t.text.as_str()).collect::<String>(), mt.text);
        Some((mt, what))
    }

    /// The first call in an expression outside its `fn` literals, or None: aspect arguments are compile-time constants
    /// (11.8), so `@caps(Host.capabilities())` runs nothing (D-149).
    pub fn nonconstant_call(&self, node: N<'a>) -> Option<Token> {
        match node.name() {
            "lambda" => return None,
            "methodCall" => return Some(node.child_node("memberName").map(|m| m.tokens()[0].clone()).unwrap_or_else(|| node.tokens()[0].clone())),
            "postfix" if node.direct_tokens().first().map_or(false, |t| t.text == "(") => return Some(node.direct_tokens()[0].clone()),
            "primaryExpr" if node.child_node("memberName").is_some() && node.direct_tokens().iter().any(|t| t.text == "(") => {
                return Some(node.child_node("memberName").unwrap().tokens()[0].clone())
            }
            _ => {}
        }
        for c in node.kids().into_iter().filter_map(|c| c.node()) {
            if let Some(t) = self.nonconstant_call(c) {
                return Some(t);
            }
        }
        None
    }

    /// A constant, a default or a class constant is typed outside every body: a fresh activation under a label of its
    /// own, whose effects belong to no function's summary (D-149).
    pub fn decl_context(&mut self, label: String) {
        self.fresh_activation();
        self.self_type = None;
        self.self_mode = "self".into();
        self.ret_type = None;
        self.in_try = false;
        self.ctx.clear();
        self.loop_labels.clear();
        self.current_label = label;
        self.current_pure = false;
    }

    /// Each parameter default (5.8) is typed where it is declared, against the parameter's type, under a label of its
    /// own: outside every body, so it cannot create the capabilities either (D-149).
    pub fn check_param_defaults(&mut self, sig: &Sig<'a>, label: &str) {
        let node = match sig.node {
            Some(n) => n,
            None => return,
        };
        let types: Vec<(String, Type)> = sig.params.iter().map(|(n, t, _)| (n.clone(), t.clone())).collect();
        self.check_defaults(node.find_all("param"), &types, label);
    }

    pub fn check_defaults(&mut self, params: Vec<N<'a>>, types: &[(String, Type)], label: &str) {
        for p in params {
            let ce = match p.child_node("constExpr") {
                Some(c) => c,
                None => continue,
            };
            let ts: Vec<&Token> = p.direct_tokens().into_iter().filter(|t| t.text != "...").collect();
            let pname = match ts.first() {
                Some(t) => t.text.clone(),
                None => continue,
            };
            let want = match types.iter().find(|(n, _)| *n == pname) {
                Some((_, t)) => t.clone(),
                None => continue,
            };
            self.decl_context(format!("default of parameter `{pname}` of {label}"));
            let fixed = known(strip(&want)) && !has_free(&want);
            let t = self.infer(Some(ce), &env_new(None), if fixed { Some(&want) } else { None });
            if fixed {
                self.expect(&t, &want, ftok(ce), &format!("default of `{pname}`"));
            }
        }
    }

    pub fn has_default(sig: &Sig<'a>, pname: &str) -> bool {
        let node = match sig.node {
            Some(n) => n,
            None => return false,
        };
        for p in node.find_all("param") {
            let ts: Vec<&Token> = p.direct_tokens().into_iter().filter(|t| t.text != "...").collect();
            if ts.first().map_or(false, |t| t.text == pname) {
                // the default is the parameter's own `= constExpr`, never a bound inside its refined type (D-62)
                return p.child_node("constExpr").is_some();
            }
        }
        false
    }

    /// A lambda value, including one wrapped in parentheses (8.4).
    pub fn is_lambda(&self, e: Option<N<'a>>) -> bool {
        Self::lambda_literal(e).is_some()
    }

    /// The lambda literal that expression `e` is, including one wrapped in parentheses (8.4), else None.
    ///
    /// `(fn ...)(1)` is a call: a postfix on the group is not a lambda value. A bare lambda's
    /// first token is a lambda keyword; parentheses hide that token, so a group with an empty
    /// postfix is peeled and the inner expression is judged again. A lambda nested inside another
    /// expression (a call's argument, a branch) is not the expression's value (D-1509).
    pub fn lambda_literal(e: Option<N<'a>>) -> Option<N<'a>> {
        let mut node = e;
        while let Some(n) = node {
            if n.name() == "lambda" {
                return Some(n);
            }
            if n.name() == "postfixExpr" {
                if n.child_node("postfix").is_some() {
                    return None;
                }
                node = n.child_node("primaryExpr");
                continue;
            }
            if n.name() == "primaryExpr" {
                if n.direct_tokens().first().map(|t| t.text.as_str()) == Some("(") {
                    node = n.child_node("expr");
                    continue;
                }
                return n.child_node("lambda");
            }
            let kids: Vec<N<'a>> = n.kids().into_iter().filter_map(|c| c.node()).collect();
            let has_op = n.direct_tokens().iter().any(|t| !matches!(t.kind, Kind::Nl | Kind::Newline));
            if kids.len() == 1 && !has_op {
                node = Some(kids[0]);
                continue;
            }
            if n.first_token().map_or(false, |t| ["fn", "pure", "noalloc", "async", "try"].contains(&t.text.as_str())) {
                return n.find("lambda");
            }
            return None;
        }
        None
    }

    /// Bind type parameters from the expected result (LR 6.10), then drop what must not stick.
    ///
    /// A binding that still names an unsolved type parameter (the caller's, not this body's) is dropped.
    /// A binding to a function type is dropped only when a lambda argument is pending (8.4).
    ///
    /// A result that is itself a type parameter is left unbound. The arguments fix it, and the caller
    /// checks that result against the expected type. Binding `T` to `print`'s `StringView` would reject
    /// `same(text)` for a Copyable `String` (6.6, 6.10). `List[T]` against `List[Int]` still binds `T`.
    /// Arguments that disagree are joined to their common type (6.10, X-513): a type parameter an earlier argument fixed
    /// is widened to a later argument's type when that contains it, or to the hull of two integer refinements of one
    /// base (`List.of(small, big)`); a parameter the receiver or the expected type fixed stays, and every argument is
    /// checked against it. Anything else is left for the argument check to report.
    fn join_pin(&self, pt: &Type, t: &Type, m: &mut BTreeMap<String, Type>, fixed: &BTreeSet<String>) {
        let mut s = strip(pt);
        if let Type::Optional(i) = s {
            s = i;
        }
        let Type::TypeParam(n) = s else { return };
        if !m.contains_key(n) || fixed.contains(n) || !known(strip(t)) {
            return;
        }
        let mut a = crate::literals::concrete(strip(t)).clone();
        if let (Type::Optional(i), Type::Optional(_)) = (&a, strip(pt)) {
            a = (**i).clone();
        }
        let exact = a.clone(); // a literal joins by its value, the hull of [9, 9] and Int<0..3> being Int<0..9>
        if let Type::Refined { base, kind, .. } = &a {
            if kind == "exact" {
                a = Type::Named(base.clone());
            }
        }
        let cur = m[n].clone();
        if cur == a { m.insert(n.clone(), carry_failures(&cur, &a, true, false, false)); return; }
        if a == never() || !known(&a) || assignable(&exact, &cur).0 == Some(true) {
            return;
        }
        if assignable(&cur, &a).0 == Some(true) {
            m.insert(n.clone(), a);
            return;
        }
        if let (Some(cb), Some(ab)) = (int_bounds(&cur), int_bounds(&exact)) {
            if core_name(&cur) == core_name(&a) {
                let base = match &cur {
                    Type::Refined { base, .. } => base.clone(),
                    Type::Named(b) => b.clone(),
                    _ => return,
                };
                let (lo, hi) = (cb.0.min(ab.0), cb.1.max(ab.1));
                let full = int_types(&base.name).unwrap_or((lo, hi));
                m.insert(n.clone(), if (lo, hi) == full { Type::Named(base) } else { Type::Refined { base, lo: Some(lo), hi: Some(hi), kind: "range".into() } });
            }
        }
    }

    /// X-781: probe only the type; the real walk keeps left-to-right ownership and effects.
    /// An operand of `==` or `!=` that is a bare variant read from the other operand's enum: that enum need not be
    /// imported (9.7, D-905).
    fn note_compared_variant(&mut self, operand: C<'a>) {
        let Some(node) = operand.node().map(super::reading::ungroup) else { return };
        if !matches!(node.name(), "primaryExpr" | "typeRef") { return; }
        let first = ftok(node);
        if self.bare_variant_uses.contains_key(&(first.line, first.col)) {
            self.compared_variants.insert((first.line, first.col));
        }
    }

    fn equality_context(&self, left: C<'a>, right: C<'a>, env: &Env) -> Option<Type> {
        let left = left.node().map(super::reading::ungroup).map(C::N).unwrap_or(left);
        let first = ctok(left);
        if first.kind != Kind::Upper { return None; }
        // an undeclared name may be a variant of an enum this module does not import: the right operand names it (D-905)
        let enum_or_undeclared = self.dc.table.get(&first.text).map_or(true, |d| d.kind == "enum");
        if self.variant_owners(&first.text).is_empty() && !enum_or_undeclared { return None; }
        let mut probe = Typer::new(self.dc.clone());
        probe.dc.records.clear();
        probe.aliases = self.aliases.clone();
        probe.summaries = self.summaries.clone();
        probe.self_type = self.self_type.clone();
        probe.self_mode = self.self_mode.clone();
        probe.tparams_in_scope = self.tparams_in_scope.clone();
        probe.where_in_scope = self.where_in_scope.clone();
        probe.linear_in_scope = self.linear_in_scope.clone();
        probe.facts = self.facts.clone();
        let outer = env_new(None);
        let mut frame = Some(env.clone());
        while let Some(f) = frame {
            for (n, b) in f.vars.borrow().iter() {
                if !outer.vars.borrow().contains_key(n) { outer.vars.borrow_mut().insert(n.clone(), b.clone()); }
            }
            frame = f.parent.clone();
        }
        // A probe must not establish closure identities or inferred constants for the real walk.
        let closures = self.dc.sess.field_closures.borrow().clone();
        let constants = self.dc.sess.inferred_consts.borrow().clone();
        let result = probe.infer_c(right, &outer, None);
        *self.dc.sess.field_closures.borrow_mut() = closures;
        *self.dc.sess.inferred_consts.borrow_mut() = constants;
        self.enum_operand(&result)
    }

    fn seed_expected_result(&self, ret: &Type, expected: &Type, m: &mut BTreeMap<String, Type>, drop_functions: bool) -> BTreeMap<String, Type> {
        let pat = self.subst(ret, m);
        let mut target = strip(expected);
        while let Type::Optional(inner) = target { target = strip(inner); }
        if matches!(strip(&pat), Type::TypeParam(_)) && target != &string() {
            return BTreeMap::new();
        }
        let before: BTreeSet<String> = m.keys().cloned().collect();
        // a result that is not optional reaches an optional expected type by present injection (6.8), so the injected
        // type fixes it: `Outcome.failure(e)` where an `Outcome[Int]?` is expected is an `Outcome[Int]` (D-2011)
        self.unify(&pat, if strip(&pat).is_optional() { strip(expected) } else { target }, m);
        // each binding that holds a declared `fn` type, before a pending lambda drops it: where the arguments give
        // different closures there, the expected type holds them all (`declared_fn_join`; D-2572)
        let mut seeds: BTreeMap<String, Type> = m.iter().filter(|(k, v)| !before.contains(*k) && declared_fn_in(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        let keys: Vec<String> = m.keys().cloned().collect();
        for k in keys {
            if before.contains(&k) {
                continue;
            }
            let v = match m.get(&k) {
                Some(v) => v.clone(),
                None => continue,
            };
            if !Self::tparams_of(&v).iter().all(|p| self.tparams_in_scope.contains(p)) {
                m.remove(&k);
                seeds.remove(&k);
                continue;
            }
            if drop_functions {
                let mut bound = &v;
                let drop_it = loop {
                    match bound {
                        Type::Optional(inner) | Type::Loan { inner, .. } => bound = inner,
                        Type::Fn { .. } => break true,
                        _ => break false,
                    }
                };
                if drop_it {
                    m.remove(&k);
                }
            }
        }
        seeds
    }

    /// Where the expected result gives a type parameter a declared `fn` type and the arguments give it different
    /// closures (`let fs: List[fn(Int) Int] = List.of(f, g)`), the parameter is the expected type, which holds each of
    /// them, as a collection filled one `push` at a time does (8.4; the owner's decision of 9 December 2026, D-2572). A
    /// single closure still fixes it, as before. checker/typer.py's `declared_fn_join`.
    fn declared_fn_join(&self, seeds: &BTreeMap<String, Type>, arg_types: &[(Param, Type, Option<N<'a>>)], m: &mut BTreeMap<String, Type>) {
        for (k, seed) in seeds {
            if !m.contains_key(k) {
                continue;
            }
            let mut ids: BTreeSet<String> = BTreeSet::new();
            let mut join = false;
            for (p, t, _) in arg_types {
                if !Self::tparams_of(&p.1).contains(k) {
                    continue;
                }
                let want = self.subst(&p.1, m);
                if crate::literals::closure_conflict(t, &want) || crate::literals::declared_vs_lambda(t, &want) {
                    join = true;
                    break;
                }
                closure_ids_of(t, &mut ids);
            }
            if join || ids.len() > 1 {
                m.insert(k.clone(), seed.clone());
            }
        }
    }

    /// A `List` or `Map` binding annotated with a declared `fn` element type holds different lambdas (8.4): the first
    /// lambda its initialiser gives keeps its captures in the binding's type, but does not fix the element's closure, so
    /// a later `push` or `set` may give another (`let mut fs: List[fn(Int) Int] = [f]`, then `fs.push(g)`; D-2572).
    /// checker/typer.py's `declared_elements`.
    pub fn declared_elements(&self, want: &Type, t: Type) -> Type {
        let Type::Named(ws) = strip(want) else { return t };
        if !matches!(ws.name.as_str(), "List" | "Map") || !self.dc.is_core_type(strip(want)) || !ws.args.last().is_some_and(declared_fn_in) {
            return t;
        }
        match t {
            Type::Named(mut n) if n.name == ws.name && n.args.len() == ws.args.len() => {
                if let Some(Type::Fn { dynamic: false, identity, .. }) = n.args.last_mut() {
                    identity.clear();
                }
                Type::Named(n)
            }
            other => other,
        }
    }

    /// Bind an unbound type parameter where the expected type already says `dynamic fn` (8.4).
    ///
    /// A non-dynamic expected type is left alone, so the first lambda still pins the parameter and a
    /// second, different lambda conflicts with it. An expected stack is not used: `List.of(1, 2).count()`
    /// must not take its element type from the chain's result. A bare type parameter is bound to the
    /// complete expected type, optional wrappers included, so `List[(dynamic fn)?]` keeps the `?`.
    /// Optional injection is then peeled one layer at a time (6.8): `List[dynamic fn]?` and
    /// `(List[dynamic fn]?)?` still seed the list.
    fn seed_dynamic_fn(&self, pattern: &Type, actual: &Type, m: &mut BTreeMap<String, Type>) {
        let pattern = strip(pattern);
        let actual = strip(actual);
        // a bare type parameter takes the complete expected type, optional wrappers included
        if let Type::TypeParam(n) = pattern {
            if !m.contains_key(n) && contains_dynamic_fn(actual) {
                let mut a = concrete(strip(actual));
                if let Type::Refined { base, kind, .. } = &a {
                    if kind == "exact" {
                        a = Type::Named(base.clone());
                    }
                }
                m.insert(n.clone(), a);
            }
            return;
        }
        // present injection, one layer at a time, after the type parameter has kept its own optional
        if let Type::Optional(p) = pattern {
            if !matches!(actual, Type::Optional(_)) {
                self.seed_dynamic_fn(p, actual, m);
                return;
            }
        }
        if let Type::Optional(a) = actual {
            if !matches!(pattern, Type::Optional(_)) {
                self.seed_dynamic_fn(pattern, a, m);
                return;
            }
        }
        match (pattern, actual) {
            (Type::Named(p), Type::Named(a)) if (p.name == a.name && p.package == a.package && p.origin == a.origin) => {
                for (pa, aa) in p.args.iter().zip(a.args.iter()) {
                    self.seed_dynamic_fn(pa, aa, m);
                }
            }
            (Type::Optional(p), Type::Optional(a)) => self.seed_dynamic_fn(p, a, m),
            (Type::Loan { inner, .. }, _) => self.seed_dynamic_fn(inner, actual, m),
            (Type::Fn { params: pp, ret: pr, .. }, Type::Fn { params: ap, ret: ar, .. }) => {
                for (x, y) in pp.iter().zip(ap.iter()) {
                    self.seed_dynamic_fn(x, y, m);
                }
                self.seed_dynamic_fn(pr, ar, m);
            }
            (Type::Tuple(pi), Type::Tuple(ai)) => {
                for (x, y) in pi.iter().zip(ai.iter()) {
                    self.seed_dynamic_fn(x, y, m);
                }
            }
            (Type::Record(pf), Type::Record(af)) => {
                let am: BTreeMap<&str, &Type> = af.iter().map(|(k, t)| (k.as_str(), t)).collect();
                for (k, ft) in pf {
                    if let Some(at) = am.get(k.as_str()) {
                        self.seed_dynamic_fn(ft, at, m);
                    }
                }
            }
            _ => {}
        }
    }

    /// Callable values in an owned argument, including aggregate holders (8.3).
    pub(super) fn closure_values<'t>(have: &'t Type, want: &'t Type, out: &mut Vec<(&'t str, &'t [(String, String)], &'t str)>) {
        let (have, want) = (strip(have), strip(want));
        match (have, want) {
            (h, Type::Optional(w)) => Self::closure_values(h.opt_inner().unwrap_or(h), w, out),
            (Type::Fn { origin: ho, capture_origins, .. }, Type::Fn { origin: wo, .. }) => out.push((ho, capture_origins, wo)),
            (Type::Named(h), Type::Named(w)) => for (h, w) in h.args.iter().zip(&w.args) { Self::closure_values(h, w, out); },
            (Type::Tuple(h), Type::Tuple(w)) => for (h, w) in h.iter().zip(w) { Self::closure_values(h, w, out); },
            (Type::Record(h), Type::Record(w)) => for (k, w) in w {
                if let Some((_, h)) = h.iter().find(|(n, _)| n == k) { Self::closure_values(h, w, out); }
            },
            _ => {}
        }
    }

    /// Narrow a declared function type to the one lambda that initialises it (8.4).
    ///
    /// The declared signature stays; an empty identity is filled in except for `dynamic fn`.
    /// Capture provenance is always retained, including at a dynamic or already fixed position.
    pub fn with_closure(&self, want: &Type, have: &Type) -> Type {
        if let Type::Loan { inner, mode, origin } = want {
            return Type::Loan { inner: Box::new(self.with_closure(inner, strip(have))), mode: mode.clone(), origin: origin.clone() };
        }
        let ws = strip(want);
        let hs = strip(have);
        if future::is_future(ws) && !future::is_future(hs) && known(hs) {
            let Type::Named(mut n) = ws.clone() else { unreachable!() };
            if n.deferred.is_none() { n.deferred = Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() })); }
            return Type::Named(n);
        }
        if let Type::Optional(inner) = ws {
            let inner_have = match hs {
                Type::Optional(i) => i.as_ref(),
                _ => hs,
            };
            return Type::Optional(Box::new(self.with_closure(inner, inner_have)));
        }
        if matches!(ws, Type::Fn { .. }) && matches!(hs, Type::Unknown(why) if matches!(why.as_str(), "stored function loan" | "unsupported function value")) {
            let mut value = ws.clone();
            value.set_deferred(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() })));
            return value;
        }
        if let (Type::Fn { deferred, failures, params, ret, kind, modifiers, origin, dynamic, identity, param_modes, capture_origins }, Type::Fn { deferred: hdeferred, identity: hid, dynamic: hd, origin: ho, capture_origins: hc, .. }) = (ws, hs) {
            let mut origins = capture_origins.clone();
            origins.extend(hc.iter().cloned());
            if !ho.is_empty() && ho != origin { origins.push((ho.clone(), "alias".into())); }
            origins.sort();
            origins.dedup();
            return Type::Fn { deferred: crate::types::ValueEffects(future::join(&deferred.0, &hdeferred.0)), failures: failures.clone(),
                params: params.clone(), ret: ret.clone(), kind: kind.clone(), modifiers: modifiers.clone(),
                origin: origin.clone(), dynamic: *dynamic,
                identity: if !*dynamic && identity.is_empty() && !*hd { hid.clone() } else { identity.clone() },
                param_modes: param_modes.clone(), capture_origins: origins,
            };
        }
        if let (Type::Named(w), Type::Named(h)) = (ws, hs) {
            if (w.name == h.name && w.package == h.package && w.origin == h.origin) && w.args.len() == h.args.len() {
                let args = w.args.iter().zip(h.args.iter()).map(|(a, b)| self.with_closure(a, b)).collect();
                // the declared type's origin stays. `named_pkg` would drop it, so a later use of the binding
                // (`sum = Money.add(sum, …)` in a loop, which rewrites the binding) would name a different Money.
                return Type::Named(NamedT { deferred: future::join(&w.deferred, &h.deferred), failures: w.failures.clone(), name: w.name.clone(), args, package: w.package.clone(), origin: w.origin.clone() });
            }
        }
        if let (Type::Tuple(wi), Type::Tuple(hi)) = (ws, hs) {
            if wi.len() == hi.len() {
                return Type::Tuple(wi.iter().zip(hi.iter()).map(|(a, b)| self.with_closure(a, b)).collect());
            }
        }
        if let (Type::Record(wf), Type::Record(hf)) = (ws, hs) {
            let hm: BTreeMap<&str, &Type> = hf.iter().map(|(k, t)| (k.as_str(), t)).collect();
            return Type::Record(wf.iter().map(|(k, ft)| (k.clone(), hm.get(k.as_str()).map(|ht| self.with_closure(ft, ht)).unwrap_or_else(|| ft.clone()))).collect());
        }
        want.clone()
    }

    fn field_pin_key(decl: &crate::decls::Decl<'a>, field: &str, path: &str) -> (String, String, String, String) {
        (decl.type_identity(), decl.name.clone(), field.to_string(), path.to_string())
    }

    /// `slot` with each empty closure identity replaced by the lambda this field already holds (8.4).
    fn overlay_pins(&self, decl: &crate::decls::Decl<'a>, field: &str, slot: &Type, path: &str) -> Type {
        let slot = strip(slot);
        if let Type::Optional(inner) = slot {
            return Type::Optional(Box::new(self.overlay_pins(decl, field, inner, path)));
        }
        if let Type::Loan { inner, mode, origin } = slot {
            return Type::Loan { inner: Box::new(self.overlay_pins(decl, field, inner, path)), mode: mode.clone(), origin: origin.clone() };
        }
        if let Type::Fn { deferred, failures, capture_origins, dynamic, identity, params, ret, kind, modifiers, origin, param_modes } = slot {
            if *dynamic || !identity.is_empty() {
                return slot.clone();
            }
            let key = Self::field_pin_key(decl, field, path);
            let ident = self.dc.sess.field_closures.borrow().get(&key).cloned();
            if let Some(ident) = ident {
                return Type::Fn { deferred: deferred.clone(), failures: failures.clone(), capture_origins: capture_origins.clone(), params: params.clone(), ret: ret.clone(), kind: kind.clone(), modifiers: modifiers.clone(), origin: origin.clone(), dynamic: false, identity: ident, param_modes: param_modes.clone() };
            }
            return slot.clone();
        }
        match slot {
            Type::Named(n) => {
                let args = n.args.iter().enumerate().map(|(i, a)| self.overlay_pins(decl, field, a, &format!("{path}/{i}"))).collect();
                Type::Named(NamedT { deferred: n.deferred.clone(), failures: n.failures.clone(), name: n.name.clone(), args, package: n.package.clone(), origin: n.origin.clone() })
            }
            Type::Tuple(xs) => Type::Tuple(xs.iter().enumerate().map(|(i, a)| self.overlay_pins(decl, field, a, &format!("{path}/{i}"))).collect()),
            Type::Record(fs) => Type::Record(fs.iter().map(|(k, ft)| (k.clone(), self.overlay_pins(decl, field, ft, &format!("{path}/{k}")))).collect()),
            _ => slot.clone(),
        }
    }

    /// A field whose type contains a closure holds one lambda at that position for the whole check (8.4).
    pub fn note_field_closure(&mut self, decl: &crate::decls::Decl<'a>, field: &str, field_ty: &Type, value_ty: &Type, tok: &Token) {
        self.check_stored_type(&self.with_closure(field_ty, value_ty), tok, true);
        self.pin_field_closure(decl, field, field_ty, value_ty, tok, "");
    }

    /// Pin each non-dynamic closure inside `slot` to the lambda in `value` (8.4).
    ///
    /// Optional injection, a loan, and the elements of a collection, tuple or record are the same
    /// position as their inner closure. The first identity wins. A second, different lambda is rejected.
    /// `dynamic fn` is not pinned: it is the boxed heterogeneous position.
    fn pin_field_closure(&mut self, decl: &crate::decls::Decl<'a>, field: &str, slot: &Type, value: &Type, tok: &Token, path: &str) {
        let slot_s = strip(slot);
        let value_s = strip(value);
        if let Type::Optional(inner) = slot_s {
            let v = match value_s {
                Type::Optional(i) => i.as_ref(),
                other => other,
            };
            self.pin_field_closure(decl, field, inner, v, tok, path);
            return;
        }
        if let Type::Loan { inner, .. } = slot_s {
            let v = match value_s {
                Type::Loan { inner: i, .. } => i.as_ref(),
                other => other,
            };
            self.pin_field_closure(decl, field, inner, v, tok, path);
            return;
        }
        if let Type::Fn { dynamic, .. } = slot_s {
            if *dynamic {
                return;
            }
            let Type::Fn { identity, dynamic: vdyn, .. } = value_s else { return };
            if identity.is_empty() || *vdyn {
                return;
            }
            let key = Self::field_pin_key(decl, field, path);
            let prev = self.dc.sess.field_closures.borrow().get(&key).cloned();
            match prev {
                None => {
                    self.dc.sess.field_closures.borrow_mut().insert(key, identity.clone());
                }
                Some(prev) if prev != *identity => {
                    let names = diagnostic_types(&[value, slot_s]);
                    let (shown, expected) = (&names[0], &names[1]);
                    self.typ("E-TYP-040", format!("field `{field}` has type {shown}, expected {expected}: {CLOSURE_WHY}"), tok, &expected, &shown, field, "LANG-08-04");
                }
                _ => {}
            }
            return;
        }
        match (slot_s, value_s) {
            (Type::Named(s), Type::Named(v)) if (s.name == v.name && s.package == v.package && s.origin == v.origin) => {
                for (i, (a, b)) in s.args.iter().zip(v.args.iter()).enumerate() {
                    self.pin_field_closure(decl, field, a, b, tok, &format!("{path}/{i}"));
                }
            }
            (Type::Tuple(ss), Type::Tuple(vs)) => {
                for (i, (a, b)) in ss.iter().zip(vs.iter()).enumerate() {
                    self.pin_field_closure(decl, field, a, b, tok, &format!("{path}/{i}"));
                }
            }
            (Type::Record(sf), Type::Record(vf)) => {
                let vm: BTreeMap<&str, &Type> = vf.iter().map(|(k, t)| (k.as_str(), t)).collect();
                for (k, ft) in sf {
                    if let Some(vt) = vm.get(k.as_str()) {
                        self.pin_field_closure(decl, field, ft, vt, tok, &format!("{path}/{k}"));
                    }
                }
            }
            _ => {}
        }
    }

    /// `p.field = fn …`: the field's class, not the binding, owns the one closure type (8.4).
    pub fn note_field_assign(&mut self, pl: N<'a>, value_ty: &Type, tok: &Token, env: &Env) {
        let members: Vec<Token> = pl.tokens().into_iter().filter(|t| t.kind == Kind::Lower).cloned().collect();
        if members.len() < 2 {
            return;
        }
        let field = members.last().unwrap().text.clone();
        let mut owner = if members[0].text == "self" { self.self_type.clone().unwrap_or_else(|| unknown("self")) } else { env_get(env, &members[0].text).unwrap_or_else(|| unknown("field owner")) };
        owner = strip(&owner).clone();
        let mut decl = self.decl_of(&owner);
        for mid in &members[1..members.len() - 1] {
            let Some(d) = decl.clone() else { return };
            if !d.fields.contains(&mid.text) {
                return;
            }
            let mm = if matches!(owner, Type::Named(_)) { self.recv_subst(&owner, &d) } else { BTreeMap::new() };
            let ft = d.fields.get(&mid.text).unwrap().0.clone();
            owner = strip(&self.subst(&ft, &mm)).clone();
            decl = self.decl_of(&owner);
        }
        let Some(d) = decl else { return };
        if !d.fields.contains(&field) {
            return;
        }
        let mm = if matches!(owner, Type::Named(_)) { self.recv_subst(&owner, &d) } else { BTreeMap::new() };
        let ft = self.subst(&d.fields.get(&field).unwrap().0, &mm);
        self.note_field_closure(&d, &field, &ft, value_ty, tok);
    }

    // ---- assignability ------------------------------------------------------------------
    /// A value converts to `dynamic I` only from a type that implements `I` with the written arguments, from a type
    /// parameter whose bound grants `I`, or from a `dynamic J` where `J` is `I` or requires it (9.5); E-TYP-040
    /// otherwise. True when refused.
    pub fn dynamic_conversion_refused(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) -> bool {
        let Type::Dynamic(wi) = strip(want).clone() else { return false };
        let hs = strip(have).clone();
        match &hs {
            Type::Dynamic(hi) => {
                if self.grants(hi, &wi, &[]) {
                    return false;
                }
                let shown = diagnostic_types(&[have, want, &hi.as_type(), &wi.as_type()]);
                self.typ("E-TYP-040", format!("{what} has type {}, expected {}: {} is not {} and does not require it (9.5)", shown[0], shown[1], shown[2], shown[3]), tok, &shown[1], &shown[0], what, "LANG-09-07");
                true
            }
            Type::Named(_) | Type::Refined { .. } | Type::TypeParam(_) => {
                let a = if crate::literals::is_strlit(&hs) { string() } else { hs.clone() };
                if self.bound_holds(&a, &wi) == Some(false) {
                    let names = diagnostic_types(&[&hs, want, &wi.as_type()]);
                    let shown = if crate::literals::is_strlit(&hs) { "a string literal" } else { &names[0] };
                    self.typ("E-TYP-040", format!("{what} has type {shown}, expected {}: {shown} does not implement {} (9.5)", names[1], names[2]), tok, &names[1], shown, what, "LANG-09-07");
                    return true;
                }
                false
            }
            Type::Tuple(_) | Type::Record(_) | Type::Fn { .. } | Type::Optional(_) => {
                // D-1005 (X-894): only a class, an enum, a type parameter or another `dynamic` value becomes `dynamic`
                let names = diagnostic_types(&[have, want]);
                let why = if matches!(hs, Type::Optional(_)) { "it is optional; unwrap it first" } else { "a tuple, record or function value never becomes `dynamic`" };
                self.typ("E-TYP-040", format!("{what} has type {}, expected {}: {why} (9.5)", names[0], names[1]), tok, &names[1], &names[0], what, "LANG-09-07");
                true
            }
            _ => false,
        }
    }

    /// Does `have` convert to the `dynamic` type `want` names (9.5), judged without recording: the implementation, and
    /// linearity, since a constant is never lent (DQ3).
    pub fn converts(&self, have: &Type, want: &Type) -> bool {
        let Type::Dynamic(wi) = strip(want).clone() else { return false };
        match strip(have).clone() {
            Type::Dynamic(hi) => self.grants(&hi, &wi, &[]),
            hs @ (Type::Named(_) | Type::Refined { .. } | Type::TypeParam(_)) => {
                let a = if crate::literals::is_strlit(&hs) { string() } else { hs };
                self.bound_holds(&a, &wi) != Some(false) && !self.is_linear(have)
            }
            _ => false,
        }
    }

    /// The owner's rule (X-875; D-970): destroying a `dynamic I` value is charged as a foreign cleanup without `block`
    /// (X-862), so a value whose drop may block (its class's `cleanup`, or a field's drop, has `block`) cannot become
    /// one: E-EFF-020 where it is converted (a return, binding, argument, field or element of a `dynamic` type). A type
    /// parameter's drop is judged where the generic is instantiated, through a `dynamic` term (11.3).
    fn dynamic_drop_blocks(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) {
        let claims: BTreeMap<String, String> = [("block".to_string(), "dynamic".to_string())].into_iter().collect();
        let hs = strip(have).clone();
        if let Type::TypeParam(tp) = &hs {
            self.eff.term(tp, "dynamic", &claims);
            return;
        }
        if !matches!(hs, Type::Named(_) | Type::Refined { .. }) || !known(&hs) {
            return;
        }
        let resolved = self.operation_summary(have, "cleanup", tok, &mut Vec::new());
        if resolved.has("block") {
            let names = diagnostic_types(&[have, want]);
            let (shown, wanted) = (&names[0], &names[1]);
            self.eff_err("E-EFF-020", format!("{what}: {shown} becomes {wanted} here, but destroying it may block (its cleanup, or a field's, has `block`), and a `dynamic` value's destruction is charged without `block`: destroy the value in synchronous code, or keep the concrete type (11.3, X-875)"), tok, "dynamic", "block", shown, "LANG-11-01");
        }
        for (tp, op) in resolved.terms.keys() {
            if op == "cleanup" {
                self.eff.term(tp, "dynamic", &claims);
            }
        }
    }

    /// A linear value never becomes a `dynamic` value (6.12, 9.5; X-880): a `dynamic I` is not linear, so the obligation
    /// the value holds would be dropped unseen with it. E-OBL-003, as for `Shared` or `Mutex` over a linear type (X-868),
    /// at every position. True when refused.
    fn linear_dynamic_refused(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) -> bool {
        if !self.is_linear(have) {
            return false;
        }
        let names = diagnostic_types(&[have, want]);
        let (shown, wanted) = (&names[0], &names[1]);
        self.obl_err("E-OBL-003", format!("{what}: the linear type {shown} cannot become {wanted}: a `dynamic` value is not linear, so the obligation it holds would be lost when it is dropped; consume the obligation first, or keep the concrete type (6.12, 9.5; X-880)"), tok, &format!("{}:{}", tok.line, tok.col), shown, "LANG-10-02");
        true
    }

    /// The owner's rule for closures (X-881; X-875, D-970): destroying a `dynamic fn` is charged as a foreign cleanup
    /// without `block`, as a `dynamic I` is, so a closure whose environment's destruction may block cannot become one:
    /// E-EFF-020 where it is boxed. An owned callable parameter's environment is judged where the function is
    /// instantiated, through a `dynamic` term (11.3).
    fn dynamic_fn_drop_blocks(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) {
        let claims: BTreeMap<String, String> = [("block".to_string(), "dynamic".to_string())].into_iter().collect();
        let resolved = self.future_operation(strip(have), "destroy");
        if resolved.has("block") {
            let names = diagnostic_types(&[have, want]);
            let (shown, wanted) = (&names[0], &names[1]);
            self.eff_err("E-EFF-020", format!("{what}: a closure becomes {wanted} here, but destroying its environment may block (a capture's cleanup, or a field's, has `block`), and a `dynamic fn`'s destruction is charged without `block`: destroy the closure in synchronous code, or keep the closure's own type (11.3, X-881)"), tok, "dynamic", "block", shown, "LANG-11-01");
        }
        let terms: Vec<(String, String)> = resolved.terms.keys().cloned().collect();
        for (tp, op) in terms {
            if op == "cleanup" || op == "destroy" {
                self.eff.term(&tp, "dynamic", &claims);
            }
        }
    }

    pub fn expect(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) {
        self.check_static_source(have, want, tok, what);
        self.expect_type(have, want, tok, what);
    }

    /// `expect` (`expect_return` for a returned value) of the value of the expression `e`, which a refusal's correction
    /// may rewrite: an argument, an initialiser, an assigned or returned value, a constructor's field (D-2960; the Python
    /// checker's `expect_value`).
    pub fn expect_value(&mut self, have: &Type, want: &Type, e: N<'a>, what: &str, returned: bool) {
        let saved = self.expected_value.replace(e);
        let tok = ftok(e).clone();
        if returned {
            self.expect_return(have, want, &tok, what);
        } else {
            self.expect(have, want, &tok, what);
        }
        self.expected_value = saved;
    }

    /// A refined integer whose interval the expected integer type's range does not contain, `Int<0..1000>` where a
    /// `UInt8` is expected (6.13; D-2960): that conversion is fallible, never implicit, so it is `E-TYP-040`, as an
    /// unrefined value of a type the range does not contain is (D-2516). A value whose interval lies within the range
    /// widens, and a place's interval is its facts' (`fact_type`); one of the expected type's own base, whose facts a
    /// refused initialiser left past its range, is not refused again. In a `try` function, outside a lambda and an
    /// interpolation hole, the record's correction converts the value `expect_value` judges, `a as UInt8 or fail`, a pun
    /// with its name, `b: b as UInt8 or fail`. The Python checker's `narrowing_refused`.
    fn narrowing_refused(&mut self, have: &Type, want: &Type, tok: &Token, what: &str, target: Option<&Type>) {
        let shown_types = diagnostic_types(&[have, want]);
        let (shown, wanted) = (&shown_types[0], &shown_types[1]);
        let as_t = match target {
            Some(t) => diagnostic_types(&[have, t])[1].clone(),
            None => wanted.clone(),
        };
        let before = self.dc.records.len();
        let interval = Self::show_iv(self.interval_of(strip(have)));
        self.typ(
            "E-TYP-040",
            format!("{what} has type {shown}, expected {wanted}: its interval {interval} is not within the range of {as_t}, so the conversion is fallible (6.13): convert it with `as {as_t}`"),
            tok,
            wanted,
            shown,
            what,
            "LANG-06-01",
        );
        let Some(e) = self.expected_value else { return };
        if self.dc.records.len() <= before || !self.or_fail_offered() {
            return;
        }
        let toks: Vec<&Token> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let (Some(first), Some(last)) = (toks.first(), toks.last()) else { return };
        if (first.line, first.col) != (tok.line, tok.col) || first.line != last.line || e.find("markerExpr").is_some() {
            return;
        }
        let text = spelled(&toks);
        // a pun, `b` for `b: b`, keeps its name as the argument's
        let label = if toks.len() == 1 && self.punned.contains(&(first.line, first.col)) { format!("{text}: ") } else { String::new() };
        let operand = if postfix_shape(C::N(e)).is_some() { text } else { format!("({text})") };
        let edit = crate::decls::edit(&self.dc.file, first.line, first.col, crate::decls::tok_end(last), &format!("{label}{operand} as {as_t} or fail"));
        self.dc.records[before].correction = Some(crate::decls::correction("convert the value", vec![edit]));
    }

    /// Whether a correction may write `or fail` here: in a `try` function, outside a lambda, an interpolation hole
    /// (D-1893), a deferred block (12.1) and a handler whose caught failure is still live (10.4), where it would be
    /// E-ERR-001, E-DEF-001 or E-OBL-005 (Antigravity's review of 10 December). The Python checker's `or_fail_offered`.
    fn or_fail_offered(&self) -> bool {
        self.in_try
            && !self.ctx.iter().any(|c| c == "lambda")
            && self.hole_depth == 0
            && self.defer_depth == 0
            && !self.own.obligations.items.iter().any(|(p, _)| self.catch_bound.contains(p))
    }

    pub fn expect_return(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) {
        // Returned value origins use check_returned_loans' expression and region evidence. Callable signatures
        // cannot strengthen a result's origin or weaken a static parameter's precondition.
        self.check_static_signatures(have, want, tok, what);
        self.expect_type(have, want, tok, what);
    }

    /// A conversion judged while its target still holds a free type parameter is not `expect`ed, but it boxes all the
    /// same: a callable made a `dynamic fn` (X-761), or a class value or a bounded `T`'s made an owned `dynamic I` (C.3;
    /// X-117), allocates. A generic function that boxes its owned parameter into a `dynamic fn` field is charged as the
    /// non-generic one is (D-1102).
    fn charge_boxing(&mut self, have: &Type, want: &Type, tok: &Token) {
        let boxes = boxes_callable(have, want)
            || dynamic_positions(have, want).iter().any(|(h, w)| matches!(w, Type::Dynamic(_)) && matches!(strip(h), Type::Named(_) | Type::Refined { .. } | Type::TypeParam(_)));
        if boxes {
            self.eff.add("alloc", "proved", Some(tok));
        }
    }

    /// Can a value be judged against `want`, which is `declared` with `bound` applied (6.12; D-1135)? A parameter the call
    /// or the constructor has not bound is not known yet. One bound to this body's own type parameter is known: it is
    /// rigid, and a value is judged against it as against any type, so `(Int, A)` refuses a `String` and
    /// `Hold[(dynamic Tag, A)]` refuses a `Hold[(Pending, A)]`, since a type argument is no conversion position (9.5). A port
    /// of checker/typer.py `judged_now`.
    fn judged_now(&self, declared: &Type, bound: &BTreeMap<String, Type>, want: &Type) -> bool {
        if !has_free(want) {
            return true;
        }
        Self::tparams_of(declared).iter().all(|p| bound.contains_key(p)) && Self::tparams_of(want).iter().all(|p| self.tparams_in_scope.contains(p))
    }

    /// `declared` once this value has bound its parameters, and whether it can be judged: `let b = Box(item: move h)` fixes
    /// `A` from `h` and still refuses a `Hold[(Pending, Int)]` as a `Hold[(dynamic Tag, A)]`. A literal's own type bound to a
    /// parameter is no type to judge against; the binding it reaches decides (D-1135).
    fn rejudged(&self, declared: &Type, bound: &BTreeMap<String, Type>) -> (Type, bool) {
        let now = self.subst(declared, bound);
        let judge = self.judged_now(declared, bound, &now) && !Self::holds_literal(&now);
        (now, judge)
    }

    /// Does a type mention a string literal's own type, which only a literal has (6.6)?
    fn holds_literal(t: &Type) -> bool {
        let s = strip(t);
        if is_strlit(s) || *s == interp() {
            return true;
        }
        match s {
            Type::Optional(i) => Self::holds_literal(i),
            Type::Tuple(xs) => xs.iter().any(Self::holds_literal),
            Type::Record(fs) => fs.iter().any(|(_, x)| Self::holds_literal(x)),
            Type::Named(n) => n.args.iter().any(Self::holds_literal),
            _ => false,
        }
    }

    /// The type an argument or field is inferred against: `declared` with `bound` applied. A parameter still unbound that
    /// is spelt as one of this body's own is renamed for the inference, so a value nested in the argument does not read
    /// it as the body's rigid one (D-1135).
    fn expected_of(&self, declared: &Type, bound: &BTreeMap<String, Type>) -> Type {
        let clash: Vec<String> = Self::tparams_of(declared).into_iter().filter(|p| !bound.contains_key(p) && self.tparams_in_scope.contains(p)).collect();
        if clash.is_empty() {
            return self.subst(declared, bound);
        }
        let mut with = bound.clone();
        for p in clash {
            with.insert(p.clone(), Type::TypeParam(format!("{p}'")));
        }
        self.subst(declared, &with)
    }

    /// A conversion judged while its target still holds a free type parameter is not `expect`ed, but each position where
    /// the value becomes `dynamic I` is judged as `expect` judges it (9.5; D-1135): the interface, when `I`'s own
    /// arguments are fixed, and for a value made rather than lent its linearity (X-880) and whether its destruction, or a
    /// boxed closure's, may block (X-875, X-881). `charge_boxing` charges the allocation; a port of checker/typer.py
    /// `free_dynamic_checks`.
    fn free_dynamic_checks(&mut self, have: &Type, want: &Type, tok: &Token, what: &str, lent: bool) {
        for (h, w) in &dynamic_positions(have, want) {
            let Type::Dynamic(iface) = strip(w) else { continue };
            if !has_free(&Type::Named(iface.clone())) && self.dynamic_conversion_refused(h, w, tok, what) {
                return;
            }
            if !lent && !matches!(strip(h), Type::Dynamic(_)) {
                if self.linear_dynamic_refused(h, w, tok, what) {
                    return;
                }
                self.dynamic_drop_blocks(h, w, tok, what);
            }
        }
        if !lent {
            for (h, w) in callable_boxings(have, want) {
                self.dynamic_fn_drop_blocks(&h, &w, tok, what);
            }
        }
    }

    fn expect_type(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) {
        self.dc.check_linear_instantiation(want, &self.linear_in_scope, tok);
        if self.web_local_path_literal(have, want, tok, what) { return; }
        let mut target = strip(want);
        while let Type::Optional(inner) = target { target = strip(inner); }
        if boxes_callable(have, want) {
            self.eff.add("alloc", "proved", Some(tok)); // X-761: explicit callable boxing at its creation site.
        }
        if is_strlit(strip(have)) && (target == &string() || matches!(target, Type::Refined { base, .. } if base.as_type() == string())) {
            self.eff.add("alloc", "proved", Some(tok)); // X-780: contextual literals create owned text.
        }
        // one conversion rule at every position a value becomes `dynamic I` (9.5; D-970, X-880): the value itself, inside
        // an optional, a tuple element or a record field
        // A loan (a read or editable parameter's argument) makes no value and drops nothing, so of the conversion's checks
        // only the interface check applies there (X-883): not linearity (X-880), X-875 or X-881.
        let lent = std::mem::replace(&mut self.lending, false);
        let lent_place = std::mem::replace(&mut self.lending_place, false);
        let positions = dynamic_positions(have, want);
        if lent && lent_place && !positions.is_empty() && crate::literals::nested_in_aggregate(have, want) && positions.iter().any(|(h, w)| strip(h) != strip(w)) {
            // DQ5 (X-894; D-996): a loan makes no new value, so it converts only where the value itself becomes `dynamic I`
            // (injected into an optional too); an element of a lent tuple or record, or the inside of a lent optional,
            // keeps its own representation
            let names = diagnostic_types(&[have, want]);
            self.typ("E-TYP-040", format!("{what} has type {}, expected {}: a lent value converts to `dynamic` only as a whole; inside a tuple, record or optional it cannot, since a loan makes no new value. Pass a fresh value, which converts where it is made (9.5)", names[0], names[1]), tok, &names[1], &names[0], what, "LANG-09-07");
            return;
        }
        for (h, w) in &positions {
            // a class value, or a bounded `T`'s, made an owned `dynamic I` is boxed: the creation allocates (Appendix C.3;
            // X-117; D-88)
            if matches!(w, Type::Dynamic(_)) && matches!(strip(h), Type::Named(_) | Type::Refined { .. } | Type::TypeParam(_)) {
                self.eff.add("alloc", "proved", Some(tok));
            }
        }
        for (h, w) in &positions {
            if self.dynamic_conversion_refused(h, w, tok, what) {
                return;
            }
            if !lent && !matches!(strip(h), Type::Dynamic(_)) {
                if self.linear_dynamic_refused(h, w, tok, what) {
                    return;
                }
                self.dynamic_drop_blocks(h, w, tok, what);
            }
        }
        if !lent {
            for (h, w) in callable_boxings(have, want) {
                self.dynamic_fn_drop_blocks(&h, &w, tok, what);
            }
        }
        if matches!(strip(want), Type::Dynamic(_)) && matches!(strip(have), Type::TypeParam(_)) {
            return; // The bound proved the explicit boxing conversion above (9.5).
        }
        // every conversion is judged here, as converted; a class value is never `assignable` to a `dynamic I` (X-882)
        let judged = if !positions.is_empty() { converted(have, want) } else { have.clone() };
        let (ok, why) = assignable(&judged, want);
        let hs = strip(have).clone();
        let ws = strip(want).clone();
        // an optional's value converts as the value does
        let wi_ = match &ws {
            Type::Optional(inner) => strip(inner).clone(),
            other => other.clone(),
        };
        // (a literal's exact interval that does not fit is E-REF-001, below)
        if ok != Some(true) {
            if let (Type::Refined { base, kind, .. }, Type::Named(wn)) = (&hs, &wi_) {
                if kind != "exact" && base != wn && self.is_int(&hs) && self.is_int(&wi_) {
                    self.narrowing_refused(have, want, tok, what, Some(&wi_));
                    return;
                }
            }
        }
        if ok.is_none() {
            if let Type::Refined { .. } = &ws {
                if self.is_int(&ws) && self.is_int(&hs) {
                    let hi_ = self.interval_of(&hs);
                    let wi = self.interval_of(&ws);
                    if let (Some(hi_), Some(wi)) = (hi_, wi) {
                        if wi.0 <= hi_.0 && hi_.1 <= wi.1 {
                            return;
                        }
                        let status = iv::classify(hi_, wi);
                        self.ref_(
                            "E-REF-001",
                            format!("{what} has interval {}, which is not within {} ({status}); validate it or widen the declared type", Self::show_iv(Some(hi_)), ws.show()),
                            tok,
                            status,
                            &ws.show(),
                            &Self::show_iv(Some(hi_)),
                            "",
                        );
                        return;
                    }
                }
            }
            if let Type::Refined { base: wb, lo: wlo, hi: whi, kind: wk } = &ws {
                if wk == "length" || wk == "scalars" {
                    if let Type::Refined { base: hb, lo: hlo, hi: hhi, kind: hk } = &hs {
                        let base_ok = hb == wb || is_strlit(&hs);
                        let lo_ok = wlo.is_none() || (hlo.is_some() && hlo.unwrap() >= wlo.unwrap());
                        let hi_ok = whi.is_none() || (hhi.is_some() && hhi.unwrap() <= whi.unwrap());
                        if hk == wk && base_ok && lo_ok && hi_ok {
                            return;
                        }
                    }
                    self.ref_("E-REF-001", format!("{what} is not proved to satisfy {}: the domain has no {wk} facts (unknown); validate it", ws.show()), tok, "unknown", &ws.show(), "?", "");
                    return;
                }
            }
            if let Some((ha, wa)) = self.nested_unproved(&hs, &ws) {
                self.ref_(
                    "E-REF-001",
                    format!("{what} has type {}, whose type argument {} is not proved within {} (unproved): a refinement inside a type argument is proved like the type itself (6.3); validate each element", hs.show(), ha.show(), wa.show()),
                    tok,
                    "unproved",
                    &wa.show(),
                    "?",
                    "",
                );
                return;
            }
        }
        if ok == Some(false) {
            let shown_types = diagnostic_types(&[have, want]);
            let shown = if is_strlit(have) { "a string literal".to_string() } else { shown_types[0].clone() };
            let wanted = &shown_types[1];
            if let Type::Refined { lo, hi, kind, .. } = have {
                if kind == "exact" && why.contains("interval") {
                    let (l, h) = (lo.unwrap(), hi.unwrap());
                    self.ref_("E-REF-001", format!("literal {l} does not fit {}: {why}", want.show()), tok, "violated", &want.show(), &format!("[{l}, {h}]"), "");
                    return;
                }
            }
            let rule = if closure_conflict(have, want) {
                "LANG-08-04"
            } else if strip(have).is_optional() || strip(want).is_optional() {
                "LANG-06-08"
            } else {
                "LANG-06-01"
            };
            self.typ("E-TYP-040", format!("{what} has type {shown}, expected {wanted}: {why}{}", map_literal_hint(have, want, tok)), tok, wanted, &shown, what, rule);
        }
    }

    /// A refined type argument of `want` that the matching argument of `have` is not proved to satisfy (6.3, X-514;
    /// D-465): the pair, or none. A refinement inside a type argument is proved like the type itself, and a value no
    /// literal built is never proved element by element.
    fn nested_unproved(&self, have: &Type, want: &Type) -> Option<(Type, Type)> {
        let (hs, ws) = (strip(have), strip(want));
        match (hs, ws) {
            (hs, Type::Refined { kind, .. }) if matches!(kind.as_str(), "range" | "scalars" | "length") && known(hs) && assignable(hs, ws).0.is_none() => Some((hs.clone(), ws.clone())),
            (Type::Optional(a), Type::Optional(b)) => self.nested_unproved(a, b),
            (a, Type::Optional(b)) => self.nested_unproved(a, b),
            (Type::Record(xs), Type::Record(ys)) => xs.iter().find_map(|(k, x)| ys.iter().find(|(l, _)| k == l).and_then(|(_, y)| self.nested_unproved(x, y))),
            (Type::Tuple(xs), Type::Tuple(ys)) => xs.iter().zip(ys.iter()).find_map(|(a, b)| self.nested_unproved(a, b)),
            (Type::Named(h), Type::Named(w)) if (h.name == w.name && h.package == w.package && h.origin == w.origin) && h.args.len() == w.args.len() => {
                for (a, b) in h.args.iter().zip(w.args.iter()) {
                    let (a2, b2) = (strip(a), strip(b));
                    if matches!(b2, Type::Refined { kind, .. } if kind == "range" || kind == "scalars" || kind == "length") && known(a2) && assignable(a2, b2).0.is_none() {
                        return Some((a2.clone(), b2.clone()));
                    }
                    if let Some(r) = self.nested_unproved(a, b) {
                        return Some(r);
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// DQ2 (X-889, X-894; D-1008, D-1004): when the expected type, or any branch, is `dynamic I`, a join is `dynamic I` in
    /// any order; with several `dynamic` branches it is the one every other grants (an upcast). None when no branch is
    /// `dynamic`, or no such `dynamic I` exists (the branches are then judged as before).
    fn dynamic_join(&self, types: &[(Type, Token)], expected: Option<&Type>) -> Option<Type> {
        fn unwrap(t: &Type) -> &Type {
            match strip(t) {
                Type::Optional(i) => strip(i),
                s => s,
            }
        }
        let dyns: Vec<NamedT> = types.iter().filter(|(t, _)| known(t)).filter_map(|(t, _)| match unwrap(t) { Type::Dynamic(i) => Some(i.clone()), _ => None }).collect();
        if dyns.is_empty() {
            return None; // branches of classes alone join as before, and convert where the join is used
        }
        let exp = expected.filter(|e| known(e)).map(unwrap);
        let target = match exp {
            Some(Type::Dynamic(i)) => i.clone(),
            _ => dyns.iter().find(|c| dyns.iter().all(|d| self.grants(d, c, &[])))?.clone(),
        };
        let optional = types.iter().any(|(t, _)| known(t) && matches!(strip(t), Type::Optional(_))) || expected.map_or(false, |e| matches!(strip(e), Type::Optional(_)));
        Some(if optional { Type::Optional(Box::new(Type::Dynamic(target))) } else { Type::Dynamic(target) })
    }

    pub fn unify_branches(&mut self, types: &[(Type, Token)], what: &str, expected: Option<&Type>) -> Type {
        let values: Vec<_> = types.iter().map(|(t, tok)| (crate::future_effects::forget_local_cleanup(t), tok.clone())).collect();
        let types = values.as_slice();
        if let Some(joined) = self.dynamic_join(types, expected) {
            // each branch converts where it is produced, with every check of the conversion rule (9.5)
            for (t, tok) in types {
                if known(t) && *t != never() {
                    self.expect_type(t, &joined, tok, what);
                }
            }
            return joined;
        }
        let mut result: Option<Type> = None;
        for (t, tok) in types {
            if !known(t) || *t == never() {
                continue;
            }
            let t = if is_interp(t) { string() } else { t.clone() };
            let r = match &result {
                None => {
                    result = Some(t);
                    continue;
                }
                Some(r) => r.clone(),
            };
            if t == r {
                result = Some(carry_failures(&r, &t, true, false, false));
                continue;
            }
            if let Some(hull) = parts_hull(&r, &t) {
                result = Some(hull); // a tuple's or record's integer parts join by the hull too (D-2570)
                continue;
            }
            // LR 6.3/6.10: branch values join by the hull of their intervals.
            if let (Some(rb), Some(tb)) = (int_bounds(&r), int_bounds(&t)) {
                if core_name(&r) == core_name(&t) {
                    let base = match &r {
                        Type::Refined { base, .. } => base.clone(),
                        Type::Named(base) => base.clone(),
                        _ => unreachable!(),
                    };
                    let (lo, hi) = (rb.0.min(tb.0), rb.1.max(tb.1));
                    result = Some(if Some((lo, hi)) == int_types(&base.name) { Type::Named(base) } else {
                        Type::Refined { base, lo: Some(lo), hi: Some(hi), kind: "range".into() }
                    });
                    continue;
                }
            }
            if is_strlit(&r) && (t == string() || t == string_view() || is_strlit(&t)) {
                if !is_strlit(&t) {
                    result = Some(t);
                }
                continue;
            }
            if is_strlit(&t) && (r == string() || r == string_view()) {
                continue;
            }
            if t == null_t() && !strip(&r).is_optional() {
                result = Some(optional(r));
                continue;
            }
            if r == null_t() && !strip(&t).is_optional() {
                result = Some(optional(t));
                continue;
            }
            if let Type::Optional(ti) = strip(&t) {
                if !strip(&r).is_optional() && assignable(&r, ti).0 == Some(true) {
                    result = Some(t.clone());
                    continue;
                }
            }
            // past this point the branches differ by more than a hull: an exact literal inside one never stands for the
            // other's value, so the joined type keeps its base (6.3, 6.10; D-3052)
            let (ok, _) = assignable(&t, &r);
            if ok == Some(true) {
                result = Some(crate::literals::int_parts(&r, true));
                continue;
            }
            let (ok2, _) = assignable(&r, &t);
            if ok2 == Some(true) {
                result = Some(crate::literals::int_parts(&t, true));
                continue;
            }
            if ok == Some(false) {
                if closure_conflict(&t, &r) && dynamic_covers(expected, &t) && dynamic_covers(expected, &r) {
                    continue; // `dynamic fn` is the one position two lambdas may join (8.4)
                }
                let rule = if closure_conflict(&t, &r) { "LANG-08-04" } else { "LANG-06-01" };
                let names = diagnostic_types(&[&t, &r]);
                self.typ("E-TYP-040", format!("{what} yields {} where the other branches yield {}", names[0], names[1]), tok, &names[1], &names[0], what, rule);
            } else {
                result = Some(crate::literals::int_parts(&r, true));
            }
        }
        if let Some(r) = result.as_mut() {
            for (t, _) in types {
                *r = self.with_closure(r, t);
                if known(t) && *t != never() { *r = carry_failures(r, t, true, false, false); }
            }
        }
        if let Some(r) = result.as_ref() {
            let target = expected.filter(|t| known(t) && !has_free(t)).unwrap_or(r);
            for (t, tok) in types { self.check_static_source(t, target, tok, "branch result"); }
        }
        result.unwrap_or_else(|| unknown("branches"))
    }

    // ---- expressions ------------------------------------------------------------------
    pub fn infer_c(&mut self, c: C<'a>, env: &Env, expected: Option<&Type>) -> Type {
        match c {
            C::T(_) => unknown(""),
            C::N(n) => self.infer(Some(n), env, expected),
        }
    }

    pub fn infer(&mut self, node: Option<N<'a>>, env: &Env, expected: Option<&Type>) -> Type {
        TYPED.with(|c| c.set((c.get().0 + 1, c.get().1)));
        if self.unresolved_args > 0 {
            if let Some(n) = node {
                self.typed_count += 1;
                self.typed_order.insert(n.id(), self.typed_count);
            }
        }
        let incoming = self.carried.clone();
        let mut saved_borrows = std::mem::take(&mut self.temporary_borrows);
        // Only function values consult this context. Keep its saved state small across recursive inference.
        let storage_expected = expected.filter(|t| matches!(strip(t), Type::Fn { .. })).map(|t| Box::new(t.clone()));
        let saved_storage_expected = std::mem::replace(&mut self.storage_expected, storage_expected);
        let ops = node.map(|n| self.test_region(n)).unwrap_or_default();
        let mut t = if ops.is_empty() {
            self.infer_raw(node, env, expected)
        } else {
            // unproved `Int` arithmetic in a test body is a checked region with an implied `or fail` (14, 6.4; X-345)
            let first = *ops.iter().next().unwrap();
            self.regions.push((ops, Vec::new(), false));
            let t = self.infer_raw(node, env, expected);
            let (_, checked, _) = self.regions.pop().unwrap();
            if let Some(op) = checked.first() {
                self.eff.add("fail", "proved", Some(op));
                self.unwind_point(op, "or fail", env, None);
                if self.defer_depth > 0 {
                    self.def_err("E-DEF-001", "failing arithmetic inside a deferred block: there is no outcome to propagate to (12.1)".into(), op, "or fail", "LANG-12-01");
                }
                self.implied_regions.insert(first);
            }
            t
        };
        t = self.complete_future_values(t);
        if let Some(n) = node {
            if self.test_body && (n.name() == "postfixExpr" || n.name() == "markerExpr") && !self.consumed_ops.contains(&n.id()) {
                t = self.implied_or_fail(n, t, env);
            }
        }
        // a call whose arguments do not fix its type arguments, with no expected type to fix them (6.10): a proved
        // inference failure, repaired by annotating the receiving binding
        if let (Type::Unknown(why), None, Some(n)) = (&t, expected, node) {
            if why == "generic result" && !self.branch_target {
                // each enclosing expression node sees the same result; the record is kept once per line and message
                let tok = ftok(n);
                // a literal's call names its type after the standard alias: `[]` is List's, `[:]` Map's (6.2; D-2821)
                let span = if tok.text == fortis_diag::STANDARD_ALIAS { n.tokens().get(2).map(|t| t.text.clone()).unwrap_or_else(|| tok.text.clone()) } else { tok.text.clone() };
                self.typ("E-TYP-160", "the type arguments of this call are not fixed by its arguments; annotate the receiving binding (6.10)".to_string(), tok, "an annotated binding", "uninferred type arguments", &span, "LANG-06-11");
            }
        }
        if let Some(n) = node {
            self.dc.check_linear_instantiation(&t, &self.linear_in_scope, ftok(n));
            self.dc.check_keys(&t, ftok(n), None, true);
            self.check_stored_type(&t, ftok(n), false);
        }
        if let Some(n) = node { self.literal_reading(n, expected, &t); }
        if let (Some(nt_), Some(n)) = (self.node_types.as_mut(), node) {
            nt_.insert(n.id(), t.clone());
        }
        if let Some(n) = node {
            if self.temporary_value(Some(n), Some(&t)) { self.temporary_values.insert(n.id()); }
            self.note_temporary(n, &t); // a fresh value is a statement temporary until handed on (R28)
        }
        if self.borrows_value(&t) { saved_borrows.append(&mut self.temporary_borrows); }
        self.temporary_borrows = saved_borrows;
        self.storage_expected = saved_storage_expected;
        if known(&t) && !has_free(&t) && !self.carries_onward(&t) {
            // End only this expression's carried operand loans (D-709, D-720).
            let expired: Vec<_> = self.carried.iter().filter(|l| !incoming.iter().any(|old| Rc::ptr_eq(l, old))).cloned().collect();
            self.own.loans.retain(|l| !expired.iter().any(|old| Rc::ptr_eq(l, old)));
            self.carried.retain(|l| incoming.iter().any(|old| Rc::ptr_eq(l, old)));
        }
        t
    }

    fn infer_raw(&mut self, node: Option<N<'a>>, env: &Env, expected: Option<&Type>) -> Type {
        // Grammar wrappers still pass through `infer`, which records every node's
        // type and loan facts. Keep the larger compound-operation frame off this
        // common recursive path so sources within the nesting quota fit (D-762).
        if let Some(n) = node {
            let kids = n.kids();
            if kids.len() == 1 && matches!(n.name(),
                "constExpr" | "expr" | "exprStmt" | "coalesceExpr" | "orExpr" | "andExpr" |
                "bitOrExpr" | "bitXorExpr" | "bitAndExpr" | "shiftExpr" | "additiveExpr" |
                "multiplicativeExpr" | "equalityExpr" | "relationalExpr" | "asExpr" | "unaryExpr") {
                return self.infer_c(kids[0], env, expected);
            }
        }
        self.infer_compound(node, env, expected)
    }

    #[inline(never)]
    fn infer_compound(&mut self, node: Option<N<'a>>, env: &Env, expected: Option<&Type>) -> Type {
        let node = match node {
            Some(n) => n,
            None => return unknown(""),
        };
        let n = node.name();
        let kids = node.kids();
        match n {
            "constExpr" if kids.len() > 1 => return self.const_arith(&kids, env),
            "constExpr" | "expr" | "exprStmt" => return self.infer_c(kids[0], env, expected),
            "constTerm" => return self.const_term(node, env, expected),
            "outcomeExpr" => return self.outcome(node, env, expected),
            "coalesceExpr" => {
                if kids.len() == 1 {
                    return self.infer_c(kids[0], env, expected);
                }
                return self.coalesce_expr(node, &kids, env);
            }
            "orExpr" | "andExpr" => {
                if kids.len() == 1 {
                    return self.infer_c(kids[0], env, expected);
                }
                let mut cur = self.facts.clone();
                // the state after each operand: the expression may end there (D-73)
                let mut exits: Vec<Facts> = vec![];
                let opt = kids[1].tok().unwrap().text.clone();
                let mut first = true;
                for k in kids.iter().step_by(2) {
                    let pre = cur.clone();
                    self.facts = cur.clone();
                    // the first operand always runs; each later one is skipped when an earlier operand decides (5.7)
                    let skip_own = if first { None } else { Some(self.own.copy()) };
                    let t = self.infer_c(*k, env, None);
                    cur = self.facts.clone();
                    exits.push(cur.clone());
                    if known(strip(&t)) && core_name(strip(&t)) != Some("Bool") {
                        let names = diagnostic_types(&[&t, &boolean()]);
                        self.typ("E-TYP-040", format!("`{opt}` operand has type {}, expected {}", names[0], names[1]), ctok(*k), &names[1], &names[0], &opt, "LANG-06-01");
                    }
                    if n == "andExpr" {
                        let before = self.nrecords();
                        self.facts = pre; // narrowing re-reads the operand from its own start (D-73)
                        cur = self.narrow(k.node().unwrap(), env).0;
                        self.truncate_records(before);
                    } else if n == "orExpr" {
                        // R12 (6.3; X-1402): the next operand runs where this one was false; a null test narrows nothing
                        let before = self.nrecords();
                        self.facts = pre;
                        self.or_depth += 1;
                        let (yes, no, _) = self.narrow(k.node().unwrap(), env);
                        self.or_depth -= 1;
                        cur = Self::overlay(&cur, if iv::fault("or-rhs-true") { &yes } else { &no }); // v1.0's state, the first cut's facts
                        self.truncate_records(before);
                    }
                    if let Some(skip) = &skip_own {
                        self.join_conditional(skip); // a consume on the skipped operand is one path only (7.4, 10.1)
                    }
                    first = false;
                }
                // D-73: the operands' effects stay (an `editable` argument in the right operand invalidates its place);
                // the state after the expression is the join of the states where it can end
                self.facts = Facts::join_all(&exits);
                return boolean();
            }
            "bitOrExpr" | "bitXorExpr" | "bitAndExpr" | "shiftExpr" | "additiveExpr" | "multiplicativeExpr" => {
                if kids.len() == 1 {
                    return self.infer_c(kids[0], env, expected);
                }
                let mut t = self.infer_c(kids[0], env, None);
                let mut acc_iv: Option<iv::Interval> = None; // an arithmetic newtype's interval so far (6.9, X-1404)
                let mut lf = self.fine_of(kids[0].node(), &t);
                let mut i = 1;
                while i < kids.len() {
                    let r = self.infer_c(kids[i + 1], env, None);
                    if i == 1 {
                        t = self.literal_beside(kids[0], &t, &r);
                        lf = self.fine_of(kids[0].node(), &t);
                    }
                    let r = self.literal_beside(kids[i + 1], &r, &t);
                    let rf = self.fine_of(kids[i + 1].node(), &r);
                    let op = kids[i].tok().unwrap().clone();
                    let lnode = if i == 1 { Some(kids[0]) } else { None };
                    if let Some(nt_) = self.newtype_arith(&op, &t, &r, lnode, Some(kids[i + 1]), acc_iv) {
                        acc_iv = if known(&nt_) { self.nt_result_iv } else { None };
                        t = nt_;
                        lf = None; // a newtype's interval is acc_iv's, never the first cut's (X-1402)
                        if i + 2 >= kids.len() {
                            if let Some(span) = Self::expr_span(C::N(node)) {
                                match acc_iv {
                                    Some(a) => { self.nt_ivs.insert(span, a); }
                                    // no interval this time: an earlier typing's does not stand
                                    None => { self.nt_ivs.remove(&span); }
                                }
                            }
                        }
                        i += 2;
                        continue;
                    }
                    acc_iv = None;
                    let before = self.nrecords();
                    let family = core_name(strip(&t)).filter(|n| crate::types::has_families(n)).map(str::to_string);
                    let left = t.clone();
                    self.last_fine = None;
                    t = self.arith_fine(&op, &t, &r, lf, rf);
                    lf = self.last_fine.or_else(|| self.interval_of(&t));
                    if self.nrecords() > before {
                        if let Some(c) = self.decimal_correction(node, i, &left, &r) {
                            self.dc.records.last_mut().unwrap().correction = Some(c);
                        }
                    }
                    if kids.len() == 3 && family.is_some() && self.nrecords() > before && self.dc.records.last().map_or(false, |x| x.code == "E-REF-002") {
                        if let Some(c) = self.checked_alternative(node, &op, family.as_deref().unwrap_or("Int")) {
                            self.dc.records.last_mut().unwrap().correction = Some(c);
                        }
                    }
                    i += 2;
                }
                if let Some(f) = lf {
                    if Some(f) != self.interval_of(&t) {
                        self.fine_iv.insert(node.id(), f);
                    }
                }
                return t;
            }
            "equalityExpr" | "relationalExpr" => {
                if kids.len() == 1 {
                    return self.infer_c(kids[0], env, expected);
                }
                let want = if n == "equalityExpr" { self.equality_context(kids[0], kids[2], env) } else { None };
                let l = self.infer_c(kids[0], env, want.as_ref());
                // `s == Error`: the right operand is expected to have the left operand's enum (9.7, X-345)
                let mut want = self.enum_operand(&l);
                if n == "equalityExpr" {
                    // an owned list or map comparison supplies its element context (X-818, X-1415)
                    if let Type::Named(list) = strip(&l) {
                        if list.package.is_empty() && (list.name == "List" || list.name == "Map") { want = Some(strip(&l).clone()); }
                    }
                }
                let r = self.infer_c(kids[2], env, want.as_ref());
                if n == "equalityExpr" {
                    self.note_compared_variant(kids[0]);
                    self.note_compared_variant(kids[2]);
                }
                let op = kids[1].tok().unwrap().clone();
                if !self.newtype_compare(&op, &l, &r, kids[0], kids[2]) {
                    self.compare(&op, &l, &r); // a fresh operand is read, then destroyed with the statement (D-937, R28)
                }
                return boolean();
            }
            "rangeExpr" => {
                for k in kids.iter().step_by(2) {
                    let t = self.infer_c(*k, env, None);
                    if known(strip(&t)) && int_bounds(strip(&t)).is_none() {
                        let displays = diagnostic_types(&[&t, &named("Int")]);
                        self.typ("E-TYP-040", format!("range bound has type {}, expected an integer", displays[0]), ctok(*k), &displays[1], &displays[0], "range", "LANG-06-01");
                    }
                }
                return unknown("range");
            }
            "asExpr" => {
                if kids.len() == 1 {
                    return self.infer_c(kids[0], env, expected);
                }
                return self.conversion(node, env);
            }
            "unaryExpr" => {
                if let C::T(optok) = kids[0] {
                    let op = optok.text.clone();
                    let operand_records = self.dc.records.len();
                    let t = self.infer_c(kids[1], env, if op == "-" { expected } else { None });
                    let s = strip(&t).clone();
                    if op == "!" {
                        if known(&s) && core_name(&s) != Some("Bool") {
                            let names = diagnostic_types(&[&t, &boolean()]);
                            self.typ("E-TYP-040", format!("`!` operand has type {}, expected {}", names[0], names[1]), ctok(kids[1]), &names[1], &names[0], "!", "LANG-06-01");
                        }
                        return boolean();
                    }
                    if op == "-" {
                        self.last_fine = None;
                        let nt_ = self.negated_type(optok, kids[1], &t);
                        if let Some(f) = self.last_fine {
                            if Some(f) != self.interval_of(&nt_) {
                                self.fine_iv.insert(node.id(), f);
                            }
                        }
                        return nt_;
                    }
                    if op == "await" {
                        return self.await_(optok, kids[1], env, &t, &s, operand_records);
                    }
                }
                return self.infer_c(kids[0], env, expected);
            }
            "markerExpr" => return self.marker(node, env),
            "postfixExpr" => return self.postfix_chain(node, env, expected),
            "primaryExpr" => return self.primary(node, env, expected),
            "literal" => {
                let tk = node.tokens()[0];
                if tk.kind == Kind::Str && tk.text.contains("${") {
                    self.check_interpolation(tk, env);
                    self.eff.add("alloc", "proved", Some(tk));
                }
                if tk.kind.as_str() == "DEC" && crate::effects::lowering_allocates("decimal_literal") {
                    self.eff.add("alloc", "proved", Some(tk));
                }
                let result = self.stamp_literal(literal_type(tk));
                let mut target = expected.map(strip);
                while let Some(Type::Optional(inner)) = target { target = Some(strip(inner)); }
                if let Some(target) = target {
                    if is_strlit(&result) && self.web_local_path_literal(&result, target, tk, "literal") { return target.clone(); }
                }
                if is_strlit(&result) && (target == Some(&string()) || matches!(target, Some(Type::Refined { base, .. }) if base.as_type() == string())) {
                    self.eff.add("alloc", "proved", Some(tk));
                }
                return result;
            }
            "place" => return self.place_type(node, env),
            "lambda" => return self.lambda_type(node, env, expected),
            "matchExpr" => return self.match_(node, env, expected, false),
            "ifExpr" => return self.if_expr(node, env, expected),
            "block" => {
                self.walk_block(node, env);
                return void();
            }
            "tupleLit" => return self.tuple_lit(node, env, expected),
            "recordLit" => return self.record_lit(node, &kids, env, expected),
            "argList" => {
                // the arguments of a call the checker could not resolve: every expression in them is typed with no
                // context, which proves nothing about what it expects (D-304)
                // Typing an argument types the expressions inside it, a nested unresolved call's own arguments among
                // them: one typed since this list began is not typed again, which doubled the work at each level (D-2387)
                self.unresolved_args += 1;
                let began = self.typed_count;
                for a in node.find_all("expr") {
                    if self.typed_order.get(&a.id()).is_some_and(|&at| at > began) {
                        continue;
                    }
                    self.infer(Some(a), env, None);
                    self.hand_on(Some(a)); // what an unresolved callee does with it is unknown (R28)
                }
                self.unresolved_args -= 1;
                if self.unresolved_args == 0 {
                    self.typed_order.clear();
                }
                return void();
            }
            _ => {}
        }
        for c in kids {
            if let C::N(k) = c {
                self.infer(Some(k), env, None);
            }
        }
        unknown(n)
    }

    /// `a ?? b` (6.8, 7.5, 7.9). Its own function, so that `infer_raw`'s frame stays small enough for a source nested
    /// to the quota (E-LIM-002).
    #[inline(never)]
    fn coalesce_expr(&mut self, node: N<'a>, kids: &[C<'a>], env: &Env) -> Type {
        let lts = kids[0].tokens();
        let span = match (lts.first(), lts.last()) {
            (Some(a), Some(b)) => Some(((a.line, a.col), (b.line, b.col))),
            _ => None,
        };
        let saved_left = std::mem::replace(&mut self.optional_left, span);
        let left = self.infer_c(kids[0], env, None);
        self.optional_left = saved_left;
        self.settle_element(); // `move p ?? …` moves `p` on every path; `copy p` is done (7.5; D-357)
        let after_left = self.facts.clone();
        let skip_own = self.own.copy(); // the fallback runs only when the left is null (5.7)
        let exp_r = if let Type::Optional(i) = strip(&left) { Some((**i).clone()) } else { None };
        let right = self.infer_c(kids[2], env, exp_r.as_ref());
        self.facts = after_left.join(&self.facts); // D-76: the fallback runs only when the left is null
        self.join_conditional(&skip_own);
        self.hand_on(kids[0].node()); // the result is one operand's value or the other's (R28)
        self.hand_on(kids[2].node());
        let ls = strip(&left).clone();
        if known(&ls) && !ls.is_optional() {
            self.typ("E-TYP-040", format!("`??` needs an optional left operand, got {}", ls.show()), ctok(kids[0]), "T?", &ls.show(), "??", "LANG-06-08");
            return unknown("");
        }
        let Type::Optional(i) = &ls else { return unknown("") };
        let rf = self.fine_type(kids[2].node(), &right);
        self.expect(&rf, i, ctok(kids[2]), "`??` fallback");
        let res = self.coalesce_result(i, &right, kids[0].node(), kids[2].node(), env);
        let lp = self.path_of_expr(kids[0].node());
        let left_n = kids[0].node().unwrap();
        let bare_owned = lp.is_some() && left_n.find("markerExpr").is_none() && self.is_bearing(i) && !i.is_loan() && self.lent_operand(Some(left_n), env).is_none();
        if lp.is_none() && !res.is_loan() && self.lent_operand(Some(left_n), env).is_none() {
            if let Some(ep) = self.unmarked_element(Some(left_n), i) {
                self.coalesced_places.insert(node.id(), ep); // `ts[0] ?? d`: a list's element is a place (7.2; D-2369)
            }
        }
        if let (true, Some(lp)) = (bare_owned, &lp) {
            if !res.is_loan() {
                // the left operand owns its value and the result is owned: in a position that takes ownership
                // (`let x = p ?? move d`) the result and `p` would own one value each, so the marker rule of
                // `let x = p` applies there (7.5; D-357); lent for a call or an interpolation, the value is a
                // read loan of `p`, as `p` is
                self.coalesced_places.insert(node.id(), lp.clone());
            } else if self.use_ok {
                // the result lends on the fallback path, so it is a loan of `p` on the other (7.3)
                let d = self.depth;
                let l = self.own.add_loan(lp, "alias", None, d, ctok(kids[0]).line);
                l.borrow_mut().nested = true;
                self.carried.push(l);
            }
        }
        // a fallback of the expression's own beside a lent left side: whatever receives the value owns the
        // fallback, and a loan drawn from it is a loan of that owner (7.9; D-366, D-369)
        let owned = self.owns_value(kids[2].node(), &right, env) || self.has_owned_part(kids[2].node());
        self.note_owned_part(node, &res, owned);
        res
    }

    #[inline(never)]
    fn tuple_lit(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let es = node.child_nodes("expr");
        let exp = expected.map(peel_optional);
        let mut items = Vec::new();
        let mut owned = false;
        let n_hand = self.handing.len();
        for (i, e) in es.into_iter().enumerate() {
            let child = match exp {
                Some(Type::Tuple(ts)) if i < ts.len() => Some(&ts[i]),
                _ => None,
            };
            let t = self.infer(Some(e), env, child);
            self.check_element_marker(e, &t, child, env);
            owned = owned || self.owns_value(Some(e), &t, env) || self.has_owned_part(Some(e));
            self.settle_element(); // a move in this element is consumed before the next one (D-159)
            self.hand_later(e);
            items.push(t);
        }
        self.hand_over(n_hand); // the tuple holds its items (D-881)
        let tt = Type::Tuple(items);
        self.note_owned_part(node, &tt, owned); // a tuple owns the parts beside its loans (7.9; D-366)
        tt
    }

    // ---- variant maps (LR 6.9; X-1173, D-1643) -------------------------------------------------------------------
    /// The core `VariantMap[E, V]` a variant-keyed literal is written for, through optional injection, or None.
    pub fn variant_map_expected(&self, expected: Option<&Type>) -> Option<Type> {
        let exp = peel_optional(expected?);
        match exp {
            Type::Named(n) if n.package.is_empty() && n.name == "VariantMap" && n.args.len() == 2 => {
                match self.decl_of(exp) {
                    Some(d) if !crate::decls::library_decl(&d) => None,
                    _ => Some(exp.clone()),
                }
            }
            _ => None,
        }
    }

    /// A variant-keyed literal where no `VariantMap[E, V]` is expected is E-TYP-040: its keys are variants of no enum
    /// the checker knows, so nothing checks them, and it would pass as any type (6.9; X-1173, D-1643). The HTTP kit's
    /// own `failures:` argument is the one exception, by declaration: its keys are errors, which the kit checks
    /// (typer/http.rs `http_check_failures`); any other aspect's argument is checked here (X-1182; D-1661).
    fn variant_map_unexpected(&mut self, node: N<'a>, expected: Option<&Type>) {
        if self.kit_argument.as_deref() == Some("failures") {
            self.kit_argument = None; // the argument's own literal only, never one nested in its values
            return;
        }
        let exp = expected.map(peel_optional);
        if exp.is_some_and(|t| !known(t)) {
            return; // a type the checker cannot see, reported where it is written
        }
        let shown = exp.map(|t| t.show()).unwrap_or_else(|| "no type".to_string());
        let brackets = match exp.map(strip) {
            Some(Type::Named(n)) if n.name == "Map" && n.package.is_empty() => "; a `Map` with variant keys is written with brackets, `[Found: 200]` (6.2)",
            _ => "",
        };
        self.typ(
            "E-TYP-040",
            format!("a variant map literal is written where a VariantMap[E, V] is expected, which gives its keys their enum; here {shown} is expected: annotate it, as `let statuses: VariantMap[Lookup, Int] = {{ Found: 200, NotFound: 404 }}` (6.9){brackets}"),
            node.tokens()[0],
            "VariantMap[E, V]",
            &shown,
            "variant map literal",
            "LANG-06-01",
        );
    }

    /// The variants of a variant map's key type in declaration order: none for a known type that is not an enum (a
    /// type parameter included), and None for a type the checker cannot see, whose name is reported where it is
    /// written.
    fn variant_names(&self, t: &Type) -> Option<Vec<String>> {
        if !known(strip(t)) {
            return None;
        }
        match self.decl_of(t) {
            Some(d) if d.kind == "unknown" => None,
            Some(d) if d.kind == "enum" => Some(d.variants.keys().cloned().collect()),
            _ => Some(Vec::new()),
        }
    }

    /// `{ Found: 200, NotFound: 404 }` where a `VariantMap[E, V]` is expected (LR 6.9; X-1173, D-1643). Each key
    /// names a variant of the enum `E` (else E-NAM-001), no key is written twice (E-TYP-070), every variant has an
    /// entry (else E-TYP-050, an entry left unbound as a constructor field is), and each value is a `V`. The literal
    /// is then a `VariantMap[E, V]`, so a read of it finds an entry for every variant. This covers an aspect's
    /// argument too, whose `E` is the target's result (the HTTP kit's `responses:`, which therefore names the
    /// `fallback:` variant as well).
    fn variant_map_literal(&mut self, node: N<'a>, ks: &[&Token], es: &[N<'a>], vm: &Type, env: &Env, constant: bool) -> Type {
        let Type::Named(n) = vm else { return vm.clone() };
        let (e_t, v_t) = (n.args[0].clone(), n.args[1].clone());
        let label = vm.show();
        let e_label = strip(&e_t).show();
        let variants = self.variant_names(&e_t);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for k in ks {
            match &variants {
                Some(vs) if !vs.contains(&k.text) => {
                    let mut cands = vs.clone();
                    cands.sort();
                    self.rec("E-NAM-001", format!("{e_label} has no variant `{}`: a key of {label} is a variant of {e_label} (6.9)", k.text), "LANG-04-08", k, Self::nam(&k.text, cands));
                }
                _ if seen.contains(&k.text) => {
                    self.typ("E-TYP-070", format!("`{}` is a key of this {label} twice: a variant map has one entry per variant (6.9)", k.text), k, "one entry per variant", &k.text, &k.text, "LANG-06-01");
                }
                _ => {}
            }
            seen.insert(k.text.clone());
        }
        let missing: Vec<String> = variants.iter().flatten().filter(|v| !seen.contains(*v)).cloned().collect();
        if !missing.is_empty() {
            let listed = missing.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", ");
            let word = if missing.len() > 1 { "variants" } else { "variant" };
            let first = node.tokens()[0];
            self.typ("E-TYP-050", format!("this {label} lacks an entry for {word} {listed}: a variant map has one entry per variant of {e_label} (6.9)"), first, &missing.join(", "), "absent", &label, "LANG-06-01");
        }
        // the HTTP kit's own `responses:` map, by declaration, has status numbers for its `HttpStatus` entries, which the
        // kit checks from 100 to 599 (typer/http.rs `http_check_responses`; X-1182, D-1646); every other variant map's
        // entries, an aspect's argument included, are `V`s (D-1661)
        let values = self.kit_argument.as_deref() != Some("responses");
        self.kit_argument = None; // the argument's own literal only, never one nested in its values
        let mut owned = false;
        let n_hand = self.handing.len();
        for (k, e) in ks.iter().zip(es.iter()) {
            let t = self.infer(Some(*e), env, if values { Some(&v_t) } else { None });
            if !constant {
                self.check_element_marker(*e, &t, Some(&v_t), env);
                owned = owned || self.owns_value(Some(*e), &t, env) || self.has_owned_part(Some(*e));
            }
            if values {
                self.expect(&t, &v_t, e.tokens()[0], &format!("the entry `{}` of {label}", k.text));
            }
            if !constant {
                self.settle_element();
                self.hand_later(*e);
            }
        }
        if constant {
            return vm.clone();
        }
        self.hand_over(n_hand); // the variant map holds its values, as a record holds its fields (D-934)
        self.note_owned_part(node, vm, owned);
        vm.clone()
    }

    #[inline(never)]
    fn record_lit(&mut self, node: N<'a>, kids: &[C<'a>], env: &Env, expected: Option<&Type>) -> Type {
        let mut ks: Vec<&Token> = kids.iter().filter(|k| k.is("ident")).map(|k| ctok(*k)).collect();
        if ks.is_empty() {
            ks = kids.iter().filter_map(|k| k.tok()).filter(|t| matches!(t.kind, Kind::Lower | Kind::Upper | Kind::Kw)).collect();
        }
        let es = node.child_nodes("expr");
        if ks.iter().any(|k| k.kind == Kind::Upper) {
            if let Some(vm) = self.variant_map_expected(expected) {
                return self.variant_map_literal(node, &ks, &es, &vm, env, false);
            }
            self.variant_map_unexpected(node, expected);
            for e in es {
                self.infer(Some(e), env, None);
                self.settle_element();
            }
            return unknown("variant map");
        }
        let exp = expected.map(peel_optional);
        let em: BTreeMap<&str, &Type> = match exp {
            Some(Type::Record(fs)) => fs.iter().map(|(k, t)| (k.as_str(), t)).collect(),
            _ => BTreeMap::new(),
        };
        let mut fields = Vec::new();
        let mut owned = false;
        let n_hand = self.handing.len();
        for (k, e) in ks.iter().zip(es.iter()) {
            let child = em.get(k.text.as_str()).copied();
            let t = self.infer(Some(*e), env, child);
            self.check_element_marker(*e, &t, child, env);
            owned = owned || self.owns_value(Some(*e), &t, env) || self.has_owned_part(Some(*e));
            self.settle_element();
            self.hand_later(*e);
            fields.push((k.text.clone(), t));
        }
        self.hand_over(n_hand); // the record holds its fields (D-934)
        let rt = Type::Record(fields);
        self.note_owned_part(node, &rt, owned); // a record owns the fields beside its loans (7.9; D-366)
        rt
    }

    fn await_(&mut self, optok: &Token, operand: C<'a>, env: &Env, t: &Type, s: &Type, operand_records: usize) -> Type {
        if self.defer_depth > 0 {
            self.def_err("E-DEF-001", "`await` inside a deferred block: `defer await` is not in v1 (12.1)".into(), optok, "await", "LANG-12-01");
        }
        for (gname, gdepth, gtok) in self.guards.clone() {
            if gdepth <= self.depth && env_lookup(env, &gname).is_some() && !self.own.is_moved(&gname) {
                let direct = env_lookup(env, &gname).is_some_and(|b| matches!(strip(&b.ty), Type::Named(n) if n.name == "MutexGuard"));
                let what = if direct { format!("the MutexGuard `{gname}`") } else { format!("the MutexGuard that `{gname}` holds") };
                self.rec(
                    "E-ASY-002",
                    format!("{what} (line {}) is live across this await: an exclusive guard may not be held across a suspension (12.3)", gtok.line),
                    "LANG-12-06",
                    optok,
                    Json::obj([("offending_statement", Json::str("await")), ("rule_reference", Json::str("12.3"))]),
                );
            }
        }
        self.obs_exit("cancellation", optok, &format!("the await at line {} (a cancellation point)", optok.line));
        self.pool_note_await(optok, operand.node());
        // the awaited value is consumed by the await, not live across it (X-123)
        let awaited = self.path_of_expr(operand.node());
        self.hand_on(operand.node()); // the awaited future is consumed (12.3; R28)
        self.unwind_point(optok, "await", env, awaited.as_deref());
        self.eff.add("suspend", "proved", Some(optok));
        // the future awaited here lends its temporaries no further, unless what it gives can still carry them (a
        // future, a task, a loan); another future's stay (D-31)
        let onward = match strip(t) {
            Type::Named(n) if ((n.package.is_empty() && n.name == "Future") || (n.package.is_empty() && n.name == "Task")) && !n.args.is_empty() => self.carries_onward(&n.args[0]),
            _ => false,
        };
        let ots: Vec<Token> = if onward { vec![] } else { match operand {
            C::N(n) => n.tokens().into_iter().cloned().collect(),
            C::T(t) => vec![t.clone()],
        } };
        if let (Some(a), Some(b)) = (ots.first(), ots.last()) {
            let (lo, hi) = ((a.line, a.col), (b.line, b.col));
            self.carried_temps.retain(|(tk, _)| !(lo <= (tk.line, tk.col) && (tk.line, tk.col) <= hi));
        }
        let keep_future = matches!(strip(t), Type::Named(n) if (n.package.is_empty() && n.name == "Future") && !n.args.is_empty() && self.loan_carrying(&n.args[0]));
        for l in self.carried.clone() {
            if self.own.has_loan(&l) && !keep_future {
                self.own.remove_loan(&l);
            }
        }
        let own = &self.own;
        self.carried.retain(|l| own.has_loan(l));
        if let Type::Named(n) = s {
            if ((n.package.is_empty() && n.name == "Future") || (n.package.is_empty() && n.name == "Task")) && !n.args.is_empty() {
                let ap = self.path_of_expr(operand.node());
                if let Some(ap) = &ap {
                    // awaiting consumes the future (12.3) or the task handle (12.5): the place must own it, and is moved
                    // (a loan or a Shared owns nothing to consume; a second await is a use after move; D-33)
                    let root = root_of(ap);
                    let lent = self.own.holders.get(&root).map(|h| h.borrow().owner.clone()).filter(|o| root_of(o) != root);
                    match lent {
                        Some(owner) => self.own_err(
                            "E-OWN-001",
                            format!("`await {ap}`: `{root}` holds a loan of `{owner}` and owns no future to consume (12.3)"),
                            ctok(operand),
                            ap,
                            "await of a loan",
                            "LANG-07-01",
                            "",
                        ),
                        None => self.use_place(Some(ap), ctok(operand), "move", env),
                    }
                    self.own.move_(ap);
                }
                if !self.dc.records[operand_records..].iter().any(|r| r.code.starts_with("E-OWN")) { self.import_future(s, optok, false); }
                self.consume(ap, ctok(operand).line, "awaited");
                return n.args[0].clone();
            }
        }
        if known(s) {
            self.typ("E-TYP-040", format!("`await` on {}, which is not a Future or a Task", t.show()), ctok(operand), "Future[T] or Task[T]", &t.show(), "await", "LANG-06-01");
        }
        unknown("await")
    }

    /// Whether `t` is an integer type, or an integer literal's, whose interval lies within `full`: a value that widens to
    /// the type of that range at a call (6.3, 6.13; X-1377). The Python checker's `fits`.
    fn fits(&self, t: &Type, full: (Int, Int)) -> bool {
        core_name(strip(t)).is_some_and(is_int_type) && self.interval_of(t).is_some_and(|i| full.0 <= i.0 && i.1 <= full.1)
    }

    /// `T.abs`, `T.min`, `T.max` and `T.clamp` (6.3, 6.4; X-1378): the value has the interval the function gives on its
    /// arguments' intervals, as a checked operation's success value has (`abs` clipped to `T`'s range); and `clamp` is
    /// total, so its call must prove its low bound at most its high bound, or it is `E-REF-002`, as `Array.set`'s index
    /// is (D-1891). An argument of another type, refused already, leaves the declared result. The Python checker's
    /// `integer_function` gives the same.
    fn integer_function(&mut self, owner: &str, sig: &Sig, arg_types: &[(Param, Type, Option<N<'a>>)], result: Type, tok: &Token) -> Type {
        let full = int_types(owner).unwrap();
        let mut spans: BTreeMap<String, iv::Interval> = BTreeMap::new();
        let mut low_at: Option<Token> = None;
        for p in &sig.params {
            let Some((_, t, e)) = arg_types.iter().find(|(ap, _, _)| ap.0 == p.0) else { return result };
            if !self.fits(t, full) {
                return result;
            }
            let Some(i) = self.interval_of(t) else { return result };
            spans.insert(p.0.clone(), (i.0.max(full.0), i.1.min(full.1)));
            if p.0 == "low" {
                low_at = e.map(|e| ftok(e).clone());
            }
        }
        let r = match sig.name.as_str() {
            "clamp" => {
                let (v, low, high) = (spans["value"], spans["low"], spans["high"]);
                if low.1 > high.0 {
                    let at = low_at.unwrap_or_else(|| tok.clone());
                    let status = if low.0 > high.1 { "violated" } else { "unproved" };
                    let shown = format!("low {}, high {}", Self::show_iv(Some(low)), Self::show_iv(Some(high)));
                    self.ref_("E-REF-002", format!("`{owner}.clamp` is not proved safe: its low bound may exceed its high bound ({shown}); give it bounds the checker can order, such as constants or refined types, or write `{owner}.max(low, {owner}.min(value, high))`"), &at, status, "low <= high", &shown, "");
                    return result;
                }
                (v.0.max(low.0).min(high.0), v.1.max(low.1).min(high.1))
            }
            "min" => (spans["a"].0.min(spans["b"].0), spans["a"].1.min(spans["b"].1)),
            "max" => (spans["a"].0.max(spans["b"].0), spans["a"].1.max(spans["b"].1)),
            _ => {
                let a = spans["a"];
                let r = if a.0 >= 0 { a } else if a.1 <= 0 { (-a.1, -a.0) } else { (0, (-a.0).max(a.1)) };
                // `abs` of MIN alone always fails: the declared result
                let Some(c) = iv::meet(r, full) else { return result };
                return match result {
                    Type::Named(mut n) if n.name == "Outcome" => {
                        n.args = vec![refined(nt(owner), Some(c.0), Some(c.1), "range")];
                        Type::Named(n)
                    }
                    other => other,
                };
            }
        };
        refined(nt(owner), Some(r.0), Some(r.1), "range")
    }

    /// The correction at a checked operation whose arguments its type does not contain, `Int.add(a, b)` on `UInt64`
    /// values (6.4, 6.13; D-2516): each such argument converted, `a as Int or fail`, in a `try` function. The ordinary
    /// call check refused each with `E-TYP-040`; the first of those records carries the edits for all of them, so that
    /// applying it fixes the call. None is offered where another record of the call would stay, or where `or fail` may
    /// not stand: outside a `try` function, in a lambda or in an interpolation hole (D-1893). The Python checker's
    /// `family_argument_correction`.
    fn family_argument_correction(&mut self, family: &str, before: usize, refused: &[N<'a>]) {
        if refused.is_empty() || !self.or_fail_offered() {
            return;
        }
        let (mut edits, mut at) = (Vec::new(), BTreeSet::new());
        for arg in refused {
            let Some(e) = Self::arg_expr(*arg) else { return };
            let toks: Vec<&Token> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
            let (Some(first), Some(last)) = (toks.first(), toks.last()) else { return };
            if first.line != last.line || e.find("markerExpr").is_some() {
                return;
            }
            let text = spelled(&toks);
            // a pun, `a` for `a: a` after a named argument, keeps its name (Antigravity's review of 10 December)
            let label = if toks.len() == 1 && self.punned.contains(&(first.line, first.col)) { format!("{text}: ") } else { String::new() };
            let operand = if postfix_shape(C::N(e)).is_some() { text } else { format!("({text})") };
            edits.push(crate::decls::edit(&self.dc.file, first.line, first.col, crate::decls::tok_end(last), &format!("{label}{operand} as {family} or fail")));
            at.insert((first.line, first.col));
        }
        let new = &self.dc.records[before.min(self.dc.records.len())..];
        if new.len() != at.len() || new.iter().any(|r| r.code != "E-TYP-040" || !at.contains(&(r.line, r.column))) {
            return;
        }
        let kind = if edits.len() == 1 { "convert the argument" } else { "convert the arguments" };
        self.dc.records[before].correction = Some(crate::decls::correction(kind, edits));
    }

    /// `a + b` as `Int.add(a, b) or fail` in a `try` function (Programme 7.1: the explicit checked alternative), and on
    /// another integer type with the checked family its own, `Int32.add(a, b) or fail` (X-1377).
    fn checked_alternative(&self, node: N<'a>, op: &Token, family: &str) -> Option<Json> {
        if !self.in_try || self.ctx.iter().any(|c| c == "lambda") {
            return None;
        }
        let f = match op.text.as_str() {
            "+" => "add",
            "-" => "sub",
            "*" => "mul",
            _ => return None,
        };
        let kids = node.kids();
        let toks: Vec<&Token> = node.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let (first, last) = (toks.first()?, toks.last()?);
        if first.line != last.line {
            return None;
        }
        // each operand as the source spells it, spliced from its own columns: re-joining tokens would rewrite the text
        // inside a string literal operand, and so the program's meaning (D-2013)
        let l = spelled(&kids[0].tokens());
        let r = spelled(&kids[2].tokens());
        let file = self.dc.file.clone();
        Some(crate::decls::correction("use the checked operation", vec![crate::decls::edit(&file, first.line, first.col, crate::decls::tok_end(last), &format!("{family}.{f}({l}, {r}) or fail"))]))
    }

    /// The explicit Decimal literal, conversion or checked handler for a refused operator (6.4). The text is the
    /// operand's own spelling, and `as Decimal` takes parentheses only where it would bind into the operand (5.6); the
    /// Python checker's `decimal_correction` gives the same edit. A correction is offered only where applying it fixes
    /// the operator (D-1893): the checked form `(a + b or fail)` only in a `try` function, and an operand's spelling
    /// only in a region; none in an interpolation hole, which may not handle an outcome (3.6).
    fn decimal_correction(&self, node: N<'a>, i: usize, left: &Type, right: &Type) -> Option<Json> {
        let (lb, rb) = (core_name(strip(left)), core_name(strip(right)));
        let kids = node.kids();
        let op = kids[i].tok()?;
        if ![lb, rb].contains(&Some("Decimal")) || !["+", "-", "*", "/", "%"].contains(&op.text.as_str()) || self.hole_depth > 0 {
            return None;
        }
        if lb == rb && !self.in_try {
            return None;
        }
        if lb != rb && !self.regions.last().is_some_and(|r| r.0.contains(&(op.line, op.col))) {
            return None;
        }
        let (toks, replacement) = if lb == rb {
            let toks = node.tokens();
            let text = spelled(&toks);
            (toks, format!("({text} or fail)"))
        } else if (lb == Some("Decimal") && rb.is_some_and(is_int_type)) || (rb == Some("Decimal") && lb.is_some_and(is_int_type)) {
            let operands = if lb == Some("Decimal") { &kids[i + 1..i + 2] } else { &kids[..i] };
            let toks: Vec<_> = operands.iter().flat_map(|c| c.tokens()).collect();
            let text = spelled(&toks);
            let shape = if operands.len() == 1 { postfix_shape(operands[0]) } else { None };
            let checked = operands.iter().any(|c| {
                c.tok().is_some_and(|t| self.checked_ops.contains(&(t.line, t.col)))
                    || region_operators(*c).iter().any(|op| self.checked_ops.contains(op))
            });
            let replacement = if checked {
                let inner = if shape == Some("parenthesised") && toks.len() > 2 { spelled(&toks[1..toks.len() - 1]) } else { text };
                format!("({inner} or fail) as Decimal")
            } else if toks.len() == 1 && toks[0].kind == Kind::Int { crate::literals::decimal_spelling(&text) }
            else if shape.is_some() { format!("{text} as Decimal") }
            else { format!("({text}) as Decimal") };
            (toks, replacement)
        } else { return None; };
        let (first, last) = (*toks.first()?, *toks.last()?);
        if first.line != last.line { return None; }
        Some(crate::decls::correction("use Decimal checked arithmetic", vec![crate::decls::edit(&self.dc.file, first.line, first.col, crate::decls::tok_end(last), &replacement)]))
    }

    /// An operand of a binary integer operator that is an unsuffixed integer literal, or `-` before one, takes the
    /// integer type of the other operand (6.4; X-591, D-2517): `b + 1` on an `Int8` is `Int8` arithmetic. A literal
    /// outside that type's range is E-REF-001, as in a binding. Any other operand keeps its type. checker/typer.py's
    /// `literal_beside`.
    pub fn literal_beside(&mut self, operand: C<'a>, t: &Type, other: &Type) -> Type {
        let v = match strip(t) {
            Type::Refined { base, lo: Some(lo), hi: Some(hi), kind } if kind == "exact" && lo == hi && base.name == "Int" && base.package.is_empty() && base.args.is_empty() => *lo,
            _ => return t.clone(),
        };
        let base = match strip(other) {
            Type::Named(n) => n.clone(),
            Type::Refined { base, .. } => base.clone(),
            _ => return t.clone(),
        };
        if !base.package.is_empty() || base.name == "Int" || !is_int_type(&base.name) {
            return t.clone();
        }
        let toks = operand.tokens();
        let literal = match toks.as_slice() {
            [one] if one.kind == Kind::Int => *one,
            [minus, one] if minus.text == "-" && one.kind == Kind::Int => *minus,
            _ => return t.clone(),
        };
        let (lo, hi) = int_types(&base.name).unwrap();
        if v < lo || v > hi {
            let shown = Type::Named(base.clone()).show();
            self.ref_("E-REF-001", format!("literal {v} does not fit {shown}: interval [{v}, {v}] is outside [{lo}, {hi}]"), literal, "violated", &shown, &format!("[{v}, {v}]"), "");
            return unknown("literal");
        }
        // the lowering reads each node's recorded type: the literal, and `-` before it, have the operand's type
        if let (Some(types), C::N(n)) = (self.node_types.as_mut(), operand) {
            fn retype(n: N<'_>, base: &NamedT, types: &mut HashMap<usize, Type>) {
                if let Some(Type::Refined { base: b, lo: Some(lo), hi: Some(hi), kind }) = types.get(&n.id()) {
                    if kind == "exact" && lo == hi && b.name == "Int" && b.package.is_empty() {
                        let w = *lo;
                        types.insert(n.id(), refined(base.clone(), Some(w), Some(w), "exact"));
                    }
                }
                for k in n.kids() {
                    if let C::N(m) = k {
                        retype(m, base, types);
                    }
                }
            }
            retype(n, &base, types);
        }
        refined(base, Some(v), Some(v), "exact")
    }

    // ---- arithmetic newtypes (6.9, X-1404) ------------------------------------------------------------------------

    /// (declaration, representation, base) of a newtype that derives `Arithmetic` (6.9, X-1404), else None. A core
    /// type has no package and is never one. The reference checker's `arith_newtype`.
    pub fn arith_newtype(&self, t: &Type) -> Option<(DeclRef<'a>, Type, NamedT)> {
        match strip(t) {
            Type::Named(n) if !n.package.is_empty() => self.dc.arithmetic_base(strip(t)),
            _ => None,
        }
    }

    /// The integer type a range or literal pattern reads a scrutinee as: an arithmetic newtype's representation (9.8,
    /// 6.9; X-1404), else the type itself.
    pub fn int_view(&self, t: &Type) -> Type {
        self.arith_newtype(t).map(|(_, rep, _)| rep).filter(|rep| int_bounds(rep).is_some()).unwrap_or_else(|| t.clone())
    }

    /// The first and last token positions of an expression, its parentheses taken off: every wrapper of one
    /// expression has its span, so an arithmetic newtype's interval is found under it (6.9, X-1404).
    pub fn expr_span(c: C<'a>) -> Option<(usize, usize, usize, usize)> {
        let all: Vec<&Token> = c.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let mut ts: &[&Token] = &all;
        while ts.len() >= 3 && ts[0].text == "(" && ts[ts.len() - 1].text == ")" && outer_parens(ts) {
            ts = &ts[1..ts.len() - 1];
        }
        let (first, last) = (ts.first()?, ts.last()?);
        Some((first.line, first.col, last.line, last.col))
    }

    /// The interval of an arithmetic newtype's operand (6.9, 6.3; X-1404): its place's fact, the interval the typer
    /// computed for it as an operation or a construction from a literal, or its representation's interval.
    pub fn nt_operand(&self, c: Option<C<'a>>, rep_iv: iv::Interval) -> iv::Interval {
        let Some(c) = c else { return rep_iv };
        let path = match c.node() {
            Some(n) if n.name() == "place" => Some(self.path_of_place(n)),
            Some(n) => self.path_of_expr(Some(n)),
            None => None,
        };
        if let Some(p) = path {
            return self.facts.ints.get(&p).copied().unwrap_or(rep_iv);
        }
        if let Some(i) = Self::expr_span(c).and_then(|s| self.nt_ivs.get(&s)) {
            return *i;
        }
        let mut ts: Vec<&Token> = c.tokens().into_iter().filter(|t| t.text != "(" && t.text != ")").collect();
        if ts.len() > 2 && ts[0].kind == Kind::Lower && ts[1].text == "." {
            ts.drain(..2);
        }
        if (ts.len() == 2 || ts.len() == 3) && ts[0].kind == Kind::Upper && ts[ts.len() - 1].kind == Kind::Int && (ts.len() == 2 || ts[1].text == "-") {
            let v = crate::literals::parse_int(&ts[ts.len() - 1].text);
            let v = if ts.len() == 3 { -v } else { v };
            if rep_iv.0 <= v && v <= rep_iv.1 {
                return (v, v); // `Pence(100)`: a construction from a literal in range (6.9)
            }
        }
        rep_iv
    }

    /// A literal operand read as the newtype or as its base (6.9, X-1404): judged as `N(literal)`, or as a literal of
    /// the base's type, so out of range it is `E-REF-001`.
    pub fn nt_literal_reading(&mut self, v: Int, tok: &Token, n_name: &str, rep: &Type, base: &NamedT, as_newtype: bool) -> bool {
        let full = if as_newtype { int_bounds(rep) } else { int_types(&base.name) };
        let Some(full) = full else { return true };
        if full.0 <= v && v <= full.1 {
            return true;
        }
        let what = if as_newtype { format!("{n_name} ({})", rep.show()) } else { base.name.clone() };
        let required = if as_newtype { rep.show() } else { base.name.clone() };
        self.ref_("E-REF-001", format!("the literal {v} is read as {what} here (6.9), and it is not within {}", Self::show_iv(Some(full))), tok, "violated", &required, &format!("[{v}, {v}]"), "");
        false
    }

    /// An unproved newtype operator's record names the checked form alone: `Int.add` and its family do not take the
    /// newtype (6.9, X-1404).
    fn nt_unnamed_family(&mut self, before: usize, base: &NamedT, o: &str) {
        let f = match o { "+" => "add", "-" => "sub", "*" => "mul", "/" => "div", "%" => "rem", "<<" => "shiftLeft", ">>" => "shiftRight", _ => return };
        if self.nrecords() > before {
            let r = self.dc.records.last_mut().unwrap();
            r.message = r.message.replace(&format!("use {}.{f}, or write", base.name), "write");
            let (code, line, message) = (r.code.clone(), r.line, r.message.clone());
            let n = self.dc.records.len();
            if self.dc.records[..n - 1].iter().any(|x| x.code == code && x.line == line && x.message == message) {
                self.dc.records.pop(); // once per code, line and message, as every record (DeclChecker::rec)
            }
        }
    }

    /// The construction that follows an arithmetic newtype's operation whose result is the newtype (6.9, X-1404):
    /// proved within the representation's refinement, or in a checked region the checked `x as N`, which fails with
    /// `refinement.out_of_range` at this operator; `E-REF-001` otherwise.
    pub fn nt_construct(&mut self, op: &Token, n_name: &str, rep: &Type, r: &Type, unary: bool) {
        let (Some(rep_iv), Some(r_iv)) = (int_bounds(rep), int_bounds(strip(r))) else { return };
        if rep_iv.0 <= r_iv.0 && r_iv.1 <= rep_iv.1 {
            return;
        }
        if self.regions.last().is_some_and(|rg| rg.0.contains(&(op.line, op.col))) {
            self.regions.last_mut().unwrap().1.push(op.clone());
            let (lo, hi) = match rep { Type::Refined { lo, hi, .. } => (*lo, *hi), _ => (None, None) };
            self.refine_ops.insert((op.line, op.col), (lo, hi, n_name.to_string()));
            return;
        }
        let status = iv::classify(r_iv, rep_iv);
        let form = if unary { "-x".to_string() } else { format!("a {} b", op.text) };
        self.ref_(
            "E-REF-001",
            format!("`{}` on {n_name} gives {}, which is not within its representation {} ({status}): prove it from the operands' intervals, or write the operation in a checked region (`{form} or fail`) (6.9)", op.text, Self::show_iv(Some(r_iv)), rep.show()),
            op,
            status,
            &rep.show(),
            &Self::show_iv(Some(r_iv)),
            "",
        );
    }

    fn nt_refuse(&mut self, op: &Token, ls: &Type, rs: &Type, why: &str) -> Type {
        let names = diagnostic_types(&[ls, rs]);
        let why = if why.is_empty() { String::new() } else { format!(": {why}") };
        self.typ("E-TYP-040", format!("`{}` is not defined on {} and {}{why} (6.9)", op.text, names[0], names[1]), op, "the operands of 6.9's table", &format!("{}, {}", names[0], names[1]), &op.text, "LANG-06-17");
        unknown("")
    }

    /// An arithmetic operator with an operand of a newtype that derives `Arithmetic` (6.9, X-1404): the unit table
    /// (`N ± N`, `N × B`, `N ÷ B`, `N % B` and `N % N` give `N`, `N ÷ N` gives `B`), a literal read as the table says,
    /// each operation the representation's own (int_arith: its proof or, in a region, its checked operation), then
    /// the construction of `N` (nt_construct). `l_iv` is a chain's accumulated left interval. None when neither
    /// operand is such a newtype: the ordinary rules apply. Sets `nt_result_iv`. The reference checker's
    /// `newtype_arith`.
    pub fn newtype_arith(&mut self, op: &Token, l: &Type, r: &Type, lnode: Option<C<'a>>, rnode: Option<C<'a>>, l_iv: Option<iv::Interval>) -> Option<Type> {
        let ls = strip(l).clone();
        let rs = strip(r).clone();
        if !known(&ls) || !known(&rs) {
            return None;
        }
        let la = self.arith_newtype(&ls);
        let ra = self.arith_newtype(&rs);
        let (decl, rep, base) = la.clone().or_else(|| ra.clone())?;
        let o = op.text.as_str();
        let n_t = if la.is_some() { ls.clone() } else { rs.clone() };
        if la.is_some() && ra.is_some() && ls != rs {
            return Some(self.nt_refuse(op, &ls, &rs, ""));
        }
        if !["+", "-", "*", "/", "%"].contains(&o) {
            return Some(self.nt_refuse(op, &ls, &rs, &format!("{} has no shift or bitwise operators", decl.name)));
        }
        let Some(rep_iv) = int_bounds(&rep) else {
            return Some(self.newtype_number_arith(op, &ls, &rs, la.is_some(), ra.is_some(), lnode, rnode, &decl.name, &base, n_t));
        };
        let lit_l = if la.is_none() { int_literal(lnode) } else { None };
        let lit_r = if ra.is_none() { int_literal(rnode) } else { None };
        let role = |s: &Type, a: bool, lit: Option<Int>| -> Option<&'static str> {
            if a {
                Some("N")
            } else if lit.is_some() {
                Some("lit")
            } else if matches!(s, Type::Named(_) | Type::Refined { .. }) && core_name(s) == Some(base.name.as_str()) && int_bounds(s).is_some() {
                Some("B")
            } else {
                None
            }
        };
        let (Some(mut lr), Some(mut rr)) = (role(&ls, la.is_some(), lit_l), role(&rs, ra.is_some(), lit_r)) else {
            return Some(self.nt_refuse(op, &ls, &rs, ""));
        };
        // a literal is read as N beside `+` and `-`, and as B beside `*`, `/` and `%` (6.9)
        let as_n = o == "+" || o == "-";
        let mut fits = true;
        if let (Some(v), Some(c)) = (lit_l, lnode) {
            fits = self.nt_literal_reading(v, ctok(c), &decl.name, &rep, &base, as_n) && fits;
            lr = if as_n { "N" } else { "B" };
        }
        if let (Some(v), Some(c)) = (lit_r, rnode) {
            fits = self.nt_literal_reading(v, ctok(c), &decl.name, &rep, &base, as_n) && fits;
            rr = if as_n { "N" } else { "B" };
        }
        if let Some(refused) = self.nt_unit_refusal(op, &ls, &rs, &decl.name, (lr, rr)) {
            return Some(refused);
        }
        if !fits {
            self.nt_result_iv = Some(rep_iv); // the literal is refused already: no second record for it
            return Some(n_t);
        }
        let a = match lit_l {
            Some(v) => Some((v, v)),
            None if lr == "N" => Some(l_iv.unwrap_or_else(|| self.nt_operand(lnode, rep_iv))),
            None => self.interval_of(&ls),
        };
        let b = match lit_r {
            Some(v) => Some((v, v)),
            None if rr == "N" => Some(self.nt_operand(rnode, rep_iv)),
            None => self.interval_of(&rs),
        };
        let before = self.nrecords();
        let res = self.int_arith(op, &base, a, b);
        self.nt_unnamed_family(before, &base, o);
        self.nt_result_iv = int_bounds(strip(&res));
        if o == "/" && (lr, rr) == ("N", "N") {
            return Some(res); // a plain number, refined to the computed interval (6.9)
        }
        if self.nrecords() == before {
            self.nt_construct(op, &decl.name, &rep, &res, false);
        }
        self.nt_result_iv = Some(self.nt_result_iv.and_then(|r| iv::meet(r, rep_iv)).unwrap_or(rep_iv));
        Some(n_t)
    }

    /// The unit table's refusals (6.9, X-1404): `N ± B`, `N × N`, `B ÷ N` and `B % N`, each `E-TYP-040`.
    fn nt_unit_refusal(&mut self, op: &Token, ls: &Type, rs: &Type, n_name: &str, pair: (&str, &str)) -> Option<Type> {
        let o = op.text.as_str();
        if (o == "+" || o == "-") && pair != ("N", "N") {
            return Some(self.nt_refuse(op, ls, rs, &format!("`{o}` takes two {n_name}: write {n_name}(value) to make one")));
        }
        if o == "*" && pair == ("N", "N") {
            return Some(self.nt_refuse(op, ls, rs, &format!("a product of two {n_name} is not a {n_name}; scale by a plain number")));
        }
        if (o == "/" || o == "%") && pair == ("B", "N") {
            return Some(self.nt_refuse(op, ls, rs, &format!("a number divided by {n_name} has no unit Fortis names")));
        }
        None
    }

    /// The unit table on a `Decimal`, `Float` or `Float32` representation (6.9, X-1404): the roles of
    /// `newtype_arith`, a literal of the representation's own kind (`2d`, `2.0`), and the representation's operator:
    /// on `Decimal` a checked region's checked operation and `E-TYP-040` outside one (6.4), on a float the total IEEE
    /// operation, with no `%` (6.5). Its construction is total, as neither has a refinement.
    #[allow(clippy::too_many_arguments)]
    fn newtype_number_arith(&mut self, op: &Token, ls: &Type, rs: &Type, la: bool, ra: bool, lnode: Option<C<'a>>, rnode: Option<C<'a>>, n_name: &str, base: &NamedT, n_t: Type) -> Type {
        let o = op.text.clone();
        let float = base.name == "Float" || base.name == "Float32";
        if o == "%" && float {
            return self.nt_refuse(op, ls, rs, &format!("{} has no `%`", base.name));
        }
        let role = |s: &Type, a: bool, node: Option<C<'a>>| -> Option<&'static str> {
            if a {
                Some("N")
            } else if number_literal(node, &base.name) {
                Some(if o == "+" || o == "-" { "N" } else { "B" }) // a literal is read as the table says (6.9)
            } else if matches!(s, Type::Named(_)) && core_name(s) == Some(base.name.as_str()) {
                Some("B")
            } else {
                None
            }
        };
        let (Some(lr), Some(rr)) = (role(ls, la, lnode), role(rs, ra, rnode)) else {
            let ints = [core_name(ls), core_name(rs)].into_iter().flatten().filter(|n| *n != base.name).any(|n| is_int_type(n) || n == "Float" || n == "Float32" || n == "Decimal");
            let hint = match base.name.as_str() {
                _ if !ints => "",
                "Decimal" => "write a Decimal literal with `d`",
                "Float" => "write a Float literal with a point (`2.0`)",
                "Float32" => "write a Float32 literal with `f32` (`2.0f32`)",
                _ => "",
            };
            return self.nt_refuse(op, ls, rs, hint);
        };
        if let Some(refused) = self.nt_unit_refusal(op, ls, rs, n_name, (lr, rr)) {
            return refused;
        }
        self.nt_result_iv = None;
        let b = Type::Named(base.clone());
        let res = self.arith(op, &b, &b);
        if !known(&res) || (o == "/" && (lr, rr) == ("N", "N")) {
            return res; // refused, or a plain number (6.9)
        }
        n_t
    }

    /// After `let` or an assignment of an arithmetic newtype: the place has the interval of the value (6.3, 6.9;
    /// X-1404), as an integer place has: a compound assignment's computed interval, or its value's.
    pub fn nt_fact(&mut self, path: Option<&str>, t: &Type, e: Option<C<'a>>, computed: Option<iv::Interval>) {
        let Some(path) = path else { return };
        let Some((_, rep, _)) = self.arith_newtype(t) else { return };
        let Some(rep_iv) = int_bounds(&rep) else { return };
        let i = match (computed, e) {
            (Some(i), _) => Some(i),
            (None, Some(e)) => Some(self.nt_operand(Some(e), rep_iv)),
            _ => None,
        };
        if let Some(i) = i.filter(|i| *i != rep_iv) {
            self.facts.ints.insert(path.to_string(), i);
        }
    }

    /// `-x` on an arithmetic newtype (6.9, X-1404): `0 - x` on the representation, then the construction.
    pub fn newtype_negated(&mut self, optok: &Token, operand: C<'a>, t: &Type) -> Option<Type> {
        let (decl, rep, base) = self.arith_newtype(t)?;
        let Some(rep_iv) = int_bounds(&rep) else {
            return Some(strip(t).clone()); // `Decimal`'s negation is total (6.5)
        };
        let a = self.nt_operand(Some(operand), rep_iv);
        let minus = synth("-", optok.line, optok.col);
        let before = self.nrecords();
        let res = self.int_arith(&minus, &base, Some((0, 0)), Some(a));
        self.nt_unnamed_family(before, &base, "-");
        if self.nrecords() == before {
            self.nt_construct(&minus, &decl.name, &rep, &res, true);
        }
        self.nt_result_iv = Some(int_bounds(strip(&res)).and_then(|r| iv::meet(r, rep_iv)).unwrap_or(rep_iv));
        Some(strip(t).clone())
    }

    /// `total < 500`: a literal compared with an arithmetic newtype is read as the newtype (6.9, X-1404), judged as
    /// `N(literal)`. True when this was such a comparison.
    pub fn newtype_compare(&mut self, op: &Token, l: &Type, r: &Type, lnode: C<'a>, rnode: C<'a>) -> bool {
        let ls = strip(l).clone();
        let rs = strip(r).clone();
        let la = self.arith_newtype(&ls);
        let ra = self.arith_newtype(&rs);
        if let (Some(a), Some(_)) = (&la, &ra) {
            // two of one newtype over a float: IEEE comparisons, `NaN` equal to nothing, with the derivation (6.9, 6.5)
            return (a.2.name == "Float" || a.2.name == "Float32") && ls == rs;
        }
        if la.is_none() && ra.is_none() {
            return false;
        }
        let other = if la.is_some() { rnode } else { lnode };
        let (decl, rep, base) = la.clone().or(ra).unwrap();
        let n_t = if la.is_some() { ls } else { rs };
        if int_bounds(&rep).is_none() {
            if !number_literal(Some(other), &base.name) {
                return false;
            }
            if base.name != "Float" && base.name != "Float32" {
                self.compare(op, &n_t, &n_t); // `price > 0d`: the literal is read as the newtype (6.9)
            }
            return true;
        }
        let Some(lit) = int_literal(Some(other)) else { return false };
        self.nt_literal_reading(lit, ctok(other), &decl.name, &rep, &base, true);
        self.compare(op, &n_t, &n_t);
        true
    }

    /// The intervals a comparison of an arithmetic newtype's places narrows by (6.3, 6.9; X-1404): two of the same
    /// newtype, or one and a literal read as it; None otherwise.
    pub fn newtype_narrowing(&self, lnode: C<'a>, rnode: C<'a>, lt: &Type, rt: &Type) -> Option<(iv::Interval, iv::Interval)> {
        let (ls, rs) = (strip(lt), strip(rt));
        let la = self.arith_newtype(ls);
        let ra = self.arith_newtype(rs);
        let rep = la.as_ref().or(ra.as_ref())?.1.clone();
        let rep_iv = int_bounds(&rep)?;
        if la.is_some() && ra.is_some() {
            if ls != rs {
                return None;
            }
            return Some((self.nt_operand(Some(lnode), rep_iv), self.nt_operand(Some(rnode), rep_iv)));
        }
        if la.is_some() {
            let lit = int_literal(Some(rnode))?;
            Some((self.nt_operand(Some(lnode), rep_iv), (lit, lit)))
        } else {
            let lit = int_literal(Some(lnode))?;
            Some(((lit, lit), self.nt_operand(Some(rnode), rep_iv)))
        }
    }

    pub fn arith(&mut self, op: &Token, l: &Type, r: &Type) -> Type {
        self.arith_fine(op, l, r, None, None)
    }

    /// `arith`, with the first cut's intervals of the operands (X-1402; D-2610).
    pub fn arith_fine(&mut self, op: &Token, l: &Type, r: &Type, lf: Option<iv::Interval>, rf: Option<iv::Interval>) -> Type {
        let ls = strip(l).clone();
        let rs = strip(r).clone();
        if !known(&ls) || !known(&rs) {
            return unknown("arithmetic");
        }
        let lb = core_name(&ls).map(|s| s.to_string());
        let rb = core_name(&rs).map(|s| s.to_string());
        if let (Some(lb), Some(rb)) = (&lb, &rb) {
            if is_int_type(lb) && is_int_type(rb) {
                if lb != rb {
                    self.typ("E-TYP-040", format!("`{}` on {lb} and {rb}: distinct integer types do not mix", op.text), op, lb, rb, &op.text, "LANG-06-01");
                    return unknown("");
                }
                let (a, b) = (self.interval_of(&ls), self.interval_of(&rs));
                return self.int_arith_fine(op, &nt(lb), a, b, lf, rf);
            }
            if ["+", "-", "*", "/"].contains(&op.text.as_str()) && lb == rb && (lb == "Float" || lb == "Float32") {
                return named(lb);
            }
        }
        if lb.as_deref() == Some("Decimal") && rb == lb && ["+", "-", "*", "/", "%"].contains(&op.text.as_str()) {
            if self.regions.last().is_some_and(|r| r.0.contains(&(op.line, op.col))) {
                self.regions.last_mut().unwrap().1.push(op.clone());
                self.checked_ops.insert((op.line, op.col));
                if crate::effects::lowering_allocates("failure_payload") {
                    self.eff.add("alloc", "proved", Some(op));
                }
                return named("Decimal");
            }
            let o = &op.text;
            let how = if self.in_try || self.test_body { format!("write `a {o} b or fail`") } else { format!("handle `a {o} b` with `or recover` or `catch`, or write `a {o} b or fail` in a `try` function") };
            self.typ("E-TYP-040", format!("Decimal `{o}` needs a checked region: {how}"), op, "checked Decimal arithmetic", "Decimal, Decimal", &op.text, "LANG-06-01");
            return unknown("");
        }
        let lbs = lb.clone().unwrap_or_default();
        let rbs = rb.clone().unwrap_or_default();
        let hint = if lbs == "Decimal" || rbs == "Decimal" {
            " (write a Decimal literal with `d`, or convert the integer with `as Decimal`)"
        } else if lbs == "Duration" || rbs == "Duration" {
            " (use Duration.add and friends)"
        } else if lbs == "String" || lbs == "StringView" {
            " (text is built with text.Builder)"
        } else {
            ""
        };
        let names = diagnostic_types(&[&ls, &rs]);
        self.typ("E-TYP-040", format!("`{}` is not defined on {} and {}{hint}", op.text, names[0], names[1]), op, "integer or float operands", &format!("{}, {}", names[0], names[1]), &op.text, "LANG-06-01");
        unknown("")
    }

    pub fn int_arith(&mut self, op: &Token, base: &NamedT, a: Option<iv::Interval>, b: Option<iv::Interval>) -> Type {
        self.int_arith_fine(op, base, a, b, None, None)
    }

    /// Proof-required integer operators (6.4): the result is the base refined to the computed interval, or E-REF-002.
    /// `a` and `b` are the operands' intervals by their types, v1.0's, and give the result's type, v1.0's; `fa` and `fb`
    /// are the first cut's, within them, and decide whether the operation is proved, and give `last_fine`, the result's
    /// interval for the proofs that read it (X-1402; D-2610). checker/typer.py's `int_arith`.
    pub fn int_arith_fine(&mut self, op: &Token, base: &NamedT, a: Option<iv::Interval>, b: Option<iv::Interval>, fa: Option<iv::Interval>, fb: Option<iv::Interval>) -> Type {
        self.last_fine = None;
        let (a, b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            _ => return Type::Named(base.clone()),
        };
        let fa = fa.map_or(a, |f| iv::meet(f, a).unwrap_or(a));
        let fb = fb.map_or(b, |f| iv::meet(f, b).unwrap_or(b));
        let full = int_types(&base.name).unwrap();
        let width: Int = match base.name.as_str() {
            "Int8" | "UInt8" | "Byte" => 8,
            "Int16" | "UInt16" => 16,
            "Int32" | "UInt32" => 32,
            _ => 64,
        };
        let o = op.text.as_str();
        if ["&", "|", "^"].contains(&o) {
            return Type::Named(base.clone());
        }
        let is_int = crate::types::has_families(&base.name);
        let operation = match o {
            "+" => Some("add"),
            "-" => Some("sub"),
            "*" => Some("mul"),
            "/" => Some("div"),
            "%" => Some("rem"),
            "<<" => Some("shiftLeft"),
            ">>" => Some("shiftRight"),
            _ => None,
        };
        let named = operation.filter(|_| is_int).map(|f| format!("{}.{f}", base.name));
        let checked = named.as_deref().unwrap_or("a checked operation");
        let r = iv::arith(o, a, b, width);
        let rf = iv::arith(o, fa, fb, width);
        let in_region = self.regions.last().map_or(false, |rg| rg.0.contains(&(op.line, op.col)));
        if in_region && is_int {
            // the operator's type, whose checked operation it is when unproved (6.4, X-1377); a proved one gives the
            // same value whichever bounds check it
            self.region_types.insert((op.line, op.col), base.name.clone());
        }
        let proved = Self::proved(o, full, fa, fb, rf);
        if in_region && is_int && CHECKED_OPS.contains(&o) && !proved {
            // the checked operation (6.4, X-345, X-1377): it fails as `Int.add` and its family fail, `Int32.add` and its
            // family on an `Int32`, and its success value has the operation's interval clipped to the type's range, as
            // theirs does (6.3)
            self.regions.last_mut().unwrap().1.push(op.clone());
            self.checked_ops.insert((op.line, op.col));
            if op.text != "%" && crate::effects::lowering_allocates("failure_payload") { self.eff.add("alloc", "proved", Some(op)); }
            self.last_fine = rf.and_then(|r| iv::meet(r, full));
            return match r.and_then(|r| iv::meet(r, full)) {
                Some(c) => refined(base.clone(), Some(c.0), Some(c.1), "range"),
                None => Type::Named(base.clone()),
            };
        }
        if proved {
            self.last_fine = rf;
            if Self::proved(o, full, a, b, r) {
                let r = r.unwrap();
                return refined(base.clone(), Some(r.0), Some(r.1), "range");
            }
            if in_region && is_int && CHECKED_OPS.contains(&o) {
                // v1.0 checked it: its type stays the checked operation's success value (D-2610)
                return match r.and_then(|r| iv::meet(r, full)) {
                    Some(c) => refined(base.clone(), Some(c.0), Some(c.1), "range"),
                    None => Type::Named(base.clone()),
                };
            }
            return Type::Named(base.clone()); // v1.0 refused it, with this type: nothing narrower is inferred (D-2610)
        }
        let checked_hint;
        let checked = if is_int && CHECKED_OPS.contains(&o) {
            let form = if o == "-" && a == (0, 0) { "-x".to_string() } else { format!("a {o} b") };
            checked_hint = format!("{checked}, or write the operator as the checked operation: `{form} or fail` (or `or recover`, `catch`)");
            checked_hint.as_str()
        } else if !is_int {
            // `Byte` declares no checked family (6.4, X-1377): only a proof makes the operator safe
            checked_hint = format!("a refined type or a test that proves it ({} has no checked operation)", base.name);
            checked_hint.as_str()
        } else {
            checked_hint = format!("a refined type or a test that proves it (`{o}` has no checked operation)");
            checked_hint.as_str()
        };
        if in_region {
            self.regions.last_mut().unwrap().2 = true; // rejected below: the region's handler adds no record of its own (6.4)
        }
        let rf = match rf {
            None => {
                let why = if o == "/" || o == "%" { "the divisor may be zero".to_string() } else { format!("the shift amount is not proved within [0, {}]", width - 1) };
                let status = if (o == "/" || o == "%") && fb == (0, 0) { "violated" } else { "unproved" };
                let req = if o == "/" || o == "%" { "divisor excluding 0".to_string() } else { format!("[0, {}]", width - 1) };
                self.ref_(
                    "E-REF-002",
                    format!("`{o}` is not proved safe: {why} (operands {}, {}); use {checked}", Self::show_iv(Some(fa)), Self::show_iv(Some(fb))),
                    op,
                    status,
                    &req,
                    &Self::show_iv(Some(fb)),
                    "",
                );
                return Type::Named(base.clone());
            }
            Some(r) => r,
        };
        if o == "/" && fa.0 <= full.0 && fb.0 <= -1 && -1 <= fb.1 {
            self.ref_(
                "E-REF-002",
                format!("`/` is not proved safe: MIN / -1 cannot be excluded (operands {}, {}); use {checked}", Self::show_iv(Some(fa)), Self::show_iv(Some(fb))),
                op,
                "unproved",
                &Self::show_iv(Some(full)),
                &Self::show_iv(Some(fa)),
                "",
            );
            return Type::Named(base.clone());
        }
        let status = if rf.1 < full.0 || rf.0 > full.1 { "violated" } else { "unproved" };
        if !iv::fault("clip-drops-root") {
            self.ref_(
                "E-REF-002",
                format!("`{o}` may overflow {}: operands {} and {} give {}; use {checked}", base.name, Self::show_iv(Some(fa)), Self::show_iv(Some(fb)), Self::show_iv(Some(rf))),
                op,
                status,
                &Self::show_iv(Some(full)),
                &Self::show_iv(Some(rf)),
                "",
            );
        }
        self.last_fine = Self::unproved_interval(rf, full);
        Type::Named(base.clone())
    }

    /// R11 (6.4; X-1402): an operation that is not proved has the interval of the operation clipped to its type's range,
    /// so the code after it is judged as if it had succeeded, and one unproved operation gives one record.
    pub fn unproved_interval(r: iv::Interval, full: iv::Interval) -> Option<iv::Interval> {
        iv::meet(r, full)
    }

    /// `Int.add(a, b) or fail` and its family, whose operator would be unproved, written as the checked operator
    /// `a + b or fail` (6.4, X-345): a rewrite for the formatter. One line only, so no comment is inside. Under `or fail`,
    /// an operand that is itself such a call under `or fail` joins the region: both propagate the same failure.
    fn note_operator_form(&mut self, left: C<'a>, or_fail: bool) {
        let Some(prim) = Self::unwrap_to(left, "primaryExpr") else { return };
        let Some((text, _)) = self.operator_form(prim, or_fail) else { return };
        let toks = prim.tokens();
        let (first, last) = (toks[0], *toks.last().unwrap());
        self.migrations.push(crate::migrate::Edit { from: (first.line, first.col), to: (last.line, crate::decls::tok_end(last)), text, rule: "R14" });
    }

    /// The node a chain of single-child wrappers leads to, when it is a `name` node.
    fn unwrap_to(c: C<'a>, name: &str) -> Option<N<'a>> {
        let mut c = c;
        while let Some(n) = c.node() {
            if n.name() == name {
                return Some(n);
            }
            let ks = n.kids();
            if ks.len() != 1 {
                return None;
            }
            c = ks[0];
        }
        None
    }

    /// The operator form of a checked call `Int.add(a, b)` whose operator would be unproved, with its precedence.
    fn operator_form(&self, prim: N<'a>, or_fail: bool) -> Option<(String, u8)> {
        if self.int_calls.get(&prim.id()) != Some(&true) {
            return None;
        }
        let m = prim.child_node("memberName")?.tokens()[0].text.clone();
        let op = match m.as_str() {
            "add" => "+",
            "sub" => "-",
            "mul" => "*",
            "div" => "/",
            "shiftLeft" => "<<",
            "shiftRight" => ">>",
            _ => "%",
        };
        let args = Self::arg_nodes(prim.find("argList"));
        let toks = prim.tokens();
        if args.len() != 2 || toks[0].line != toks.last().unwrap().line {
            return None;
        }
        let prec = |o: &str| -> u8 {
            match o {
                "*" | "/" | "%" => 4,
                "+" | "-" => 5,
                _ => 6,
            }
        };
        // an operand keeps its own grouping: parentheses where its top operator binds looser than `op` (or as loose,
        // on the right, since the operators associate to the left)
        let operand = |x: N<'a>, right: bool| -> String {
            let mut top: u8 = 0;
            let mut text = spelled(&x.tokens()); // the operand's own spelling, never re-joined tokens (D-2013)
            let mut cur = C::N(x);
            loop {
                let Some(n) = cur.node() else { break };
                let ks = n.kids();
                if ks.len() == 1 {
                    cur = ks[0];
                    continue;
                }
                top = match n.name() {
                    "multiplicativeExpr" | "additiveExpr" | "shiftExpr" => ks.get(1).and_then(|k| k.tok()).map_or(9, |t| prec(&t.text)),
                    "unaryExpr" if ks[0].tok().map_or(false, |t| t.text == "-") => 2,
                    "outcomeExpr" if or_fail && ks.len() == 3 && ks[1].tok().map_or(false, |t| t.text == "or") && ks[2].tok().map_or(false, |t| t.text == "fail") => {
                        match Self::unwrap_to(ks[0], "primaryExpr").and_then(|p| self.operator_form(p, true)) {
                            Some((inner, p)) => {
                                text = inner;
                                p
                            }
                            None => 9,
                        }
                    }
                    "postfixExpr" | "primaryExpr" | "markerExpr" | "unaryExpr" | "literal" => 0,
                    _ => 9,
                };
                break;
            }
            if top > prec(op) || (right && top == prec(op)) {
                format!("({text})")
            } else {
                text
            }
        };
        let (a, b) = (Self::arg_expr(args[0])?, Self::arg_expr(args[1])?);
        Some((format!("{} {op} {}", operand(a, false), operand(b, true)), prec(op)))
    }

    /// Whether the interval rules prove an integer operation safe (6.4): no division by zero, no out-of-range shift, no
    /// `MIN / -1` and no overflow.
    fn proved(o: &str, full: iv::Interval, a: iv::Interval, b: iv::Interval, r: Option<iv::Interval>) -> bool {
        let Some(r) = r else { return false };
        if o == "/" && a.0 <= full.0 && b.0 <= -1 && -1 <= b.1 {
            return false;
        }
        full.0 <= r.0 && r.1 <= full.1
    }

    pub fn compare(&mut self, op: &Token, l: &Type, r: &Type) {
        let ls = concrete(strip(l));
        let rs = concrete(strip(r));
        if !known(&ls) || !known(&rs) { return; }
        let operation = if op.text == "==" || op.text == "!=" { "equals" } else { "compare" };
        let actual = ls.opt_inner().unwrap_or(&ls);
        let effects = self.operation_summary(actual, operation, op, &mut Vec::new());
        self.eff.imports(&effects, Some(op), &[]);
        self.instantiate_terms(&effects, &BTreeMap::new(), op, true);
        if op.text == "==" || op.text == "!=" {
            if (ls.is_optional() && rs == null_t()) || (rs.is_optional() && ls == null_t()) {
                return;
            }
            let a = ls.opt_inner().cloned().unwrap_or_else(|| ls.clone());
            let b = rs.opt_inner().cloned().unwrap_or_else(|| rs.clone());
            if ["Float", "Float32"].contains(&core_name(&a).unwrap_or("")) && core_name(&b) == core_name(&a) {
                return;
            }
            let (ok, _) = assignable(&a, &b);
            let (ok2, _) = assignable(&b, &a);
            if ok == Some(false) && ok2 == Some(false) {
                let rule = if ls.is_optional() != rs.is_optional() { "LANG-06-08" } else { "LANG-06-01" };
                let names = diagnostic_types(&[&ls, &rs]);
                self.typ("E-TYP-040", format!("`{}` compares {} with {}", op.text, names[0], names[1]), op, &names[0], &names[1], &op.text, rule);
                return;
            }
            if self.bound_holds(&a, &nt("Equatable")) == Some(false) {
                let displays = diagnostic_types(&[&a, &named("Equatable")]);
                self.typ("E-TYP-040", format!("`{}` needs {expected}; {} does not implement it", op.text, displays[0], expected = displays[1]), op, &displays[1], &displays[0], &op.text, "LANG-06-01");
            }
            return;
        }
        let (a, b) = (ls, rs);
        if ["Float", "Float32"].contains(&core_name(&a).unwrap_or("")) && core_name(&b) == core_name(&a) {
            return;
        }
        let (ok, _) = assignable(&a, &b);
        let (ok2, _) = assignable(&b, &a);
        if ok == Some(false) && ok2 == Some(false) {
            let names = diagnostic_types(&[&a, &b]);
            self.typ("E-TYP-040", format!("`{}` compares {} with {}", op.text, names[0], names[1]), op, &names[0], &names[1], &op.text, "LANG-06-01");
            return;
        }
        if self.bound_holds(&a, &nt("Comparable")) == Some(false) {
            let displays = diagnostic_types(&[&a, &named("Comparable")]);
            self.typ("E-TYP-040", format!("`{}` needs {expected}; {} does not implement it", op.text, displays[0], expected = displays[1]), op, &displays[1], &displays[0], &op.text, "LANG-06-01");
        }
    }

    fn optional_failure(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        let want = expected.map(|t| optional(t.clone()));
        let left = self.infer_c(kids[0], env, want.as_ref());
        self.hand_on(kids[0].node()); // the present value is the expression's (R28)
        self.settle_element();
        let inner = match strip(&left) {
            Type::Optional(inner) => self.coalesce_result(inner, &never(), kids[0].node(), None, env),
            _ => {
                self.typ("E-TYP-040", "`or fail Error(...)` needs an optional left operand".into(), ctok(kids[0]), "T?", &left.show(), "or fail", "LANG-06-08");
                unknown("optional")
            }
        };
        if let Some(lp) = self.path_of_expr(kids[0].node()) {
            if kids[0].node().and_then(|n| n.find("markerExpr")).is_none() && self.is_bearing(&inner) && !matches!(inner, Type::Loan { .. }) {
                self.coalesced_places.insert(node.id(), lp);
            }
        } else if let Some(ep) = self.unmarked_element(kids[0].node(), &inner) {
            self.coalesced_places.insert(node.id(), ep); // `ts[0] or fail …`: a list's element is a place (7.2; D-2369)
        }
        // The error branch terminates; only the present path contributes continuing ownership and facts.
        let success_facts = self.facts.clone();
        let success_own = self.own.copy();
        let success_carried = self.carried.clone();
        let failure = self.infer_c(kids[3], env, Some(&named("Failure")));
        self.hand_on(kids[3].node()); // the failure propagates (R28)
        self.expect(&failure, &named("Failure"), ctok(kids[3]), "optional failure");
        let fp = self.path_of_expr(kids[3].node());
        if let Some(p) = &fp {
            self.use_place(Some(p), ctok(kids[3]), "move", env);
            self.own.move_(p);
        }
        self.consume(fp, ctok(kids[3]).line, "optional failure");
        self.settle_element();
        let ortok = ctok(kids[1]);
        self.eff.fails_with(&failure_set(&failure), Some(ortok), "proved");
        self.journal_exit("or fail", ortok.line);
        self.unwind_point(ortok, "or fail", env, None);
        self.obs_exit("failure", ortok, &format!("the `or fail` at line {}", ortok.line));
        if !self.in_try {
            self.rec("E-ERR-001", "`or fail` outside a `try` function".into(), "LANG-10-01", ortok,
                Json::obj([("obligation_origin", Json::str(format!("{}:{}", ortok.line, ortok.col))), ("unconsumed_path", Json::str("or fail"))]));
        }
        if self.defer_depth > 0 {
            self.def_err("E-DEF-001", "`or fail` inside a deferred block".into(), ortok, "or fail", "LANG-12-01");
        }
        self.facts = success_facts;
        self.own = success_own;
        self.carried = success_carried;
        self.note_owned_part(node, &inner, self.has_owned_part(kids[0].node()));
        inner
    }

    pub fn outcome(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        let words: Vec<String> = kids.iter().filter_map(|k| k.tok()).map(|t| t.text.clone()).collect();
        if words.first().map(String::as_str) == Some("or") && words.get(1).map(String::as_str) == Some("fail") && kids.len() == 4 {
            return self.optional_failure(node, env, expected);
        }
        if kids.len() > 1 {
            self.mark_consumed(kids[0].node()); // `or` and `catch` consume the outcome themselves (14)
        }
        // the left operand of an outcome operator, when it is integer arithmetic, is a checked region: an `Int` operator
        // in it that the interval rules cannot prove safe is the checked operation, and the region fails as it fails
        // (6.4, X-345)
        let ops = if kids.len() > 1 { region_operators(kids[0]) } else { BTreeSet::new() };
        let is_region = !ops.is_empty();
        if is_region {
            self.regions.push((ops, Vec::new(), false));
        }
        let handled_as = if kids.len() > 1 { Self::handled_conversion(kids[0]) } else { None };
        if let Some(pos) = handled_as {
            self.handled_as.insert(pos); // a conversion the handler handles directly (6.13, X-1402)
        }
        let mut left = self.infer_c(kids[0], env, if kids.len() == 1 { expected } else { None });
        let mut region = if is_region { self.regions.pop() } else { None };
        if kids.len() == 1 {
            return left;
        }
        self.hand_on(kids[0].node()); // `or` and `catch` consume the outcome (10.2; R28)
        if self.final_pass && !is_region {
            let or_fail = words.len() >= 2 && words[0] == "or" && words[1] == "fail";
            self.note_operator_form(kids[0], or_fail);
        }
        if let Some(r) = region.as_ref().filter(|r| !r.1.is_empty()) {
            left = with_failures(named_args("Outcome", vec![left]), self.region_failures(&r.1));
        }
        left = self.proved_handler(node, left, region.as_mut(), handled_as);
        let ls = strip(&left).clone();
        let inner = match &ls {
            Type::Named(n) if (n.package.is_empty() && n.name == "Outcome") && !n.args.is_empty() => n.args[0].clone(),
            _ => {
                if known(&ls) {
                    if region.as_ref().is_some_and(|r| r.2) {
                        return unknown(""); // an operator the region could not check is E-REF-002 already (6.4)
                    }
                    let w = words[..words.len().min(2)].join(" ");
                    let msg = if region.is_some() {
                        format!("`{w}` needs an Outcome left operand: this arithmetic is proved safe ({}) and cannot fail, so drop `{w}`", ls.show())
                    } else {
                        format!("`{w}` needs an Outcome left operand, got {}", ls.show())
                    };
                    self.typ("E-TYP-040", msg, ctok(kids[0]), "Outcome[T]", &ls.show(), &words[0], "LANG-06-08");
                    return unknown("");
                }
                unknown("outcome")
            }
        };
        let lp = self.path_of_expr(kids[0].node());
        self.consume(lp, ctok(kids[0]).line, "handled");
        let or_tok = kids.iter().filter_map(|k| k.tok()).find(|t| t.text == "or").cloned();
        if words.iter().any(|w| w == "fail") {
            if self.defer_depth > 0 {
                self.def_err("E-DEF-001", "`or fail` inside a deferred block: there is no outcome to propagate to (12.1)".into(), or_tok.as_ref().unwrap(), "or fail", "LANG-12-01");
            }
            self.eff.fails_with(&failure_set(&ls), Some(ctok(kids[0])), "proved");
            let ortok = or_tok.unwrap();
            self.journal_exit("or fail", ortok.line);
            self.unwind_point(&ortok, "or fail", env, None);
            self.obs_exit("failure", &ortok, &format!("the `or fail` at line {}", ortok.line));
            if !self.in_try {
                let t0 = ctok(kids[0]);
                let c = if self.ctx.iter().any(|c| c == "lambda") || self.try_breaks { None } else { self.insert_modifier("make the function `try`", "try", &["recovers", "coercion", "func"]) };
                self.rec_c(
                    "E-ERR-001",
                    "`or fail` outside a `try` function".into(),
                    "LANG-10-01",
                    &ortok,
                    Json::obj([("obligation_origin", Json::str(format!("{}:{}", t0.line, t0.col))), ("unconsumed_path", Json::str("or fail"))]),
                    c,
                );
            }
            return inner;
        }
        let mut target = inner.clone();
        if let Some(es) = expected.map(|e| strip(e).clone()) {
            if known(&es) && known(&inner) && assignable(&inner, &es).0 == Some(true) {
                target = es;
            }
        }
        let after_left = self.facts.clone(); // the success path's state (D-76)
        let skip_own = self.own.copy(); // the handler runs only on failure (10.2); the outcome itself is already consumed
        if words.iter().any(|w| w == "recover") {
            let last = *kids.last().unwrap();
            self.eff.add("recovers", "proved", Some(ctok(last)));
            let r = self.infer_c(last, env, Some(&target));
            self.hand_on(last.node()); // the replacement is the expression's value (R28)
            self.facts = after_left.join(&self.facts); // D-76: the replacement runs only on failure
            self.join_conditional(&skip_own);
            // an `or recover` whose value side lends and whose replacement is the expression's own (7.9; D-366, D-369)
            let owned = self.owns_value(last.node(), &r, env) || self.has_owned_part(last.node()) || self.has_owned_part(kids[0].node());
            self.note_owned_part(node, &target, owned);
            if known(&target) {
                if r == null_t() && !strip(&target).is_optional() {
                    return optional(target);
                }
                let rf = self.fine_type(last.node(), &r);
                self.expect(&rf, &target, ctok(last), "`or recover` value");
                self.loan_into_owned(&r, Some(&target), ctok(last), "the `or recover` value");
            }
            return target;
        }
        let ident = kids.iter().filter_map(|k| k.tok()).find(|t| t.kind == Kind::Lower).unwrap().clone();
        let e = env_new(Some(env));
        env_set(&e, &ident.text, with_failures(named("Failure"), failure_set(&ls)), false, "catch");
        self.ctx.push("catch".into());
        self.arm_types.push(vec![]);
        self.arm_loans.push(vec![]);
        self.arm_owned.push(false);
        self.exit_frames.push((self.depth, vec![]));
        self.give_captures.push(vec![]);
        self.branch_expected.push(Some(target.clone()));
        // the handler is the expression's own block, never a lambda's in the left operand (D-941)
        let blk = node.child_node("block").unwrap();
        let d = self.depth + 1;
        self.own.open_obligation(&ident.text, ident.clone(), d);
        self.catch_bound.push(ident.text.clone());
        if !self.terminates(blk) {
            let ct = kids.iter().filter_map(|k| k.tok()).find(|t| t.text == "catch").unwrap().clone();
            self.obl_err("E-OBL-002", "a catch block must end every path in `recover`, `return`, `fail` or a Never call".into(), &ct, &format!("{}:{}", ident.line, ident.col), &ident.text, "LANG-10-01");
        }
        self.walk_block(blk, &e);
        let recovered = self.exit_frames.pop().map(|f| f.1).unwrap_or_default();
        self.give_captures.pop(); // the skip path joins the handler's end state below, which keeps a capture partial
        // A handler that terminates without `recover` leaves the function; it does not continue (10.2).
        let handler_returns = self.terminates(blk) && recovered.is_empty();
        // D-76: the handler runs only on failure, and its value leaves at each `recover`
        let mut paths = if iv::fault("expr-last-path") && !recovered.is_empty() { vec![] } else { vec![after_left] };
        paths.extend(recovered);
        if !self.terminates(blk) {
            paths.push(self.facts.clone());
        }
        self.facts = Facts::join_all(&paths);
        self.branch_expected.pop();
        self.catch_bound.pop();
        self.reported.remove(&ident.text);
        self.own.close_obligation(&ident.text, ident.line, "catch block");
        self.own.reinit(&ident.text);
        // A handler that leaves the function (`return`, `fail`) does not continue into this expression,
        // so its consume is not a path of the value (10.2). A `recover` does continue, and so does a
        // handler that fails to terminate. The catch binding itself was closed above.
        if handler_returns {
            self.own = skip_own;
        } else {
            self.join_conditional(&skip_own);
        }
        let rec = self.arm_types.pop().unwrap();
        let handed = self.arm_loans.pop().unwrap_or_default();
        let owned = self.arm_owned.pop().unwrap_or(false);
        self.ctx.pop();
        if known(&target) && rec.iter().any(|(t, _)| *t == null_t()) && !strip(&target).is_optional() {
            target = optional(target);
        }
        for (t, tok) in &rec {
            if known(&target) {
                self.expect(t, &target, tok, "`recover` value");
                self.loan_into_owned(t, Some(&target), tok, "the `recover` value");
            }
        }
        self.take_handed(handed); // a recovered loan goes to the expression's consumer (7.3; D-355)
        let owned = owned || self.has_owned_part(kids[0].node());
        self.note_owned_part(node, &target, owned);
        target
    }

    // ---- conversions (6.13, X-475) ---------------------------------------------------------------------------

    /// The position of the last `as` of a conversion that is the whole left operand of a handler, through
    /// parentheses: `x as T or fail`, `(x as T) catch e { … }` (P0; X-1402). checker/typer.py's `handled_conversion`.
    pub fn handled_conversion(left: C<'a>) -> Option<(usize, usize)> {
        let mut n = left.node()?;
        loop {
            let kids = n.kids();
            if n.name() == "asExpr" && kids.len() > 1 {
                let t = kids[kids.len() - 2].tok()?;
                return Some((t.line, t.col));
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

    /// P0 (6.4, 6.13; X-1402): a handler on a checked region whose operators the interval rules all prove, or on a
    /// conversion the checker proves within its target (`proved_conversion`), never runs. The checker accepts it with
    /// the warning `E-REF-004`, whose correction removes the handler (and the `as T` of a conversion into a
    /// refinement), and types it as it would if the proof were missing: an `Outcome` with the same failures, its
    /// operators the checked operations, which cannot fail. So a release that proves more never turns an accepted
    /// program into a rejected one, and never changes a function's `try`, `recovers` or failures. checker/typer.py's
    /// `proved_handler`.
    pub fn proved_handler(&mut self, node: N<'a>, left: Type, region: Option<&mut (BTreeSet<(usize, usize)>, Vec<Token>, bool)>, handled_as: Option<(usize, usize)>) -> Type {
        let kids = node.kids();
        let ls = strip(&left).clone();
        let is_outcome = matches!(&ls, Type::Named(n) if n.package.is_empty() && n.name == "Outcome");
        let conv = handled_as.and_then(|p| self.p0_conversions.remove(&p));
        let family = match &ls {
            Type::Refined { base, .. } if base.package.is_empty() => Some(base.name.clone()),
            Type::Named(n) if n.package.is_empty() => Some(n.name.clone()),
            _ => None,
        };
        let mut proved = region.as_ref().map_or(false, |r| r.1.is_empty() && !r.2) && known(&ls) && !is_outcome
            && family.as_deref().map_or(false, crate::types::has_families);
        if iv::fault("region-proved-early") && region.as_ref().map_or(false, |r| !r.1.is_empty() && !r.2) {
            proved = true; // the apparatus's fault: a region with some operators proved counts
        }
        if conv.is_none() && !proved {
            return left;
        }
        let Some(handler) = kids[1..].iter().find_map(|k| k.tok()).cloned() else { return left };
        let written = if handler.text == "catch" { "catch".to_string() } else { kids[1..3.min(kids.len())].iter().filter_map(|k| k.tok()).map(|t| t.text.clone()).collect::<Vec<_>>().join(" ") };
        let ts = kids[0].node().map(|n| n.tokens()).unwrap_or_default();
        if ts.is_empty() {
            return left;
        }
        let mut checked: Vec<Token> = Vec::new(); // the region's operators, now its checked operations
        let (cut, msg, shown) = match &conv {
            Some((what, src_t, dst_t)) => {
                if *what == "refine" {
                    let at = ts.iter().position(|t| Some((t.line, t.col)) == handled_as).unwrap_or(ts.len());
                    (at.saturating_sub(1), format!("`as {}` never fails: the checker proves the value within it ({}), so `{written}` handles nothing; drop the conversion and its handling (6.13)", dst_t.show(), src_t.show()), src_t.show())
                } else {
                    (ts.len() - 1, format!("`as {}` is proved total ({}), so `{written}` handles nothing; drop `{written}` (6.13)", dst_t.show(), src_t.show()), src_t.show())
                }
            }
            None => {
                if !is_outcome {
                    // the region is typed as though unproved: each operator is its checked operation, which cannot fail
                    if let Some(r) = region {
                        for t in &ts {
                            if r.0.contains(&(t.line, t.col)) && CHECKED_OPS.contains(&t.text.as_str()) {
                                r.1.push((*t).clone());
                                self.checked_ops.insert((t.line, t.col));
                                if t.text != "%" && crate::effects::lowering_allocates("failure_payload") { self.eff.add("alloc", "proved", Some(t)); }
                            }
                        }
                        checked = r.1.clone();
                    }
                }
                (ts.len() - 1, format!("`{written}` handles nothing: this arithmetic is proved safe ({}) and cannot fail; drop `{written}` (6.4)", ls.show()), ls.show())
            }
        };
        let last = ts[cut];
        let end = node.tokens().last().copied().cloned().unwrap_or_else(|| handler.clone());
        let corr = (self.hole_depth == 0).then(|| crate::decls::correction("drop the proved handler", vec![Json::obj([
            ("file", Json::str(&self.dc.file)),
            ("line", Json::Int(last.line as i64)),
            ("column", Json::Int(crate::decls::tok_end(last) as i64)),
            ("end_line", Json::Int(end.line as i64)),
            ("end_column", Json::Int(crate::decls::tok_end(&end) as i64)),
            ("replacement", Json::str("")),
        ])]));
        let fields = Json::obj([("required_range", Json::str("an outcome to handle")), ("proved_interval", Json::str(&shown)), ("widening_point", Json::str(""))]);
        let i = self.dc.rec_standing("E-REF-004", msg, "LANG-06-02", Some(&handler), fields, "violated", corr, false);
        self.dc.records[i].severity = "warning";
        if is_outcome {
            left
        } else if checked.is_empty() {
            named_args("Outcome", vec![left])
        } else {
            // the failures the region would have unproved (X-1401): a proof never changes a function's failures
            with_failures(named_args("Outcome", vec![left]), self.region_failures(&checked))
        }
    }

    /// A conversion the interval rules prove within its target (P0, 6.13; X-1402): into a refinement the operand's
    /// declared type is not already within, or a newtype wrap a handler handles. It stays the fallible conversion (its
    /// `as` lowered checked, which cannot fail), and is the warning `E-REF-004`: `proved_handler` reports it with its
    /// correction where a handler handles it directly, and here, with none, where it does not.
    pub fn proved_conversion(&mut self, as_tok: &Token, s: &Type, d: &Type, what: &'static str) {
        let pos = (as_tok.line, as_tok.col);
        self.checked_ops.insert(pos); // the backends lower this `as` as the checked conversion
        if self.handled_as.contains(&pos) {
            self.p0_conversions.insert(pos, (what, s.clone(), d.clone()));
            return;
        }
        let fields = Json::obj([("required_range", Json::str(&d.show())), ("proved_interval", Json::str(&s.show())), ("widening_point", Json::str(""))]);
        let i = self.dc.rec_standing("E-REF-004", format!("`as {}` never fails: the checker proves the value within it ({}); use the value without the conversion (6.13)", d.show(), s.show()), "LANG-06-02", Some(as_tok), fields, "violated", None, false);
        self.dc.records[i].severity = "warning";
    }

    /// A refinement `s` whose range lies within the refinement `d` of the same kind (6.3): a subtype already.
    pub fn refinement_within(s: &Type, d: &Type) -> bool {
        match (s, d) {
            (Type::Refined { lo: slo, hi: shi, kind: skind, .. }, Type::Refined { lo: dlo, hi: dhi, kind: dkind, .. }) => {
                skind == dkind && dlo.map_or(true, |l| slo.map_or(false, |x| x >= l)) && dhi.map_or(true, |h| shi.map_or(false, |x| x <= h))
            }
            _ => false,
        }
    }

    /// `x as T` (6.13, X-475): the operand converted by the one conversion declared for the pair (its type, `T`):
    /// a row of the built-in table (`crate::conversions`), or a base type into a refinement of it, the old
    /// `validate` (6.3). A total conversion has type `T`; a fallible one `Outcome[T]`, handled on the line like any
    /// outcome. A pair with no conversion is `E-TYP-180`; the identity, and a refinement to its base or a wider
    /// refinement (subtyping, 6.3), is `E-TYP-181`. The chain reads left to right. The operand is passed as to a
    /// call with one read parameter (5.7): a bare ownership-bearing place is loaned for the conversion, `move p`
    /// moves it in, and the loan ends when the conversion returns.
    pub fn conversion(&mut self, node: N<'a>, env: &Env) -> Type {
        let kids = node.kids();
        let operand = kids[0];
        let as_tok = kids[1].tok().unwrap();
        let incoming_loans = self.carried.len();
        let saved_res = std::mem::take(&mut self.own.reservations);
        self.res_stack.push(saved_res.clone());
        self.pending = None;
        // Table fields are typed by use (14). A newtype wrap has exactly one representation source, so it
        // supplies that expected base just as the retired validator's parameter does (D-507).
        let mut row_source = self.path_of_expr(operand.node()).filter(|path| self.row_name.as_ref().map_or(false, |row| {
            path.strip_prefix(&format!("{row}.")).map_or(false, |field| !field.is_empty() && !field.contains('.'))
        })).and_then(|_| kids.get(2).and_then(|k| k.node())).and_then(|tr| {
            let target = self.dc.type_of_ref(tr);
            self.dc.resolve_type(&target, None).filter(|d| d.kind == "type").and_then(|d| d.alias.clone())
        }).map(|rep| match rep { Type::Refined { base, .. } => base.as_type(), rep => rep });
        if row_source.is_none() {
            if let (Some(row), Some(path), Some(tr)) = (&self.row_name, self.path_of_expr(operand.node()), kids.get(2).and_then(|k| k.node())) {
                if let Some(field) = path.strip_prefix(&format!("{row}.")) {
                    if !field.contains('.') {
                        row_source = self.row_source_types.get(field).cloned();
                        if row_source.is_none() {
                            let target = self.dc.type_of_ref(tr);
                            if let Some(decl) = self.dc.resolve_type(&target, None) {
                                let sources: Vec<_> = self.dc.instantiated_conversions(&decl, &target).into_iter().filter(|c| c.direction == "from" && (c.exported || decl.module == self.module)).map(|c| c.other).collect();
                                if sources.len() == 1 { row_source = Some(sources[0].clone()); }
                            }
                        }
                    }
                }
            }
        }
        let saved_sharpened = self.sharpened.replace(Some(BTreeMap::new()));
        let mut t = self.infer_c(operand, env, row_source.as_ref());
        let sharpened = std::mem::replace(&mut *self.sharpened.borrow_mut(), saved_sharpened).unwrap_or_default();
        if !known(&t) {
            if let Some(source) = row_source { t = source; }
        }
        // the operand's type as declared, before the facts sharpened it: a place's binding, parameter or field type;
        // any other operand's type comes from the interval rules, so nothing is declared (P0, 6.13; X-1402)
        let declared: Option<Type> = self.path_of_expr(operand.node()).map(|p| sharpened.get(&p).cloned().unwrap_or_else(|| t.clone()));
        if let Some((path, mk, mtok)) = self.pending.take() {
            if mk == "move" {
                self.reserve(&path, "move", &mtok); // moved into the conversion, as into a read parameter (7.5)
            } else if mk == "editable" {
                self.own_err("E-OWN-001", format!("a conversion reads `{path}`: write `{path}` or `alias {path}`, not `editable`"), &mtok, &path, "wrong marker", "LANG-07-01", "");
            }
        } else if let Some(n) = operand.node() {
            if let Some(path) = self.path_of_expr(Some(n)) {
                if n.find("markerExpr").is_none() && self.is_bearing(&t) {
                    self.reserve(&path, "alias", as_tok); // the implicit read loan of a call argument (7.5)
                }
            }
        }
        self.activate(as_tok, false, env, &BTreeMap::new());
        self.res_stack.pop();
        self.own.reservations = saved_res;
        // the operand the first `as` of the chain converts, for a declared member that consumes it (6.13, X-551)
        let mk_node = operand.node().and_then(|n| n.find("markerExpr"));
        let ctx = (operand.node().and_then(|n| self.path_of_expr(Some(n))), mk_node.map(|m| m.tokens()[0].text.clone()));
        let mut i = 1;
        while i < kids.len() {
            let dst = match kids[i + 1].node() {
                Some(tr) => self.dc.type_of_ref(tr),
                None => unknown("conversion target"),
            };
            if i == 1 { self.parse_reading(node, &t, &dst); }
            self.conversion_takes = false;
            t = if i == 1 {
                let fine = self.fine_type(operand.node(), &t);
                self.convert_once_declared(&t, &dst, kids[i].tok().unwrap(), Some(env), Some(ctx.clone()), Some(declared.clone()), Some(fine))
            } else {
                self.convert_once(&t, &dst, kids[i].tok().unwrap(), Some(env), None)
            };
            if i == 1 && self.conversion_takes {
                self.hand_on(operand.node()); // the conversion takes its fresh source; a read one leaves it a temporary (R28)
            }
            if self.test_body && (i + 2 < kids.len() || !self.consumed_ops.contains(&node.id())) {
                t = self.unwrap_call(kids[i].tok().unwrap(), t, env, None);
            }
            let result = match &t { Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && !n.args.is_empty() => &n.args[0], _ => &t };
            if known(result) && !self.loan_carrying_or_cursor(result) && !self.holds_loan(result) {
                self.carried.truncate(incoming_loans); // D-419: keep enclosing receiver/argument loans.
            }
            i += 2;
        }
        t
    }

    /// The declared conversion for the pair (`s`, `d`): a `convert to d` member of the source's type, or a
    /// `convert from s` member of the target's (6.13, X-551). A member without `export` resolves only inside the
    /// module that declares it, so the pair has no conversion elsewhere. A refined source is a value of its base
    /// (6.3): the member converts the base's values, as a built-in row does.
    pub fn member_conversion(&self, s: &Type, d: &Type) -> MemberConv<'a> {
        let src = match s {
            Type::Refined { base, .. } => Type::Named(base.clone()),
            _ => s.clone(),
        };
        let mut found: Vec<(DeclRef<'a>, Convert<'a>)> = Vec::new();
        for (t, direction, other) in [(&src, "to", d), (d, "from", &src)] {
            if !matches!(t, Type::Named(_)) {
                continue;
            }
            let Some(decl) = self.decl_of(t) else { continue };
            if decl.kind != "class" && decl.kind != "enum" {
                continue;
            }
            for cvm in self.dc.instantiated_conversions(&decl, t) {
                if cvm.direction == direction && cvm.other == *other && (cvm.exported || decl.module == self.module) {
                    found.push((decl.clone(), cvm.clone()));
                }
            }
        }
        match found.len() {
            0 => MemberConv::None,
            1 => {
                let (decl, cvm) = found.pop().unwrap();
                MemberConv::One(decl, cvm)
            }
            _ => MemberConv::Two,
        }
    }

    /// The two steps from text to a newtype over a refined integer (6.3, 6.13, D-907): `as Name` takes the
    /// newtype's representation, and text reaches that representation by `as Int<...>` alone.
    fn newtype_text_hint(&self, s: &Type, d: &Type) -> Option<String> {
        let Type::Named(_) = d else { return None };
        let dd = self.decl_of(d)?;
        if dd.kind != "type" { return None; }
        let rep = dd.alias.clone()?;
        let Type::Refined { base, kind, .. } = &rep else { return None };
        if kind != "range" || !crate::types::INT_TYPE_NAMES.contains(&base.name.as_str()) || !self.dc.is_core_type(&rep) { return None; }
        if !matches!(cv::base_of(s), Some("String" | "StringView")) || !self.dc.is_core_type(s) { return None; }
        Some(format!("`as {}` takes its representation {}; convert in two steps, `let n = text as {} or fail`, then `{}(n)`", d.show(), rep.show(), rep.show(), d.show()))
    }

    pub fn newtype_conversion(&self, src: &Type, dst: &Type) -> Option<(DeclRef<'a>, Type, bool, bool)> {
        self.dc.newtype_conversion(src, dst)
    }

    /// One `as T` of a chain: the conversion for (type of the operand, `T`) and its result type. The IR builder
    /// resolves the same pair again (`resolve_conversion`, `member_conversion`) to name the backends' row or
    /// member. `operand` is the (path, marker) of the chain's operand, for the first `as`: a declared member
    /// written `owned` consumes it, and the use site needs `move` (or `copy`).
    /// The failure set of a checked region (6.4, 8.1; X-1401): the union of its checked operators' sets, each the set
    /// its checked operation's signature lists (`+` on an `Int32` is `Int32.add`, which `fails NumericOverflow`; `/` on
    /// a `Decimal` is `Decimal.div`), named through reference/library/failure-kinds.json. Open where the operation has
    /// no written bound (checker/typer.py `region_failures`).
    pub fn region_failures(&self, checked: &[Token]) -> FailureSet {
        let mut out = FailureSet::default();
        for op in checked {
            let ty = self.region_types.get(&(op.line, op.col)).map(String::as_str).unwrap_or("Decimal");
            let bound = crate::effects::checked_operation(&op.text)
                .and_then(|name| self.dc.prelude_decls.get(ty).and_then(|d| d.methods.get(name)).and_then(|sig| sig.failures.clone()));
            match bound {
                Some(fs) => out = out.join(&fs),
                None => return FailureSet::open(),
            }
        }
        out
    }

    pub fn convert_once(&mut self, src: &Type, dst: &Type, as_tok: &Token, env: Option<&Env>, operand: Option<(Option<String>, Option<String>)>) -> Type {
        self.convert_once_declared(src, dst, as_tok, env, operand, None, None)
    }

    /// `convert_once` for the first `as` of a chain, with its operand's type before the facts sharpened it:
    /// `Some(None)` when the operand is not a place and so declares nothing, `None` when `src` is it (P0; X-1402).
    /// `fine` is the operand's type narrowed to the first cut's interval (`fine_type`), for the warning E-REF-004 alone.
    pub fn convert_once_declared(&mut self, src: &Type, dst: &Type, as_tok: &Token, env: Option<&Env>, operand: Option<(Option<String>, Option<String>)>, declared: Option<Option<Type>>, fine: Option<Type>) -> Type {
        self.dc.check_keys(dst, as_tok, None, false);
        let mut s = strip(src).clone();
        if let Type::Loan { inner, .. } = &s {
            s = strip(inner).clone();
        }
        let d = strip(dst).clone();
        if let Some((decl, rep, wrapping, proved)) = self.newtype_conversion(&s, &d) {
            if !wrapping && decl.module != self.module {
                self.rec("E-NAM-004", format!("representation of {} is not visible outside its declaring module {}", decl.name, decl.module), "LANG-06-14", as_tok, Self::nam(&decl.name, vec![]));
                return unknown("private representation");
            }
            let rep_base = if let Type::Refined { base, .. } = &rep { base.as_type() } else { rep.clone() };
            if wrapping && is_strlit(&s) && rep_base == string() {
                self.eff.add("alloc", "proved", Some(as_tok)); // X-17's literal-to-owned-String representation
            }
            if self.is_bearing(&rep) {
                self.conversion_takes = true; // a newtype conversion takes its representation (6.14)
                let (path, marker) = operand.clone().unwrap_or((None, None));
                if matches!(src, Type::Loan { .. }) || (path.is_some() && matches!(marker.as_deref(), None | Some("alias" | "editable"))) {
                    let shown = path.as_deref().unwrap_or("the operand");
                    self.own_err("E-OWN-001", format!("a newtype conversion takes ownership of its representation: write `move {shown}` or `copy {shown}`"), as_tok, shown, "move or copy required", "LANG-07-01", "");
                }
            }
            let mut proved = proved;
            if wrapping && proved && self.handled_as.contains(&(as_tok.line, as_tok.col)) && !self.is_linear(&rep) {
                proved = false; // P0 (X-1402): a handled proved wrap stays the checked one
                self.proved_conversion(as_tok, &s, &d, "newtype");
            }
            if wrapping && !proved && self.is_linear(&rep) {
                self.obl_err("E-OBL-001", format!("an unproved conversion to {} would discard its linear representation on failure: prove the refinement before wrapping", d.show()), as_tok, &format!("{}:{}", as_tok.line, as_tok.col), "linear representation", "LANG-10-01");
            }
            let view = self.dc.view_newtype(if wrapping { &d } else { &s });
            let mut result = if wrapping { d } else { rep };
            if view {
                let path = operand.as_ref().and_then(|(p, _)| p.as_deref());
                if let Some(p) = path {
                    let loan = self.own.add_loan(p, "alias", None, self.depth, as_tok.line);
                    self.carried.push(loan);
                }
                let origin = if let Type::Loan { origin, .. } = src { origin.clone() } else { path.map(root_of).unwrap_or_else(|| "value".into()) };
                result = Type::Loan { inner: Box::new(result), mode: "alias".into(), origin };
            }
            // 6.13 (X-1401)
            return if wrapping && !proved { with_failures(named_args("Outcome", vec![result]), crate::effects::conversion_failures("newtype_validate")) } else { result };
        }
        if is_strlit(&s) {
            s = string_view(); // a string literal is a `StringView from static` (6.6)
        }
        if !known(&s) || !known(&d) {
            return unknown("conversion");
        }
        // the rows are keyed by the built-in types, not by their spellings: a user's class named `Int` is itself,
        // and converts by declaration alone (D-516)
        let core_pair = match (cv::base_of(&s), cv::base_of(&d)) {
            (Some(_), Some(_)) => self.dc.is_core_type(&s) && self.dc.is_core_type(&d),
            _ => false,
        };
        let resolved = match Self::resolve_conversion(&s, &d, core_pair) {
            // a declared refinement within the target converts nothing (E-TYP-181); one only the interval rules prove
            // within is the checked conversion, which cannot fail, and the warning E-REF-004 (P0, X-1402)
            Resolved::Identity(why) if matches!(d, Type::Refined { .. }) => {
                let dec = match &declared { None => Some(s.clone()), Some(Some(t)) => Some(strip(t).clone()), Some(None) => None };
                if dec.as_ref().map_or(false, |t| Self::refinement_within(t, &d)) {
                    Resolved::Identity(why)
                } else {
                    self.proved_conversion(as_tok, &s, &d, "refine");
                    Resolved::Refine
                }
            }
            r => r,
        };
        if let (Resolved::Refine, Some(f)) = (&resolved, &fine) {
            if Self::refinement_within(strip(f), &d) {
                self.proved_conversion(as_tok, strip(f), &d, "refine"); // the first cut proves it (X-1402)
            }
        }
        match resolved {
            Resolved::Identity(why) => {
                self.typ("E-TYP-181", format!("`as {}` converts nothing: the operand already has type {} ({why})", d.show(), s.show()), as_tok, "a different type", &s.show(), "as", "LANG-06-14");
                d
            }
            Resolved::None => {
                match self.member_conversion(&s, &d) {
                    MemberConv::Two => {
                        self.typ("E-TYP-182", format!("two conversions are declared from {} to {}: the source declares `convert to` and the target declares `convert from`: one conversion per pair (6.13)", s.show(), d.show()), as_tok, "one conversion", "two", "as", "LANG-06-15");
                        return unknown("two conversions");
                    }
                    MemberConv::One(decl, cvm) => {
                        let text_copy = cvm.direction == "from" && cvm.owned && cvm.sig.params[0].1 == string() && self.dc.is_core_type(&s) && cv::base_of(&s) == Some("StringView");
                        if text_copy { self.eff.add("alloc", "proved", Some(as_tok)); }
                        if cvm.owned && !text_copy {
                            self.conversion_takes = true; // a member written `owned` consumes its source (6.13, X-551)
                            if let Some((Some(p), omk)) = &operand {
                                // `editable` is refused for every conversion operand where the marker is read
                                // (7.5), so only a bare place and a loan marker reach here
                                if omk.is_none() && self.is_bearing(&s) {
                                    self.own_err("E-OWN-001", format!("`as {}` consumes its source ({} declares it `owned`): write `move {p} as {}` or `copy {p} as {}`", d.show(), decl.name, d.show(), d.show()), as_tok, p, "move or copy required", "LANG-07-01", "");
                                } else if omk.as_deref() == Some("alias") {
                                    self.own_err("E-OWN-001", format!("`as {}` consumes its source: `alias {p}` is a loan; write `move {p} as {}` or `copy {p} as {}`", d.show(), d.show(), d.show()), as_tok, p, "wrong marker", "LANG-07-01", "");
                                }
                            }
                        }
                        if let Some(env) = env {
                            // the member's effects reach the use site, as a callee's reach its caller (11.3)
                            let label = self.method_label(&decl, &cvm.sig.name);
                            let summary = self.callee_summary(Some(&decl), &cvm.sig, &label);
                            self.import_call(&summary, as_tok, None, &[], env, false);
                        }
                        // text to a derived enum fails `conversion.parse`; a declared conversion keeps an open set (6.13; X-1401)
                        let failures = if cvm.derived && decl.kind == "enum" { crate::effects::conversion_failures("parse_enum") } else { FailureSet::open() };
                        return if cvm.fallible { with_failures(named_args("Outcome", vec![d.clone()]), failures) } else { d.clone() };
                    }
                    MemberConv::None => {}
                }
                let hint = cv::rounding_hint(cv::base_of(&s).unwrap_or(""), cv::base_of(&d).unwrap_or("")).map(str::to_string).or_else(|| self.newtype_text_hint(&s, &d));
                let why = hint.map(|h| format!(": {h}")).unwrap_or_default();
                let names = diagnostic_types(&[&s, &d]);
                self.typ("E-TYP-180", format!("no conversion from {} to {}{why} (6.13)", names[0], names[1]), as_tok, &format!("a conversion from {} to {}", names[0], names[1]), "none", "as", "LANG-06-14");
                unknown("no conversion")
            }
            Resolved::Refine => {
                if crate::effects::lowering_allocates("failure_payload") { self.eff.add("alloc", "proved", Some(as_tok)); }
                let result = if self.loan_carrying(&d) {
                    let path = operand.as_ref().and_then(|(p, _)| p.as_deref());
                    if let Some(p) = path {
                        let loan = self.own.add_loan(p, "alias", None, self.depth, as_tok.line);
                        self.carried.push(loan);
                    }
                    let origin = if let Type::Loan { origin, .. } = src { origin.clone() } else { path.map(root_of).unwrap_or_else(|| "value".into()) };
                    Type::Loan { inner: Box::new(d), mode: "alias".into(), origin }
                } else { d };
                with_failures(named_args("Outcome", vec![result]), crate::effects::conversion_failures("refine"))
            },
            Resolved::Builtin(c) => {
                if c.allocates() || (c.fallible && crate::effects::lowering_allocates("failure_payload")) {
                    self.eff.add("alloc", "proved", Some(as_tok)); // a new String or Bytes (6.6)
                }
                if c.fallible {
                    with_failures(named_args("Outcome", vec![d]), crate::effects::conversion_failures(&c.kind))
                } else {
                    d
                }
            }
        }
    }

    /// The conversion for the pair (`s`, `d`), both stripped and known: a built-in row, a base type into a
    /// refinement of it (`Refine`, the old `validate`), the identity (nothing to convert, with the section that
    /// says so), or none. `core_pair` says whether both sides are core built-in types here: the rows are keyed by
    /// the built-in types, not by their spellings, so a user's class named `Int` is itself and converts by
    /// declaration alone (D-516).
    pub fn resolve_conversion(s: &Type, d: &Type, core_pair: bool) -> Resolved {
        if let Type::Refined { base: dbase, lo: dlo, hi: dhi, kind: dkind } = d {
            let s_base = match s {
                Type::Refined { base, .. } => Type::Named(base.clone()),
                _ => s.clone(),
            };
            if s_base == Type::Named(dbase.clone()) {
                // a refinement into a refinement whose range contains it is a subtype already (6.3)
                if let Type::Refined { lo: slo, hi: shi, kind: skind, .. } = s {
                    let within = skind == dkind && dlo.map_or(true, |l| slo.map_or(false, |x| x >= l)) && dhi.map_or(true, |h| shi.map_or(false, |x| x <= h));
                    if within {
                        return Resolved::Identity("6.3, 6.13");
                    }
                }
                return Resolved::Refine;
            }
            if core_pair && dkind == "range" && is_int_type(&dbase.name) && matches!(cv::base_of(s), Some("String" | "StringView")) {
                let bound = |n: &Option<i128>| n.map(|n| n.to_string()).unwrap_or_else(|| "_".into());
                return Resolved::Builtin(Conversion { kind: "parse_refined", source: cv::base_of(s).unwrap().into(),
                    target: format!("{}:{}:{}", dbase.name, bound(dlo), bound(dhi)), fallible: true });
            }
            return Resolved::None;
        }
        if let Type::Refined { base, .. } = s {
            if Type::Named(base.clone()) == *d {
                return Resolved::Identity("6.3, 6.13");
            }
        }
        let (Some(sname), Some(dname)) = (cv::base_of(s), cv::base_of(d)) else { return Resolved::None };
        if s == d || (core_pair && cv::same_builtin(sname, dname)) {
            return Resolved::Identity("6.13");
        }
        if !core_pair {
            return Resolved::None;
        }
        match cv::resolve(sname, dname) {
            Some(c) => Resolved::Builtin(c),
            None => Resolved::None,
        }
    }

    pub fn marker(&mut self, node: N<'a>, env: &Env) -> Type {
        let kids = node.kids();
        let pl = node.find("place").unwrap();
        self.in_marker = true;
        let mut t = self.place_type_value(pl, env, false, kids.len() == 2);
        self.in_marker = false;
        let mtok = kids[0].tokens()[0].clone();
        let mk = mtok.text.clone();
        let members: Vec<N<'a>> = pl.child_nodes("memberName");
        let call_follows = kids.len() > 2 && kids[2].text_is("(") && !members.is_empty();
        // 5.6: a marker takes a place, optionally followed by a call on it; a function's name is not a place, so a
        // marker written on a call of a function (`alias first(alias xs)`) marks nothing: the call is written plain
        // and the markers sit on its arguments (D-382). The call is then checked as the plain call it is.
        let root_tok = pl.direct_tokens()[0].clone();
        let func_call = kids.len() > 2
            && kids[2].text_is("(")
            && members.is_empty()
            && root_tok.text != "self"
            && env_lookup(env, &root_tok.text).is_none()
            && self.dc.table.get(&root_tok.text).map_or(false, |d| d.kind == "func");
        if func_call {
            self.own_err(
                "E-OWN-001",
                format!("`{mk} {}(…)`: a marker takes a place (5.6), and `{}` is a function, not a place: write `{}(…)` and put the markers on its arguments", root_tok.text, root_tok.text, root_tok.text),
                &mtok,
                &root_tok.text,
                "marker on a call",
                "LANG-07-01",
                "",
            );
        }
        // the receiver of the call that follows is the place without the method's name, its elements included (D-2549)
        let path = if !call_follows {
            self.path_of_place(pl)
        } else {
            let whole = self.path_of_place(pl);
            whole.rsplit_once('.').map(|(head, _)| head.to_string()).unwrap_or(whole)
        };
        if !func_call {
            self.use_place(Some(&path), &mtok, if mk == "copy" { "copy" } else { &mk }, env);
        }
        if mk == "copy" {
            // `copy v` of a binding that holds a loan copies the value it lends, narrowed or not (7.5; D-341)
            let declared = if !call_follows { self.declared_type(pl, env) } else { unknown("") };
            let base = Self::lent(&declared).unwrap_or_else(|| strip(&declared).clone());
            if known(&base) && self.dc.copy_allocates(&base) {
                self.eff.add("alloc", "proved", Some(&mtok));
            }
            // `copy x` of a `T` needs `T implements Copyable` (6.10, X-513; D-352)
            if (known(&base) || matches!(base, Type::TypeParam(_))) && !self.dc.is_copyable(&base) {
                let rule = if matches!(&base, Type::Named(n) if (n.package.is_empty() && n.name == "Shared") || (n.package.is_empty() && n.name == "Weak")) { "LANG-07-08" } else { "LANG-07-01" };
                self.copy_refused.insert((mtok.line, mtok.col));
                let fix = if let Type::TypeParam(n) = &base { format!(": bound it, `where {n} implements Copyable` (6.10)") } else { String::new() };
                self.own_err("E-OWN-002", format!("`copy {path}`: {} is not Copyable (6.11){fix}", base.show()), &mtok, &path, "copy of a non-copyable place", rule, "");
            }
        }
        if kids.len() > 2 {
            self.receiver = Some((path.clone(), mk.clone()));
        } else if let Some(mode) = self.arg_mode.clone() {
            let mut ok = self.use_ok;
            if mk == "move" || mk == "copy" {
                if mode == "editable" {
                    self.own_err("E-OWN-001", format!("an `editable` parameter takes `editable {path}`, not `{mk}`"), &mtok, &path, "wrong marker", "LANG-07-01", "");
                    ok = false;
                } else if mode == "loan" {
                    self.own_err("E-OWN-001", format!("a stored loan takes `alias {path}` or `editable {path}`, not `{mk}`"), &mtok, &path, "wrong marker", "LANG-07-06", "");
                    ok = false;
                }
                if mk == "move" && ok {
                    self.reserve(&path, "move", &mtok);
                }
            } else if mk == "editable" {
                if mode == "owned" {
                    self.own_err("E-OWN-001", format!("an `owned` parameter takes `move {path}` or `copy {path}`, not `editable`"), &mtok, &path, "wrong marker", "LANG-07-01", "");
                    ok = false;
                }
                if ok {
                    self.reserve(&path, "editable", &mtok);
                }
            } else {
                if mode == "owned" {
                    self.own_err("E-OWN-001", format!("an `owned` parameter takes `move {path}` or `copy {path}`, not `alias`"), &mtok, &path, "wrong marker", "LANG-07-01", "");
                    ok = false;
                }
                if ok {
                    self.reserve(&path, "alias", &mtok);
                }
            }
        } else {
            self.pending = Some((path.clone(), mk.clone(), mtok.clone()));
        }
        // the call's receiver, narrowed where the marker stands, captured before the loan drops that fact (6.8)
        let mut narrowed_recv: Option<Type> = None;
        if mk == "editable" {
            let saved = std::mem::take(&mut self.facts);
            let decl_t = self.place_prefix_type(pl, env, call_follows);
            self.facts = saved;
            let decl_t = strip(&decl_t).clone();
            if let Type::Refined { kind, .. } = &decl_t {
                if kind == "length" {
                    self.ref_("E-REF-003", format!("`{path}` has a length refinement and may not be loaned editable"), &mtok, "violated", &decl_t.show(), "", "");
                }
            }
            if call_follows {
                narrowed_recv = Some(self.fact_type(Some(&path), decl_t));
            }
            self.inval_log.push(path.clone());
            self.facts.invalidate(&path);
        }
        if kids.len() == 2 {
            if (mk == "alias" || mk == "editable") && (known(&t) || matches!(t, Type::TypeParam(_))) && !t.is_loan() {
                return Type::Loan { inner: Box::new(t), mode: mk, origin: pl.direct_tokens()[0].text.clone() };
            }
            if mk == "copy" {
                if let Some(owned) = Self::lent(&t) {
                    return owned; // a copy is owned, whatever the place holds (7.5; D-341)
                }
            }
            return t;
        }
        let mut rest: Vec<C<'a>> = kids[2..].to_vec();
        if rest[0].is("methodCall") {
            let mc = rest[0].node().unwrap();
            t = self.method_call(&t, mc, env);
            if let Some(types) = self.node_types.as_mut() {
                types.insert(mc.id(), t.clone());
            }
            rest = rest[1..].to_vec();
        } else if rest[0].text_is("(") {
            let al = kids.iter().filter_map(|k| k.node()).find(|k| k.name() == "argList");
            if !members.is_empty() {
                let prefix_t = if let Some(n) = narrowed_recv.take() {
                    n // captured before `editable` invalidated the receiver (6.8)
                } else {
                    let prefix_t = self.place_prefix_type(pl, env, true);
                    self.fact_type(Some(&path), prefix_t) // a receiver narrowed where the marker stands keeps its narrowing (6.8)
                };
                // the place node carries the receiver type the call was checked at, so lowering sees a narrowed `T` (6.8)
                if let Some(nt_) = self.node_types.as_mut() {
                    nt_.insert(pl.id(), prefix_t.clone());
                }
                let last = members.last().unwrap().tokens()[0].clone();
                let msg = format!("`{}`", last.text);
                self.dc.records.retain(|r| !(r.code == "E-NAM-001" && r.line == last.line && r.message.contains(&msg)));
                if mk == "editable" && self.receiver_mode(&prefix_t, &last.text).as_deref() == Some("editable self") && self.unmarked_editable_root(&path, env) {
                    self.redundant_markers.insert((mtok.line, mtok.col)); // the declaration shows it (X-345)
                }
                t = self.method_call_named(&prefix_t, &last, al, env);
            } else if let Type::Fn { kind, .. } = strip(&t).clone() {
                let ft = strip(&t).clone();
                if kind == "fn mut" && mk == "editable" && self.unmarked_editable_root(&path, env) {
                    self.redundant_markers.insert((mtok.line, mtok.col)); // the declaration shows it (X-345)
                }
                if kind == "fn mut" && mk != "editable" {
                    self.own_err("E-OWN-001", format!("a `fn mut` closure is called `editable {path}(…)`, not `{mk}`"), &mtok, &path, "wrong call marker", "LANG-08-02", "");
                } else if kind == "fn once" && mk != "move" {
                    self.own_err("E-OWN-001", format!("a `fn once` closure is called `move {path}(…)`: it is consumed by the call"), &mtok, &path, "wrong call marker", "LANG-08-02", "");
                }
                let info = self.closures.get(&root_of(&path)).cloned();
                for (cp, cm) in info.as_ref().map(|i| i.captures.clone()).unwrap_or_default() {
                    if cm == "editable" {
                        self.inval_log.push(cp.clone());
                        self.facts.invalidate(&cp);
                    }
                }
                t = self.call_fn(&ft, al, env, "closure", Some(&mtok), info.and_then(|i| i.eff));
            } else {
                self.receiver = None;
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                if known(&t) {
                    // a marked call of a value that is no function is the plain call's E-TYP-040 (D-382)
                    let s = strip(&t).clone();
                    self.typ("E-TYP-040", format!("call of a value of type {}", s.show()), &root_tok, "a function type", &s.show(), "call", "LANG-06-01");
                }
                t = unknown("call");
            }
            rest = rest.into_iter().filter(|r| r.is("postfix")).collect();
            // the marker's own node carries the type of the call it marks, which lowering reads when more follows (D-2310)
            if let (false, Some(mark), Some(types)) = (rest.is_empty(), kids[0].node(), self.node_types.as_mut()) {
                types.insert(mark.id(), t.clone());
            }
        }
        self.receiver = None;
        self.marker_call_field(pl, &mk, &mtok, &rest, env);
        let mut fresh = true; // what follows a marked call has the call's result as its receiver
        for pf in rest {
            if pf.is("postfix") {
                let pfn = pf.node().unwrap();
                self.temp_field_siblings(&t, pfn);
                self.receiver_span = Some(Self::span_names(kids.iter().take_while(|k| !matches!(k, C::N(n) if n.same(pfn)))));
                (t, fresh) = self.temp_postfix(&t, pfn, env, fresh, false, false);
                if let Some(types) = self.node_types.as_mut() {
                    types.insert(pfn.id(), t.clone()); // as a chain with no marker records each step (D-2310)
                }
            }
        }
        t
    }

    /// The names the expression made of `parts` reads: a receiver expression's (D-1595).
    fn span_names<'b>(parts: impl Iterator<Item = &'b C<'a>>) -> BTreeSet<String> where 'a: 'b {
        parts.flat_map(|c| c.tokens()).filter(|tk| tk.kind == Kind::Lower).map(|tk| tk.text.clone()).collect()
    }

    pub fn call_fn(&mut self, ft: &Type, al: Option<N<'a>>, env: &Env, where_: &str, tok: Option<&Token>, known_eff: Option<Summary>) -> Type {
        let (params, ret, modifiers, param_modes) = match ft {
            Type::Fn { params, ret, modifiers, param_modes, .. } => (params.clone(), (**ret).clone(), modifiers.clone(), param_modes.clone()),
            _ => return unknown(""),
        };
        let mut sig = Sig::simple(where_, params.iter().enumerate().map(|(i, p)| (format!("p{i}"), p.clone(), param_modes.get(i).cloned().unwrap_or_default())).collect(), ret, modifiers);
        sig.failures = Some(failure_set(ft));
        self.call_decl = None;
        self.call_label = "closure".into();
        // A substituted null constant has no invocation, including in a hook's unreachable present arm.
        let absent = self.coll_path.as_ref().and_then(|p| env_lookup(env, p)).is_some_and(|b| b.absent_callable);
        let mut s = if absent { Summary::default() } else { known_eff.clone().unwrap_or_else(|| self.declared_summary(&sig)) };
        if !absent {
            if let Some(info) = ft.deferred() {
                // The call imports the closure's effects; its result's facts come with the result's type (D-1581).
                s = crate::future_effects::flat(&s);
                // An inferred-pure closure still carries the authorities its callees take (D-1553).
                s.imports(&Summary { authorities: info.poll.authorities.clone(),
                    authority_exclusions: info.poll.authority_exclusions.clone(),
                    auth_paths: info.poll.auth_paths.clone(), needs_auth: info.poll.needs_auth,
                    ..Summary::default() }, None, &[]);
                s.cancels = info.poll.cancels;
                s.cancel_params = info.poll.cancel_params.clone();
                s.cancel_guards = info.poll.cancel_guards.clone();
            }
        }
        self.summaries.insert("closure".into(), s);
        let t = match tok {
            Some(t) => t.clone(),
            None => al.and_then(|a| a.first_token()).cloned().unwrap_or_else(|| synth("(", 1, 1)),
        };
        if matches!(ft, Type::Fn { kind, .. } if kind == "fn once") { self.charge_drop(ft, &t); }
        let mut m = BTreeMap::new();
        self.check_call(&sig, al, env, &mut m, where_, &t)
    }

    /// The declared type of a marked place, without its last member when `drop_last` (the method a marked receiver
    /// calls, `editable us[0].fill(6)`): its fields, a tuple's elements and a list's elements at a literal or a variable
    /// index, which `place_type` proved where the marker stands (7.2, 7.5; D-2549). checker/typer.py's
    /// `place_prefix_type`.
    pub fn place_prefix_type(&mut self, pl: N<'a>, env: &Env, drop_last: bool) -> Type {
        let kids: Vec<C<'a>> = pl.kids().into_iter().skip(1).collect();
        let last = if drop_last { kids.iter().rposition(|k| k.is("memberName")) } else { None };
        let mut t = self.root_type(pl.direct_tokens()[0], env);
        for (n, k) in kids.iter().enumerate() {
            if Some(n) == last {
                break;
            }
            let index = match k {
                C::N(m) if m.name() == "memberName" => {
                    t = self.member_type(&t, m.tokens()[0]);
                    continue;
                }
                C::T(tk) if tk.kind == Kind::Int => Some(tk.text.parse::<usize>().unwrap_or(usize::MAX)),
                C::T(tk) if tk.kind == Kind::Lower => None,
                _ => continue,
            };
            let st = match strip(&t) {
                Type::Refined { base, .. } => Type::Named(base.clone()),
                other => other.clone(),
            };
            t = match (&st, index) {
                (Type::Tuple(items), Some(i)) => items.get(i).cloned().unwrap_or_else(|| unknown("tuple field")),
                (Type::Named(nt), _) if nt.package.is_empty() && matches!(nt.name.as_str(), "List" | "Array" | "FixedList") && !nt.args.is_empty() => nt.args[0].clone(),
                _ => unknown("element"),
            };
        }
        t
    }

    pub fn place_type(&mut self, pl: N<'a>, env: &Env) -> Type {
        self.place_type_access(pl, env, false)
    }

    pub fn place_type_access(&mut self, pl: N<'a>, env: &Env, writing: bool) -> Type {
        self.place_type_value(pl, env, writing, false)
    }

    fn place_type_value(&mut self, pl: N<'a>, env: &Env, writing: bool, as_value: bool) -> Type {
        let ts = pl.direct_tokens();
        let path = self.path_of_place(pl);
        if as_value && env_lookup(env, &ts[0].text).is_none() {
            if let Some(d) = self.dc.table.get(&path).cloned().filter(|d| d.kind == "func") {
                if let Some(sig) = &d.sig {
                    self.entry_main_ref(&d, ts[0]);
                    return self.function_value(sig, &BTreeMap::new(), &d, ts[0]);
                }
            }
        }
        let mut t = self.root_type(ts[0], env);
        let mut skip = 1;
        let first = pl.kids().get(2).and_then(|k| k.node()).filter(|n| n.name() == "memberName").map(|n| n.tokens()[0].text.clone());
        if let (Some(first), true) = (first, self.aliases.contains_key(&ts[0].text) && env_lookup(env, &ts[0].text).is_none()) {
            if let Some(dq) = self.dc.table.get(&format!("{}.{first}", ts[0].text)).cloned().filter(|d| d.kind == "const") {
                // `copy boxes.h`: a module constant read through its module's alias is that constant (7.2, 9.3; X-1333)
                t = self.const_use_type(&dq.module, &dq.name, dq.alias.as_ref());
                self.route_group_value(&t, ts[0], &format!("`{}.{first}`", ts[0].text));
                skip = 3;
            }
        }
        for k in pl.kids().into_iter().skip(skip) {
            if writing && k.text_is("[") {
                let coll = strip(&t);
                if matches!(coll, Type::Refined { kind, .. } if kind == "length") {
                    self.ref_("E-REF-003", format!("{} may not be mutated through an index", coll.show()), k.tok().unwrap(), "violated", &coll.show(), "", "");
                }
            }
            match k {
                C::N(n) if n.name() == "memberName" => t = self.member_type_as(&t, n.tokens()[0], as_value),
                C::T(tk) if tk.kind == Kind::Int => {
                    let s = strip(&t).clone();
                    if !writing && !self.declaring {
                        self.check_read_index_place(&s, tk);
                    }
                    if writing {
                        self.check_index_place(&s, tk);
                        if let Type::Named(n) = &s {
                            if n.package.is_empty() && matches!(n.name.as_str(), "List" | "Array" | "FixedList") && !n.args.is_empty() {
                                // the write is proved against the current count, as the read is (6.7; D-1674)
                                let prefix = self.path_of_place_prefix(pl, tk);
                                let saved = std::mem::replace(&mut self.coll_path, Some(prefix));
                                self.index_proof(&s, n, &literal_type(tk), None, tk, true);
                                self.coll_path = saved;
                            }
                        }
                    }
                    t = match &s {
                        Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "List" | "Array" | "FixedList") && !n.args.is_empty() => n.args[0].clone(),
                        _ => unknown("element"),
                    };
                }
                C::T(tk) if tk.kind == Kind::Lower => t = self.variable_index_place(pl, tk, &t, env),
                _ => {}
            }
        }
        let p = self.path_of_place(pl);
        self.fact_type(Some(&p), t)
    }

    /// `ts[i]` in a place, which a marker takes (`alias ts[i]`, 7.2; D-2545, X-1380): the index, a binding's name, is
    /// read and proved as the index of a read `ts[i]` is, a lower bound of at least 0 and `i < ts.count()` in force
    /// (6.3), else E-REF-002; a `List`'s, an `Array`'s or a `FixedList`'s element is the place's type. Anything else
    /// has no element place. checker/typer.py's `variable_index_place`.
    fn variable_index_place(&mut self, pl: N<'a>, tok: &'a Token, t: &Type, env: &Env) -> Type {
        let s = strip(t).clone();
        let base = match &s {
            Type::Refined { base, .. } => Type::Named(base.clone()),
            other => other.clone(),
        };
        let element = match &base {
            Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "List" | "Array" | "FixedList") && !n.args.is_empty() => Some(n.clone()),
            _ => None,
        };
        let elem_t = element.as_ref().map(|n| n.args[0].clone()).unwrap_or_else(|| unknown("element"));
        if self.declaring {
            return elem_t;
        }
        let kids = pl.kids();
        let at = kids.iter().position(|k| k.tok().is_some_and(|t| std::ptr::eq(t, tok))).unwrap_or(1);
        let bracket: &'a Token = kids.get(at.wrapping_sub(1)).and_then(|k| k.tok()).unwrap_or(tok);
        if env_lookup(env, &tok.text).is_none() {
            self.rec("E-NAM-001", format!("`{}` is not declared: the index of a marked element is a binding's name or a literal", tok.text), "LANG-04-03", tok, Self::nam(&tok.text, vec![]));
            return elem_t;
        }
        self.use_place(Some(&tok.text), tok, "read", env);
        let root = self.root_type(tok, env);
        let it = self.fact_type(Some(&tok.text), root);
        if known(strip(&it)) && int_bounds(strip(&it)).is_none() {
            let displays = diagnostic_types(&[&it, &named("Int")]);
            self.typ("E-TYP-040", format!("index has type {}, expected an integer", displays[0]), tok, &displays[1], &displays[0], "index", "LANG-06-01");
        }
        if let Some(n) = element {
            let prefix = self.path_of_place_prefix(pl, bracket);
            let saved = std::mem::replace(&mut self.coll_path, Some(prefix));
            let saved_index = std::mem::replace(&mut self.index_path, Some(tok.text.clone()));
            self.index_proof(&s, &n, &it, None, bracket, false);
            self.index_path = saved_index;
            self.coll_path = saved;
            return elem_t;
        }
        if known(&base) {
            let written = spelled(&pl.tokens());
            self.typ("E-TYP-040", format!("`{written}`: only a List's, an Array's or a FixedList's element is a place at a variable index (7.2)"), tok, "a List, Array or FixedList", &base.show(), "index", "LANG-06-01");
        }
        elem_t
    }

    /// An index place is an element of a `List`, `Array` or `FixedList` (6.7, 7.2): a write through an index into
    /// anything else, a map's entry, a set's member or a view's element included, is E-TYP-040, since no backend has
    /// such a place and a map's `set` is the operation that judges what it replaces (10.7; D-1674). checker/typer.py's
    /// `check_index_place`.
    /// A marked place's literal index reads a `List`'s, an `Array`'s or a `FixedList`'s element, or a tuple's (7.2):
    /// `alias m[0]` on a map or any other value has no such place, E-TYP-040, a map's entry being read with `get(key)`
    /// (6.7; D-2551). checker/typer.py's `check_read_index_place`.
    fn check_read_index_place(&mut self, coll: &Type, tok: &Token) {
        let base = match coll {
            Type::Refined { base, .. } => Type::Named(base.clone()),
            other => other.clone(),
        };
        if !known(&base) || matches!(base, Type::TypeParam(_) | Type::Tuple(_)) {
            return;
        }
        let named = |names: &[&str]| matches!(&base, Type::Named(n) if n.package.is_empty() && names.contains(&n.name.as_str()));
        if named(&["List", "Array", "FixedList"]) {
            return;
        }
        let shown = base.show();
        let hint = if named(&["Map", "OrderedMap", "FixedMap"]) { "read its entry with `get(key)`" } else { "only a List's, an Array's or a FixedList's element is a place" };
        self.typ("E-TYP-040", format!("{shown} has no index place: {hint} (6.7, 7.2)"), tok, "a List, Array or FixedList", &shown, "index place", "LANG-06-01");
    }

    fn check_index_place(&mut self, coll: &Type, tok: &Token) {
        let base = match coll {
            Type::Refined { base, .. } => Type::Named(base.clone()),
            other => other.clone(),
        };
        if !known(&base) || matches!(base, Type::TypeParam(_)) {
            return;
        }
        let named = |names: &[&str]| matches!(&base, Type::Named(n) if n.package.is_empty() && names.contains(&n.name.as_str()));
        if named(&["List", "Array", "FixedList"]) {
            return;
        }
        let shown = base.show();
        let keyed = named(&["Map", "OrderedMap", "FixedMap"]);
        let hint = if keyed { "write its entry with `set(key, value)`" } else { "only a List, Array or FixedList element is assigned through an index" };
        self.typ("E-TYP-040", format!("{shown} has no index place: {hint} (6.7, 7.2)"), tok, "a List, Array or FixedList", &shown, "index place", "LANG-06-01");
        if keyed {
            self.map_place_refused = Some((tok.clone(), self.dc.records.len() - 1, named(&["FixedMap"]), base.clone()));
        }
    }

    /// The correction of `m[k] = v` on a map: `m.set(k, v)` (6.7; D-1675), when the map's index is the place's last
    /// step and the statement is on one line. A `FixedMap`'s `set` fails `collection.full`, so its call is handled:
    /// `or fail` in a `try` function, implied in a test body, and with no single edit elsewhere, no correction (D-1893).
    /// The key and the value must be ones `set` takes, the map's `K` and `V`, or `set` would be refused (D-2012).
    /// checker/typer.py's `map_set_correction`.
    #[allow(clippy::too_many_arguments)]
    pub fn map_set_correction(&mut self, pl: N<'a>, e: N<'a>, idx: &Token, at: usize, fixed: bool, coll: &Type, value: &Type) {
        let pts = pl.tokens();
        let ets = e.tokens();
        if pts.len() < 4 || (pts[pts.len() - 2].line, pts[pts.len() - 2].col) != (idx.line, idx.col) || ets.is_empty() || pts[0].line != ets[ets.len() - 1].line {
            return;
        }
        if fixed && !(self.in_try || self.test_body) {
            return;
        }
        let Type::Named(map) = coll else { return };
        if map.args.len() < 2 || assignable(&literal_type(idx), &map.args[0]).0 != Some(true) || assignable(value, &map.args[1]).0 != Some(true) {
            return;
        }
        let handled = if fixed && !self.test_body { " or fail" } else { "" };
        let last = ets[ets.len() - 1];
        let replacement = format!("{}.set({}, {}){handled}", spelled(&pts[..pts.len() - 3]), idx.text, spelled(&ets));
        if let Some(r) = self.dc.records.get_mut(at) {
            r.correction = Some(crate::decls::correction("write a map entry with set", vec![crate::decls::edit(&self.dc.file, pts[0].line, pts[0].col, crate::decls::tok_end(last), &replacement)]));
        }
    }

    /// `m[k]` on a `Map`, `OrderedMap` or `FixedMap` is E-TYP-040: a map is read with `get(key)`, which lends the entry
    /// or gives null (6.7), and no backend indexes a map (D-1675). The correction writes `.get(k)`, only where an
    /// optional is wanted (expected, or the left operand of `??`), since elsewhere `get`'s `V?` is refused in turn and
    /// no single edit fixes it (D-1893).
    /// checker/typer.py's `map_index_refused`.
    fn map_index_refused(&mut self, s: &Type, open: &Token, e: N<'a>, close: Option<&Token>, wanted: bool) {
        let shown = s.show();
        self.typ("E-TYP-040", format!("{shown} is read with `get(key)`, not by an index: `m[k]` is defined only on a List, ListView, Array or FixedList (6.7)"), open, "a List, ListView, Array or FixedList", &shown, "index", "LANG-06-01");
        let ts = e.tokens();
        if !wanted {
            return;
        }
        if let (Some(close), Some(first), Some(last)) = (close, ts.first(), ts.last()) {
            if open.line == close.line && first.line == open.line && last.line == open.line {
                let replacement = format!(".get({})", spelled(&ts));
                let c = crate::decls::correction("read a map entry with get", vec![crate::decls::edit(&self.dc.file, open.line, open.col, crate::decls::tok_end(close), &replacement)]);
                self.dc.records.last_mut().unwrap().correction = Some(c);
            }
        }
    }

    /// The path of the part of a place before its index `upto`: `xs` in `xs[0]`, `self.items` in `self.items[2]`.
    pub fn path_of_place_prefix(&self, pl: N<'a>, upto: &Token) -> String {
        let ts = pl.direct_tokens();
        let mut parts = vec![ts[0].text.clone()];
        for k in pl.kids().into_iter().skip(1) {
            match k {
                C::T(t) if std::ptr::eq(t, upto) => break,
                C::N(n) if n.name() == "memberName" => parts.push(n.tokens()[0].text.clone()),
                C::T(t) if t.kind == Kind::Int => parts.push(format!("[{}]", t.text)),
                C::T(t) if t.kind == Kind::Lower => parts.push("[*]".into()),
                _ => {}
            }
        }
        parts.join(".")
    }

    pub fn root_type(&mut self, tok: &Token, env: &Env) -> Type {
        if tok.text == "self" {
            return self.self_type.clone().unwrap_or_else(|| unknown("self"));
        }
        if let Some(b) = env_lookup(env, &tok.text) {
            return b.ty;
        }
        if let Some(d) = self.dc.table.get(&tok.text).cloned() {
            if d.kind == "const" {
                let used = match &d.alias {
                    Some(a) if known(a) => Some(a.clone()),
                    _ => self.inferred_const(&d.module, &d.name).or_else(|| self.const_value_type(&d.name)).or_else(|| d.alias.clone()),
                };
                if let Some(t) = used {
                    self.route_group_value(&t, tok, &format!("`{}`", tok.text));
                    return t;
                }
            }
            if d.kind == "func" {
                if let Some(sig) = &d.sig {
                    self.entry_main_ref(&d, tok);
                    return self.function_value(sig, &BTreeMap::new(), &d, tok);
                }
            }
        }
        unknown("untyped binding")
    }

    /// A callable expression has one complete, monomorphic signature (LR 8.1).
    /// The arguments of a call that its callee's coercions convert (8.5; D-3002), for `fortis view --review`: each at its
    /// first token, with its length on that line and the coercion's name as the parameter writes it; a coerced parameter
    /// the call leaves to its default, at the callee's name.
    fn note_coerced_args(&mut self, sig: &Sig<'a>, pairs: &[(Param, Option<N<'a>>)], bound: &BTreeSet<String>, tok: &Token) {
        for c in sig.coerced.iter().filter(|c| c.target.is_some()) {
            match pairs.iter().find(|(p, _)| p.0 == c.param).and_then(|(_, e)| *e) {
                Some(e) => {
                    let ts = e.tokens();
                    let Some(first) = ts.iter().copied().find(|t| !matches!(t.kind, Kind::Newline | Kind::Nl)) else { continue };
                    let Some(last) = ts.iter().copied().filter(|t| t.line == first.line).last() else { continue };
                    let end = last.col + last.text.split('\n').next().unwrap_or("").chars().count();
                    self.coerced_args.insert((first.line, first.col, end.saturating_sub(first.col), c.name()));
                }
                None if !bound.contains(&c.param) => {
                    self.coerced_args.insert((tok.line, tok.col, tok.text.chars().count(), c.name()));
                }
                None => {}
            }
        }
    }

    /// A function with coerced parameters taken as a value (`let f = shown`, `apply(shown, 500)`): every call of the value
    /// runs the coercions (8.5), and nothing at that call names them, so each is noted at the function's name, where
    /// the value is made (D-3002; the outside reviews' Grok and Antigravity findings of 10 December).
    fn note_coerced_value(&mut self, sig: &Sig<'a>, tok: &Token) {
        for c in sig.coerced.iter().filter(|c| c.target.is_some()) {
            self.coerced_args.insert((tok.line, tok.col, tok.text.chars().count(), c.name()));
        }
    }

    /// A function's coerced parameters, bound when it is entered (8.5, X-1413): `let name: T = c(argument)`, with
    /// `or fail` when `c` is `try`. Each is a call of its coercion: the coercion's effects and failures join the
    /// function's summary, a `try` coercion needs a `try` function (E-ERR-001), and the coercion's result must be
    /// assignable to the written type (E-TYP-040, E-REF-001). checker/typer.py's `coerce_at_entry`.
    pub fn coerce_at_entry(&mut self, sig: &Sig<'a>, env: &Env) {
        for c in sig.coerced.iter().filter(|c| c.target.is_some()) {
            let target = c.target.as_deref().unwrap();
            let (_, owner, _) = self.dc.coercion_of(c, &sig.params);
            let Some(owner) = owner else { continue };
            let label = if owner.kind == "func" { self.function_label(&owner) } else { self.method_label(&owner, &target.name) };
            let summary = self.callee_summary(Some(&owner), target, &label);
            self.import_call(&summary, c.tok, None, &[], env, false);
            if target.has_mod("try") {
                self.eff.fails_with(&summary.failures, Some(c.tok), "proved");
                if !self.in_try {
                    let corr = if self.ctx.iter().any(|c| c == "lambda") || self.try_breaks { None } else { self.insert_modifier("make the function `try`", "try", &["recovers", "coercion", "func"]) };
                    self.rec_c("E-ERR-001", format!("parameter `{}` is coerced by `{}`, which can fail, in a function that is not `try`", c.param, c.name()), "LANG-10-01", c.tok,
                        Json::obj([("obligation_origin", Json::str(format!("{}:{}", c.tok.line, c.tok.col))), ("unconsumed_path", Json::str("coerced by"))]), corr);
                }
            }
            let have = match &target.ret {
                Type::Loan { inner, .. } => (**inner).clone(),
                t => t.clone(),
            };
            if known(&have) && known(&c.body) {
                self.expect_type(&have, &c.body, c.tok, &format!("the result of coercion `{}`", c.name()));
            }
        }
    }

    pub fn function_value(&mut self, sig: &Sig<'a>, subst: &BTreeMap<String, Type>, owner: &DeclRef<'a>, tok: &Token) -> Type {
        if self.web_session_callable_value(owner, sig, tok) { return unknown("stored session-sensitive function") }
        // a member of `fortis.security.testing` taken as a value is test code too, as its call is (LR 14; X-1417; D-3077)
        self.check_test_kit_call(Some(owner), &sig.name, tok);
        self.note_coerced_value(sig, tok);
        let mut subst = subst.clone();
        let parameters: BTreeSet<_> = sig.type_params.iter().chain(&owner.type_params).cloned().collect();
        let wanted = self.storage_expected.as_deref().map(strip).cloned();
        if let Some(Type::Fn { params, ret, .. }) = wanted {
            if parameters.iter().any(|p| !subst.contains_key(p)) {
                for ((_, pt, _), actual) in sig.params.iter().zip(&params) {
                    self.unify(pt, actual, &mut subst);
                }
                self.unify(&sig.ret, &ret, &mut subst);
            }
        }
        let before = self.dc.records.len();
        self.check_storage_function(sig, &subst, owner, tok);
        if self.dc.records[before..].iter().any(|r| r.code == "E-OWN-053") { return unknown("stored function loan"); }
        // A function type stores its success result, as a lambda does. call_fn applies the modifiers once.
        let ft = Type::Fn { deferred: crate::types::ValueEffects(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() }))), failures: None, capture_origins: Vec::new(), params: sig.params.iter().map(|p| self.subst(&p.1, &subst)).collect(),
            // `coercion` marks where a parameter may name the function; its value is an ordinary function (8.5, X-1413)
            ret: Box::new(self.subst(&sig.ret, &subst)), kind: "fn".into(), modifiers: sig.modifiers.iter().filter(|m| *m != "coercion").cloned().collect(), origin: String::new(),
            dynamic: false, identity: String::new(), param_modes: sig.params.iter().map(|p| p.2.trim_start_matches('.').to_string()).collect() };
        let missing = parameters.iter().any(|p| !subst.contains_key(p)) || Self::tparams_of(&ft).iter().any(|p| !self.tparams_in_scope.contains(p));
        if missing || !sig.where_.is_empty() || !owner.where_.is_empty() {
            self.typ("E-TYP-040", format!("`{}` has unresolved type parameters or `where` bounds: call it directly, or wrap the call in a lambda with typed parameters", tok.text), tok,
                "a complete function type", "a generic or constrained function value", &tok.text, "LANG-06-01");
            return unknown("unsupported function value");
        }
        self.linear_holders(sig, &subst, &tok.text, tok, Some(&**owner)); // the value fixes its type arguments as a call does (D-1890, D-2010)
        let label = if owner.kind == "func" { self.function_label(owner) } else { self.method_label(owner, &sig.name) };
        let summary = self.callee_summary(Some(owner), sig, &label);
        self.instantiate_terms(&summary, &subst, tok, false);
        let mut ft = ft;
        ft.set_deferred(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: true, poll: future::flat(&summary), destroy: Summary::default() })));
        with_failures(ft, summary.failures)
    }

    pub fn member_type(&mut self, t: &Type, mtok: &Token) -> Type {
        self.member_type_as(t, mtok, false)
    }

    /// `as_value`: a postfix `.member` used as a value, where a method is refused (4.5); a marked call's callee place
    /// (`editable xs.push(10)`) is looked up the same way and is not one
    pub fn member_type_as(&mut self, t: &Type, mtok: &Token, as_value: bool) -> Type {
        let mut s = strip(t).clone();
        if let Type::Named(n) = &s {
            if (n.package.is_empty() && n.name == "Shared") && !n.args.is_empty() {
                s = strip(&n.args[0]).clone();
            }
        }
        if let Type::Tuple(_) = s {
            return unknown("tuple member");
        }
        if let Type::Record(fs) = &s {
            for (k, ft) in fs {
                if *k == mtok.text {
                    return ft.clone();
                }
            }
            self.rec("E-NAM-001", format!("record has no field `{}`", mtok.text), "LANG-04-08", mtok, Self::nam(&mtok.text, fs.iter().map(|(k, _)| k.clone()).collect()));
            return unknown("");
        }
        let d = match self.decl_of(&s) {
            Some(d) => d,
            None => {
                if as_value && matches!(s, Type::Dynamic(_) | Type::TypeParam(_)) {
                    self.typ("E-TYP-040", format!("member `{}` of {} has no value type: call it directly, or wrap the call in a lambda with the required captures", mtok.text, s.show()), mtok,
                        "a complete value type", "an unresolved member value", &mtok.text, "LANG-06-01");
                }
                return unknown("member of unknown");
            },
        };
        let m = &mtok.text;
        if let Some((ft, _, _)) = d.fields.get(m) {
            let ft = ft.clone();
            self.check_member(&d, m, mtok, "field");
            let rs = self.recv_subst(&s, &d);
            return self.subst(&ft, &rs);
        }
        if d.methods.contains(m) && !as_value {
            return unknown("method value");
        }
        if d.methods.contains(m) || (as_value && self.receiver_mode(t, m).is_some()) {
            // a method is called, never taken as a value (4.5: `value.field` or `value.method(...)`): a value would skip its
            // signature and its `where` bounds (D-171)
            self.typ(
                "E-TYP-040",
                format!("`{m}` is a method of {}: it is called (`.{m}(…)`), never taken as a value; to pass it, wrap the call in a `fn` literal (4.5)", d.name),
                mtok,
                &format!("a call of {}.{m}", d.name),
                "a method value",
                m,
                "LANG-06-01",
            );
            return unknown("method value");
        }
        if (d.kind == "class" || d.kind == "enum") && d.constants.contains(m) {
            self.const_through_value(&d, m, mtok);
        } else if d.kind == "class" || d.kind == "enum" {
            let mut c = d.fields.sorted_keys();
            c.extend(d.methods.sorted_keys());
            self.rec("E-NAM-001", format!("{} has no member `{m}`", d.name), "LANG-04-08", mtok, Self::nam(m, c));
        }
        unknown("member")
    }

    /// The receiver of an `editable self` method, or a `fn mut` closure being called, needs no `editable` wherever
    /// `editable` could be written (7.5, X-345), whatever the receiver's type, and the call is then checked exactly as
    /// `editable p…`. On any other root it is rejected as the marked form is (D-303).
    pub fn unmarked_editable_root(&self, path: &str, env: &Env) -> bool {
        self.editable_root(path, env)
    }

    /// The receiver mode of method `m` on `recv`, found as `method_call_named` finds it, recording nothing.
    /// The one collection representation whose instance methods a newtype forwards (LR 6.9, X-581).
    pub fn collection_representation(&self, t: &Type) -> Option<(DeclRef<'a>, Type)> {
        let d = self.decl_of(t)?;
        if d.kind != "type" { return None; }
        let rep = strip(d.alias.as_ref()?).clone();
        let base = match &rep { Type::Refined { base, .. } => base.as_type(), _ => rep.clone() };
        let rd = self.decl_of(&base)?;
        if crate::decls::library_decl(&rd) && ["List", "Array", "ListView", "Map", "Set", "OrderedMap", "FixedList", "FixedMap", "Deque", "Queue", "SortedSet"].contains(&rd.name.as_str()) {
            Some((d, rep))
        } else { None }
    }

    pub fn receiver_mode(&self, recv: &Type, m: &str) -> Option<String> {
        let mut s = concrete(strip(recv));
        let forwarded = self.collection_representation(&s);
        if let Some((_, rep)) = &forwarded { s = rep.clone(); }
        if let Type::Refined { base, .. } = &s {
            s = Type::Named(base.clone());
        }
        if let Type::Named(n) = &s {
            if (n.package.is_empty() && n.name == "Shared") && !n.args.is_empty() && m != "retain" && m != "downgrade" {
                s = strip(&n.args[0]).clone();
            }
        }
        if matches!(s, Type::Optional(_)) || !known(&s) {
            return None;
        }
        let d = match &s {
            Type::Dynamic(i) => self.dc.resolve_named(i, None),
            _ => self.decl_of(&s),
        }?;
        let mut sig = d.methods.get(m).cloned();
        if sig.is_none() && d.kind == "mixin" {
            sig = d.methods.get(&format!("requires:{m}")).cloned();
        }
        if sig.is_none() {
            for mx in &d.mixins {
                if let Some(md) = self.dc.resolve_named(mx, None) {
                    if let Some(ms) = md.methods.get(m) {
                        sig = Some(ms.clone());
                    }
                }
            }
            for iface in &d.implements {
                if sig.is_none() {
                    if let Some(idecl) = self.dc.resolve_named(iface, None) {
                        if let Some(ms) = idecl.methods.get(m) {
                            sig = Some(ms.clone());
                        }
                    }
                }
            }
        }
        if sig.is_none() && !d.fields.contains(m) {
            sig = self.extension_for(recv, m).map(|e| e.sig);
        }
        sig.and_then(|s| s.receiver)
    }

    // ---- extension methods (9.9; X-1403) ----------------------------------------------

    /// The extension method named `m` in scope that a receiver of type `recv` reaches (9.9), or None: its type with its
    /// refinement removed is the target's, or a read receiver lends a `String`, `Bytes` or `List[T]` to a view target. A
    /// newtype reaches its own extensions only. At most one applies: overlapping ones are refused.
    pub fn extension_for(&self, recv: &Type, m: &str) -> Option<crate::decls::Extension<'a>> {
        let r = concrete(strip(recv));
        if !matches!(crate::decls::extension_base(&r), Type::Named(_)) || (self.mixin_view.is_some() && self.coll_path.as_deref() == Some("self")) {
            return None; // in a mixin's body `self` reaches no extension (9.9)
        }
        self.dc.table.extensions.iter().find(|e| e.sig.name == m
            && (crate::decls::extension_same(&r, &e.target) || (e.sig.receiver.as_deref() == Some("self") && crate::decls::extension_view_reach(&r, &e.target)))).cloned()
    }

    /// A call resolved to extension `e` (9.9): the refined target is proved of the receiver as of an argument (6.3,
    /// E-REF-001), an `editable self` receiver's type is the target exactly (E-TYP-040), and the resolution is recorded at
    /// the method name for every backend, which calls the extension's function directly.
    fn extension_receiver(&mut self, e: &crate::decls::Extension<'a>, recv: &Type, mtok: &Token, env: &Env) {
        let mut r = concrete(strip(recv));
        let t = &e.target;
        if e.sig.receiver.as_deref() == Some("editable self") {
            // the place's declared type, not what a test or an assignment has narrowed it to (6.9, X-712)
            let path = self.coll_path.clone().filter(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_') && !p.starts_with(|c: char| c.is_ascii_digit()));
            if let Some(b) = path.and_then(|p| env_lookup(env, &p)).filter(|b| known(&b.ty)) {
                r = concrete(strip(&b.ty));
            }
            if !(r == *t && crate::literals::origin_clash(&r, t).is_empty()) {
                let displays = diagnostic_types(&[&r, t]);
                self.typ("E-TYP-040", format!("`{}` takes `editable self` of {}, and the receiver is {}: an editable loan is invariant, so the place's declared type must be the target exactly (9.9)", e.sig.name, displays[1], displays[0]),
                    mtok, &displays[1], &displays[0], &e.sig.name, "LANG-09-09");
            }
        } else if let Type::Refined { base: tb, lo, hi, kind } = t {
            let want = match crate::decls::extension_base(&r) {
                Type::Named(b) if b != *tb => Type::Refined { base: b, lo: lo.clone(), hi: hi.clone(), kind: kind.clone() },
                _ => t.clone(),
            };
            self.expect_type(&r, &want, mtok, &format!("the receiver of `{}`", e.sig.name));
        }
        self.extension_calls.insert((mtok.line, mtok.col), (e.module.clone(), e.block, e.sig.name.clone()));
        if e.via.is_some() {
            self.used_extensions.insert((e.via_path.clone(), e.sig.name.clone()));
            if self.dc.library().test_modules.contains(&e.via_path) && !self.in_test_code {
                // a test-only module's extension method serves test bodies only, as its other names do (4.3, 9.9)
                self.rec("E-TYP-120", format!("test-only import `{}` from {} used outside a test or property body", e.sig.name, e.via_path), "LANG-14-04", mtok,
                    Json::obj([("expected_type", Json::str("a test or property body")), ("actual_type", Json::str("program code")), ("primary_span", Json::str(&e.sig.name)), ("import", Json::str(&e.via_path))]));
            }
        }
    }

    /// An unmarked receiver or callee the declaration shows to be editable: the steps of `editable p` (`marker`).
    pub fn unmarked_editable(&mut self, path: &str, tok: &Token, env: &Env) {
        self.use_place(Some(path), tok, "editable", env);
        self.inval_log.push(path.to_string());
        self.facts.invalidate(path);
        self.receiver = Some((path.to_string(), "editable".into()));
    }

    /// `maybe.map(f)` on a `T?` receiver (6.8, X-479): a call of the prelude's `Optional.map(value, f)` whose first
    /// argument is the receiver, so `T` is fixed by the receiver and the rest of the call is checked as written.
    fn optional_helper(&mut self, inner: &Type, recv: &Type, marked: Option<(String, String)>, mtok: &Token, al: Option<N<'a>>, env: &Env) -> Option<Type> {
        let d = self.dc.decl_by_module("Optional", "fortis.prelude", None)?;
        let sig = d.methods.get(&mtok.text)?.clone();
        if sig.receiver.is_some() || sig.params.is_empty() {
            return None;
        }
        let rp = self.coll_path.clone();
        self.receiver = marked;
        if self.receiver.is_none() && self.is_bearing(recv) {
            if let Some(rp) = rp {
                self.receiver = Some((rp, "alias".into())); // the receiver is lent for the call, as a method's read receiver is
            }
        }
        self.call_decl = Some(d.clone());
        self.call_label = self.method_label(&d, &mtok.text);
        let mut rest = sig;
        rest.params.remove(0);
        let mut mm = BTreeMap::new();
        // an optional loan (`(alias T from xs)?`) lends its value: the callback sees a `T`, as it does for a `T?`
        mm.insert("T".to_string(), strip(inner).clone());
        let where_ = format!("Optional.{}", mtok.text);
        Some(self.check_call(&rest, al, env, &mut mm, &where_, mtok))
    }

    /// A member of a temporary whose type arguments nothing fixed is E-TYP-160 at the member (6.10; D-2051): the call
    /// that made it has no expected type, so its type, and the member's signature with it, is unknown, and the member's
    /// arguments, its failures and its result would go unjudged (`Wiper.make(1).wipe2(editable xs)`,
    /// `Outcome.failure(e).isFailure()`). A binding of such a value has its own record at its initialiser, so a member
    /// of the binding adds none. Annotating a binding of the value, or writing the type arguments, repairs it (the
    /// Python checker's `unfixed_receiver`).
    fn unfixed_receiver(&mut self, s: &Type, mtok: &Token, fresh: bool) {
        if fresh && matches!(s, Type::Unknown(why) if why == "generic result") {
            self.typ("E-TYP-160", format!("`.{}` of a value whose type arguments nothing fixed: bind the value with an annotated type, or write its type arguments (6.10)", mtok.text),
                mtok, "an annotated binding", "uninferred type arguments", &mtok.text, "LANG-06-11");
        }
    }

    pub fn method_call(&mut self, recv: &Type, mc: N<'a>, env: &Env) -> Type {
        let mtok = mc.find("memberName").unwrap().tokens()[0];
        let optional = mc.tokens()[0].text == "?.";
        let recv = if optional {
            match strip(recv) {
                Type::Optional(i) => &**i,
                s => {
                    self.typ("E-TYP-040", format!("`?.` on {}, which is not optional", s.show()), mtok, "T?", &s.show(), "?.", "LANG-06-08");
                    return unknown("");
                }
            }
        } else { recv };
        let t = self.method_call_named_optional(recv, mtok, mc.find("argList"), env, optional);
        let t = if optional { t } else { self.length_result(recv, mtok, mc.find("argList"), t) };
        if optional {
            if let Some(types) = self.node_types.as_mut() {
                // Preserve the instantiated call result before optional lifting for MIR, including generic U?.
                types.insert(mc.find("memberName").unwrap().id(), t.clone());
            }
        }
        if optional && known(&t) && !matches!(t, Type::Optional(_)) { Type::Optional(Box::new(t)) } else { t }
    }

    /// R3 (6.3; X-1402): a length method `fortis.prelude` declares for a built-in collection, text or byte type, matched
    /// by resolved declaration and never by name, has the interval [0, LEN_MAX], LEN_MAX being `Int.MAX`, and
    /// `Array[T, N].count()` has [N, N], recorded for `fine_of`; the call's type stays its declared one (D-2610).
    /// checker/typer.py's `length_result`.
    pub fn length_result(&mut self, recv: &Type, mtok: &Token, al: Option<N<'a>>, t: Type) -> Type {
        const LENGTH_METHODS: &[(&str, &[&str])] = &[
            ("count", &["List", "ListView", "Map", "Set", "OrderedMap", "FixedList", "FixedMap", "BytesView", "Array"]),
            ("scalarCount", &["String", "StringView"]),
            ("byteCount", &["String", "StringView", "Bytes", "BytesView"]),
        ];
        if al.is_some() || !matches!(strip(&t), Type::Named(n) if n.package.is_empty() && n.name == "Int") {
            return t;
        }
        let mut s = concrete(strip(recv));
        if let Some((_, rep)) = self.collection_representation(&s) { s = rep; }
        if let Type::Refined { base, .. } = &s { s = Type::Named(base.clone()); }
        let m = mtok.text.as_str();
        let d = if matches!(s, Type::Named(_)) { self.decl_of(&s) } else { None };
        let prelude = d.as_ref().is_some_and(|d| d.module == "fortis.prelude" && LENGTH_METHODS.iter().any(|(name, types)| *name == m && types.contains(&d.name.as_str())));
        let by_name = (iv::fault("len-by-name") && m == "count") || (iv::fault("scalars-bytes") && (m == "scalarCount" || m == "byteCount"));
        if !prelude && !by_name {
            return t;
        }
        if prelude && d.as_ref().is_some_and(|d| d.name == "Array") {
            if let Type::Named(n) = &s {
                if let Some(c) = n.args.get(1).and_then(crate::literals::capacity_value) {
                    self.length_calls.insert((mtok.line, mtok.col), (c, c));
                }
            }
            return t;
        }
        let hi = int_types("Int").unwrap().1;
        // the call keeps its declared type, as in v1.0: the interval proves what reads it (`fine_of`; D-2610)
        let held = (if iv::fault("len-nonempty") { 1 } else { 0 }, if iv::fault("len-cap-low") { hi - 1 } else { hi });
        self.length_calls.insert((mtok.line, mtok.col), held);
        if iv::fault("length-in-type") {
            return refined(nt("Int"), Some(held.0), Some(held.1), "range"); // the apparatus's fault: D-2610 again
        }
        t
    }

    pub fn method_call_named(&mut self, recv: &Type, mtok: &Token, al: Option<N<'a>>, env: &Env) -> Type {
        self.method_call_named_optional(recv, mtok, al, env, false)
    }

    fn method_call_named_optional(&mut self, recv: &Type, mtok: &Token, al: Option<N<'a>>, env: &Env, optional: bool) -> Type {
        self.web_shown_field(recv, mtok, al);
        // A marked receiver (`editable p.m(...)`) belongs to this call only: it is handed back on the path that
        // reaches check_call and dropped on every other exit, so it cannot attach to a later call (7.6; X-114).
        let marked = self.receiver.take();
        let span = self.receiver_span.take(); // the receiver expression's names (D-1595)
        let fresh_recv = std::mem::replace(&mut self.fresh_receiver, false); // the chain's own: not an argument's (D-937)
        let mut s = concrete(strip(recv));
        let forwarded = self.collection_representation(&s);
        if let Some((_, rep)) = &forwarded { s = rep.clone(); }
        if let Type::Refined { base, .. } = &s {
            s = Type::Named(base.clone());
        }
        if let Type::Named(n) = &s {
            if (n.package.is_empty() && n.name == "Shared") && !n.args.is_empty() && mtok.text != "retain" && mtok.text != "downgrade" {
                s = strip(&n.args[0]).clone();
            }
        }
        // a method call reads its receiver as T only where a null test, an `&&` conjunct or a diverging guard narrowed
        // the place (6.8); `||` and function calls do not narrow (6.3), so an unnarrowed T? receiver is rejected (D-51.6)
        if let Type::Optional(i) = &s {
            if !matches!(**i, Type::Unknown(_)) {
                if OPTIONAL_HELPERS.contains(&mtok.text.as_str()) {
                    let inner = (**i).clone();
                    if let Some(t) = self.optional_helper(&inner, recv, marked.clone(), mtok, al, env) {
                        return t;
                    }
                }
                self.typ("E-TYP-040", format!("method `{}` of an optional {}: narrow it with a null test, or match on it", mtok.text, s.show()), mtok, &i.show(), &s.show(), &mtok.text, "LANG-06-08");
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return unknown("");
            }
        }
        // a `dynamic I` receiver's methods are I's (X-124: they were looked up after an early unknown return)
        let d = match &s {
            Type::Dynamic(i) => self.dc.resolve_named(i, None),
            Type::TypeParam(tp) => self.where_in_scope.iter().filter(|(p, _)| p == tp)
                .filter_map(|(_, bound)| self.dc.resolve_named(bound, None))
                .find_map(|d| self.effect_member(&d, &mtok.text, &mut BTreeSet::new())),
            _ => self.decl_of(&s),
        };
        if let (None, Type::TypeParam(tp)) = (&d, &s) {
            // a type parameter has the methods its in-scope bounds declare and no others: a call no bound proves would
            // be a dynamic lookup that fails for a type without the method (6.10, X-750; D-913)
            let m = &mtok.text;
            self.typ("E-TYP-040", format!("method `{m}` on the type parameter {tp}, which no bound in scope declares: add `where {tp} implements I` for an interface I that declares `{m}` (6.10)"),
                mtok, &format!("a bound of {tp} declaring `{m}`"), tp, m, "LANG-06-01");
            if let Some(al) = al {
                self.infer(Some(al), env, None);
            }
            return unknown("method on an unbounded type parameter");
        }
        if let Type::Record(_) = &s {
            // a record has fields, not methods: `holder.work(args)` calls the field's value (X-790; D-932); a fresh
            // record is read for the call and destroyed with the statement (D-937)
            if marked.is_none() && fresh_recv {
                self.charge_fresh(recv, mtok);
            }
            // a record that is not a place is only read for the call and destroyed with the statement: a linear one is
            // lost, as a class method's linear temporary receiver is (10.1; v0.2.0-rc.3 A2)
            if marked.is_none() && self.coll_path.is_none() && self.is_linear(recv) {
                self.obl_err("E-OBL-001", format!("the linear receiver of `{}` is only loaned for the call and dropped afterwards; bind it and consume it after the call", mtok.text), mtok, &format!("{}:{}", mtok.line, mtok.col), "temporary receiver", "LANG-10-01");
            }
            return self.record_field_call(&s, mtok, al, env);
        }
        if d.is_none() || matches!(s, Type::Unknown(_)) {
            self.unfixed_receiver(&s, mtok, fresh_recv);
            if let Some(al) = al {
                self.infer(Some(al), env, None);
            }
            return unknown("method on unknown");
        }
        let d = d.unwrap();
        let m = mtok.text.clone();
        if m == "count" && al.is_none() && d.module == "fortis.prelude" && d.name == "Array" {
            if let Type::Named(n) = &s {
                if let Some(c) = n.args.get(1).and_then(crate::literals::capacity_value) {
                    self.array_counts.insert((mtok.line, mtok.col), c);
                }
            }
        }
        if d.module == "fortis.host" && d.name == "Console" && m == "printed" && !self.in_test_code {
            let actual = if self.current_label.is_empty() { "a function body".into() } else { self.current_label.clone() };
            self.typ("E-TYP-120", "`Console.printed()` outside a `test` or `property` body: it is test code (14)".into(), mtok,
                "a test or property body", &actual, "printed", "LANG-14-04");
        }
        let mut sig = d.methods.get(&m).cloned();
        if sig.is_none() && d.kind == "mixin" {
            sig = d.methods.get(&format!("requires:{m}")).cloned();
        }
        if sig.is_none() {
            for mx in &d.mixins {
                if let Some(md) = self.dc.resolve_named(mx, None) {
                    if let Some(ms) = md.methods.get(&m) {
                        sig = Some(ms.clone());
                    }
                }
            }
            for iface in &d.implements {
                if sig.is_none() {
                    if let Some(idecl) = self.dc.resolve_named(iface, None) {
                        if let Some(ms) = idecl.methods.get(&m) {
                            sig = Some(ms.clone());
                        }
                    }
                }
            }
            if sig.is_none() && m == "to" {
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                let target = self.result_expected.clone().filter(known);
                if self.final_pass {
                    self.legacy_conversions.insert((mtok.line, mtok.col), crate::migrate::LegacyConversion { target: if self.inferred_conversion_target { None } else { target.clone() }, kind: "to" });
                    self.legacy_conversion_sources.insert((mtok.line, mtok.col), s.clone());
                }
                if let Some(target) = target {
                    return self.convert_once(&s, &target, mtok, Some(env), None);
                }
                return unknown("to[T]");
            }
            if sig.is_none() && m == "toJson" && self.applies_json(&d, "JsonSerialised") {
                // the JSON format's method (6.10, Platform 4.5): a class that applies `JsonSerialised` has it (X-903)
                if !self.dc.proves_interface(&s, "Encodable") {
                    let displays = diagnostic_types(&[&s, &named("Encodable")]);
                    self.typ("E-TYP-090", format!("`toJson` needs {} to be {expected}", displays[0], expected = displays[1]), mtok, &displays[1], &displays[0], &m, "LANG-06-10");
                }
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                self.eff.add("alloc", "proved", Some(mtok));
                return string();
            }
            if sig.is_none() && (m == "toText" || m == "toBytes") {
                if !self.dc.proves_interface(&s, "Encodable") && !self.dc.model_codec_allowed(mtok,&s) {
                    let displays = diagnostic_types(&[&s, &named("Encodable")]);
                    self.typ("E-TYP-090", format!("`{m}` needs {} to be {expected}", displays[0], expected = displays[1]), mtok, &displays[1], &displays[0], &m, "LANG-06-10");
                }
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                self.eff.add("alloc", "proved", Some(mtok));
                return if m == "toText" { string() } else { named("Bytes") };
            }
            if sig.is_none() && ["equals", "compare", "hash", "display", "encode"].contains(&m.as_str()) && (self.dc.implements(&s, "Equatable") || self.dc.implements(&s, "Encodable") || self.dc.implements(&s, "Displayable")) {
                // a written `equals`, `hash`, `compare`, `display` or `encode` needs its interface, judged as `==`, `<`, a
                // hole and a key judge it: at the receiver's instantiation, and in a generic body by its `where` bounds. A
                // type that only displays or encodes has no `equals` (an `Instant` no `compare`), and a tuple or a record
                // satisfies no interface, through a type argument too (6.9, 6.10; X-916, D-1896, D-2982, D-2983, D-3063)
                let iface = match m.as_str() { "equals" => "Equatable", "hash" => "Hashable", "compare" => "Comparable", "display" => "Displayable", _ => "Encodable" };
                if self.bound_holds(&s, &nt(iface)) == Some(false) {
                    let displays = diagnostic_types(&[&s, &named(iface)]);
                    self.typ("E-TYP-040", format!("`{m}` needs {expected}; {} does not implement it", displays[0], expected = displays[1]), mtok, &displays[1], &displays[0], m.as_str(), "LANG-06-01");
                    if let Some(al) = al {
                        self.infer(Some(al), env, None);
                    }
                } else if let Some(want) = Some(iface).filter(|w| (*w == "Displayable" || *w == "Encodable") && !self.dc.proves_interface(&s, w)) {
                    // `display` and `encode` write the value's fields: a derived one is the interface's only where every
                    // field proves it, so `ShowBox[PasswordHash]` shows no hash (6.10; D-3066)
                    let displays = diagnostic_types(&[&s, &named(want)]);
                    self.typ("E-TYP-090", format!("`{m}` needs {} to be {expected}", displays[0], expected = displays[1]), mtok, &displays[1], &displays[0], &m, "LANG-06-10");
                    if let Some(al) = al {
                        self.infer(Some(al), env, None);
                    }
                } else {
                    let where_ = format!("{}.{m}", d.name);
                    self.interface_argument(m.as_str(), iface, &s, al, env, mtok, &where_);
                }
                return match m.as_str() {
                    "equals" => boolean(),
                    "compare" => named("Ordering"),
                    _ => void(),
                };
            }
        }
        let mut ext = None;
        if sig.is_none() && !(m == "cleanup" && d.has_cleanup) && !d.fields.contains(&m) && !matches!(s, Type::TypeParam(_) | Type::Dynamic(_)) {
            // no member of the type has the name: an extension method in scope that the receiver reaches (9.9)
            if let Some(e) = self.extension_for(recv, &m) {
                self.extension_receiver(&e, recv, mtok, env);
                sig = Some(e.sig.clone());
                ext = Some(e);
            }
        }
        let d: DeclRef<'a> = match &ext {
            // the callee is the extension's function in its own module, named by its target (9.9)
            Some(e) => Rc::new(crate::decls::Decl::new("extension", &e.target.show(), e.sig.exported, &e.module, &e.package)),
            None => d,
        };
        let sig = match sig {
            Some(s) => s,
            None => {
                if m == "cleanup" && d.has_cleanup {
                    self.typ("E-TYP-040", format!("`cleanup` of {} runs at destruction and cannot be called directly (9.4)", d.name), mtok, "destruction", "direct call", &m, "LANG-06-01");
                } else if d.fields.contains(&m) {
                    self.typ("E-TYP-040", format!("`{m}` is a field of {}, not a method", d.name), mtok, "a method", "field", &m, "LANG-06-01");
                } else if let Some(path) = self.dc.table.test_only_imports.get(&m).cloned().filter(|_| !self.in_test_code) {
                    // a test-only module's extension method, in a build that leaves the module out (4.3, 9.9)
                    self.rec("E-TYP-120", format!("test-only import `{m}` from {path} used outside a test or property body"), "LANG-14-04", mtok,
                        Json::obj([("expected_type", Json::str("a test or property body")), ("actual_type", Json::str("program code")), ("primary_span", Json::str(&m)), ("import", Json::str(&path))]));
                } else {
                    self.rec("E-NAM-001", format!("{} has no method `{m}`", d.name), "LANG-04-08", mtok, Self::nam(&m, d.methods.sorted_keys()));
                }
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return unknown("");
            }
        };
        if optional && (sig.receiver.as_deref() != Some("self") || sig.has_mod("try")) {
            self.typ("E-TYP-040", format!("`?.{m}` requires a read, non-try method: test for null, then call with its receiver mode and handle its outcome"), mtok, "a read, non-try method", sig.receiver.as_deref().unwrap_or("associated function"), &m, "LANG-06-08");
            return unknown("");
        }
        if let Some((nd, rep)) = forwarded.as_ref().filter(|_| ext.is_none()) {
            if matches!(sig.receiver.as_deref(), Some("editable self" | "owned self")) {
                if self.foreign(nd) {
                    self.rec("E-NAM-004", format!("`{m}` of {} is visible only in its declaring module {}", nd.name, nd.module), "LANG-04-09", mtok, Self::nam(&m, vec![]));
                }
                if sig.receiver.as_deref() == Some("editable self") && matches!(rep, Type::Refined { kind, .. } if kind == "length") {
                    self.ref_("E-REF-003", format!("{} represents {}, which may not be loaned editable", nd.name, rep.show()), mtok, "violated", &rep.show(), "", "");
                }
            }
        }
        if sig.receiver.is_none() {
            self.typ("E-TYP-040", format!("`{m}` is an associated function of {}: call it as {}.{m}(…)", d.name, d.name), mtok, &format!("{}.{m}", d.name), "method call", &m, "LANG-06-01");
        }
        if ext.is_none() {
            self.check_member(&d, &m, mtok, "method");
        }
        if matches!(strip(recv), Type::Dynamic(_)) && sig.modifiers.iter().any(|x| x == "async") {
            self.eff.add("alloc", "proved", Some(mtok)); // an async call through `dynamic` boxes its future (C.3; X-122)
        }
        let mut mm = if ext.is_none() { self.recv_subst(&s, &d) } else { BTreeMap::new() }; // an extension's target is concrete (9.9)
        if let Type::TypeParam(_) = &s { mm.insert("$effect_receiver".into(), s.clone()); }
        let rp = self.coll_path.clone();
        let detach_receiver = rp.clone(); // the scope `detach` is called on (X-956)
        let receiver_place = rp.is_some();
        if marked.is_none() && rp.is_none() && matches!(sig.receiver.as_deref(), Some("self" | "editable self")) && self.is_linear(recv) {
            self.obl_err("E-OBL-001", format!("the linear receiver of `{m}` is only loaned for the call and dropped afterwards; bind it and consume it after the call"), mtok, &format!("{}:{}", mtok.line, mtok.col), "temporary receiver", "LANG-10-01");
        }
        self.call_decl = Some(d.clone());
        self.call_label = self.method_label(&d, &m);
        if self.final_pass {
            // a launched method's `self`, as the call passes it: a `Shared` handle before its auto-dereference (pool_placement.rs)
            self.pool_receivers.insert((mtok.line, mtok.col), strip(recv).clone());
        }
        // `clear()` on a list of linear elements would drop them (10.7); `consumeEach` and `pop` are the consuming ways
        if d.name == "List" && m == "clear" && crate::decls::library_decl(&d) {
            if let Type::Named(n) = strip(&s) {
                if let Some(e) = n.args.first() {
                    if self.is_linear(e) {
                        self.obl_err("E-OBL-001", format!("`clear()` on a List of {} drops its linear elements (10.7): consume them (`consumeEach`, `pop`) instead", e.show()), mtok, &format!("{}:{}", mtok.line, mtok.col), "elements", "LANG-10-01");
                    }
                }
            }
        }
        if d.name == "Scope" && crate::decls::library_decl(&d) && (m == "launchParallel" || m == "launchBlocking") {
            self.check_pool_launch(&m, al, env, mtok);
        }
        self.receiver = marked;
        if self.receiver.is_none() && rp.is_none() && sig.receiver.is_some() && Self::lends_from_self(&sig) && (self.temporary_receiver || (self.is_bearing(recv) && !recv.is_loan() && !self.loan_carrying_or_cursor(recv))) {
            self.temporary_borrows.push(mtok.clone());
        }
        if self.receiver.is_none() && fresh_recv && matches!(sig.receiver.as_deref(), Some("self") | Some("editable self")) && self.is_bearing(recv) && !recv.is_loan() {
            self.charge_drop(recv, mtok); // a temporary receiver is destroyed with the statement (7.9, 11.3; D-393, D-937)
        }
        if self.receiver.is_none() && rp.is_some() && sig.receiver.as_deref() == Some("editable self") {
            // reached only on a root `editable` could not be written on (X-345; D-303: whatever the receiver's type, a
            // trivial value or a read loan included): a `let` binding, a read parameter, capture or loan, a read `self`
            let rp = rp.clone().unwrap();
            self.own_err("E-OWN-001", format!("`{m}` takes `editable self`, and `{rp}` cannot change: declare it `let mut` or take it `editable`"), mtok, &rp, "editable receiver on an immutable root", "LANG-07-01", "");
        } else if self.receiver.is_none() && rp.is_some() && sig.receiver.is_some()
            && (self.is_bearing(recv) || sig.has_mod("async") && sig.receiver.as_deref() != Some("owned self") && self.holds_loan(recv)) {
            // A bound loan is not ownership-bearing, but an async call keeps its receiver loan (D-1572).
            let rp = rp.clone().unwrap();
            match sig.receiver.as_deref() {
                Some("owned self") => self.own_err("E-OWN-001", format!("`{m}` takes `owned self`: write `move {rp}.{m}(…)`"), mtok, &rp, "move receiver marker required", "LANG-07-01", ""),
                _ => self.receiver = Some((rp, "alias".into())),
            }
        } else if let Some(ep) = self.coll_element.clone().filter(|e| self.receiver.is_none() && rp.is_none() && sig.receiver.as_deref() == Some("editable self") && !self.unmarked_editable_root(e, env)) {
            // a list's element is a place (7.2): unmarked, an `editable self` call on it is `editable p.m(…)`, which a root
            // that cannot change refuses, whatever the element's type (X-345; D-303, D-2369)
            let variable = ep.contains("[*]") && self.coll_element_text.is_some();
            let shown = if variable { self.coll_element_text.clone().unwrap() } else { ep.replace(".[", "[") };
            self.own_err("E-OWN-001", format!("`{m}` takes `editable self`, and `{shown}` cannot change: declare `{}` `let mut` or take it `editable`", root_of(&ep)), mtok, if variable { &shown } else { &ep }, "editable receiver on an immutable root", "LANG-07-01", "");
        } else if let Some(ep) = self.coll_element.clone().filter(|_| self.receiver.is_none() && rp.is_none() && sig.receiver.as_deref() == Some("owned self") && self.element_asks_marker(recv)) {
            // a list's element is a place the list keeps (7.2): `owned self` would consume it there, and `move` of it is a
            // partial move (E-OWN-040), so only a copy, or the element taken out of the list, gives the call its value (D-2369)
            let variable = ep.contains("[*]") && self.coll_element_text.is_some();
            let shown = if variable { self.coll_element_text.clone().unwrap() } else { ep.replace(".[", "[") };
            let list = ep[..ep.find(".[").unwrap_or(ep.len())].to_string();
            let told = if self.dc.is_copyable(strip(recv)) {
                format!("copy it first (`let c = copy {shown}`, then `move c.{m}(…)`)")
            } else {
                format!("{} is not Copyable, so only taking the element out of the list (`pop`) gives a value of its own", strip(recv).show())
            };
            self.own_err("E-OWN-001", format!("`{m}` takes `owned self`: `{shown}` is an existing ownership-bearing place, kept by the list `{list}`: {told}"), mtok, if variable { &shown } else { &ep }, "move receiver marker required", "LANG-07-01", "");
        } else if let (Some((rpath, rmk)), Some(srecv)) = (self.receiver.clone(), sig.receiver.clone()) {
            if srecv == "editable self" && rmk != "editable" {
                self.own_err("E-OWN-001", format!("`{m}` takes `editable self`: the receiver needs `editable`, not `{rmk}`"), mtok, &rpath, "wrong receiver marker", "LANG-07-01", "");
            } else if srecv == "owned self" && rmk != "move" {
                self.own_err("E-OWN-001", format!("`{m}` takes `owned self`: the receiver needs `move`, not `{rmk}`"), mtok, &rpath, "wrong receiver marker", "LANG-07-01", "");
            } else if srecv == "self" && rmk == "move" {
                self.own_err("E-OWN-001", format!("`{m}` takes a read loan of self: `move` is not permitted on the receiver"), mtok, &rpath, "wrong receiver marker", "LANG-07-01", "");
            }
        }
        // a temporary receiver of an async read method is lent to the future (12.3; D-31)
        let temp_receiver = match &self.receiver {
            None => !receiver_place,
            Some((_, mk)) => mk == "copy",
        };
        if sig.has_mod("async") && sig.receiver.as_deref() == Some("self") && self.is_bearing(recv) && temp_receiver {
            self.carried_temps.push((mtok.clone(), self.call_depth + 1));
        }
        let where_ = format!("{}.{m}", d.name);
        self.pending_owner_where = d.where_.clone();
        if self.result_expected.is_some() {
            self.pending_call_expected = self.result_expected.clone(); // copied here, after every early return (8.4)
        }
        let mut sig = sig;
        if d.module == "fortis.prelude"
            && !sig.params.is_empty()
            && ((matches!(d.name.as_str(), "Map" | "OrderedMap" | "FixedMap") && matches!(m.as_str(), "get" | "containsKey" | "remove") && mm.get("K") == Some(&string()))
                || (d.name == "Set" && matches!(m.as_str(), "contains" | "remove") && mm.get("T") == Some(&string())))
        {
            // these only read their key: on a Map[String, V] or Set[String] the key is a StringView, so no copy makes
            // one (6.7, X-345; X-479 for `containsKey`, `remove` and the Set's)
            sig.params[0].1 = string_view();
        }
        let logger = d.name == "Logger" && d.module == "fortis.http.server" && fortis_names::reading::LOG_LEVELS.contains(&m.as_str()) && sig.receiver.as_deref() == Some("self");
        if logger && !self.log_arguments_shape(&Self::arg_nodes(al), mtok, &format!("Logger.{m}"), env) {
            self.receiver = None;
            self.pending_call_expected = None;
            return void();
        }
        let saved_optional = self.optional_arguments;
        self.optional_arguments |= optional;
        if logger {
            self.call_args_limit = Some(1); // the message is the method's argument; its fields follow (X-907)
        }
        if sig.receiver.as_deref() == Some("owned self") && recv.is_loan() && self.holds_loan(recv) && self.receiver.as_ref().is_none_or(|r| r.1 == "move") {
            // a loan cannot give up the value it borrows: `owned self` would consume the owner's value through it, in
            // synchronous code as in async (7.6; D-1598, D-1842)
            let shown = self.receiver.as_ref().map(|r| r.0.clone()).or_else(|| rp.clone()).unwrap_or_else(|| "the receiver".into());
            let inner = match recv { Type::Loan { inner, .. } => strip(inner).show(), _ => recv.show() };
            self.own_err("E-OWN-001", format!("`{m}` takes `owned self`, but `{shown}` is a loan of {inner}, which cannot give up the value it borrows: copy it first (`let c = copy {shown}`, then `move c.{m}(…)`)"), mtok, &shown, "loan into owned self", "LANG-07-01", "");
        } else if sig.has_mod("async") && sig.receiver.is_some() && self.holds_loan(recv) {
            self.retain_receiver_loans(rp.as_deref(), span, mtok);
        }
        let n_carried = self.carried.len();
        let mut t = self.check_call(&sig, al, env, &mut mm, &where_, mtok);
        self.optional_arguments = saved_optional;
        if sig.has_mod("async") && sig.receiver.is_some() {
            // Method lookup strips a `from` result's loan, but the future still holds that receiver (D-1539).
            if let Some(mut deferred) = t.deferred().cloned() {
                deferred.pool_safe &= self.pool_value(recv);
                t.set_deferred(Some(Box::new(deferred)));
            }
        }
        if d.name == "Scope" && crate::decls::library_decl(&d) {
            if m == "launch" || m == "launchBlocking" {
                // what its task carries (X-956)
                let carried = self.carried.get(n_carried..).map(|c| c.to_vec()).unwrap_or_default();
                self.launch_loans.insert((mtok.line, mtok.col), carried);
            } else if m == "detach" {
                self.check_detach(al, env, detach_receiver.as_deref()); // after its argument is inferred: a launch written there (X-956)
            }
        }
        if logger {
            self.log_fields(&Self::arg_nodes(al)[1..], env);
        }
        if d.module == "fortis.prelude" && d.name == "Outcome" && m == "map" { t = with_failures(t, failure_set(&recv)); }
        if d.name == "Scope" && crate::decls::library_decl(&d) && (m == "launch" || m == "launchParallel") {
            // a future launched directly owns its call's own temporaries (its arguments and receiver): they live as
            // long as the task; a nested future's are not the launched call's (12.3, X-251)
            if let Some(al) = al {
                let ats = al.tokens();
                if let (Some(a), Some(b)) = (ats.first(), ats.last()) {
                    let (lo, hi) = ((a.line, a.col), (b.line, b.col));
                    let launched = self.call_depth + 2;
                    self.carried_temps.retain(|(tk, d)| !(*d == launched && lo <= (tk.line, tk.col) && (tk.line, tk.col) <= hi));
                }
            }
        }
        t
    }

    /// `move make().a` marks the function name. A function is not a place, and neither is its result (7.2).
    fn marker_call_field(&mut self, pl: N<'a>, mk: &str, mtok: &Token, rest: &[C<'a>], env: &Env) {
        let has_field = rest.iter().any(|c| c.node().map(|n| Self::taken_field(n).is_some()).unwrap_or(false));
        if !has_field {
            return;
        }
        let root = pl.direct_tokens()[0].text.clone();
        if root == "self" || self.binding_kind(&root, env).is_some() {
            return;
        }
        let path = self.path_of_place(pl);
        let func = self.dc.table.get(&path).or_else(|| self.dc.table.get(&root)).map(|d| d.kind == "func").unwrap_or(false);
        if !func {
            return;
        }
        self.own_err("E-OWN-001", format!("`{mk} {root}` applies a marker to `{root}`, which is not a place; a call result is not a place either (7.2)"), mtok, &root, "marker on a non-place", "LANG-07-01", "");
    }

    /// The field a `.` or `?.` postfix projects, and the token that names it.
    fn taken_field(pf: N<'a>) -> Option<(String, &'a Token)> {
        let kids = pf.kids();
        if kids.len() < 2 || !(kids[0].text_is(".") || kids[0].text_is("?.")) {
            return None;
        }
        let second = kids[1];
        if second.is("memberName") {
            let tok = second.node()?.tokens().into_iter().next()?;
            return Some((tok.text.clone(), tok));
        }
        if let C::T(st) = second {
            if st.kind == Kind::Int {
                return Some((st.text.clone(), st));
            }
        }
        None
    }

    /// Fields of a class, a record or a tuple, in declaration order. A field type is substituted.
    fn aggregate_fields(&self, recv: &Type) -> Vec<(String, Type)> {
        let s = strip(recv);
        match s {
            Type::Tuple(items) => items.iter().enumerate().map(|(i, t)| (i.to_string(), t.clone())).collect(),
            Type::Record(fs) => fs.clone(),
            _ => {
                let Some(d) = self.decl_of(s) else { return vec![] };
                if d.kind != "class" {
                    return vec![];
                }
                let mm = self.recv_subst(s, &d);
                d.fields.iter().map(|(f, (ft, _, _))| (f.clone(), self.subst(ft, &mm))).collect()
            }
        }
    }

    /// Projecting a field from a value that is not a place drops the other fields at the end of the statement
    /// (7.9). A linear one has no consumer (10.2). The projected field itself is the expression's result.
    fn temp_field_siblings(&mut self, recv: &Type, pf: N<'a>) {
        let Some((taken, tok)) = Self::taken_field(pf) else { return };
        // `?.` projects a field of the value inside the optional. One layer, as the member lookup does.
        let base = if pf.kids().first().is_some_and(|c| c.text_is("?.")) {
            let Some(inner) = strip(recv).opt_inner() else { return };
            inner
        } else {
            recv
        };
        for (fname, ft) in self.aggregate_fields(base) {
            if fname == taken || !self.is_linear(&ft) {
                continue;
            }
            self.obl_err("E-OBL-007", format!("projecting `{taken}` from this temporary drops field `{fname}` ({}), which is linear", ft.show()), tok, &fname, &fname, "LANG-10-02");
        }
    }

    pub fn apply_postfix(&mut self, t: &Type, pf: N<'a>, env: &Env) -> Type {
        self.apply_postfix_context(t, pf, env, false, false)
    }

    /// One postfix applied to a value, and whether its result is fresh. A fresh value is one the statement owns: not
    /// a place, not a loan, not an element of a place. It is destroyed with the statement unless it is handed on, so
    /// its drop is charged where it is used up: a field projected from it takes that field and drops the rest, an
    /// index or a call of it drops it whole, and a method call charges a read or `editable` receiver
    /// (method_call_named; an `owned self` receiver is handed on). A call's owned result is fresh, a field of a fresh
    /// value is fresh, an element is not (7.9, 11.3; D-393, D-936, D-937).
    pub fn temp_postfix(&mut self, t: &Type, pf: N<'a>, env: &Env, fresh: bool, temporary: bool, for_receiver: bool) -> (Type, bool) {
        let fresh = fresh && !t.is_loan();
        let got = if pf.name() == "postfix" { Self::taken_field(pf).map(|(f, tok)| (f, tok.clone())) } else { None };
        let k = pf.kids();
        let index = pf.name() == "postfix" && k.first().is_some_and(|c| c.text_is("["));
        if fresh {
            if let Some((taken, tok)) = &got {
                let base = strip(t);
                let base = if k[0].text_is("?.") { base.opt_inner().unwrap_or(base).clone() } else { base.clone() };
                self.charge_drop_skip(&base, tok, Some(taken.as_str()));
            } else if index || (pf.name() == "postfix" && k.first().is_some_and(|c| c.text_is("("))) {
                let tok = k[0].tok().unwrap().clone();
                self.charge_drop(t, &tok);
            }
        }
        let saved = std::mem::replace(&mut self.fresh_receiver, fresh);
        let r = self.apply_postfix_context(t, pf, env, temporary, for_receiver);
        self.fresh_receiver = saved;
        if r.is_loan() || index {
            return (r, false);
        }
        let f = if got.is_some() { fresh } else { true };
        (r, f)
    }

    fn apply_postfix_context(&mut self, t: &Type, pf: N<'a>, env: &Env, temporary: bool, for_receiver: bool) -> Type {
        let saved = std::mem::replace(&mut self.temporary_receiver, temporary);
        let result = self.apply_postfix_raw(t, pf, env, for_receiver);
        self.temporary_receiver = saved;
        if !self.borrows_value(&result) { self.temporary_borrows.clear(); }
        result
    }

    /// `holder.work(args)` on an anonymous record calls the value of its field `work` exactly as `(holder.work)(args)`
    /// does: the field's signature, effects, outcome and result (8.x, X-790; D-932). A record has no methods, so a
    /// member that is not a field is E-NAM-001 and a field that is not a function is not callable.
    pub fn record_field_call(&mut self, s: &Type, mtok: &Token, al: Option<N<'a>>, env: &Env) -> Type {
        let ft = self.member_type(s, mtok);
        let saved = self.coll_path.clone();
        self.coll_path = saved.as_ref().map(|p| format!("{p}.{}", mtok.text));
        let t = self.call_value(&ft, al, env, mtok);
        self.coll_path = saved;
        t
    }

    /// A call of a function value, `f(args)` or `(h.work)(args)`: its kind decides the marker the place needs.
    pub fn call_value(&mut self, t: &Type, al: Option<N<'a>>, env: &Env, ft: &Token) -> Type {
        let ft = ft.clone();
        let s = strip(t).clone();
        if let Type::Fn { kind, .. } = &s {
            if let Some(cp) = self.coll_path.clone() {
                if kind == "fn mut" && self.unmarked_editable_root(&cp, env) {
                    // X-345: a `fn mut` held by a binding that shows it may change is called as `editable f(…)` (8.2)
                    self.unmarked_editable(&cp, &ft, env);
                    let info = self.closures.get(&root_of(&cp)).cloned();
                    for (cap, cm) in info.as_ref().map(|i| i.captures.clone()).unwrap_or_default() {
                        if cm == "editable" {
                            self.inval_log.push(cap.clone());
                            self.facts.invalidate(&cap);
                        }
                    }
                    return self.call_fn(&s, al, env, "closure", Some(&ft), info.and_then(|i| i.eff));
                }
                if kind == "fn mut" {
                    self.own_err("E-OWN-001", format!("a `fn mut` closure is called `editable {cp}(…)`"), &ft, &cp, "editable call marker required", "LANG-08-02", "");
                } else if kind == "fn once" {
                    self.own_err("E-OWN-001", format!("a `fn once` closure is called `move {cp}(…)` and consumed"), &ft, &cp, "move call marker required", "LANG-08-02", "");
                }
            }
            return self.call_fn(&s, al, env, "closure", Some(&ft), None);
        }
        if let Some(al) = al {
            self.infer(Some(al), env, None);
        }
        if known(&s) {
            self.typ("E-TYP-040", format!("call of a value of type {}", s.show()), &ft, "a function type", &s.show(), "call", "LANG-06-01");
        }
        return unknown("call");
    }

    fn apply_postfix_raw(&mut self, t: &Type, pf: N<'a>, env: &Env, for_receiver: bool) -> Type {
        let kids = pf.kids();
        if pf.name() == "methodCall" {
            return self.method_call(t, pf, env);
        }
        if let Some(C::N(k0)) = kids.first() {
            if k0.name() == "methodCall" {
                return self.method_call(t, *k0, env);
            }
        }
        let first = kids[0];
        if first.text_is(".") || first.text_is("?.") {
            let second = kids[1];
            if second.is("memberName") {
                let mt = second.node().unwrap().tokens()[0];
                let s = strip(t).clone();
                if first.text_is("?.") {
                    if known(&s) && !s.is_optional() {
                        self.typ("E-TYP-040", format!("`?.` on {}, which is not optional", s.show()), mt, "T?", &s.show(), "?.", "LANG-06-08");
                        return unknown("");
                    }
                    let mut base = s.opt_inner().cloned().unwrap_or_else(|| s.clone());
                    self.unfixed_receiver(&base, mt, self.fresh_receiver);
                    let r0 = self.member_type_as(&base, mt, true);
                    if for_receiver && !base.is_loan() {
                        if let Some(path) = self.coll_path.clone() {
                            base = Type::Loan { inner: Box::new(base), mode: "alias".into(), origin: root_of(&path).into() };
                            if self.is_bearing(&r0) {
                                let loan = self.own.add_loan(&path, "alias", None, self.depth, mt.line);
                                loan.borrow_mut().nested = true;
                                self.carried.push(loan);
                            }
                        }
                    }
                    let r = self.lent_member(&base, r0);
                    return if r.is_optional() || !known(&r) { r } else { optional(r) };
                }
                if let Type::Optional(i) = &s {
                    self.typ("E-TYP-040", format!("member `{}` of an optional {}: use `?.` or match on it", mt.text, s.show()), mt, &i.show(), &s.show(), &mt.text, "LANG-06-08");
                    return unknown("");
                }
                self.unfixed_receiver(&s, mt, self.fresh_receiver);
                let r0 = self.member_type_as(&s, mt, true);
                return self.lent_member(t, r0);
            }
            if let C::T(st) = second {
                if st.kind == Kind::Int {
                    let s = strip(t).clone();
                    if let Type::Tuple(items) = &s {
                        let i: usize = st.text.parse().unwrap_or(usize::MAX);
                        if i < items.len() {
                            return items[i].clone();
                        }
                        self.typ("E-TYP-040", format!("tuple {} has no field .{i}", s.show()), st, &format!(".0 to .{}", items.len() as i64 - 1), &format!(".{i}"), &format!(".{i}"), "LANG-06-01");
                        return unknown("");
                    }
                    if known(&s) {
                        self.typ("E-TYP-040", format!(".{} on {}, which is not a tuple", st.text, s.show()), st, "a tuple", &s.show(), &format!(".{}", st.text), "LANG-06-01");
                    }
                    return unknown("tuple field");
                }
            }
        }
        if first.text_is("(") {
            let ft = first.tok().unwrap().clone();
            return self.call_value(t, pf.find("argList"), env, &ft);
        }
        if first.text_is("[") {
            let ft = first.tok().unwrap().clone();
            let e = pf.find("expr").unwrap();
            let cp = self.coll_path.clone();
            let it = self.infer(Some(e), env, None);
            self.coll_path = cp;
            let coll_t = strip(t);
            let s = match coll_t {
                Type::Refined { base, .. } => base.as_type(),
                _ => coll_t.clone(),
            };
            if let Type::Named(n) = &s {
                if (n.package.is_empty() && ["Map", "OrderedMap", "FixedMap"].contains(&n.name.as_str())) && n.args.len() >= 2 {
                    let close = pf.kids().last().and_then(|k| k.tok()).filter(|t| t.text == "]").cloned();
                    // an optional is wanted where one is expected, or where the read is the whole left operand of `??`
                    let mut wanted = self.result_expected.as_ref().is_some_and(|t| matches!(strip(t), Type::Optional(_)));
                    wanted = wanted || close.as_ref().is_some_and(|c| self.chain_span.is_some() && self.chain_span == self.optional_left && self.chain_span.map(|s| s.1) == Some((c.line, c.col)));
                    self.map_index_refused(&s, &ft, e, close.as_ref(), wanted);
                    return unknown("index");
                }
                if n.package.is_empty() && n.name == "VariantMap" && n.args.len() >= 2 {
                    // a VariantMap is read with `get(variant)` (6.9), not by an index: one record, not an integer index's too
                    let shown = s.show();
                    self.typ("E-TYP-040", format!("{shown} is read with `get(variant)`, not by an index: `v[k]` is defined only on a List, ListView, Array or FixedList (6.7, 6.9)"), &ft, "a List, ListView, Array or FixedList", &shown, "index", "LANG-06-01");
                    return unknown("index");
                }
            }
            if known(strip(&it)) && int_bounds(strip(&it)).is_none() {
                let displays = diagnostic_types(&[&it, &named("Int")]);
                self.typ("E-TYP-040", format!("index has type {}, expected an integer", displays[0]), ftok(e), &displays[1], &displays[0], "index", "LANG-06-01");
            }
            if let Type::Named(n) = &s {
                if (n.package.is_empty() && ["List", "ListView", "Array", "FixedList"].contains(&n.name.as_str())) && !n.args.is_empty() {
                    self.index_proof(coll_t, n, &it, Some(e), &ft, false);
                    if n.name != "ListView" {
                        self.element_indexes.insert((ft.line, ft.col)); // its element, at a literal index, is a place (7.2; D-2369)
                    }
                    return n.args[0].clone();
                }
            }
            if known(&s) {
                // a literal's internal type is a String to the reader (D-1897)
                let shown = if crate::literals::is_strlit(&s) { "String".to_string() } else { s.show() };
                self.typ("E-TYP-040", format!("indexing a value of type {shown}"), &ft, "a List, ListView, Array or FixedList", &shown, "index", "LANG-06-01");
            }
            return unknown("index");
        }
        unknown("postfix")
    }

    /// `list[i]` needs i >= 0 and i below the length (6.7): from the type, a `i < p.count()` fact, or Array[T, N]. A
    /// write through an index place (`xs[0] = v`, whose index is a literal: 7.2) needs the same proof (D-1674); `e`
    /// is None for it.
    /// `Array.set`'s index needs the proof an index needs, in [0, N), from its interval or a `i < a.count()` fact
    /// (6.7; D-1891): `set` replaces in place and cannot fail.
    pub fn array_set_proof(&mut self, s: &NamedT, it: &Type, e: Option<N<'a>>, tok: &Token) {
        let ii = match self.interval_of(it) {
            Some(i) => i,
            None => return,
        };
        let ip = if e.is_some() { self.path_of_expr(e) } else { None };
        let cp = self.coll_path.clone();
        let upper = if s.args.len() > 1 { crate::literals::capacity_value(&s.args[1]) } else { None };
        let fact = matches!((&ip, &cp), (Some(ip), Some(cp)) if self.facts.is_below(ip, cp));
        let fixed = ip.as_ref().and_then(|p| self.facts.ints.get(&crate::intervals::below_key(p)).copied()); // `i < N` (D-1891)
        let below = upper.map_or(false, |u| ii.1 < u || fixed.map_or(false, |f| f.1 <= u)) || fact;
        if ii.0 < 0 || !below {
            let status = if ii.1 < 0 || upper.map_or(false, |u| ii.0 >= u) { "violated" } else { "unproved" };
            let range = format!("[0, {})", upper.map_or("N".to_string(), |u| u.to_string()));
            let array = cp.as_deref().map(crate::intervals::shown_place).unwrap_or("array".into());
            self.ref_(
                "E-REF-002",
                format!("the index of `{array}.set` has interval {}, not proved in {range}: `Array.set` needs the proof an index needs (6.7); test `0 <= i && i < {array}.count()` first", Self::show_iv(Some(ii))),
                tok,
                status,
                &range,
                &Self::show_iv(Some(ii)),
                "",
            );
        }
    }

    pub fn index_proof(&mut self, coll_t: &Type, s: &NamedT, it: &Type, e: Option<N<'a>>, tok: &Token, writing: bool) {
        // the index's interval is the first cut's (`fine_of`; X-1402)
        let ii = match if e.is_some() { self.fine_of(e, it) } else { self.interval_of(it) } {
            Some(i) => i,
            None => return,
        };
        let ip = if e.is_some() { self.path_of_expr(e) } else { self.index_path.clone() }; // a marked place's index (D-2545)
        if ii.0 < 0 {
            self.ref_(
                "E-REF-002",
                format!("index interval {} is not proved non-negative; test `i >= 0` or use get/at", Self::show_iv(Some(ii))),
                tok,
                if ii.1 >= 0 { "unproved" } else { "violated" },
                "[0, length)",
                &Self::show_iv(Some(ii)),
                "",
            );
            return;
        }
        let mut upper: Option<Int> = None;
        if s.name == "Array" && s.args.len() > 1 {
            upper = crate::literals::capacity_value(&s.args[1]); // any integer spelling (6.2, 3.5): `Array[T, 0x10]` has 16
        }
        let mut maximum = upper;
        if let Type::Refined { kind, lo, hi, .. } = coll_t {
            if kind == "length" {
                // Every value has at least lo elements; hi is only a maximum (LR 6.3).
                upper = *lo;
                maximum = *hi;
            }
        }
        let cp = self.coll_path.clone();
        if let (Some(ip), Some(cp)) = (&ip, &cp) {
            if self.facts.is_below(ip, cp) {
                return;
            }
        }
        // a literal index below a literal one proved below the count (D-1674)
        if let (None, Some(cp)) = (&ip, &cp) {
            if ii.0 == ii.1 && self.facts.below.iter().any(|(k, v)| v.contains(cp) && k.strip_prefix('#').and_then(|n| n.parse::<Int>().ok()).map_or(false, |n| n >= ii.0)) {
                return;
            }
        }
        if let Some(u) = upper {
            // `i < N` from an Array's count, which no loan or write of the array discards (D-1891)
            let fixed = ip.as_ref().and_then(|p| self.facts.ints.get(&crate::intervals::below_key(p)).copied());
            if ii.1 < u || fixed.map_or(false, |f| f.1 <= u) {
                return;
            }
            self.ref_("E-REF-002", format!("index interval {} is not below the length {u}", Self::show_iv(Some(ii))), tok, if maximum.map_or(false, |h| ii.0 >= h) { "violated" } else { "unproved" }, &format!("[0, {u})"), &Self::show_iv(Some(ii)), "");
            return;
        }
        if writing {
            let shown = cp.as_deref().map(crate::intervals::shown_place);
            let list = shown.clone().unwrap_or("list".into());
            let index = if ii.0 == ii.1 { ii.0.to_string() } else { "i".into() };
            let of = shown.unwrap_or("the list".into());
            let call = format!("{list}.set({index}, value)");
            let how = if self.in_try { format!("write `{call} or fail`, which fails `collection.index`") } else { format!("write `{call}`, which fails `collection.index`, and handle its outcome (`or recover`, `catch`, or `or fail` in a `try` function)") };
            self.ref_("E-REF-002", format!("the index place is not proved below the length of {of}: an index write needs the proof a read needs (6.7); {how}"), tok, "unproved", "[0, length)", &Self::show_iv(Some(ii)), "");
            return;
        }
        self.ref_(
            "E-REF-002",
            format!(
                "index is not proved below the length: no `{} < {}.count()` fact is in force; use get/at or test the bound",
                ip.clone().unwrap_or("i".into()),
                cp.clone().unwrap_or("list".into())
            ),
            tok,
            "unproved",
            "[0, length)",
            &Self::show_iv(Some(ii)),
            "",
        );
    }

    /// `row.f` in a `cases` body: the field is read, and where the use expects a type the row literals are checked
    /// against it (14, D-50.3).
    fn note_row_use(&mut self, prim: N<'a>, pfs: &[C<'a>], expected: Option<&Type>) {
        let Some(row) = self.row_name.clone() else { return };
        let pk = prim.kids();
        if pfs.is_empty() || pk.len() != 1 || !pk[0].text_is(&row) {
            return;
        }
        let Some(pf) = pfs[0].node() else { return };
        let k = pf.kids();
        if k.len() < 2 || !k[0].text_is(".") || !k[1].is("memberName") {
            return;
        }
        let f = k[1].node().unwrap().tokens()[0].text.clone();
        let wants = self.row_uses.entry(f).or_default();
        if let Some(e) = expected {
            if pfs.len() == 1 && known(strip(e)) && !wants.iter().any(|w| w.show() == e.show()) {
                wants.push(e.clone());
            }
        }
    }

    pub fn postfix_chain(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let saved_result = self.result_expected.clone();
        let ts = node.tokens();
        let span = match (ts.first(), ts.last()) {
            (Some(a), Some(b)) => Some(((a.line, a.col), (b.line, b.col))),
            _ => None,
        };
        let saved_span = std::mem::replace(&mut self.chain_span, span);
        let t = self.postfix_chain_at(node, env, expected);
        self.result_expected = saved_result;
        self.chain_span = saved_span;
        t
    }

    fn postfix_chain_at(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        let prim = kids[0].node().unwrap();
        let pk = prim.kids();
        if pk.len() == 1 && kids.len() > 1 {
            if let C::T(t0) = pk[0] {
                if t0.kind == Kind::Lower && self.aliases.contains_key(&t0.text) && env_lookup(env, &t0.text).is_none() {
                    if let Some(mn) = kids[1].node().and_then(|k| k.find("memberName")) {
                        let mtok = mn.tokens()[0];
                        let d = self.dc.table.get(&format!("{}.{}", t0.text, mtok.text)).cloned();
                        let exported = || {
                            let prefix = format!("{}.", t0.text);
                            let mut cands: Vec<String> = self.dc.table.decls.iter().filter(|(k, v)| k.starts_with(&prefix) && v.exported).map(|(k, _)| k.splitn(2, '.').nth(1).unwrap().to_string()).collect();
                            cands.sort();
                            cands
                        };
                        match &d {
                            Some(d) if !d.exported && d.kind != "unknown" && !fortis_di::models::intrinsic_allowed(&self.dc.file, mtok, &self.aliases[&t0.text], &mtok.text) => {
                                let cands = exported();
                                self.rec("E-NAM-004", format!("{} does not export `{}`", self.aliases[&t0.text], mtok.text), "LANG-04-09", mtok, Self::nam(&mtok.text, cands));
                            }
                            // a member the module does not declare (D-36), reported as the same name in a type position
                            // is (fortis-names); a module the corpus does not contain has no declarations to judge against
                            None if self.dc.library().modules.contains_key(&self.aliases[&t0.text]) => {
                                let cands = exported();
                                self.rec("E-NAM-001", format!("{} declares no {}", self.aliases[&t0.text], mtok.text), "LANG-04-03", mtok, Self::nam(&mtok.text, cands));
                            }
                            _ => {}
                        }
                        let mut t = unknown("module member");
                        if let Some(d) = &d {
                            self.entry_main_ref(d, mtok);
                        }
                        let k1 = kids[1].node().unwrap();
                        let al = k1.find("argList");
                        let is_call = k1.name() == "postfix" && k1.kid(0).map_or(false, |c| c.is("methodCall"));
                        match &d {
                            Some(d) if d.kind == "func" && d.sig.is_some() && is_call => {
                                let sig = d.sig.clone().unwrap();
                                // every call names its callee (SP-12): an alias call never inherits an earlier call's
                                self.call_decl = Some(d.clone());
                                self.call_label = self.function_label(d);
                                if kids.len() == 2 {
                                    self.pending_call_expected = expected.cloned(); // the call is the chain's result
                                }
                                t = self.check_call(&sig, al, env, &mut BTreeMap::new(), &format!("{}.{}", t0.text, mtok.text), mtok);
                            }
                            Some(d) if d.kind == "func" && d.sig.is_some() => {
                                t = self.function_value(d.sig.as_ref().unwrap(), &BTreeMap::new(), d, mtok);
                            }
                            Some(d) if d.kind == "const" => t = self.const_use_type(&d.module, &d.name, d.alias.as_ref()),
                            _ => {
                                if let Some(al) = al {
                                    self.infer(Some(al), env, None);
                                }
                            }
                        }
                        if let Some(nt_) = self.node_types.as_mut() {
                            nt_.insert(k1.id(), t.clone());
                        }
                        self.coll_path = None; // a call's result is not a place (7.2): what follows has a temporary receiver
                        if matches!(&d, Some(d) if d.kind == "const") && !is_call {
                            self.coll_path = Some(format!("{}.{}", t0.text, mtok.text)); // a module constant is a place no code changes (7.2; X-1333)
                        }
                        let mut fresh = matches!(&d, Some(d) if d.kind == "func" && d.sig.is_some()) && is_call;
                        for (i, pf) in kids[2..].iter().enumerate() {
                            let pfn = pf.node().unwrap();
                            self.temp_field_siblings(&t, pfn);
                            self.receiver_span = Some(Self::span_names(kids[..2 + i].iter()));
                            (t, fresh) = self.temp_postfix(&t, pfn, env, fresh, false, false);
                            if let Some(nt_) = self.node_types.as_mut() {
                                nt_.insert(pfn.id(), t.clone());
                            }
                        }
                        self.chain_fresh.insert(node.id(), fresh);
                        return t;
                    }
                }
            }
        }
        if pk.len() == 1 && kids.len() > 1 {
            if let C::T(t0) = pk[0] {
                if t0.kind == Kind::Lower && env_lookup(env, &t0.text).is_none() {
                    let fd = self.dc.table.get(&t0.text).cloned();
                    let first_pf = kids[1].node().map(|k| k.kids()).unwrap_or_default();
                    if let Some(fd) = fd {
                        if fd.kind == "func" && fd.sig.is_some() && !first_pf.is_empty() && first_pf[0].text_is("(") {
                            self.entry_main_ref(&fd, t0);
                            self.call_decl = Some(fd.clone());
                            self.call_label = self.function_label(&fd);
                            let sig = fd.sig.clone().unwrap();
                            if kids.len() == 2 {
                                self.pending_call_expected = expected.cloned(); // the call is the chain's result
                            }
                            let mut t = self.check_call(&sig, kids[1].node().unwrap().find("argList"), env, &mut BTreeMap::new(), &t0.text, t0);
                            if let Some(nt_) = self.node_types.as_mut() {
                                nt_.insert(kids[1].node().unwrap().id(), t.clone());
                            }
                            if kids.len() > 2 {
                                t = self.unwrap_call(t0, t, env, None); // a receiver in a test body (14)
                            }
                            self.coll_path = None; // a call's result is not a place (7.2)
                            let posts: Vec<N<'a>> = kids[1..].iter().filter_map(|k| k.node()).collect();
                            let mut fresh = true;
                            for (i, pf) in kids[2..].iter().enumerate() {
                                let pfn = pf.node().unwrap();
                                self.temp_field_siblings(&t, pfn);
                                self.receiver_span = Some(Self::span_names(kids[..2 + i].iter()));
                                (t, fresh) = self.temp_postfix(&t, pfn, env, fresh, false, false);
                                if let Some(nt_) = self.node_types.as_mut() {
                                    nt_.insert(pfn.id(), t.clone());
                                }
                                if i + 3 < kids.len() {
                                    if let Some(ct) = fortis_names::reading::postfix_call_token(&posts, i + 1, Some(prim)) {
                                        t = self.unwrap_call(ct, t, env, None);
                                    }
                                }
                            }
                            self.chain_fresh.insert(node.id(), fresh && !t.is_loan());
                            return t;
                        }
                    }
                }
            }
        }
        let mut t = self.primary(prim, env, if kids.len() == 1 { expected } else { None });
        if kids.len() > 1 {
            self.hand_on(Some(prim)); // the postfix rules below account for the receiver (D-937; R28)
        }
        self.note_row_use(prim, &kids[1..], expected);
        if let Some(nt_) = self.node_types.as_mut() {
            nt_.insert(prim.id(), t.clone());
        }
        let mut path = self.path_of_expr(Some(prim));
        let mut temporary = self.temporary_value(Some(prim), Some(&t));
        // a value the statement owns and destroys unless it hands it on: not a place, not a loan, not a type name
        let mut fresh = path.is_none() && !t.is_loan() && !(pk.len() == 1 && matches!(pk[0], C::T(t0) if t0.kind == Kind::Upper));
        let mut member_toks: Vec<Token> = Vec::new();
        let posts = &kids[1..];
        let post_nodes: Vec<N<'a>> = posts.iter().filter_map(|k| k.node()).collect();
        // a read of the root through `?.`, an index or a call's result is a read of the root: a moved binding there is
        // E-OWN-020 as it is in a member path (7.4); a method call's receiver is checked below
        let root_read = path.is_some() && !self.in_marker && !posts.is_empty() && self.path_of_expr(Some(node)).is_none() && !post_nodes.first().map_or(false, |p| p.name() == "methodCall" || p.kid(0).map_or(false, |c| c.is("methodCall")));
        if root_read {
            self.use_place(path.as_deref(), ftok(prim), "read", env);
        }
        if !posts.is_empty() && self.test_body {
            if let Some(pt0) = fortis_names::reading::primary_call_token(prim) {
                t = self.unwrap_call(pt0, t, env, None); // `Type.m(a).n()` in a test body (14)
            }
        }
        let mut epath = path.clone();
        for (i, pf) in posts.iter().enumerate() {
            if i > 0 && self.test_body {
                if let Some(ct) = fortis_names::reading::postfix_call_token(&post_nodes, i - 1, Some(prim)) {
                    t = self.unwrap_call(ct, t, env, None); // the receiver of the next postfix, in a test body (14)
                }
            }
            // only the last call's result is the chain's result; an earlier `List.of` must not see it (8.4)
            self.result_expected = if i + 1 == posts.len() { expected.cloned() } else { None };
            let pfn = pf.node().unwrap();
            self.coll_path = path.clone();
            let is_mc = pfn.name() == "methodCall" || pfn.kid(0).map_or(false, |c| c.is("methodCall"));
            if path.is_some() && !self.in_marker && is_mc {
                let p = path.clone().unwrap();
                let mc = if pfn.name() == "methodCall" { pfn } else { pfn.kid(0).and_then(|c| c.node()).unwrap() };
                let mname = mc.find("memberName").unwrap().tokens()[0].text.clone();
                if self.receiver_mode(&t, &mname).as_deref() == Some("editable self") && self.unmarked_editable_root(&p, env) {
                    // X-345: the declaration shows the receiver is editable; checked as `editable p.m(…)` (7.5), whatever
                    // the receiver's type: a trivial value or a binding holding a loan takes the same exclusive loan (D-303)
                    let saved = std::mem::take(&mut self.facts);
                    let mut decl_t = self.root_type(ftok(prim), env);
                    for mt in &member_toks {
                        if mt.kind == Kind::Int {
                            // a tuple's element (D-1593)
                            decl_t = match strip(&decl_t) {
                                Type::Tuple(items) => mt.text.parse::<usize>().ok().and_then(|i| items.get(i).cloned()).unwrap_or_else(|| unknown("tuple field")),
                                _ => unknown("tuple field"),
                            };
                        } else {
                            decl_t = self.member_type(&decl_t, mt);
                        }
                    }
                    self.facts = saved;
                    let decl_t = strip(&decl_t).clone();
                    if let Type::Refined { kind, .. } = &decl_t {
                        if kind == "length" {
                            self.ref_("E-REF-003", format!("`{p}` has a length refinement and may not be loaned editable"), ftok(prim), "violated", &decl_t.show(), "", "");
                        }
                    }
                    self.unmarked_editable(&p, ftok(prim), env);
                } else {
                    self.use_place(path.as_deref(), ftok(prim), "read", env);
                }
            }
            if path.is_none() {
                self.temp_field_siblings(&t, pfn);
            }
            let for_receiver = posts.iter().skip(i + 1).any(|q| q.node().is_some_and(|n| n.name() == "methodCall" || n.kid(0).is_some_and(|c| c.is("methodCall"))));
            self.receiver_span = Some(Self::span_names(kids[..i + 1].iter()));
            self.coll_element = epath.clone().filter(|e| path.is_none() && e.contains(".["));
            self.coll_element_text = self.coll_element.as_ref().map(|_| {
                let ts: Vec<&Token> = kids[..i + 1].iter().flat_map(|k| match k { C::N(n) => n.tokens(), C::T(t) => vec![*t] }).collect();
                super::written_tokens(&ts)
            });
            (t, fresh) = self.temp_postfix(&t, pfn, env, fresh && path.is_none(), temporary, for_receiver);
            self.coll_element = None;
            epath = epath.and_then(|e| self.element_step(&e, pfn));
            temporary = self.is_bearing(&t) && !self.borrows_value(&t);
            let k = pfn.kids();
            if path.is_some() && !k.is_empty() && k[0].text_is(".") && k.len() > 1 && k[1].is("memberName") {
                member_toks.push(k[1].node().unwrap().tokens()[0].clone());
                path = Some(format!("{}.{}", path.unwrap(), k[1].node().unwrap().tokens()[0].text));
                if !is_mc {
                    t = self.fact_type(path.as_deref(), t); // `d.p.read()` sees `d.p` as the null test narrowed it (6.8)
                }
            } else if let (true, Some(C::T(it))) = (path.is_some() && !k.is_empty() && k[0].text_is("."), k.get(1).copied()) {
                if it.kind == Kind::Int {
                    member_toks.push(it.clone());
                    path = Some(format!("{}.[{}]", path.unwrap(), it.text)); // a tuple's element is a place (7.2; D-1593)
                    if !is_mc {
                        t = self.fact_type(path.as_deref(), t); // its value, when a fact gives it (6.3; D-2570)
                    }
                } else {
                    path = None;
                }
            } else {
                path = None;
            }
            if let Some(nt_) = self.node_types.as_mut() {
                nt_.insert(pfn.id(), t.clone());
            }
        }
        self.coll_path = None;
        self.chain_fresh.insert(node.id(), fresh && path.is_none() && !t.is_loan());
        let full = self.path_of_expr(Some(node));
        if full.is_some() && !self.in_marker {
            self.use_place(full.as_deref(), ftok(node), "read", env);
        }
        t
    }

    /// `-e` (5.6): a numeric operand, its exact value or interval negated.
    pub fn negated_type(&mut self, optok: &Token, operand: C<'a>, t: &Type) -> Type {
        let s = strip(t).clone();
        if known(&s) {
            if let Some(nt_) = self.newtype_negated(optok, operand, &s) {
                return nt_;
            }
        }
        if known(&s) && int_bounds(&s).is_none() && !["Float", "Float32", "Decimal", "Duration"].contains(&core_name(&s).unwrap_or("")) {
            self.typ("E-TYP-040", format!("unary `-` on {}", t.show()), ctok(operand), "a numeric type", &t.show(), "-", "LANG-06-01");
        }
        if let Type::Refined { kind, .. } = &s {
            if kind == "exact" {
                return negate(&s);
            }
        }
        if let Some(i) = self.interval_of(&s) {
            let base = match &s {
                Type::Refined { base, .. } => base.clone(),
                Type::Named(n) => n.clone(),
                _ => return t.clone(),
            };
            let st = synth("-", optok.line, optok.col);
            let fi = self.fine_of(operand.node(), t);
            return self.int_arith_fine(&st, &base, Some((0, 0)), Some(i), Some((0, 0)), fi);
        }
        t.clone()
    }

    /// The arguments of an argument list: `arg` in an expression, `constArg` in a constant expression (D-149).
    pub fn arg_nodes(al: Option<N<'a>>) -> Vec<N<'a>> {
        al.map(|a| a.kids().into_iter().filter_map(|k| k.node()).filter(|k| k.name() == "arg" || k.name() == "constArg").collect()).unwrap_or_default()
    }

    /// An argument's expression: `expr`, or a constant argument's `constExpr`.
    /// A written `equals`, `compare`, `hash`, `display` or `encode` that the receiver has by derivation or by a built-in
    /// implementation is its interface's method, and its argument is judged by that method's declared parameter, as any
    /// call's are (5.8, 6.10): one argument, under the parameter's label where one is written (E-TYP-130, as any call),
    /// of the parameter's type with `Self` the receiver's own (`Box[Int].equals(123)` compared a box with an integer on
    /// two backends and did not build natively; D-3063), with the marker its mode asks (`editable b` for `display`'s
    /// builder). `p.display(1, 2, 3)` and `p.equals(bogusName: q)` failed at run time (D-3101). typer.py's twin.
    #[allow(clippy::too_many_arguments)]
    fn interface_argument(&mut self, m: &str, iface: &str, s: &Type, al: Option<N<'a>>, env: &Env, mtok: &Token, where_: &str) {
        let param = self.dc.interface_decl(iface).and_then(|d| d.methods.get(m).cloned()).filter(|sig| sig.params.len() == 1).map(|sig| sig.params[0].clone());
        let Some((pname, ptype, pmode)) = param else {
            if let Some(al) = al {
                self.infer(Some(al), env, None);
            }
            return;
        };
        let mut self_type = BTreeMap::new();
        self_type.insert("Self".to_string(), s.clone());
        let want = self.subst(&ptype, &self_type);
        let args = Self::arg_nodes(al);
        let e = if args.len() == 1 { Self::arg_expr(args[0]) } else { None };
        let Some(e) = e else {
            let shown = diagnostic_types(&[&want]).remove(0);
            let mode = if pmode == "editable" { "editable " } else { "" };
            self.typ("E-TYP-040", format!("`{m}` takes one argument, `{pname}: {mode}{shown}`; this call passes {}", args.len()), mtok, &shown, &args.len().to_string(), m, "LANG-06-01");
            if let Some(al) = al {
                self.infer(Some(al), env, None);
            }
            return;
        };
        let ts = args[0].direct_tokens();
        if ts.len() > 1 && ts[0].kind == Kind::Lower && ts[1].text == ":" && ts[0].text != pname {
            self.typ("E-TYP-130", format!("{where_} has no parameter `{}`", ts[0].text), ts[0], &pname, &ts[0].text, &ts[0].text, "LANG-05-09");
            self.infer(Some(e), env, None);
            return;
        }
        self.arg_mode = Some(pmode.clone());
        let t = self.infer(Some(e), env, Some(&want));
        self.arg_mode = None;
        // an argument lent for the call, as any read parameter's (X-883)
        self.lending = !Self::moved_place_expr(e);
        self.lending_place = self.lending && self.path_of_expr(Some(e)).is_some();
        self.expect(&t, &want, ftok(e), &format!("argument `{pname}`"));
        self.lending = false;
        self.lending_place = false;
        self.check_arg_marker(e, &pname, &pmode, &t, ftok(e), env);
    }

    pub fn arg_expr(a: N<'a>) -> Option<N<'a>> {
        if a.name() == "arg" {
            a.find("expr")
        } else {
            a.child_node("constExpr")
        }
    }

    /// A term of a constant expression (grammar constTerm: a constant, a field or parameter default), typed like the
    /// expression it spells; before, every one was left untyped (D-149).
    /// A tuple of constant expressions, `(1, "a")` (5.1; X-1415): typed as the tuple literal it spells, each item
    /// against the expected tuple's item. A map literal in a constant writes one per entry. checker/typer.py's
    /// `const_tuple` is the same.
    pub fn const_tuple(&mut self, es: &[N<'a>], env: &Env, expected: Option<&Type>) -> Type {
        let exp = expected.map(peel_optional);
        let mut items = Vec::new();
        for (i, e) in es.iter().enumerate() {
            let child = match exp {
                Some(Type::Tuple(ts)) if i < ts.len() => Some(&ts[i]),
                _ => None,
            };
            items.push(self.infer(Some(*e), env, child));
        }
        Type::Tuple(items)
    }

    /// A term of a constant expression, typed like the expression it spells (D-149). `const_depth` counts the constant
    /// expressions being typed, where a route group may be named and built (D-3116). checker/typer.py `const_term`.
    pub fn const_term(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        self.const_depth += 1;
        let t = self.const_term_typed(node, env, expected);
        self.const_depth -= 1;
        t
    }

    fn const_term_typed(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        match kids[0] {
            C::T(first) => {
                match first.text.as_str() {
                    "null" => return null_t(),
                    "(" => {
                        let es = node.child_nodes("constExpr");
                        if es.len() > 1 {
                            return self.const_tuple(&es, env, expected);
                        }
                        return self.infer(es.first().copied(), env, expected);
                    }
                    "-" => {
                        let t = self.infer_c(kids[1], env, expected);
                        return self.negated_type(first, kids[1], &t);
                    }
                    "{" => {
                        let mut ks: Vec<&Token> = kids.iter().filter(|k| k.is("ident")).map(|k| ctok(*k)).collect();
                        if ks.is_empty() {
                            ks = kids.iter().filter_map(|k| k.tok()).filter(|t| matches!(t.kind, Kind::Lower | Kind::Upper | Kind::Kw)).collect();
                        }
                        let es = node.child_nodes("constExpr");
                        if ks.iter().any(|k| k.kind == Kind::Upper) {
                            if let Some(vm) = self.variant_map_expected(expected) {
                                return self.variant_map_literal(node, &ks, &es, &vm, env, true);
                            }
                            self.variant_map_unexpected(node, expected);
                            for e in es {
                                self.infer(Some(e), env, None);
                            }
                            return unknown("variant map");
                        }
                        let mut fields = Vec::new();
                        for (k, e) in ks.iter().zip(es.iter()) {
                            let t = self.infer(Some(*e), env, None);
                            fields.push((k.text.clone(), t));
                        }
                        return Type::Record(fields);
                    }
                    _ => {}
                }
                if first.kind == Kind::Lower {
                    let ms: Vec<&Token> = kids.iter().filter_map(|k| k.node()).filter(|k| k.name() == "memberName").map(|k| k.tokens()[0]).collect();
                    if ms.is_empty() {
                        if let Some(value) = self.const_value_type(&first.text) {
                            return value;
                        }
                        let rt = self.root_type(first, env);
                        return self.fact_type(Some(&first.text), rt);
                    }
                    if self.aliases.contains_key(&first.text) && ms.len() == 1 {
                        if let Some(d) = self.dc.table.get(&format!("{}.{}", first.text, ms[0].text)).cloned() {
                            self.entry_main_ref(&d, ms[0]);
                            if d.kind == "const" {
                                return self.const_use_type(&d.module, &d.name, d.alias.as_ref());
                            }
                        }
                    }
                    // a field of a constant is not a constant expression (5.1; X-1317, D-2074): it was Unknown, the
                    // interpreter read the whole value and the VM refused it
                    if let Some((field, path, c)) = self.const_part_read(node) {
                        self.typ("E-TYP-040", format!("`{path}` reads a part of the constant `{c}`, which is not a constant expression (5.1): a constant expression names a constant, never a field of one"), &field,
                            "a constant expression", &format!("a field of {c}"), &path, "LANG-04-02");
                        return unknown("not constant");
                    }
                    return unknown("constant path");
                }
                unknown("constant term")
            }
            C::N(n) if n.name() == "literal" => {
                if let Some((at, src, what)) = self.const_hole_problem(n) {
                    self.typ("E-TYP-040", format!("`${{{src}}}` in a constant's string is not a constant expression (5.1): a hole is evaluated where its string is built, so it is a constant expression itself, which {what}"), &at, "a constant expression", &what, &format!("${{{src}}}"), "LANG-04-02");
                }
                let saved = std::mem::replace(&mut self.const_string, true); // its holes' values are shown at each read (D-3111)
                let t = self.infer(Some(n), env, expected);
                self.const_string = saved;
                t
            }
            C::N(n) if n.name() == "typeRef" => {
                if let Some((tok, what)) = self.nonconstant_term(node) {
                    self.typ("E-TYP-040", format!("`{what}(…)` is not a constant expression (4.2): a constant, a field default or a parameter default calls only constructors, enum variants, the `fortis` package's `Type.of` constructors and a derived `Type.default()`"), &tok, "a constant expression", &format!("a call of {what}"), &what, "LANG-04-02");
                    return unknown("not constant");
                }
                if let Some(value) = self.assoc_const_term(node) {
                    return value;
                }
                self.type_primary(node, env, expected)
            }
            _ => unknown("constant term"),
        }
    }

    pub fn primary(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        if kids.first().and_then(|c| c.tok()).is_some_and(|t| t.kind.as_str() == "BLOCK") {
            return self.block(node, env, expected);
        }
        match kids[0] {
            C::T(first) => {
                if first.text == "self" {
                    return self.self_type.clone().unwrap_or_else(|| unknown("self"));
                }
                if first.kind == Kind::Lower {
                    if self.aliases.contains_key(&first.text) && env_lookup(env, &first.text).is_none() {
                        // a module is not a value: its members are named as `alias.member`, where they are checked
                        // (4.5; D-36: a grouped or bound alias hid its members from that check)
                        let prefix = format!("{}.", first.text);
                        let mut cands: Vec<String> = self.dc.table.decls.iter().filter(|(k, v)| k.starts_with(&prefix) && v.exported).map(|(k, _)| k.splitn(2, '.').nth(1).unwrap().to_string()).collect();
                        cands.sort();
                        let msg = format!("`{}` names the module {}, which is not a value: name a member as `{}.member`", first.text, self.aliases[&first.text], first.text);
                        self.rec("E-NAM-001", msg, "LANG-04-03", first, Self::nam(&first.text, cands));
                        return unknown("module");
                    }
                    let rt = self.root_type(first, env);
                    let t = self.fact_type(Some(&first.text), rt);
                    if expected.is_some_and(|x| known(x) && !has_free(x)) && matches!(t, Type::Tuple(_) | Type::Record(_)) {
                        return self.with_part_facts(Some(&first.text), &t); // where a type is expected, its parts' values count (6.3; D-2570)
                    }
                    return t;
                }
                if first.text == "null" {
                    return null_t();
                }
                if first.text == "present" {
                    let inner_e = node.find("expr");
                    // The constructor adds one layer; its payload inherits the remaining
                    // context, including the layer at which null is absent (X-800).
                    let payload = expected.and_then(|t| match strip(t) {
                        Type::Optional(inner) => Some(&**inner), _ => None,
                    });
                    let inner = self.infer(inner_e, env, payload);
                    self.hand_on(inner_e); // the optional holds the value (R28)
                    if let Some(want) = payload {
                        self.expect(&inner, want, inner_e.unwrap().tokens()[0], "present payload");
                    }
                    let pt = match payload {
                        // a loan stays a loan: an owned payload is not met by erasing it (D-1840)
                        Some(p) if self.holds_loan(&inner) && !self.holds_loan(p) => optional(inner),
                        Some(p) => optional(self.with_closure(p, &inner)),
                        None => optional(inner),
                    };
                    let owned = self.has_owned_part(inner_e);
                    self.note_owned_part(node, &pt, owned); // an optional holds nothing of its own (D-369)
                    return pt;
                }
                if first.text == "fail" {
                    if self.defer_depth > 0 {
                        self.def_err("E-DEF-001", "`fail` inside a deferred block: a defer consumes its own failures (or recover, catch … recover, report) (12.1)".into(), first, "fail", "LANG-12-01");
                    }
                    let fe = node.find("expr");
                    let ft = self.infer(fe, env, None);
                    self.hand_on(fe); // the failure propagates (R28)
                    let fp = self.path_of_expr(fe);
                    if let Some(fp) = &fp {
                        self.use_place(Some(fp), first, "move", env);
                        self.own.move_(fp);
                    }
                    self.consume(fp, first.line, "failed");
                    if !self.in_try {
                        let c = if self.ctx.iter().any(|c| c == "lambda") || self.try_breaks { None } else { self.insert_modifier("make the function `try`", "try", &["recovers", "coercion", "func"]) };
                        self.rec_c("E-ERR-001", "`fail` outside a `try` function".into(), "LANG-10-01", first, Json::obj([("obligation_origin", Json::str(format!("{}:{}", first.line, first.col))), ("unconsumed_path", Json::str("fail"))]), c);
                    }
                    self.expect(&ft, &named("Failure"), first, "failure");
                    self.eff.fails_with(&failure_set(&ft), Some(first), "proved");
                    self.journal_exit("fail", first.line);
                    self.unwind_point(first, "fail", env, None);
                    self.obs_exit("failure", first, &format!("the fail at line {}", first.line));
                    return never();
                }
                if first.text == "(" {
                    return self.infer(node.find("expr"), env, expected);
                }
                unknown("primary token")
            }
            C::N(f) => match f.name() {
                "literal" => self.infer(Some(f), env, expected),
                "typeRef" => self.type_primary(node, env, expected),
                "lambda" | "matchExpr" | "ifExpr" | "tupleLit" | "recordLit" => self.infer(Some(f), env, expected),
                _ => unknown("primary"),
            },
        }
    }

    /// The enums in scope that declare `vname` as a variant, reachable bare: the table's entries under their own
    /// name (the module's, braced imports', the prelude's). An alias import's enum sits under its `alias.name`
    /// key and does not make the bare name ambiguous (the resolver's `enum_variants` agrees).
    /// The correction that names `ed`'s variant `vname` qualified: `write Enum.V` where the module reaches the enum
    /// by its name, `write alias.Enum.V` where only a module alias reaches it, and otherwise the import the qualified
    /// form needs first (D-928).
    fn qualify_variant(&self, ed: &Decl, vname: &str) -> String {
        let reaches = |x: &Decl| x.kind == "enum" && x.name == ed.name && x.module == ed.module;
        if self.dc.table.get(&ed.name).is_some_and(|x| reaches(x)) {
            return format!("write `{}.{vname}`", ed.name);
        }
        let suffix = format!(".{}", ed.name);
        let mut alias: Vec<&String> = self.dc.table.decls.iter().filter(|(k, x)| k.ends_with(&suffix) && reaches(x)).map(|(k, _)| k).collect();
        alias.sort();
        match alias.first() {
            Some(a) => format!("write `{a}.{vname}`"),
            None => format!("import `{}` from {} and write `{}.{vname}`", ed.name, ed.module, ed.name),
        }
    }

    fn variant_owners(&self, vname: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .dc
            .table
            .decls
            .iter()
            .filter(|(k, d)| k.as_str() == d.name.as_str() && d.kind == "enum" && d.variants.contains(vname))
            .map(|(_, d)| d.name.clone())
            .collect();
        out.sort();
        out
    }

    /// The constructor a variant name denotes where a function type is expected (LR 9.7): the payload fields are
    /// positional parameters and the result is that enum. `pure`, so it meets a `pure fn` position.
    fn variant_constructor(&mut self, d: &DeclRef<'a>, vname: &str, ret: &Type, tok: &Token) -> Type {
        let payload = d.variants.get(vname).cloned().unwrap_or_default();
        let mm = self.recv_subst(ret, d);
        let params: Vec<Type> = payload.iter().map(|(_, t)| self.subst(t, &mm)).collect();
        // a variant constructor is a declared function, not a lambda: empty identity, not `dynamic` (8.4)
        let ft = Type::Fn { deferred: crate::types::ValueEffects(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy: Summary::default() }))), failures: None, capture_origins: Vec::new(), params, ret: Box::new(ret.clone()), kind: "fn".into(), modifiers: vec!["pure".into()], origin: String::new(), dynamic: false, identity: String::new(), param_modes: vec![] };
        if d.type_params.iter().any(|p| !mm.contains_key(p)) || Self::tparams_of(&ft).iter().any(|p| !self.tparams_in_scope.contains(p)) {
            self.typ("E-TYP-040", format!("`{}.{vname}` needs a complete expected function type, including the enum's type arguments: annotate it or wrap the call in a lambda", d.name), tok,
                "a complete function type", "an unresolved variant constructor", vname, "LANG-06-01");
            return unknown("unresolved variant constructor");
        }
        ft
    }

    /// The result of `Enum.Variant` where a function type is expected (LR 9.7). A reference that already carries
    /// type arguments keeps them. When the expected result is this enum, that result is used so its arguments flow
    /// (`Level.Low` where `fn() Level[Int]` is expected). Otherwise the enum itself, and the expected function is
    /// checked against this constructor.
    /// Explicit type arguments that are a different concrete instantiation from the expected result (LR 9.7).
    fn note_ctor_mismatch(&mut self, have: &Type, want: &Type, tok: &Token) {
        let (Type::Named(hs), Type::Named(ws)) = (strip(have), strip(want)) else { return };
        if (hs.name != ws.name || hs.package != ws.package || hs.origin != ws.origin) || hs.args.len() != ws.args.len() || hs.args.is_empty() {
            return;
        }
        let hk: Option<Vec<String>> = hs.args.iter().map(nominal_key).collect();
        let wk: Option<Vec<String>> = ws.args.iter().map(nominal_key).collect();
        if hk.is_none() || wk.is_none() || hk == wk {
            return;
        }
        let names = diagnostic_types(&[&hs.as_type(), &ws.as_type()]);
        self.typ(
            "E-TYP-040",
            format!("variant constructor has type {}, expected {}: {} is not {}", names[0], names[1], names[0], names[1]),
            tok,
            &names[1],
            &names[0],
            "variant constructor",
            "LANG-06-01",
        );
    }

    fn variant_ctor_result(&self, d: &DeclRef<'a>, tref: &Type, expected_fn: &Type) -> Type {
        // `named_of_decl` keeps a core enum's module, so `money.Currency` is not this package's `Currency` (D-142).
        let Type::Fn { ret, .. } = expected_fn else {
            return named_of_decl(d, vec![]);
        };
        if let Type::Named(tn) = tref {
            if !tn.args.is_empty() || d.type_params.is_empty() {
                return named_of_decl(d, tn.args.clone());
            }
        }
        if let Some(ret_d) = self.decl_of(ret) {
            if ret_d.kind == "enum" && ret_d.name == d.name && ret_d.type_identity() == d.type_identity() && core_origin_of(&ret_d) == core_origin_of(d) {
                return (**ret).clone();
            }
        }
        if d.type_params.is_empty() {
            return named_of_decl(d, vec![]);
        }
        named_of_decl(d, d.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect())
    }

    /// Language 1.0 (X-180): no associated call on a type parameter; it needs run-time type arguments.
    pub fn tparam_call_err(&mut self, p: &str, member: Option<&Token>, tr_tok: &Token) {
        let what = member.map(|m| format!("{p}.{}", m.text)).unwrap_or_else(|| p.to_string());
        self.typ(
            "E-TYP-170",
            format!("`{what}` is an associated call on the type parameter `{p}`, which Language 1.0 does not support (X-180); it comes with run-time type arguments in a later release. Take a value of `{p}`, or a function that makes one, as a parameter instead"),
            tr_tok,
            "an associated call on a concrete type",
            &format!("an associated call on type parameter {p}"),
            &what,
            "LANG-06-12",
        );
    }

    /// A constant expression of a generic declaration (a field default, a class constant, a parameter default) is not
    /// typed as a body is, so an associated call on a type parameter in it is found here, as `type_primary` finds one
    /// in a body (E-TYP-170, X-180).
    pub fn const_tparams(&mut self, ce: Option<N<'a>>, scope: &[String]) {
        let Some(ce) = ce else { return };
        if scope.is_empty() {
            return;
        }
        for ct in ce.find_all("constTerm") {
            let kids = ct.kids();
            let tr = match kids.first() {
                Some(C::N(n)) if n.name() == "typeRef" => *n,
                _ => continue,
            };
            let called = kids.iter().any(|k| k.text_is("("));
            let mut member: Option<Token> = None;
            for k in &kids[1..] {
                match k {
                    C::N(n) if n.name() == "memberName" => member = Some(n.tokens()[0].clone()),
                    C::T(t) if t.kind == Kind::Upper => member = Some((*t).clone()),
                    _ => {}
                }
            }
            let Some(first) = tr.direct_tokens().first().map(|t| (*t).clone()) else { continue };
            if first.kind == Kind::Upper && scope.contains(&first.text) && (member.is_some() || called) {
                let tr_tok = tr.tokens().into_iter().find(|x| x.kind == Kind::Upper).unwrap().clone();
                self.tparam_call_err(&first.text, member.as_ref(), &tr_tok);
            }
        }
    }

    /// Each parameter default of a signature, with the declaration's type parameters in scope (X-180).
    pub fn param_default_tparams(&mut self, sig: &Sig<'a>, scope: &[String]) {
        let Some(node) = sig.node else { return };
        if scope.is_empty() {
            return;
        }
        for p in node.find_all("param") {
            self.const_tparams(p.child_node("constExpr"), scope);
        }
    }

    /// A decoder (`fromText`, `fromBytes`, `fromJson`) on a generic type written without its type arguments
    /// (`List.fromText(text)`): E-TYP-160, even where the expected type would fix them (6.10; D-1651, X-1314).
    /// checker/typer.py's `decoder_unwritten`.
    fn decoder_unwritten(&mut self, type_name: &str, type_params: &[String], member: &Token, tok: &Token) {
        let form = format!("{type_name}[{}].{}", type_params.join(", "), member.text);
        self.typ(
            "E-TYP-160",
            format!("`{type_name}.{}` leaves the type arguments of {type_name} unwritten: a decoder decodes the type it names, so write them all, `{form}` (6.10)", member.text),
            tok,
            &form,
            "unwritten type arguments",
            type_name,
            "LANG-06-11",
        );
    }

    pub fn type_primary(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let kids = node.kids();
        let tr = kids[0].node().unwrap();
        let al = if node.name() != "constTerm" { node.find("argList") } else { node.child_node("constArgList") };
        let called = kids.iter().any(|k| k.text_is("("));
        let mut member: Option<Token> = None;
        for k in &kids[1..] {
            match k {
                C::N(n) if n.name() == "memberName" => member = Some(n.tokens()[0].clone()),
                C::T(t) if t.kind == Kind::Upper => member = Some((*t).clone()),
                _ => {}
            }
        }
        let t = self.dc.receiver_type(tr);
        self.dc.check_keys(&t, ftok(tr), None, false);
        self.check_stored_type(&t, ftok(tr), false);
        let mut d = self.decl_of(&t);
        let rts = tr.direct_tokens();
        if rts[0].kind == Kind::Lower && rts.len() > 2 {
            // `alias.Type` names the declaration its module alias reaches (4.3), whatever a type of that name elsewhere
            // is: a core type and a single-file program's own type share the empty identity (D-140)
            if let Some(dq) = self.dc.table.get(&format!("{}.{}", rts[0].text, rts[2].text)) {
                if dq.kind != "unknown" {
                    d = Some(dq.clone());
                }
            }
        }
        let tr_tok = tr.tokens().into_iter().find(|x| x.kind == Kind::Upper).unwrap().clone();
        // a type parameter in scope: the body's `T` names it, whatever the table says and whatever arguments follow
        // (`T[Int].create()`); a qualified name (`mod.T`) starts with its module and is never one
        let first = tr.direct_tokens()[0];
        let tparam = match &t {
            Type::TypeParam(p) => Some(p.clone()),
            _ if first.kind == Kind::Upper && self.tparams_in_scope.contains(&first.text) && !self.mixin_hidden.contains(&first.text) => Some(first.text.clone()),
            _ => None,
        };
        if let Some(p) = &tparam {
            if member.is_some() || called {
                self.tparam_call_err(p, member.as_ref(), &tr_tok);
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return unknown("associated call on a type parameter");
            }
        }
        // a bare variant where the expected type is that enum (9.7) whose name also reaches a declaration in scope is
        // ambiguous: the qualified form says which is meant, so a name never silently changes meaning (X-345). A type
        // parameter in scope is such a declaration: the body's `Blue` names it (D-922)
        let shadow = match (&tparam, &d) {
            (Some(p), _) => Some(("type parameter".to_string(), p.clone())),
            (None, Some(dd)) => Some((dd.kind.to_string(), dd.name.clone())),
            _ => None,
        };
        let bare_name = match &t {
            Type::Named(tn) => Some(tn.name.clone()),
            Type::TypeParam(p) => Some(p.clone()),
            _ => None,
        };
        if let (Some((skind, sname)), None, Some(n), Some(ex)) = (&shadow, &member, &bare_name, expected) {
            if rts[0].kind == Kind::Upper {
                let es = strip(ex).clone();
                if let Some(ed) = self.decl_of(&es) {
                    let same_enum = tparam.is_none() && d.as_ref().is_some_and(|dd| dd.kind == "enum" && dd.name == ed.name);
                    if ed.kind == "enum" && ed.variants.contains(n) && !same_enum {
                        let n = n.clone();
                        let correction = self.qualify_variant(&ed, &n);
                        self.typ(
                            "E-TYP-040",
                            format!("`{n}` is ambiguous: the {skind} `{sname}` is in scope and {}, the expected type, declares `{n}` as a variant; {correction}", ed.name),
                            &tr_tok,
                            &format!("{}.{n}", ed.name),
                            &format!("{skind} {sname}"),
                            &n,
                            "LANG-06-01",
                        );
                        if let Some(al) = al {
                            self.infer(Some(al), env, None);
                        }
                        return es;
                    }
                }
            }
        }
        if let (Some(p), None) = (&tparam, &member) {
            // a type parameter names a type, never a value: `=> T`, `discard T`, `"${T}"` (6.10; D-958)
            let p = p.clone();
            self.typ("E-TYP-040", format!("type parameter `{p}` is used as a value: a type parameter names a type, not a value (6.10)"), &tr_tok, "a value", &format!("type parameter {p}"), &p, "LANG-06-01");
            return unknown("type parameter as a value");
        }
        if d.is_none() && member.is_none() {
            if let Type::Named(tn) = &t {
                let es = expected.map(|e| strip(e).clone());
                let ed = es.as_ref().and_then(|e| self.decl_of(e));
                if let Some(ed) = ed {
                    if ed.kind == "enum" && ed.variants.contains(&tn.name) {
                        // the expected type names the enum by identity, imported or not; an import that binds it is used (D-905)
                        self.bare_variant_uses.insert((tr_tok.line, tr_tok.col), (ed.module.clone(), ed.name.clone()));
                        let m = self.variant_args(&ed, &tn.name, al, env, &tr_tok, es.as_ref());
                        let es = es.unwrap();
                        // an expected type that still names the enum's own type parameters (a payload of the generic
                        // enum, `tail: Chain[T]`) is instantiated by what this variant's payload fixes; a parameter
                        // nothing fixes leaves the value untyped, as the qualified form is (D-307)
                        let free = |t: &Type, s: &Self| Self::tparams_of(t).into_iter().any(|p| !s.tparams_in_scope.contains(&p));
                        if !free(&es, self) {
                            return es;
                        }
                        let inst = self.subst(&es, &m);
                        return if free(&inst, self) { unknown("generic enum") } else { inst };
                    }
                }
                // a variant name where a function type is expected denotes that enum's constructor (LR 9.7). The
                // result type picks the enum, as an expected enum picks the value form. One owner is unambiguous,
                // so the name denotes that enum's constructor and the expected function is checked against it.
                // Several owners otherwise stay ambiguous (D-253)
                if let Some(Type::Fn { ret, .. }) = &es {
                    if !called {
                        if let Some(ret_d) = self.decl_of(ret) {
                            if ret_d.kind == "enum" && ret_d.variants.contains(&tn.name) {
                                self.bare_variant_uses.insert((tr_tok.line, tr_tok.col), (ret_d.module.clone(), ret_d.name.clone()));
                                return self.variant_constructor(&ret_d, &tn.name, ret, &tr_tok);
                            }
                        }
                        let owners = self.variant_owners(&tn.name);
                        if owners.len() == 1 {
                            if let Some(only) = self.dc.table.get(&owners[0]).cloned() {
                                if only.kind == "enum" && only.variants.contains(&tn.name) {
                                    self.bare_variant_uses.insert((tr_tok.line, tr_tok.col), (only.module.clone(), only.name.clone()));
                                    let own = named_of_decl(&only, only.type_params.iter().map(|p| Type::TypeParam(p.clone())).collect());
                                    return self.variant_constructor(&only, &tn.name, &own, &tr_tok);
                                }
                            }
                        }
                    }
                }
                let owners = self.variant_owners(&tn.name);
                if !owners.is_empty() {
                    if let Some(ed) = es.as_ref().and_then(|e| self.decl_of(e)).filter(|d| d.kind == "enum") {
                        self.typ("E-TYP-040", format!("`{}` is not a variant of {}, the expected type", tn.name, ed.name),
                            &tr_tok, &ed.name, &tn.name, &tn.name, "LANG-06-01");
                        return unknown("variant outside expected enum");
                    }
                }
                if owners.len() > 1 {
                    // no expected type picks the enum and several in scope declare the name: the unprefixed form
                    // is ambiguous (LR 9.7 lets it out only where the expected type is that enum, or the name is
                    // unambiguous; D-253)
                    let listed = if owners.len() == 2 { owners.join(" and ") } else { format!("{} and {}", owners[..owners.len() - 1].join(", "), owners[owners.len() - 1]) };
                    let forms = owners.iter().map(|o| format!("`{o}.{}`", tn.name)).collect::<Vec<_>>().join(" or ");
                    let cands = owners.iter().map(|o| format!("{o}.{}", tn.name)).collect();
                    self.rec("E-NAM-001", format!("`{}` is ambiguous: {listed} declare it as a variant; write {forms}", tn.name), "LANG-04-08", &tr_tok, Self::nam(&tn.name, cands));
                } else if owners.len() == 1 && self.unresolved_args == 0 && !matches!(es, Some(Type::Unknown(_))) && !matches!(es.as_ref().map(|e| e.opt_inner().unwrap_or(e)), Some(Type::Fn { .. })) {
                    // the bare form is read only where the expected type is the enum (9.7): with no such type the value
                    // has no type, and no backend could build it (D-304, X-345). An unknown expected type is not a proof,
                    // and where a function (or an optional one: an aspect's `fallback`) is expected the name is the
                    // variant's constructor.
                    let o = owners[0].clone();
                    self.typ(
                        "E-TYP-040",
                        format!("`{}` is a variant of {o}, but nothing here expects a {o}: the bare form is read only where the expected type is that enum; write `{o}.{}`", tn.name, tn.name),
                        &tr_tok,
                        &format!("{o}.{}", tn.name),
                        "a bare variant with no expected enum",
                        &tn.name,
                        "LANG-06-01",
                    );
                }
            }
        }
        let d = match d {
            Some(d) => d,
            None => {
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return unknown("type primary");
            }
        };
        if let Some(mb) = &member {
            let json_decoder = mb.text == "fromJson" && called && self.applies_json(&d, "JsonDeserialised");
            if (mb.text == "fromText" || mb.text == "fromBytes" || json_decoder) && called {
                // a decoder that leaves its type's arguments unwritten is E-TYP-160's (below): its fields are not proved here
                let unwritten = matches!(&t, Type::Named(n) if n.args.len() < d.type_params.len());
                let decodable = if unwritten { self.dc.implements(&t, "Decodable") } else { self.dc.proves_interface(&t, "Decodable") };
                if !decodable && !self.dc.model_codec_allowed(mb,&t) {
                    let displays = diagnostic_types(&[&t, &named("Decodable")]);
                    self.typ("E-TYP-090", format!("`{}` needs {} to be {expected}", mb.text, displays[0], expected = displays[1]), mb, &displays[1], &displays[0], &mb.text, "LANG-06-10");
                } else if let Type::Named(n) = &t {
                    if n.args.len() < d.type_params.len() {
                        // decoding follows the written type, whose arguments every backend reads at run time: a decoder
                        // of a generic type writes them all, as `T.fromText` names no type parameter (6.10, X-180;
                        // D-1651, X-1314); each written argument is itself written whole (`List[List[Int]].fromText`;
                        // X-1319)
                        self.decoder_unwritten(&n.name, &d.type_params, mb, &tr_tok);
                    }
                }
                let inp = if mb.text == "fromText" || mb.text == "fromJson" { string_view() } else { named("BytesView") };
                let sig = Sig::simple(&mb.text, vec![("input".into(), inp, String::new())], t.clone(), vec!["try".into()]);
                self.call_decl = None;
                self.call_label = format!("codec {}", mb.text);
                self.eff.add("alloc", "proved", Some(mb));
                self.pending_call_expected = expected.cloned();
                return self.check_call(&sig, al, env, &mut BTreeMap::new(), &format!("{}.{}", t.show(), mb.text), mb);
            }
            if d.kind == "type" && mb.text == "validate" {
                let repr_t = match &d.alias {
                    Some(Type::Refined { base, .. }) => Type::Named(base.clone()),
                    Some(a) => a.clone(),
                    None => unknown(""),
                };
                let arg = Self::arg_nodes(al).first().and_then(|a| Self::arg_expr(*a));
                let transferred = self.path_of_expr(arg).is_some() && arg.and_then(|a| a.find("markerExpr")).map_or(false, |m| matches!(m.tokens()[0].text.as_str(), "move" | "copy"));
                let copying = self.is_bearing(&repr_t) && self.dc.is_copyable(&repr_t) && !transferred;
                let mode = if self.is_bearing(&repr_t) && !copying { "owned" } else { "" };
                if copying {
                    self.eff.add("alloc", "proved", Some(mb));
                }
                let linear_check = self.is_linear(&repr_t) && matches!(&d.alias, Some(Type::Refined { .. }));
                let result = named_of_decl(&d, vec![]);
                let result = if self.dc.view_newtype(&result) { Type::Loan { inner: Box::new(result), mode: "alias".into(), origin: "value".into() } } else { result };
                let mut sig = Sig::simple("validate", vec![("value".into(), repr_t, mode.into())], result, vec!["try".into()]);
                sig.failures = Some(crate::effects::conversion_failures("newtype_validate")); // 6.13 (X-1401)
                self.call_decl = Some(d.clone());
                self.call_label = format!("validate {}", d.name);
                if self.final_pass {
                    self.legacy_conversions.insert((mb.line, mb.col), crate::migrate::LegacyConversion { target: Some(t.clone()), kind: if copying { "validate-copy" } else { "validate" } });
                }
                self.pending_call_expected = expected.cloned();
                let capture = (linear_check || self.final_pass) && self.node_types.is_none();
                if capture {
                    self.node_types = Some(HashMap::new());
                }
                let result = self.check_call(&sig, al, env, &mut BTreeMap::new(), &format!("{}.validate", d.name), mb);
                if self.dc.view_newtype(&named_of_decl(&d, vec![])) {
                    if let Some(path) = self.path_of_expr(arg) {
                        let loan = self.own.add_loan(&path, "alias", None, self.depth, mb.line);
                        self.carried.push(loan);
                    }
                }
                let source = arg.and_then(|a| self.node_types.as_ref().and_then(|types| types.get(&a.id()))).cloned().unwrap_or_else(|| unknown("validation argument"));
                if self.final_pass {
                    self.legacy_conversion_sources.insert((mb.line, mb.col), source.clone());
                }
                if linear_check {
                    let proved = self.newtype_conversion(&source, &named_of_decl(&d, vec![])).map_or(false, |(_, _, _, proved)| proved);
                    if !proved {
                        self.obl_err("E-OBL-001", format!("an unproved conversion to {} would discard its linear representation on failure: prove the refinement before wrapping", d.name), mb, &format!("{}:{}", mb.line, mb.col), "linear representation", "LANG-10-01");
                    }
                }
                if capture {
                    self.node_types = None;
                }
                return result;
            }
        }
        let member = match member {
            None => {
            if called && d.name == "Void" && d.module == "fortis.prelude" {
                self.typ("E-TYP-040", "Void has no constructor: use a block lambda `fn(n) { }` or a function returning nothing (4.5)".into(), &tr_tok, "a block lambda or a function returning nothing", "Void()", "Void", "LANG-06-01");
                return void();
            }
            if d.kind == "class" && called {
                    if d.name == "Failure" && d.module == "fortis.prelude" {
                        self.failure_constructed(node, al, &tr_tok);
                    }
                    return self.construct_at(&d, &t, al, env, &tr_tok, expected, Some(node));
                }
                if d.kind == "type" && called {
                    return self.construct_newtype(&d, al, env, &tr_tok, expected);
                }
                if d.kind == "error" && called {
                    if !d.payload.is_empty() && crate::effects::lowering_allocates("failure_payload") { self.eff.add("alloc", "proved", Some(&tr_tok)); }
                    let mut seen_named = false;
                    for a in Self::arg_nodes(al) {
                        let ats = a.tokens();
                        let mut lbl = if ats.len() > 1 && ats[1].text == ":" { Some(ats[0].text.clone()) } else { None };
                        // the formatter's pun after a named argument (5.8, X-345)
                        if self.final_pass && seen_named && lbl.is_some() {
                            if let Some(v) = pun_value(a) {
                                self.migrations.push(crate::migrate::Edit { from: (ats[0].line, ats[0].col), to: (v.line, v.col), text: String::new(), rule: "R9" });
                            }
                        }
                        // `wanted` after a named argument is `wanted: wanted` (5.8, X-345)
                        if lbl.is_none() && seen_named {
                            lbl = pun_name(a).map(|t| t.text.clone());
                        }
                        seen_named |= lbl.is_some();
                        let e = Self::arg_expr(a);
                        let want = lbl.as_ref().and_then(|l| d.payload.get(l)).cloned();
                        let at = if e.is_some() { self.infer(e, env, want.as_ref()) } else { unknown("arg") };
                        if let Some(w) = &want {
                            if known(&at) && known(w) {
                                self.expect(&at, w, ats[0], &format!("payload field `{}` of {}", lbl.clone().unwrap(), d.name));
                                self.loan_into_owned(&at, Some(w), ats[0], &format!("payload field `{}` of {}", lbl.clone().unwrap(), d.name));
                            }
                        }
                        let ft_ = want.unwrap_or(at);
                        if known(strip(&ft_)) {
                            if let Type::Named(bn) = base_type(&ft_) {
                                if bn.package.is_empty() && ["String", "Bytes", "List", "Map", "Set"].contains(&bn.name.as_str()) {
                                    self.eff.add("alloc", "proved", Some(ats[0]));
                                }
                            }
                        }
                    }
                    return with_failures(named("Failure"), FailureSet::singleton(named_of_decl(&d, vec![]).named_ref().unwrap().interface_key())); // 10.3, X-805.
                }
                if !called && d.name == "Void" && d.module == "fortis.prelude" {
                    return void();
                }
                if !called {
                    // a type is not a value: there is no first-class type, so `let h = Host` names nothing a program can
                    // use (4.5's qualified forms are `Type.associated` and `Enum.Variant`; D-141). `Void` alone is also its
                    // one value (6.2)
                    self.typ(
                        "E-TYP-040",
                        format!("type `{}` is used as a value: name a value, a constructor call, `{}.associated(…)` or a variant", d.name, d.name),
                        &tr_tok,
                        "a value",
                        &format!("type {}", d.name),
                        &d.name,
                        "LANG-06-01",
                    );
                }
                return unknown("type value");
            }
            Some(m) => m,
        };
        let m = member.text.clone();
        if let Type::Refined { base, .. } = &t {
            if m == "validate" {
                let mode = if !self.is_int(&base.as_type()) { "owned" } else { "" };
                let mut sig = Sig::simple("validate", vec![("value".into(), base.as_type(), mode.into())], t.clone(), vec!["try".into()]);
                sig.failures = Some(crate::effects::conversion_failures("refine")); // 6.13 (X-1401)
                if called {
                    self.call_decl = None;
                    self.call_label = format!("validate {}", t.show());
                    if crate::effects::lowering_allocates("failure_payload") { self.eff.add("alloc", "proved", Some(&member)); }
                    if self.final_pass {
                        self.legacy_conversions.insert((member.line, member.col), crate::migrate::LegacyConversion { target: Some(t.clone()), kind: "validate" });
                    }
                    self.pending_call_expected = expected.cloned();
                    let capture = self.final_pass && self.node_types.is_none();
                    if capture { self.node_types = Some(HashMap::new()); }
                    let result = self.check_call(&sig, al, env, &mut BTreeMap::new(), &format!("{}.validate", t.show()), &member);
                    if self.final_pass {
                        let arg = Self::arg_nodes(al).first().and_then(|a| Self::arg_expr(*a));
                        let source = arg.and_then(|a| self.node_types.as_ref().and_then(|types| types.get(&a.id()))).cloned().unwrap_or_else(|| unknown("validation argument"));
                        self.legacy_conversion_sources.insert((member.line, member.col), source);
                    }
                    if capture { self.node_types = None; }
                    return result;
                }
                return Type::Fn { deferred: Default::default(), failures: None, capture_origins: Vec::new(), params: vec![base.as_type()], ret: Box::new(named_args("Outcome", vec![t.clone()])), kind: "fn".into(), modifiers: vec!["try".into()], origin: String::new(), dynamic: false, identity: String::new(), param_modes: vec![] };
            }
        }
        if d.kind == "enum" && d.variants.contains(&m) && self.final_pass && node.name() != "constTerm" && rts.len() == 1 && tr.kids().len() == 1 {
            // `Severity.Error` where the expected type is Severity and no declaration is named `Error`: the formatter
            // may drop the prefix (9.7, X-345)
            let same = expected.map(|e| strip(e).clone()).and_then(|e| self.decl_of(&e)).map_or(false, |ed| ed.kind == "enum" && ed.name == d.name && ed.module == d.module);
            // a type parameter in scope named like the variant would read the bare name as itself (D-922)
            if same && self.dc.table.get(&m).is_none() && !(self.tparams_in_scope.contains(&m) && !self.mixin_hidden.contains(&m)) {
                let first = tr.tokens()[0];
                self.migrations.push(crate::migrate::Edit { from: (first.line, first.col), to: (member.line, member.col), text: String::new(), rule: "R15" });
            }
        }
        if d.kind == "enum" && d.variants.contains(&m) {
            // `Enum.Variant` where a function type is expected denotes the constructor (LR 9.7), as the bare name
            // does. Called, or where the expected type is not a function, it stays the enum value (D-54.5).
            if !called {
                if let Some(es) = expected.map(|e| strip(e).clone()) {
                    if let Type::Fn { ret: want, .. } = &es {
                        let ret = self.variant_ctor_result(&d, &t, &es);
                        // `Level[Int].High` is not `fn(Int) Level[String]`. Assignability leaves two concrete
                        // instantiations unknown, so the let would otherwise be accepted.
                        self.note_ctor_mismatch(&ret, want, &member);
                        return self.variant_constructor(&d, &m, &ret, &member);
                    }
                }
                if d.variants.get(&m).map_or(false, |payload| !payload.is_empty()) {
                    self.typ("E-TYP-040", format!("`{}.{m}` needs an expected function type as a constructor value: annotate the binding, call it directly, or wrap the call in a lambda", d.name), &member,
                        "a function type", "a payload variant without arguments", &m, "LANG-06-01");
                }
            }
            let mut mm = self.variant_args(&d, &m, al, env, &member, Some(&t));
            let mut result = if matches!(&t, Type::Named(n) if !n.args.is_empty()) { t.clone() } else {
                named_of_decl(&d, d.type_params.iter().map(|p| self.widened(&mm.get(p).cloned().unwrap_or_else(|| Type::TypeParam(p.clone())))).collect())
            };
            if let Some(expected) = expected.filter(|ex| self.decl_of(strip(ex)).is_some_and(|ed| ed.type_identity() == d.type_identity() && ed.name == d.name)) {
                self.unify(&result, strip(expected), &mut mm);
                result = self.subst(&result, &mm);
            }
            // a constructor expression is judged where it is made, a temporary too (6.12; D-2010)
            self.dc.check_linear_instantiation(&result, &self.linear_in_scope, &member);
            return result;
        }
        if m == "from" && called {
            let legacy: Vec<_> = self.dc.instantiated_conversions(&d, &t).into_iter().filter(|c| c.legacy).collect();
            if !legacy.is_empty() && self.final_pass {
                self.legacy_conversions.insert((member.line, member.col), crate::migrate::LegacyConversion { target: Some(t.clone()), kind: "from" });
            }
            if !d.methods.contains(&m) && legacy.len() == 1 {
                let sig = &legacy[0].sig;
                self.call_decl = Some(d.clone());
                self.call_label = self.method_label(&d, &sig.name);
                self.pending_call_expected = expected.cloned();
                return self.check_call(sig, al, env, &mut BTreeMap::new(), &format!("{}.from", d.name), &member);
            }
            if !d.methods.contains(&m) && legacy.len() > 1 {
                let mut sig = Sig::simple("legacy:from", vec![("source".into(), Type::TypeParam("__FromSource".into()), String::new())], t.clone(), vec!["pure".into(), "noalloc".into()]);
                sig.type_params = vec!["__FromSource".into()];
                self.call_decl = None;
                self.call_label = "conversion argument".into();
                let mut inferred = BTreeMap::new();
                self.check_call(&sig, al, env, &mut inferred, &format!("{}.from", d.name), &member);
                let source = strip(&inferred.get("__FromSource").cloned().unwrap_or_else(|| unknown("conversion source"))).clone();
                let source = if let Type::Loan { inner, .. } = &source { strip(inner).clone() } else { source };
                if !legacy.iter().any(|c| c.other == source) {
                    let displays = diagnostic_types(&[&source, &t]);
                    self.typ("E-TYP-180", format!("no legacy From conversion from {} to {}", displays[0], displays[1]), &member, "a declared From pair", "none", "from", "LANG-06-14");
                    return unknown("no legacy conversion");
                }
                return self.convert_once(&source, &t, &member, Some(env), None);
            }
        }
        if let Some(sig) = d.methods.get(&m).cloned() {
            self.check_member(&d, &m, &member, "associated function");
            if sig.receiver.is_some() {
                self.typ("E-TYP-040", format!("`{m}` is a method of {}: call it on a value", d.name), &member, "a value receiver", &format!("{}.{m}", d.name), &m, "LANG-06-01");
            }
            let mut mm: BTreeMap<String, Type> = BTreeMap::new();
            mm.insert("Self".into(), named_of_decl(&d, vec![]));
            // Decimal calls always need the checked operator, even for literal operands. Resolve identity before
            // recording a formatter rewrite; labelled or marked arguments retain their call evaluation order.
            if self.final_pass && d.module == "fortis.prelude" && d.name == "Decimal" && ["add", "sub", "mul", "div", "rem"].contains(&m.as_str()) && called {
                let args = Self::arg_nodes(al);
                if args.len() == 2 && args.iter().all(|x| x.direct_tokens().is_empty() && x.find("markerExpr").is_none()) {
                    self.int_calls.insert(node.id(), true);
                }
            }
            let mut family_refused: Option<(usize, Vec<N<'a>>)> = None;
            if d.module == "fortis.prelude" && is_int_type(&d.name) && ["abs", "pow"].contains(&m.as_str()) && al.is_some() && called {
                // `Int.abs(u)` and `Int.pow(u, 2)` on a value of a type the operation's type does not contain are refused
                // as `Int.add`'s are, with the same correction (D-2516; Antigravity's review of 10 December)
                let full = int_types(&d.name).unwrap();
                let mut refused = Vec::new();
                for x in Self::arg_nodes(al).into_iter().take(1) {
                    let t_ = self.infer(Self::arg_expr(x), env, None);
                    if core_name(strip(&t_)).is_some_and(is_int_type) && !self.fits(&t_, full) {
                        refused.push(x);
                    }
                }
                if !refused.is_empty() {
                    family_refused = Some((self.dc.records.len(), refused));
                }
            }
            if iv::CHECKED_RESULT_INTERVAL && d.module == "fortis.prelude" && is_int_type(&d.name) && ["add", "sub", "mul", "div", "rem", "shiftLeft", "shiftRight"].contains(&m.as_str()) && al.is_some() && called {
                let args = Self::arg_nodes(al);
                // the interval of a call is the operation's on its operands in parameter order: a call that names an
                    // argument binds it by name, so only the ordinary call check, which binds them, may judge it (Grok's
                    // review of 10 December: `Int.div(b: 2, a: 8)` was proved as 2 / 8)
                    let named = args.iter().any(|a| {
                        let x = a.direct_tokens();
                        x.len() > 1 && x[0].kind == Kind::Lower && x[1].text == ":"
                    });
                    if args.len() == 2 {
                    let a_t = self.infer(Self::arg_expr(args[0]), env, None);
                    let b_t = self.infer(Self::arg_expr(args[1]), env, None);
                    let (mut ai, mut bi) = (self.interval_of(&a_t), self.interval_of(&b_t));
                    let full = int_types(&d.name).unwrap();
                    // an operation of `Int` or a sized type takes the values that fit its range, which widen as at any
                    // call (6.13): another type's go to the ordinary call check, which refuses them (X-1377), `Int`'s
                    // since 1.1 as well (D-2516)
                    if named {
                        (ai, bi) = (None, None);
                    }
                    if !(self.fits(&a_t, full) && self.fits(&b_t, full)) {
                        (ai, bi) = (None, None);
                        let refused = args.iter().zip([&a_t, &b_t]).filter(|(_, t)| core_name(strip(t)).is_some_and(is_int_type) && !self.fits(t, full)).map(|(a, _)| *a).collect();
                        family_refused = Some((self.dc.records.len(), refused));
                    }
                    let op = match m.as_str() {
                        "add" => "+",
                        "sub" => "-",
                        "mul" => "*",
                        "div" => "/",
                        "shiftLeft" => "<<",
                        "shiftRight" => ">>",
                        _ => "%",
                    };
                    if let (Some(ai), Some(bi)) = (ai, bi) {
                        // whether `a op b` would be unproved, so `Int.add(a, b) or fail` may be written `a + b or fail`
                        // (6.4, X-345); only positional, unmarked arguments
                        let plain = args.iter().all(|x| x.direct_tokens().is_empty() && x.find("markerExpr").is_none());
                        if self.final_pass && plain && (d.name == "Int" || d.name == "Int64") {
                            self.int_calls.insert(node.id(), !Self::proved(op, full, ai, bi, iv::arith(op, ai, bi, 64)));
                        }
                        if let Some(r) = iv::arith(op, ai, bi, 64) {
                            if let Some(c) = iv::meet(r, full) {
                                let summary = self.callee_summary(Some(&d), &sig, &self.method_label(&d, &m));
                                self.eff.imports(&summary, Some(&member), &["fail", "suspend"]);
                                // the operation's written bound (8.1; X-1401)
                                return with_failures(named_args("Outcome", vec![refined(nt(&d.name), Some(c.0), Some(c.1), "range")]), sig.failures.clone().unwrap_or_else(FailureSet::open));
                            }
                        }
                    }
                }
            }
            if !d.type_params.is_empty() {
                if let Type::Named(tn) = &t {
                    for (p, a) in d.type_params.iter().zip(tn.args.iter()) {
                        mm.insert(p.clone(), a.clone());
                    }
                }
            }
            if Self::is_host(&d) && m == "capabilities" {
                self.capabilities_use(&member, called);
            }
            if d.name == "Config" && d.kind == "class" && d.module == "fortis.config" && m == "load" {
                let target = self.config_load_target(&member, called);
                mm.insert("T".into(), target);
            }
            if called && super::http::is_routes_of(&d, &m) {
                let group = self.http_route_group(&d, al, env);     // the kit's route group (Platform 4.1; v0.3 X-901)
                self.route_group_value(&group, &member, "`Routes.of(…)`");
                return group;
            }
            if !called {
                mm.insert("Self".into(), t.clone());
                return self.function_value(&sig, &mm, &d, &member);
            }
            if self.final_pass && m == "from" && d.name == "String" && crate::decls::library_decl(&d) {
                self.legacy_conversions.insert((member.line, member.col), crate::migrate::LegacyConversion { target: Some(t.clone()), kind: "string" });
            }
            self.call_decl = Some(d.clone());
            self.call_label = self.method_label(&d, &m);
            self.pending_owner_where = d.where_.clone();
            // the expected result of a generic associated call fills its type parameters before the arguments are
            // typed (LR 6.10). `List.of(Red)`, where the call is expected `List[Light]`, then sees `Red` as `Light`,
            // so 9.7's unprefixed form is the variant that type picks (D-253). A binding that still names an unsolved
            // type parameter (the caller's, not this body's) is dropped: the arguments infer it. `List.of` passed to
            // `Outcome.collect` is expected `List[Outcome[T]]` while T is collect's parameter. Several owners and no
            // expected result stay ambiguous.
            //
            // A binding to a function type is dropped as well, dynamic or not, with optional and loan wrappers peeled
            // (8.4). `List[fn(Int) Int]` would otherwise fix the element before either argument, so
            // `List.of(lamA, lamB)` would accept the second lambda; left unbound, the first lambda pins the parameter
            // and the second conflicts. `dynamic fn` is not installed here either. `seed_dynamic_fn` binds that one,
            // and it peels present-injection optionals this unification does not (`(List[dynamic fn]?)?`,
            // `List[(dynamic fn)?]`). An enum, or any other non-function expected type, still binds.
            if let Some(want) = expected {
                let pat = self.subst(&sig.ret, &mm);
                // A bare result parameter is fixed by the arguments (see seed_expected_result).
                if !matches!(strip(&pat), Type::TypeParam(_)) {
                    let before: BTreeSet<String> = mm.keys().cloned().collect();
                    // present injection (6.8): an optional expected type fixes a result that is not optional (D-2011)
                    let mut target = strip(want);
                    if !strip(&pat).is_optional() {
                        while let Type::Optional(inner) = target { target = strip(inner); }
                    }
                    self.unify(&pat, target, &mut mm);
                    mm.retain(|k, v| {
                        if before.contains(k) {
                            return true;
                        }
                        if !Self::tparams_of(v).iter().all(|p| self.tparams_in_scope.contains(p)) {
                            return false;
                        }
                        let mut bound = v;
                        loop {
                            match bound {
                                Type::Optional(inner) | Type::Loan { inner, .. } => bound = inner,
                                Type::Fn { .. } => return false,
                                _ => return true,
                            }
                        }
                    });
                }
            }
            self.pending_call_expected = expected.cloned();
            let result = self.check_call(&sig, al, env, &mut mm, &format!("{}.{m}", d.name), &member);
            if let Some((before, refused)) = family_refused {
                self.family_argument_correction(&d.name, before, &refused);
            }
            return result;
        }
        if m == "default" && d.derives.iter().any(|(n, _)| n == "Default") {
            // `derive Default` generates the associated `default()` from each field's initialiser (6.10, 9.2; D-170)
            let self_t = if matches!(t, Type::Named(_)) { t.clone() } else { named_of_decl(&d, vec![]) };
            if !called {
                let sig = Sig::simple("default", vec![], self_t, vec!["pure".into()]);
                return self.function_value(&sig, &self.recv_subst(&t, &d), &d, &member);
            }
            if d.fields.iter().any(|(_, (ft, _, _))| !self.dc.is_trivial(ft)) {
                // a field that owns heap storage is created (C.3)
                self.eff.add("alloc", "proved", Some(&member));
            }
            self.call_decl = None;
            self.call_label = format!("derived {}.default", d.name);
            self.dc.check_linear_instantiation(&self_t, &self.linear_in_scope, &member); // a constructor expression (6.12; D-2010)
            let sig = Sig::simple("default", vec![], self_t, vec!["pure".into()]);
            self.pending_call_expected = expected.cloned();
            return self.check_call(&sig, al, env, &mut BTreeMap::new(), &format!("{}.default", d.name), &member);
        }
        if d.constants.contains(&m) {
            // an associated constant is typed and visibility-checked as a module constant is (4.4, 9.3; X-1317, X-1318)
            self.check_member(&d, &m, &member, "associated constant");
            return if d.kind == "class" || d.kind == "enum" { self.assoc_const_type(&d, &m) } else { d.constants.get(&m).cloned().unwrap() };
        }
        if d.kind == "enum" {
            self.rec("E-NAM-001", format!("{} has no variant `{m}`", d.name), "LANG-04-08", &member, Self::nam(&m, d.variants.sorted_keys()));
        } else {
            let mut c: Vec<String> = d.methods.iter().filter(|(_, s)| s.receiver.is_none()).map(|(k, _)| k.clone()).collect();
            c.sort();
            c.extend(d.constants.sorted_keys());
            self.rec("E-NAM-001", format!("{} has no associated member `{m}`", d.name), "LANG-04-08", &member, Self::nam(&m, c));
        }
        if let Some(al) = al {
            self.infer(Some(al), env, None);
        }
        unknown("associated")
    }

    /// A variant's payload arguments checked against its fields; returns the enum's type arguments they fix.
    pub fn variant_args(&mut self, d: &DeclRef<'a>, vname: &str, al: Option<N<'a>>, env: &Env, tok: &Token, expected: Option<&Type>) -> BTreeMap<String, Type> {
        let payload = d.variants.get(vname).cloned().unwrap_or_default();
        let args = Self::arg_nodes(al);
        if payload.is_empty() && !args.is_empty() {
            self.typ("E-TYP-130", format!("variant {}.{vname} has no payload", d.name), tok, "no arguments", &args.len().to_string(), vname, "LANG-05-09");
        }
        // a payload is passed as a read parameter is, but the variant owns it: a loan there needs `copy` (D-341)
        let sig = Sig::simple(vname, payload.iter().map(|(f, t)| (f.clone(), t.clone(), "payload".to_string())).collect(), named_of_decl(&d, vec![]), vec![]);
        let mut m = expected.map(|t| self.recv_subst(t, d)).unwrap_or_default();
        m.retain(|_, t| Self::tparams_of(t).iter().all(|p| self.tparams_in_scope.contains(p)));
        if !payload.is_empty() && al.is_some() {
            self.call_decl = Some(d.clone());
            self.call_label = format!("variant {}.{vname}", d.name);
            self.check_call(&sig, al, env, &mut m, &format!("{}.{vname}", d.name), tok);
        }
        m
    }

    /// `Name(x)` builds a newtype's value (6.9, X-511): checked as a call of `func Name(value: Representation) Name`, so
    /// `x` is a literal the checker proves in range, a value of the representation type, or a value whose interval the
    /// rules of 6.3 prove in range (E-REF-001 otherwise, E-TYP-040 for another type); the representation is taken
    /// `owned` where it is ownership-bearing (D-131, D-63, D-50.1).
    pub fn construct_newtype(&mut self, d: &DeclRef<'a>, al: Option<N<'a>>, env: &Env, tok: &Token, expected: Option<&Type>) -> Type {
        let repr_t = match &d.alias {
            Some(a) if known(strip(a)) => a.clone(),
            _ => {
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return named_of_decl(d, vec![]);
            }
        };
        let base = if let Type::Refined { base, .. } = &repr_t { base.as_type() } else { repr_t.clone() };
        let arg = Self::arg_nodes(al).first().and_then(|a| Self::arg_expr(*a));
        let literal: Vec<_> = arg.map(|a| a.tokens().into_iter().filter(|t| t.text != "(" && t.text != ")").collect()).unwrap_or_default();
        if base == string() && literal.len() == 1 && matches!(literal[0].kind, Kind::Str | Kind::Raw) {
            self.eff.add("alloc", "proved", Some(tok)); // D-521: an owned String, even from a literal
        }
        let mode = if self.is_bearing(&repr_t) { "owned" } else { "" };
        let result = named_of_decl(d, vec![]);
        let result = if self.dc.view_newtype(&result) { Type::Loan { inner: Box::new(result), mode: "alias".into(), origin: "value".into() } } else { result };
        let sig = Sig::simple(&d.name, vec![("value".into(), repr_t, mode.into())], result, vec!["pure".into()]);
        self.call_decl = Some(d.clone()); // every call names its callee (D-37, D-133)
        self.call_label = format!("newtype {}", d.name);
        self.pending_call_expected = expected.cloned();
        let result = self.check_call(&sig, al, env, &mut BTreeMap::new(), &d.name, tok);
        if self.dc.view_newtype(&named_of_decl(d, vec![])) {
            if let Some(path) = self.path_of_expr(arg) {
                let loan = self.own.add_loan(&path, "alias", None, self.depth, tok.line);
                self.carried.push(loan);
            }
        }
        result
    }

    /// `Failure(…)` is E-TYP-040, as `Void()` is (10.3; D-2015): a failure is made only by an `error` declaration's
    /// constructor, which gives it its kind, its identity and its payload; no backend builds a bare one. Where the call
    /// is `Failure(code: "a.b")` on one line, the correction declares `error AB { code: "a.b" }` at the end of the module
    /// and writes `AB()`, when that name is free (the Python checker's `failure_constructed`).
    fn failure_constructed(&mut self, node: N<'a>, al: Option<N<'a>>, tok: &Token) {
        // two calls on one line are two records, each with its own correction (D-2053)
        let record = self.dc.rec_standing("E-TYP-040", "`Failure` has no constructor: a failure is made by an `error` declaration's constructor; declare `error Name { code: \"…\" }` and write `Name()` (10.3)".into(),
            "LANG-06-01", Some(tok), DeclChecker::typ_fields("an error declaration's constructor", "a bare Failure", "Failure"), "violated", None, true);
        let ts: Vec<&Token> = node.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let args: Vec<&Token> = al.map(|a| a.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect()).unwrap_or_default();
        let Some(last) = self.module_last_tok.clone() else { return };
        let (Some(first), Some(close)) = (ts.first(), ts.last()) else { return };
        if args.len() != 3 || args[0].text != "code" || args[1].text != ":" || args[2].kind != Kind::Str || first.line != close.line {
            return;
        }
        let quoted = &args[2].text;
        let code = &quoted[1..quoted.len().saturating_sub(1).max(1)];
        let segment = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        let parts: Vec<&str> = code.split('.').collect();
        if parts.len() < 2 || !parts.iter().all(|p| segment(p)) {
            return;
        }
        let error: String = code.split(['.', '_']).filter(|w| !w.is_empty()).map(|w| {
            let mut cs = w.chars();
            cs.next().map(|c| c.to_ascii_uppercase().to_string() + cs.as_str()).unwrap_or_default()
        }).collect();
        if self.upper_uses.contains(&error) || self.dc.table.get(&error).is_some() {
            return;
        }
        let f = self.dc.file.clone();
        let end = crate::decls::tok_end(&last);
        let c = crate::decls::correction("declare an error", vec![
            crate::decls::edit(&f, first.line, first.col, crate::decls::tok_end(close), &format!("{error}()")),
            crate::decls::edit(&f, last.line, end, end, &format!("\n\nerror {error} {{\n  code: \"{code}\"\n}}")),
        ]);
        if let Some(r) = self.dc.records.get_mut(record) {
            r.correction = Some(c);
        }
    }

    /// One `error` declaration per name per module (10.3; D-2053): where several `Failure(code: …)` records' corrections
    /// declare the same name, the first in the module declares it and the others only write `Name()`, so the corrections
    /// applied together declare it once; one whose code differs from that declaration's keeps no correction, as its
    /// `Name()` would make a failure of the other code (the Python checker's `one_error_declaration`).
    pub fn one_error_declaration(&mut self) {
        one_error_declaration_in(&mut self.dc.records);
    }

    /// The literal that writes the zero of a core literal type where `expected` takes it (3.4-3.6; D-2961): `0` for an
    /// integer type, `0.0` for a `Float` (a `Float32` has no literal of its own), `0d`, `false`, `""` for a `StringView`.
    /// A literal alone has `Int`, `Float`, `Decimal`, `Bool` or `StringView`, so another type's zero is offered only where
    /// that type is expected, and a refinement's only when it holds 0 (`Int()` where `Int<1..10>` is expected has none;
    /// Grok's review of 10 December). The Python checker's `zero_literal`.
    fn zero_literal(d: &Decl<'a>, expected: Option<&Type>) -> Option<&'static str> {
        if !crate::decls::library_decl(d) || d.module != "fortis.prelude" {
            return None; // the library's by identity, never by its spelling (D-3020)
        }
        let literal = if is_int_type(&d.name) {
            "0"
        } else {
            match d.name.as_str() {
                "Float" => "0.0",
                "Decimal" => "0d",
                "Bool" => "false",
                "StringView" => "\"\"",
                _ => return None,
            }
        };
        let e = expected.map(strip);
        let e = match e {
            Some(Type::Optional(inner)) => Some(strip(inner)),
            other => other,
        };
        match e {
            None | Some(Type::Unknown(_)) | Some(Type::TypeParam(_)) => ["Int", "Float", "Decimal", "Bool", "StringView"].contains(&d.name.as_str()).then_some(literal),
            Some(Type::Named(n)) => (n.name == d.name && n.package.is_empty()).then_some(literal),
            Some(Type::Refined { base, lo, hi, .. }) if base.name == d.name && literal == "0" => (lo.map_or(true, |l| l <= 0) && hi.map_or(true, |h| 0 <= h)).then_some(literal),
            _ => None,
        }
    }

    /// (the associated function that makes a value of class `d` where its constructor is not callable, its signature,
    /// whether it takes `nargs` arguments) (9.2, 4.4; D-1182, D-2330, D-2961), or none: the first exported associated
    /// function that returns `d`'s type and takes that many arguments (`Client.create`, `List.default` for none,
    /// `List.of` for some), else the first that returns it, else its one exported associated function (`Sqlite.open`,
    /// which gives the `Database` it opens). Only one that takes the arguments given is written by a correction; the
    /// record names any. A factory-only class of any module, the standard library's or a program's, is helped alike. The
    /// Python checker's `factory_of`.
    fn factory_of(d: &Decl<'a>, nargs: usize) -> Option<(String, Sig<'a>, bool)> {
        let exported: Vec<(&String, &Sig<'a>)> = d.methods.iter().filter(|(_, s)| s.receiver.is_none() && s.exported).collect();
        let takes = |sg: &Sig<'a>| {
            let fixed: Vec<&(String, Type, String)> = sg.params.iter().filter(|p| !p.2.starts_with("...")).collect();
            let required = fixed.iter().filter(|p| !Self::has_default(sg, &p.0)).count();
            required <= nargs && (fixed.len() < sg.params.len() || nargs <= fixed.len())
        };
        let returns: Vec<&(&String, &Sig<'a>)> = exported.iter().filter(|(_, s)| matches!(strip(&s.ret), Type::Named(n) if n.name == d.name)).collect();
        if let Some((n, s)) = returns.iter().find(|(_, s)| takes(s)) {
            return Some(((*n).clone(), (*s).clone(), true));
        }
        if let Some((n, s)) = returns.first() {
            return Some(((*n).clone(), (*s).clone(), false));
        }
        if exported.len() == 1 {
            let (n, s) = exported[0];
            return Some((n.clone(), s.clone(), takes(s)));
        }
        None
    }

    /// (the factory the record names, with its signature and whether a correction may write it, the literal) for a
    /// construction of class `d` from `al` that is not callable: a core literal type's zero literal for a construction
    /// with no arguments where the expected type takes it, and no factory (`Int()` is `0`, never `Int.abs(…)`);
    /// otherwise its factory (`factory_of`). The Python checker's `made_with`.
    fn made_with(d: &Decl<'a>, al: Option<N<'a>>, expected: Option<&Type>) -> (Option<(String, Sig<'a>, bool)>, Option<&'static str>) {
        let nargs = Self::arg_nodes(al).len();
        if d.module == "fortis.prelude" && (is_int_type(&d.name) || ["Float", "Float32", "Decimal", "Bool", "StringView"].contains(&d.name.as_str())) {
            return (None, if nargs == 0 { Self::zero_literal(d, expected) } else { None });
        }
        (Self::factory_of(d, nargs), None)
    }

    /// The module's token after `tok`, line breaks aside, or none (a correction's look past the expression it
    /// rewrites). The Python checker's `token_after`.
    fn token_after(&self, tok: &Token) -> Option<&Token> {
        let i = *self.path_index.get(&(tok.line, tok.col, tok.text.clone()))?;
        self.path_toks[i + 1..].iter().find(|t| t.kind != Kind::Nl && t.kind != Kind::Eof)
    }

    /// The correction of an `E-NAM-004` at a constructor that is not callable because of a field that is not visible:
    /// the class's factory (`made_with`) after its name and written type arguments, `Client.create(…)`,
    /// `List[Int].default()`, with the arguments as written and ` or fail` after a `try` factory's call where that may
    /// stand and the source has none (`Path.parse("a/b") or fail`), or a core literal type's zero literal in place of the
    /// whole construction (`Int()` is `0`). None is offered where the factory does not take the arguments given, a field
    /// is given by name, the construction takes a spread or it is continued (`Sqlite().open(…)`), or a `try` factory's
    /// outcome could not be handled there. The Python checker's `factory_correction`.
    fn factory_correction(&mut self, d: &Decl<'a>, node: Option<N<'a>>, al: Option<N<'a>>, tok: &Token, before: usize, expected: Option<&Type>) {
        let (factory, literal) = Self::made_with(d, al, expected);
        let Some(node) = node else { return };
        if literal.is_none() && !factory.as_ref().is_some_and(|f| f.2) {
            return;
        }
        if self.dc.records.len() <= before {
            return;
        }
        let ts: Vec<&Token> = node.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let Some(at) = ts.iter().position(|t| t.line == tok.line && t.col == tok.col) else { return };
        // the class's type arguments, if written, stay with its name: the factory's call takes them
        // (`List[Int]()` is `List[Int].default()`)
        let mut last = at;
        if ts.get(last + 1).is_some_and(|t| t.text == "[") {
            let mut depth = 0i32;
            for (i, t) in ts.iter().enumerate().skip(last + 1) {
                depth += match t.text.as_str() {
                    "[" => 1,
                    "]" => -1,
                    _ => 0,
                };
                if depth == 0 {
                    last = i;
                    break;
                }
            }
        }
        if !ts.get(last + 1).is_some_and(|t| t.text == "(") || ts.iter().any(|t| t.text == "...") {
            return;
        }
        if Self::arg_nodes(al).iter().any(|a| {
            let x = a.direct_tokens();
            x.len() > 1 && x[0].kind == Kind::Lower && x[1].text == ":"
        }) {
            return;
        }
        if let (Some(a), Some(b), Some((start, end))) = (ts.first(), ts.last(), self.chain_span) {
            if start == (a.line, a.col) && end != (b.line, b.col) {
                return;
            }
        }
        let close = *ts.last().unwrap();
        if let Some(lit) = literal {
            if close.line != tok.line {
                return;
            }
            let edit = crate::decls::edit(&self.dc.file, tok.line, tok.col, crate::decls::tok_end(close), lit);
            self.dc.records[before].correction = Some(crate::decls::correction("write it as a literal", vec![edit]));
            return;
        }
        let Some((name, sig, _)) = factory else { return };
        let end = ts[last];
        if end.line != tok.line {
            return;
        }
        let mut edits = vec![crate::decls::edit(&self.dc.file, tok.line, tok.col, crate::decls::tok_end(end), &format!("{}.{name}", spelled(&ts[at..=last])))];
        if sig.modifiers.iter().any(|m| m == "try") {
            let followed = self.token_after(close).is_some_and(|t| t.text == "or");
            if !followed {
                if !self.or_fail_offered() || close.text != ")" {
                    return;
                }
                let stop = crate::decls::tok_end(close);
                edits.push(crate::decls::edit(&self.dc.file, close.line, stop, stop, " or fail"));
            }
        }
        self.dc.records[before].correction = Some(crate::decls::correction("make it with its factory", edits));
    }

    pub fn construct(&mut self, d: &DeclRef<'a>, t: &Type, al: Option<N<'a>>, env: &Env, tok: &Token, expected: Option<&Type>) -> Type {
        self.construct_at(d, t, al, env, tok, expected, None)
    }

    /// `construct`, with the construction's node, which a refusal's correction reads (`factory_correction`).
    pub fn construct_at(&mut self, d: &DeclRef<'a>, t: &Type, al: Option<N<'a>>, env: &Env, tok: &Token, expected: Option<&Type>, node: Option<N<'a>>) -> Type {
        if self.dc.implements_core_authority(d) {
            let sources = self.dc.authority_sources(d);
            if self.dc.std_module_name(&d.module) || d.module != self.module || sources.is_empty() {
                let label = if self.current_label.is_empty() { d.name.clone() } else { self.current_label.clone() };
                self.eff_err("E-EFF-010", format!("authority {} has no source constructor here: use the runtime capability or its adapter's minting function (11.6)", d.name), tok,
                    "authority minting provenance", "io", &label, "LANG-11-07");
            } else {
                self.eff.add("io", "proved", Some(tok));
                self.eff.needs_auth = true;
                self.eff.auth_paths.extend(sources);
            }
        }
        // a generic class's constructor takes its type arguments from the written type, else from the expected type,
        // and each argument is checked against them (6.10, 9.2, X-513; D-66)
        let from_expected = match (t, expected) {
            (Type::Named(n), Some(ex)) if n.args.is_empty() && !d.type_params.is_empty() => {
                let es = strip(ex);
                let es = es.opt_inner().unwrap_or(es);
                match es {
                    // an expected type still holding a type parameter that is not in scope is an outer constructor's
                    // own, not yet inferred: it fixes nothing, and the arguments decide (D-991)
                    Type::Named(en) if !en.args.is_empty() && self.decl_of(es).map_or(false, |ed| ed.name == d.name && ed.type_identity() == d.type_identity())
                        && Self::tparams_of(es).iter().all(|p| self.tparams_in_scope.contains(p)) => Some(es.clone()),
                    _ => None,
                }
            }
            _ => None,
        };
        let t = from_expected.as_ref().unwrap_or(t);
        // a constructor that is not callable here is one finding, E-NAM-004: its arguments' shape and the fields it lacks
        // are not reported beside it (4.4, 9.2; D-2961)
        let mut refused = false;
        if self.foreign(d) && !fortis_syntax::blocks::privileged(tok, &d.module, &d.name, "") {
            let hidden: Vec<String> = d.fields.iter().filter(|(_, (_, exp, _))| !exp).map(|(f, _)| f.clone()).collect();
            if !hidden.is_empty() {
                refused = true;
                let s = if hidden.len() > 1 { "s" } else { "" };
                let list = hidden.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ");
                let before = self.dc.records.len();
                let made = match Self::made_with(d, al, expected) {
                    (Some((f, _, _)), _) => format!("; make one with `{}.{f}(…)`", d.name),
                    (None, Some(lit)) => format!("; write it as a literal, `{lit}`"),
                    (None, None) => String::new(),
                };
                self.rec("E-NAM-004", format!("constructor of {} is not callable here: field{s} {list} not exported ({} is declared in {}){made}", d.name, d.name, if d.core_home.is_empty() { &d.module } else { &d.core_home }), "LANG-09-02", tok, Self::nam(&d.name, hidden));
                self.factory_correction(d, node, al, tok, before, expected);
            }
        }
        let mut given: BTreeMap<String, Token> = BTreeMap::new();
        let mut local_fields = BTreeMap::new();
        let mut local_proof = !d.has_cleanup;
        let n_hand = self.handing.len();
        let mut has_callable = false;
        let infer_args = !matches!(t, Type::Named(n) if !n.args.is_empty());
        let mut mm = match t {
            Type::Named(n) if !n.args.is_empty() => self.recv_subst(t, d),
            _ => {
                let mut m = BTreeMap::new();
                m.insert("Self".to_string(), t.clone());
                m
            }
        };
        for a in Self::arg_nodes(al) {
            let ts = a.direct_tokens();
            let e = Self::arg_expr(a);
            if ts.first().map_or(false, |t| t.text == "...") {
                local_proof = false;
                let pl = a.find("place");
                if let Some(pl) = pl {
                    let p = self.path_of_place(pl);
                    let mode = if ts[1].text == "move" { "move" } else { "copy" };
                    self.use_place(Some(&p), ftok(a), mode, env);
                    if ts[1].text == "move" {
                        self.own.move_(&p);
                    }
                }
                let st = match pl {
                    Some(pl) => strip(&self.place_type(pl, env)).clone(),
                    None => unknown(""),
                };
                if ts[1].text == "copy" && known(&st) && !self.dc.is_trivial(&st) {
                    self.eff.add("alloc", "proved", Some(ftok(a))); // `...copy` of a heap-owning value deep-copies it (6.11; X-116)
                }
                let sd = self.decl_of(&st);
                let (src_fields, src_decl): (Option<Vec<(String, Type)>>, Option<DeclRef>) = if let Type::Record(fs) = &st {
                    (Some(fs.clone()), None)
                } else if let Some(sd) = sd {
                    // only the fields visible here are spread (9.2, 4.4): another module's private field is none of
                    // this module's to take (Antigravity's review of 10 December)
                    let foreign = self.foreign(&sd);
                    (Some(sd.fields.iter().filter(|(_, v)| v.1 || !foreign).map(|(k, v)| (k.clone(), v.0.clone())).collect()), Some(sd))
                } else {
                    (None, None)
                };
                let src_fields = match src_fields {
                    Some(s) => s,
                    None => return named_of_decl(&d, vec![]),
                };
                let src_mm: BTreeMap<String, Type> = match &src_decl {
                    Some(src) if matches!(st, Type::Named(_)) => self.recv_subst(&st, src),
                    _ => BTreeMap::new(),
                };
                for (f, ft) in src_fields {
                    if d.fields.contains(&f) {
                        if given.contains_key(&f) {
                            if !refused {
                                self.typ("E-TYP-130", format!("field `{f}` of {} is given by the spread and explicitly", d.name), ftok(a), "each field once", &f, &f, "LANG-09-02");
                            }
                        }
                        let field_decl = d.fields.get(&f).unwrap().0.clone();
                        let mut declared = self.subst(&field_decl, &mm);
                        // a class field's declared type has no identity; the session pin is the lambda it holds (8.4)
                        let value_ty = if let Some(src) = &src_decl {
                            self.overlay_pins(src, &f, &self.subst(&ft, &src_mm), "")
                        } else {
                            ft.clone()
                        };
                        let mut judge = self.judged_now(&field_decl, &mm, &declared);
                        if infer_args {
                            self.unify(&field_decl, &value_ty, &mut mm);
                            if !judge {
                                (declared, judge) = self.rejudged(&field_decl, &mm);
                            }
                        }
                        if judge {
                            self.expect(&value_ty, &declared, ftok(a), &format!("field `{f}`"));
                        } else {
                            self.charge_boxing(&value_ty, &declared, ftok(a)); // D-1102
                            self.free_dynamic_checks(&value_ty, &declared, ftok(a), &format!("field `{f}`"), false); // D-1135
                        }
                        self.note_field_closure(d, &f, &declared, &value_ty, ftok(a));
                        given.insert(f, ftok(a).clone());
                    } else if ts[1].text == "move" && self.is_linear(&ft) {
                        let t0 = ftok(a);
                        self.obl_err("E-OBL-007", format!("`...move` drops field `{f}` ({}), which is linear and has no counterpart in {}", ft.show(), d.name), t0, &format!("{}:{}", t0.line, t0.col), &f, "LANG-10-02");
                    }
                }
                continue;
            }
            // the formatter's pun: in a constructor `x: x` is always `x` (9.2, X-345)
            if self.final_pass && ts.len() > 1 && ts[0].kind == Kind::Lower && ts[1].text == ":" {
                if let Some(v) = pun_value(a) {
                    self.migrations.push(crate::migrate::Edit { from: (ts[0].line, ts[0].col), to: (v.line, v.col), text: String::new(), rule: "R9" });
                }
            }
            // `sku` is `sku: sku`: constructor arguments are named (9.2, X-345)
            let pun = pun_name(a);
            if let Some(pt) = pun {
                self.punned.insert((pt.line, pt.col));
            }
            let ts: Vec<&Token> = match pun {
                Some(pt) => vec![pt, pt],
                None => ts,
            };
            if !(!ts.is_empty() && ts[0].kind == Kind::Lower && ts.len() > 1 && (ts[1].text == ":" || pun.is_some())) {
                if !refused {
                    self.typ("E-TYP-130", format!("constructor arguments of {} are named (field: value)", d.name), ftok(a), "field: value", "positional", &d.name, "LANG-09-02");
                }
                self.infer(e, env, None);
                continue;
            }
            let f = ts[0].text.clone();
            let fdecl = match d.fields.get(&f) {
                Some(x) => x.clone(),
                None => {
                    let names = d.fields.keys().cloned().collect::<Vec<_>>().join(", ");
                    let why = if pun.is_some() { format!(" (`{f}` stands for `{f}: {f}`)") } else { String::new() };
                    if !refused {
                        self.typ("E-TYP-130", format!("{} has no field `{f}`{why}", d.name), ts[0], &names, &f, &f, "LANG-09-02");
                    }
                    self.infer(e, env, None);
                    continue;
                }
            };
            if given.contains_key(&f) {
                if !refused {
                    self.typ("E-TYP-130", format!("field `{f}` of {} is given twice", d.name), ts[0], "each field once", &f, &f, "LANG-09-02");
                }
            }
            given.insert(f.clone(), ts[0].clone());
            let mut ft = self.subst(&fdecl.0, &mm);
            let fmode = if ft.is_loan() { "loan" } else { "owned" };
            self.arg_mode = Some(fmode.into());
            let inferred_against = self.expected_of(&fdecl.0, &mm);
            let et = self.infer(e, env, Some(&inferred_against));
            self.arg_mode = None;
            let mut judge = self.judged_now(&fdecl.0, &mm, &ft);
            if infer_args {
                self.unify(&fdecl.0, &et, &mut mm);
                if !judge {
                    (ft, judge) = self.rejudged(&fdecl.0, &mm);
                }
            }
            if let Some(e) = e {
                self.check_arg_marker(e, &f, fmode, &et, ftok(e), env);
                if judge {
                    let ef = self.fine_type(Some(e), &et);
                    self.expect_value(&ef, &ft, e, &format!("field `{f}`"), false);
                } else {
                    self.charge_boxing(&et, &ft, ftok(e)); // D-1102
                    self.free_dynamic_checks(&et, &ft, ftok(e), &format!("field `{f}`"), false); // D-1135
                }
                self.note_field_closure(d, &f, &ft, &et, ftok(e));
                let declared = self.subst(&fdecl.0, &mm);
                if let Type::Fn { dynamic, identity, .. } = strip(&et) {
                    has_callable = true;
                    let literal = e.find("lambda");
                    let expected_identity = literal.and_then(|l| l.direct_tokens().into_iter().find(|t| t.text == "fn")).map(|t| format!("{}:{}:{}", self.module, t.line, t.col));
                    let safe = !dynamic && !matches!(strip(&declared), Type::Fn { dynamic: true, .. })
                        && expected_identity.as_ref() == Some(identity) && literal.and_then(|l| self.closure_info.get(&l.id())).is_some_and(|c| c.captures.is_empty());
                    local_proof &= safe;
                    local_fields.insert(f.clone(), if safe { et.clone() } else { declared });
                } else { local_fields.insert(f.clone(), declared); }

            }
        }
        self.hand_over(n_hand); // the value takes its fields (D-881)
        let missing: Vec<String> = d.fields.iter().filter(|(f, (_, _, hd))| !given.contains_key(*f) && !hd).map(|(f, _)| f.clone()).collect();
        if !missing.is_empty() && !refused {
            let s = if missing.len() > 1 { "s" } else { "" };
            let list = missing.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
            self.typ("E-TYP-050", format!("constructor of {} lacks field{s} {list}", d.name), tok, &missing.join(", "), "absent", &d.name, "LANG-09-02");
        }
        self.activate(tok, d.lifetime.is_some(), env, &BTreeMap::new());
        let mut result = match t {
            Type::Named(n) if !n.args.is_empty() => t.clone(),
            _ => named_of_decl(&d, d.type_params.iter().map(|p| self.widened(&mm.get(p).cloned().unwrap_or_else(|| Type::TypeParam(p.clone())))).collect()),
        };
        if local_proof && has_callable && local_fields.len() == d.fields.len() {
            let saved = std::mem::take(&mut self.eff);
            for value in local_fields.values() { self.charge_drop(value, tok); }
            let destroy = std::mem::replace(&mut self.eff, saved);
            result.set_deferred(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: Summary::default(), destroy })));
        }
        self.check_interface_terms(d, &result, tok);
        // a constructor expression is judged where it is made, a temporary too (6.12; D-2010)
        self.dc.check_linear_instantiation(&result, &self.linear_in_scope, tok);
        // a construction refused for visibility is that one finding: its value is unknown, so nothing follows from it
        // (`Int()` where `Int<1..10>` is expected, `Sqlite() or fail`; Grok's review of 10 December)
        if refused {
            return unknown("a constructor that is not callable here");
        }
        result
    }

    /// Discover captures in an isolated typing activation, then elaborate the head for the ordinary checker
    /// and all lowerings. The written tree/tokens stay intact for formatting (LR 8.2, X-580).
    fn infer_lambda_captures(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) {
        let mut probe = Typer::new(self.dc.clone());
        probe.dc.records.clear();
        probe.aliases = self.aliases.clone();
        probe.summaries = self.summaries.clone();
        probe.self_type = self.self_type.clone();
        probe.self_mode = self.self_mode.clone();
        probe.tparams_in_scope = self.tparams_in_scope.clone();
        probe.where_in_scope = self.where_in_scope.clone();
        probe.linear_in_scope = self.linear_in_scope.clone();
        probe.capture_probe_node = Some(node.id());
        let outer = env_new(None);
        let mut frame = Some(env.clone());
        while let Some(f) = frame {
            for (n, b) in f.vars.borrow().iter() {
                if env_local(&outer, n).is_none() {
                    env_set(&outer, n, b.ty.clone(), true, "capture-probe");
                }
            }
            frame = f.parent.clone();
        }
        if let Some(t) = &self.self_type {
            env_set(&outer, "self", t.clone(), true, "capture-probe");
        }
        let fields = self.dc.sess.field_closures.borrow().clone();
        probe.lambda_type(node, &outer, expected);
        *self.dc.sess.field_closures.borrow_mut() = fields;
        // Method lookup reads a receiver's prefixes at the same source use. Its full place is the capture.
        let uses: Vec<_> = probe.capture_uses.iter().filter(|(p, _, t)| !probe.capture_uses.iter().any(|(q, _, u)|
            q.starts_with(&format!("{p}.")) && (t.line, t.col) == (u.line, u.col))).cloned().collect();
        let rank = |h: &str| match h { "move" => 2, "editable" | "write" => 1, _ => 0 };
        let mut chosen: Vec<(String, String, Token)> = vec![];
        for (p, h, t) in uses {
            if let Some((_, old, tok)) = chosen.iter_mut().find(|(q, _, _)| *q == p) {
                if rank(&h) > rank(old) { *old = h; *tok = t; }
            } else {
                chosen.push((p, h, t));
            }
        }
        if chosen.is_empty() { return; }
        let eligible = self.infer_capture_node == Some(node.id()) && !node.direct_tokens().iter().any(|t| t.text == "mut" || t.text == "once");
        if !eligible {
            for (p, _, t) in chosen {
                self.rec("E-FUN-011", format!("`{p}` is not in the lambda's capture list; only a directly loaned callback infers its captures (8.2)"), "LANG-08-03", &t,
                    Json::obj([("violation", Json::str("uncaptured name")), ("capture_span", Json::str(&p)), ("use_span", Json::str(&p))]));
            }
            return;
        }
        let mut entries = vec![];
        let mut kind = "fn";
        for (path, how, tok) in chosen {
            let mk = match how.as_str() {
                "move" => {
                    self.rec("E-FUN-010", format!("moving capture `{path}` out is not inferred: write its capture list and `fn once` (8.3)"), "LANG-08-02", &tok,
                        Json::obj([("violation", Json::str("inferred move capture")), ("capture_span", Json::str(&path)), ("use_span", Json::str(&path))]));
                    kind = "fn once";
                    "move"
                }
                "editable" | "write" => { if kind == "fn" { kind = "fn mut"; } "editable" }
                _ => {
                    let mut ct = env_get(&outer, &root_of(&path)).unwrap_or_else(|| unknown(""));
                    for part in path.split('.').skip(1) {
                        let mut mt = tok.clone(); mt.text = part.into();
                        ct = probe.member_type(&ct, &mt);
                    }
                    if !path.contains('.') && self.dc.is_trivial(strip(&ct)) { "" } else { "alias" }
                }
            };
            entries.push(if mk.is_empty() { path } else { format!("{mk} {path}") });
        }
        if kind == "fn once" { return; } // never elaborate a rejected inferred move, including later passes
        let text = format!("{kind}[{}]() => 0", entries.join(", "));
        if let Ok(mut head) = fortis_syntax::parse_from(&text, "lambda") {
            let tok = ftok(node);
            for t in &mut head.toks { t.line = tok.line; t.col = tok.col; }
            let _ = node.node.inferred_head.set(Box::new(head));
        }
    }

    pub fn lambda_type(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        // A probe finds the captures of the lambda it probes, whose body types each lambda inside it: those find their
        // own captures when the checking activation types them, so a probe never starts another, which doubled the
        // work at each level of lambdas nested in one another (D-2387)
        if node.child_node("captureList").is_none() && self.capture_probe_node.is_none() {
            self.infer_lambda_captures(node, env, expected);
        }
        if node.node.inferred_head.get().is_some() && self.infer_capture_node != Some(node.id()) && self.capture_probe_node != Some(node.id()) {
            self.rec("E-FUN-011", "this lambda must write its capture list: only a directly loaned callback infers captures (8.2)".into(), "LANG-08-03", ftok(node),
                Json::obj([("violation", Json::str("uncaptured name")), ("capture_span", Json::str("lambda")), ("use_span", Json::str("lambda"))]));
        }
        let e = env_new(Some(env));
        let exp_fn = expected.map(|x| strip(x).clone()).filter(|x| matches!(x, Type::Fn { .. }));
        let mut params = Vec::new();
        let mut param_modes = Vec::new();
        // the lambda's own parts, not a nested lambda's (D-34)
        if let Some(lp) = node.child_node("lambdaParams") {
            for (i, p) in lp.find_all("lambdaParam").into_iter().enumerate() {
                let ts = p.direct_tokens();
                let t = if let Some(pt) = p.find("paramType") {
                    self.dc.type_of(pt.find("type"))
                } else if let Some(Type::Fn { params: ep, .. }) = &exp_fn {
                    ep.get(i).cloned().unwrap_or_else(|| unknown("inferred lambda parameter"))
                } else {
                    unknown("inferred lambda parameter")
                };
                if p.find("paramType").is_none() && (!known(&t) || Self::tparams_of(&t).iter().any(|p| !self.tparams_in_scope.contains(p))) {
                    self.typ("E-TYP-040", format!("lambda parameter `{}` needs a type: no known function type gives it one here (8.2)", ts[0].text), ts[0], "an explicit type or a known function type", "uninferred lambda parameter", &ts[0].text, "LANG-08-02");
                }
                let expected_mode = match &exp_fn { Some(Type::Fn { param_modes, .. }) => param_modes.get(i).cloned().unwrap_or_default(), _ => String::new() };
                let mode = p.find("paramType").map(|pt| pt.direct_tokens().into_iter().find(|t| matches!(t.text.as_str(), "editable" | "owned")).map(|t| t.text.clone()).unwrap_or_default()).unwrap_or_else(|| expected_mode.clone());
                if exp_fn.is_some() && mode != expected_mode {
                    let shown = if mode.is_empty() { "read" } else { &mode };
                    let wanted = if expected_mode.is_empty() { "read" } else { &expected_mode };
                    self.typ("E-TYP-040", format!("lambda parameter `{}` has mode {shown}, expected {wanted} (8.4)", ts[0].text), ts[0], wanted, shown, "lambda parameter", "LANG-08-04");
                }
                env_set(&e, &ts[0].text, t.clone(), false, if mode.is_empty() { "param" } else { &mode });
                param_modes.push(mode);
                params.push(t);
            }
        }
        let words: Vec<String> = node.kids().iter().filter_map(|k| k.tok()).map(|t| t.text.clone()).collect();
        let kind = if words.iter().any(|w| w == "once") {
            "fn once"
        } else if words.iter().any(|w| w == "mut") {
            "fn mut"
        } else {
            "fn"
        }
        .to_string();
        let mut captures: Vec<(String, String)> = Vec::new();
        let mut owned_capture_types = Vec::new();
        let mut cap_loans = Vec::new();
        let mut linear_capture = false;
        let ltok = ftok(node).clone();
        if let Some(cl) = node.child_node("captureList") {
            for cap in cl.find_all("capture") {
                let ctok_ = ftok(cap).clone();
                let root_name = cap.find("place").map_or(ctok_.text.clone(), |pl| pl.direct_tokens()[0].text.clone());
                if root_name != "self" && env_lookup(env, &root_name).is_none() {
                    // not a local or parameter: the resolver rejects the entry (E-FUN-011), and the body names it directly
                    continue;
                }
                if let Some(pl) = cap.find("place").filter(|pl| pl.kids().into_iter().skip(1).any(|k| matches!(k, C::T(t) if t.kind == Kind::Lower))) {
                    // a capture names a binding or a field path; an element at a variable index is bound first (8.3; D-2545)
                    let shown = spelled(&pl.tokens());
                    let mk = ctok_.text.clone();
                    self.own_err("E-OWN-001", format!("`{mk} {shown}` in a capture list: a capture takes a binding or a field path, not an element at a variable index; bind it first (`let e = {mk} {shown}`) and capture `e`"), &ctok_, &shown, "element at a variable index in a capture list", "LANG-08-02", "");
                    continue;
                }
                if let Some(pl) = cap.find("place") {
                    let mk = ctok_.text.clone();
                    let path = self.path_of_place(pl);
                    self.in_marker = true;
                    let ct = self.place_type(pl, env);
                    self.in_marker = false;
                    self.use_place(Some(&path), &ctok_, if mk == "copy" { "copy" } else { &mk }, env);
                    if mk == "copy" {
                        let dt = strip(&self.declared_type(pl, env)).clone();
                        if known(&dt) && !self.dc.is_copyable(&dt) {
                            self.own_err("E-OWN-002", format!("`copy {path}` in a capture list: {} is not Copyable", strip(&ct).show()), &ctok_, &path, "copy of a non-copyable place", "LANG-07-01", "");
                        }
                    }
                    captures.push((path.clone(), mk.clone()));
                    if matches!(mk.as_str(), "move" | "copy") { owned_capture_types.push(crate::future_effects::forget_local_cleanup(&ct)); }
                    let root_tok = pl.direct_tokens()[0];
                    let saved_f = std::mem::take(&mut self.facts);
                    let root_t = self.root_type(root_tok, env);
                    self.facts = saved_f;
                    let prev = env_local(&e, &root_tok.text);
                    let mutable = ["editable", "move", "copy"].contains(&mk.as_str()) || prev.as_ref().map_or(false, |p| p.mutable);
                    let kind_s = match &prev {
                        None => format!("capture-{mk}"),
                        Some(p) if p.kind == "capture-alias" => format!("capture-{mk}"),
                        Some(p) => p.kind.clone(),
                    };
                    env_set(&e, &root_tok.text, root_t, mutable, &kind_s);
                } else {
                    let ct_t = env_get(env, &ctok_.text).unwrap_or_else(|| unknown(""));
                    self.use_place(Some(&ctok_.text), &ctok_, "copy", env);
                    if known(strip(&ct_t)) && !self.dc.is_trivial(strip(&ct_t)) {
                        self.own_err("E-OWN-001", format!("bare capture `{}`: only a trivial value may be listed without a marker (8.3)", ctok_.text), &ctok_, &ctok_.text, "marker required in a capture list", "LANG-08-02", "");
                    }
                    captures.push((ctok_.text.clone(), "copy".into()));
                    env_set(&e, &ctok_.text, ct_t, false, "capture-copy");
                }
            }
            for i in 0..captures.len() {
                for j in i + 1..captures.len() {
                    let (pa, ma) = &captures[i];
                    let (pb, mb) = &captures[j];
                    if (ma == "editable" || mb == "editable") && root_of(&self.own.owner_path(pa)) == root_of(&self.own.owner_path(pb)) {
                        let (pa, ma, pb, mb) = (pa.clone(), ma.clone(), pb.clone(), mb.clone());
                        self.own_err("E-OWN-010", format!("captures `{ma} {pa}` and `{mb} {pb}` loan one owner and one of them is exclusive"), &ltok, &pa, &format!("{mb} {pb}"), "LANG-08-02", "");
                    }
                }
            }
            linear_capture = false;
            for (path, mk) in captures.clone() {
                if (mk == "alias" || mk == "editable") && self.use_ok {
                    self.invalidate_local_cleanup(&path, &ltok, env);
                    if !self.res_stack.is_empty() { self.reserve(&path, &mk, &ltok); }
                    let d = self.depth;
                    cap_loans.push(self.own.add_loan(&path, &mk, None, d, ltok.line));
                } else if mk == "move" {
                    if self.own.obligations.contains(&path) {
                        linear_capture = true;
                    }
                    self.own.move_(&path);
                }
            }
            if linear_capture && kind != "fn once" {
                self.obl_err("E-OBL-006", format!("this `{kind}` lambda captures a linear value by move: a closure owning a linear value must be `fn once`"), &ltok, &format!("{}:{}", ltok.line, ltok.col), "closure", "LANG-10-02");
            }
        }
        // an expression body may leave out its return type (8.2, X-345): the callee's parameter type decides it when
        // that type names one, otherwise the body's type does, widened as an unannotated `let` widens its initialiser
        let inferred_rt = node.child_node("type").is_none();
        let mut rt = match node.child_node("type") {
            Some(t) => self.dc.type_of(Some(t)),
            None if node.child_node("lambdaBlock").is_some() => void(),
            None => match &exp_fn {
                Some(Type::Fn { ret, .. }) if known(strip(ret)) && !super::has_free(ret) => (**ret).clone(),
                _ => unknown("lambda result"),
            },
        };
        // a result declared `from` a capture lends what the capture holds: an `alias` or `editable` capture is a loan
        // the closure holds, but a `move` or `copy` capture (a bare one copies) is the closure's own value, destroyed with
        // the closure, so a loan of it would outlive its owner (7.6, 7.9; D-379)
        {
            let mut origins: Vec<String> = Vec::new();
            match &rt {
                Type::Loan { origin, .. } => origins.push(origin.clone()),
                _ => {
                    let mut nested = Vec::new();
                    Self::nested_origins(&rt, true, &mut nested);
                    origins.extend(nested.into_iter().map(|(o, _)| o));
                }
            }
            if let Some(rt_node) = node.child_node("type") {
                for (cpath, cmk) in &captures {
                    let croot = root_of(cpath);
                    if origins.contains(&croot) && (cmk == "move" || cmk == "copy") {
                        let otok = rt_node.tokens().into_iter().find(|tk| tk.text == croot).unwrap_or(rt_node.tokens()[0]).clone();
                        self.own_err(
                            "E-OWN-051",
                            format!("the result is declared `from {croot}`, a `{cmk}` capture: the closure owns its capture and destroys it when the closure ends, so a loan of it cannot be returned; return the owned value, or capture `alias {croot}` (7.6, 8.3)"),
                            &otok,
                            &croot,
                            "loan of a capture the closure owns",
                            "LANG-07-06",
                            "",
                        );
                    }
                }
            }
        }
        let written: Vec<String> = node.child_node("modifiers").map(|m| m.tokens().iter().map(|t| t.text.clone()).collect()).unwrap_or_default();
        let is_contract = |m: &String| m.chars().next().map_or(false, |c| c.is_ascii_uppercase());
        let lam_contracts: Vec<String> = written.iter().filter(|m| is_contract(m)).cloned().collect();
        let mut modifiers: Vec<String> = written.iter().filter(|m| !is_contract(m)).cloned().collect();
        {
            // a contract on a lambda binds it as its modifiers do (11.5): `P fn` with `contract P { pure }` is pure (D-145)
            let mut probe = Sig::simple("lambda", vec![], void(), modifiers.clone());
            probe.contracts = lam_contracts.clone();
            let extra: Vec<String> = self.expanded_mods(&probe).into_iter().filter(|m| !modifiers.contains(m)).collect();
            modifiers.extend(extra);
        }
        {
            let ltok = node.tokens()[0].clone();
            for part in [node.child_node("lambdaParams"), node.child_node("type")].into_iter().flatten() {
                for (q, n, qtok) in self.dc.shadowed_qualified_interfaces(part) {
                    self.typ("E-TYP-040", format!("`{q}` is the interface {n}, which no value has: write `dynamic {q}`, `Shared[dynamic {q}]` or a type parameter bounded by it (9.5)"), &qtok, &format!("dynamic {q}"), &n, "lambda", "LANG-06-01");
                }
            }
            let mut sig_types: Vec<Type> = params.clone();
            sig_types.push(rt.clone());
            for t in &sig_types {
                self.dc.check_keys(t, &ltok, None, false);
                for (code, rule, shown, why) in self.dc.dynamic_problems(t) {
                    self.typ(code, format!("a parameter or the result of this lambda: {why}"), &ltok, "a dynamic-eligible interface whose bounds hold", &shown, "lambda", rule);
                }
                for i in self.dc.bare_interfaces(t) {
                    self.typ(
                        "E-TYP-040",
                        format!("a parameter or the result of this lambda has the interface type {i}, which no value has: write `dynamic {i}`, `Shared[dynamic {i}]` or a type parameter bounded by {i} (9.5)"),
                        &ltok,
                        &format!("dynamic {i}"),
                        &i,
                        "lambda",
                        "LANG-06-01",
                    );
                }
            }
            if modifiers.iter().any(|m| m == "pure") {
                for t in params.clone() {
                    if self.is_authority(&t) {
                        let name = core_name(Self::unshared(&t)).unwrap_or("").to_string();
                        self.eff_err("E-EFF-001", format!("lambda is declared `pure` but takes the capability {name}: a pure function receives no authority (11.5)"), &ltok, "pure", "io", "lambda", "LANG-11-06");
                    }
                }
            }
        }
        let body = lambda_body(node);
        if let Some(body) = body {
            TYPED.with(|c| c.set((c.get().0, c.get().1 + 1)));
            let saved_ret = self.ret_type.replace(rt.clone());
            let saved_try = std::mem::replace(&mut self.in_try, modifiers.iter().any(|m| m == "try"));
            let saved_ctx = std::mem::replace(&mut self.ctx, vec!["lambda".into()]);
            let saved_labels = std::mem::take(&mut self.loop_labels);
            let saved_facts = std::mem::take(&mut self.facts);
            let saved_optional = std::mem::take(&mut self.optional_arguments);
            let saved_scopes = std::mem::take(&mut self.optional_scopes);
            let saved_own = std::mem::take(&mut self.own);
            // the lambda's parameters shadow the enclosing body's closures of the same name (11.3, D-903)
            let saved_closures = self.closures.clone();
            if let Some(lp) = node.child_node("lambdaParams") {
                for p in lp.find_all("lambdaParam") { self.closures.remove(&p.direct_tokens()[0].text); }
            }
            let saved_depth = std::mem::replace(&mut self.depth, 0);
            // the enclosing body's guards are its own: the lambda's blocks start again at depth 0, so they keep the guard
            // set apart rather than end the enclosing guards at their exit (12.3; D-1131)
            let saved_guards = std::mem::take(&mut self.guards);
            let saved_arg = self.arg_mode.take();
            let saved_pending = self.pending.take();
            let saved_carried = std::mem::take(&mut self.carried);
            let saved_temps = std::mem::take(&mut self.carried_temps);
            let saved_res = std::mem::take(&mut self.res_stack);
            let saved_parts = std::mem::take(&mut self.part_owners); // the body's bindings are its own (D-369)
            let saved_built = std::mem::take(&mut self.built_values);
            self.lambda_kind.push(kind.clone());
            let lt = node.direct_tokens();
            let fn_tok = lt.iter().find(|t| t.text == "fn").map(|t| (*t).clone()).unwrap_or_else(|| ltok.clone());
            let mut_tok = lt.iter().find(|t| t.text == "mut").map(|t| (*t).clone());
            self.lambda_toks.push((fn_tok, mut_tok));
            // the lambda body is a separate activation: its exits and defers are its own, and the places it writes are its
            // own (its invalidations are dropped from the log when it ends, D-74)
            let saved_exits = std::mem::take(&mut self.exit_frames);
            let saved_gives = std::mem::take(&mut self.give_captures);
            let saved_breaks = std::mem::take(&mut self.break_frames);
            let saved_linear_loops = std::mem::take(&mut self.linear_loops);
            let saved_flight = std::mem::take(&mut self.in_flight); // the body's unwinds leave the lambda only (D-881)
            let saved_defers = std::mem::take(&mut self.defer_bodies);
            let saved_rest = std::mem::take(&mut self.block_rest);
            let log_mark = self.inval_log.len();
            let outer_eff = std::mem::take(&mut self.eff);
            for (pt, pm) in params.iter().zip(&param_modes) {
                if pm == "owned" { self.charge_drop(pt, ftok(node)); }
            }
            let outer_test = std::mem::replace(&mut self.test_body, false); // a lambda's body is its own function, not the test's (14)
            if let Some(lp) = node.child_node("lambdaParams") {
                for (i, p) in lp.find_all("lambdaParam").iter().enumerate() {
                    let pn = &p.direct_tokens()[0].text;
                    if param_modes[i] == "owned" && self.is_linear(&params[i]) {
                        self.own.open_obligation(pn, ftok(node).clone(), 0);
                    } else if param_modes[i] != "owned" && self.is_bearing(&params[i]) {
                        let mode = if param_modes[i] == "editable" { "editable" } else { "alias" };
                        let loan = self.own.add_loan(pn, mode, Some(pn), 0, ftok(node).line);
                        self.own.holders.insert(pn, loan);
                    }
                }
            }
            self.pool_lambda_depth += 1; // a lambda's body is not the enclosing function's for pool placement
            let body_t = self.body(Some(body), &e, &rt, &ltok, "lambda");
            self.pool_lambda_depth -= 1;
            self.test_body = outer_test;
            if inferred_rt && !known(strip(&rt)) {
                if let Some(bt) = body_t {
                    rt = self.widened(&bt);
                }
            }
            self.exit_frames = saved_exits;
            self.give_captures = saved_gives;
            self.break_frames = saved_breaks;
            self.linear_loops = saved_linear_loops;
            self.in_flight = saved_flight;
            self.defer_bodies = saved_defers;
            self.block_rest = saved_rest;
            self.inval_log.truncate(log_mark);
            if matches!(strip(&rt), Type::Fn { .. }) {
                // natively, a closure's function result is boxed: a Rust closure cannot name an `impl Fn` result
                // (Appendix C.1), so returning one allocates (C.3; D-34)
                self.eff.add("alloc", "proved", Some(&ltok));
            }
            let lam_eff = std::mem::replace(&mut self.eff, outer_eff);
            self.lambda_kind.pop();
            if self.final_pass {
                // Exclusions concern this body; authority_scope supplies the enclosing signature (D-1553).
                let outer = std::mem::replace(&mut self.eff, lam_eff.clone());
                let lam_names: Vec<String> = node.child_node("lambdaParams").map(|lp| lp.child_nodes("lambdaParam").iter().map(|p| p.direct_tokens()[0].text.clone()).collect()).unwrap_or_default();
                let lparams: Vec<(String, Type, String)> = lam_names.into_iter().zip(params.iter().cloned()).map(|(n, t)| (n, t, String::new())).collect();
                let mut lsig = Sig::simple("lambda", lparams, rt.clone(), modifiers.clone());
                lsig.contracts = lam_contracts.clone();
                lsig.failures = self.dc.failure_clause(node.child_node("failureClause"));
                let breaks = matches!(expected.map(strip), Some(Type::Fn { modifiers, .. }) if !modifiers.iter().any(|m| m == "recovers"));
                let saved_breaks = std::mem::replace(&mut self.lambda_recovers_breaks, breaks);
                self.check_claims(&lsig, &ltok, "lambda");
                self.lambda_recovers_breaks = saved_breaks;
                self.eff = outer;
            }
            self.lambda_toks.pop(); // after the claims: a missing `recovers` is inserted before this lambda's `fn` (D-51.7)
            self.last_closure_eff = Some(lam_eff);
            self.ret_type = saved_ret;
            self.in_try = saved_try;
            self.ctx = saved_ctx;
            self.loop_labels = saved_labels;
            self.facts = saved_facts;
            self.own = saved_own;
            self.closures = saved_closures;
            self.optional_arguments = saved_optional;
            self.optional_scopes = saved_scopes;
            self.depth = saved_depth;
            self.guards = saved_guards;
            self.arg_mode = saved_arg;
            self.pending = saved_pending;
            self.carried = saved_carried;
            self.carried_temps = saved_temps;
            self.res_stack = saved_res;
            self.part_owners = saved_parts;
            self.built_values = saved_built;
        }
        let outer_effects = std::mem::take(&mut self.eff);
        // the closure's environment proof: its captures', a captured parameter value's waiting on its argument (D-1612)
        let capture_proof: Option<BTreeSet<String>> = if kind == "fn mut" { None } else {
            owned_capture_types.iter().try_fold(BTreeSet::new(), |mut acc, t| { acc.extend(self.pool_proof(strip(t))?); Some(acc) })
        };
        for capture_type in owned_capture_types { self.charge_drop(&capture_type, &ltok); }
        let destruction = std::mem::replace(&mut self.eff, outer_effects);
        let mut capture_origins: Vec<(String, String)> = cap_loans.iter().map(|l| {
            let l = l.borrow(); (l.owner.clone(), l.mode.clone())
        }).collect();
        for (path, mode) in &captures {
            if mode == "move" {
                if let Some(b) = env_lookup(env, &root_of(path)) {
                    Self::nested_origins(&b.ty, true, &mut capture_origins);
                    Self::captured_loans(&b.ty, &mut capture_origins);
                }
            }
        }
        capture_origins.sort();
        capture_origins.dedup();
        self.carried.extend(cap_loans);
        if body.is_some() {
            if let Some(le) = &self.last_closure_eff {
                if !modifiers.iter().any(|m| m == "pure") && !le.effects.iter().any(|(k, _)| PURE_FORBIDS.contains(&k.as_str())) {
                    modifiers.push("pure".into());
                }
            }
        }
        if body.is_some() {
            if let Some(mut effects) = self.last_closure_eff.clone() {
                let mut signature = Sig::simple("lambda", vec![], rt.clone(), modifiers.clone());
                signature.contracts = lam_contracts.clone();
                effects.constrain(&self.claim_constraints(&signature));
                self.instantiate_terms(&effects, &BTreeMap::new(), &ltok, false);
                self.last_closure_eff = Some(effects);
            }
        }
        if let Some(le) = &self.last_closure_eff {
            self.eff.cancel_guards.extend(le.cancel_guards.iter().cloned()); // construction does not execute the body
        }
        let info = ClosureInfo { kind: kind.clone(), captures, linear: linear_capture, eff: self.last_closure_eff.clone() };
        self.last_closure = Some(info.clone());
        self.closure_info.insert(node.id(), info);
        let identity = node.direct_tokens().iter().find(|t| t.text == "fn").map(|t| format!("{}:{}:{}", self.module, t.line, t.col)).unwrap_or_default();
        // The value's poll is the body's summary without the facts of what the body returns, as the reference's
        // `futures.flat` gives it: a call of the closure imports its effects, not its result's (D-1581).
        let poll = self.last_closure_eff.as_ref().map(crate::future_effects::flat).unwrap_or_else(|| Summary { cancels: true, ..Summary::default() });
        Type::Fn { deferred: crate::types::ValueEffects(Some(Box::new(Deferred { pool_params: if capture_origins.is_empty() { capture_proof.clone().unwrap_or_default() } else { BTreeSet::new() }, pool_safe: capture_proof.is_some() && capture_origins.is_empty(), poll, destroy: destruction }))), failures: self.last_closure_eff.as_ref().map(|s| s.failures.clone()), capture_origins, params, ret: Box::new(rt), kind, modifiers, origin: String::new(), dynamic: false, identity, param_modes }
    }

    pub fn check_interpolation(&mut self, tk: &'a Token, env: &Env) {
        for (k, src) in hole_sources(tk).into_iter().enumerate() {
            let parsed = match hole_tree_at(tk, k, &src) {
                Some(p) => p,
                None => continue,
            };
            let et = N::new(&parsed.root, &parsed.toks);
            let before = self.nrecords();
            let effects_before = self.eff.effect_set();
            self.hole_depth += 1;
            let t0 = self.infer(Some(et), env, None);
            self.hole_depth -= 1;
            let t = concrete(strip(&t0));
            for r in &mut self.dc.records[before..] {
                r.line = tk.line;
                r.column = tk.col;
            }
            let bad: Vec<String> = self.eff.effect_set().difference(&effects_before).filter(|e| *e == "fail" || *e == "suspend").cloned().collect();
            if !bad.is_empty() {
                self.rec(
                    "E-TYP-040",
                    format!("interpolated `{src}` may {}: an interpolated expression is evaluated once, in order, and is neither fallible nor suspending (3.6)", bad.join(" and ")),
                    "LANG-03-06",
                    tk,
                    DeclChecker::typ_fields("an infallible, non-suspending expression", &bad.join(", "), &format!("${{{src}}}")),
                );
            }
            if let Some(hand) = if self.const_string && known(&t) { self.dc.hand_display(&t, &mut Vec::new(), None) } else { None } {
                self.typ("E-TYP-040", format!("`${{{src}}}` in a constant's string shows a {}, which runs the `display` {hand} writes by hand, and a constant runs no code of the program (5.1): show its fields, or derive `Displayable`", t.show()),
                    tk, "a constant expression", &format!("the hand-written display of {hand}"), &format!("${{{src}}}"), "LANG-04-02");
            }
            let display = self.operation_summary(&t, "display", tk, &mut Vec::new());
            self.eff.imports(&display, Some(tk), &[]);
            self.instantiate_terms(&display, &BTreeMap::new(), tk, true);
            if known(&t) && self.bound_holds(&t, &nt("Displayable")) == Some(false) {
                self.rec(
                    "E-TYP-040",
                    format!("interpolated `{src}` has type {}, which is not Displayable", t.show()),
                    "LANG-03-05",
                    tk,
                    DeclChecker::typ_fields("Displayable", &t.show(), &format!("${{{src}}}")),
                );
            }
        }
    }

    #[allow(dead_code)]
    fn _types_used(_f: Facts, _o: Owners) {}
}

#[allow(dead_code)]
fn _interp_used() -> Type {
    interp()
}

impl<'a> Typer<'a> {
    /// The operators of a checked region that a test body's arithmetic starts at `n` (14, 6.4; X-345): integer
    /// arithmetic not already inside a region (the left operand of `or` or `catch` has its own), outside lambdas.
    pub fn test_region(&self, n: N<'a>) -> BTreeSet<(usize, usize)> {
        if !self.test_body {
            return BTreeSet::new();
        }
        let kids = n.kids();
        let root = (matches!(n.name(), "additiveExpr" | "multiplicativeExpr" | "shiftExpr") && kids.len() > 1)
            || (n.name() == "unaryExpr" && kids.len() == 2 && kids[0].tok().map_or(false, |t| t.text == "-"));
        if !root {
            return BTreeSet::new();
        }
        let ops = region_operators(C::N(n));
        if ops.is_empty() || self.regions.last().map_or(false, |rg| ops.iter().any(|o| rg.0.contains(o))) {
            return BTreeSet::new();
        }
        ops
    }

    /// The single-child chain under a consuming operand, through parentheses: a call there keeps its outcome in a
    /// test body (14).
    pub fn mark_consumed(&mut self, node: Option<N<'a>>) {
        let mut n = node;
        while let Some(x) = n {
            self.consumed_ops.insert(x.id());
            let kids = x.kids();
            if x.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                n = kids[1].node(); // through parentheses: `(f()) or fail`
                continue;
            }
            n = if kids.len() == 1 { kids[0].node() } else { None };
        }
    }

    /// In a `test` or `property` body, a call of a fallible function that nothing consumes is that call followed by
    /// `or fail` (14, LANG-14-03; X-345): it has its success type, and a failure fails the test.
    pub fn implied_or_fail(&mut self, node: N<'a>, t: Type, env: &Env) -> Type {
        match fortis_names::reading::call_name_token(node) {
            Some(tok) => {
                let path = self.path_of_expr(Some(node));
                self.unwrap_call(tok, t, env, path)
            }
            None => t,
        }
    }

    /// The implied `or fail` of a test body's call named at `tok` (14): its success type, when the call fails.
    pub fn unwrap_call(&mut self, tok: &Token, t: Type, env: &Env, path: Option<String>) -> Type {
        let inner = match strip(&t) {
            Type::Named(n) if self.test_body && (n.package.is_empty() && n.name == "Outcome") && !n.args.is_empty() => n.args[0].clone(),
            _ => return t,
        };
        if let Some((is_try, _)) = self.call_sigs.get(&(tok.line, tok.col)) {
            if !is_try {
                return t; // a function that returns an Outcome it built is not a failing call
            }
        }
        self.consume(path, tok.line, "handled");
        self.eff.fails_with(&failure_set(&t), Some(tok), "proved");
        self.unwind_point(tok, "or fail", env, None);
        if self.defer_depth > 0 {
            self.def_err("E-DEF-001", "a failing call inside a deferred block: there is no outcome to propagate to (12.1)".into(), tok, "or fail", "LANG-12-01");
        }
        self.implied_fails.insert((tok.line, tok.col));
        inner
    }

    /// `log.info(m)`, `log.warn(m)`, `log.error(m)` (13, LANG-13-04; X-345): one `StringView` message, the `io` effect
    /// like `report` and no authority. `log` is the statement only where it names nothing in scope.
    pub fn log_statement(&mut self, inner: N<'a>, env: &Env) -> bool {
        let Some((_, level, al)) = fortis_names::reading::log_call(inner) else { return false };
        if env_lookup(env, "log").is_some() || self.dc.table.get("log").is_some() {
            return false;
        }
        if !fortis_names::reading::LOG_LEVELS.contains(&level.text.as_str()) {
            return true; // the names layer reports the level (E-NAM-001)
        }
        self.eff.add("io", "proved", Some(level)); // the diagnostic plane, as `report` (10.6, 11.6)
        if crate::effects::lowering_allocates("diagnostic_log") { self.eff.add("alloc", "proved", Some(level)); }
        let args = Self::arg_nodes(al);
        if !self.log_arguments_shape(&args, level, &format!("log.{}", level.text), env) {
            return true;
        }
        let ae = Self::arg_expr(args[0]);
        let t = self.infer(ae, env, Some(&string_view()));
        if let Some(ae) = ae {
            self.expect(&t, &string_view(), ftok(ae), &format!("the message of `log.{}`", level.text));
        }
        self.log_fields(&args[1..], env);
        true
    }

    /// One message, then named fields (13; Q8, X-889), the one rule for the `log` statement and a `Logger`'s methods
    /// (X-902, X-907): otherwise one `E-TYP-040` naming the callee, and every argument is still typed.
    pub(crate) fn log_arguments_shape(&mut self, args: &[N<'a>], tok: &Token, callee: &str, env: &Env) -> bool {
        let named_first = args.first().map_or(false, |a| a.direct_tokens().iter().any(|t| t.text == ":" || t.text == "..."));
        if !args.is_empty() && !named_first && args[1..].iter().all(|a| a.direct_tokens().get(1).map_or(false, |t| t.text == ":")) {
            return true;
        }
        self.typ("E-TYP-040", format!("`{callee}` takes one message, then named fields (`name: value`)"), tok, "one StringView argument", &format!("{} arguments", args.len()), callee, "LANG-06-01");
        for a in args {
            self.infer(Self::arg_expr(*a), env, None);
        }
        false
    }

    /// A log record's named fields, after its message (13; Q8, X-889, X-907): each typed left to right, each name
    /// once, each type Encodable (a view judged as what it views), so a secret is never a field at any depth. A `fail`
    /// has type `Never`, which stands where any type is expected (5.4): no value reaches the record (D-1921).
    pub(crate) fn log_fields(&mut self, args: &[N<'a>], env: &Env) {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for a in args {
            let ftok_ = a.direct_tokens()[0];
            let ft = self.infer(Self::arg_expr(*a), env, None);
            if seen.contains(&ftok_.text) {
                self.typ("E-TYP-040", format!("log field `{}` is given twice", ftok_.text), ftok_, "distinct field names", &ftok_.text, &ftok_.text, "LANG-06-01");
            }
            seen.insert(ftok_.text.clone());
            let ft = concrete(strip(&ft));
            let nothing = ft == never() && self.dc.is_core_type(&ft);
            if known(&ft) && !nothing && !(self.dc.encodable(&Self::log_field_owned(&ft)) && self.dc.proves_interface(&Self::log_field_owned(&ft), "Encodable")) {
                let shown = ft.show();
                self.rec(
                    "E-TYP-090",
                    format!("log field `{}: {shown}` is not Encodable; a secret, an authority, a loan, a resource, a closure, a future or a task is never a log field (13)", ftok_.text),
                    "LANG-13-04",
                    ftok_,
                    DeclChecker::typ_fields("Encodable", &shown, &ftok_.text),
                );
            }
        }
    }

    /// A log field's type as the record encodes it (13, Q8): a view encodes as the value it views, so a
    /// `StringView`, `BytesView` or `ListView[T]` field is judged as `String`, `Bytes` or `List[T]`.
    fn log_field_owned(t: &Type) -> Type {
        if let Type::Named(n) = t {
            if n.package.is_empty() {
                let owned = match n.name.as_str() {
                    "StringView" => Some("String"),
                    "BytesView" => Some("Bytes"),
                    "ListView" => Some("List"),
                    _ => None,
                };
                if let Some(o) = owned {
                    return named_args(o, n.args.clone());
                }
            }
        }
        t.clone()
    }

    /// The statement is a direct call of a function declared `@ignorable` (5.5, the prelude's aspect): the callee's
    /// declaring module resolved the name to the core aspect (`Sig::ignorable`; D-314), whatever it names here.
    pub fn ignorable_call(&self, e: N<'a>) -> bool {
        let Some(tok) = fortis_names::reading::call_name_token(e) else { return false };
        self.call_sigs.get(&(tok.line, tok.col)).map_or(false, |c| c.1)
    }

    /// `@ignorable` on a function whose result is linear is rejected (5.5, 11.8): a linear value is never dropped.
    pub fn check_ignorable(&mut self, sig: &Sig<'a>, label: &str) {
        let Some(tok) = sig.ignorable else { return };
        let mods = self.expanded_mods(sig);
        let what = if mods.contains("try") {
            "a `try` function's result is an Outcome".to_string()
        } else if mods.contains("async") {
            "an `async` function's result is a Future".to_string()
        } else if self.is_linear(&sig.ret) {
            format!("{} is linear", strip(&sig.ret).show())
        } else {
            return;
        };
        let actual = strip(&sig.ret).show();
        self.typ("E-TYP-150", format!("@ignorable on {label}: {what}, and a linear result can never be dropped (5.5)"), tok, "a non-linear result", &actual, "ignorable", "LANG-11-09");
    }
}

/// The rule of `Typer::one_error_declaration` over any module's records, so the query database's unit-by-unit
/// records get it too (D-2060).
pub fn one_error_declaration_in(records: &mut [fortis_diag::Record]) {
    let kind_of = |r: &fortis_diag::Record| r.correction.as_ref().and_then(|c| c.get("kind")).and_then(|k| k.as_str()).map(str::to_string);
    let mut order: Vec<usize> = (0..records.len()).filter(|&i| kind_of(&records[i]).as_deref() == Some("declare an error")).collect();
    order.sort_by_key(|&i| (records[i].line, records[i].column));
    let mut declared: BTreeMap<(String, String), String> = BTreeMap::new();
    for i in order {
        let edits = match records[i].correction.as_ref().and_then(|c| c.get("edits")) {
            Some(Json::Arr(e)) if e.len() == 2 => e.clone(),
            _ => continue,
        };
        let text = |e: &Json, k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let key = (text(&edits[0], "file"), text(&edits[0], "replacement"));
        let declaration = text(&edits[1], "replacement");
        match declared.get(&key) {
            None => {
                declared.insert(key, declaration);
            }
            Some(first) if *first == declaration => {
                records[i].correction = Some(crate::decls::correction("use the declared error", vec![edits[0].clone()]));
            }
            Some(_) => records[i].correction = None,
        }
    }
}

/// Two tuple, record or optional values of one shape whose integer parts differ join part by part, each by the hull of
/// the two intervals (6.3, 6.10), so that a branch's exact literal never stands for the other's (D-2570); an optional
/// part joins its present value, and `null` any optional, and a text literal joins text (6.6, 6.8; D-3052). None for
/// any other pair. checker/typer.py's `parts_hull`.
pub fn parts_hull(a: &Type, b: &Type) -> Option<Type> {
    fn part(x: &Type, y: &Type) -> Option<Type> {
        if x == y {
            return Some(x.clone());
        }
        if x.is_optional() || y.is_optional() {
            if *x == null_t() {
                return Some(if y.is_optional() { y.clone() } else { optional(y.clone()) });
            }
            if *y == null_t() {
                return Some(if x.is_optional() { x.clone() } else { optional(x.clone()) });
            }
            let inner = |t: &Type| match t {
                Type::Optional(i) => (**i).clone(),
                other => other.clone(),
            };
            return part(&inner(x), &inner(y)).map(optional);
        }
        if matches!(x, Type::Tuple(_) | Type::Record(_)) {
            return parts_hull(x, y);
        }
        if is_strlit(x) || is_strlit(y) {
            if is_strlit(x) && is_strlit(y) {
                return Some(Type::Named(crate::literals::strlit()));
            }
            let other = if is_strlit(x) { y } else { x };
            return (*other == string() || *other == string_view()).then(|| other.clone());
        }
        let (xb, yb) = (int_bounds(x)?, int_bounds(y)?);
        if core_name(x) != core_name(y) {
            return None;
        }
        let base = match x {
            Type::Refined { base, .. } => base.clone(),
            Type::Named(base) => base.clone(),
            _ => return None,
        };
        let (lo, hi) = (xb.0.min(yb.0), xb.1.max(yb.1));
        Some(if Some((lo, hi)) == int_types(&base.name) { Type::Named(base) } else { Type::Refined { base, lo: Some(lo), hi: Some(hi), kind: "range".into() } })
    }
    match (a, b) {
        (Type::Tuple(xs), Type::Tuple(ys)) if xs.len() == ys.len() => xs.iter().zip(ys).map(|(x, y)| part(x, y)).collect::<Option<Vec<_>>>().map(Type::Tuple),
        (Type::Record(xs), Type::Record(ys)) => {
            let mut xk: Vec<&String> = xs.iter().map(|(k, _)| k).collect();
            let mut yk: Vec<&String> = ys.iter().map(|(k, _)| k).collect();
            xk.sort();
            yk.sort();
            if xk != yk {
                return None;
            }
            xs.iter().map(|(k, x)| ys.iter().find(|(j, _)| j == k).and_then(|(_, y)| part(x, y)).map(|v| (k.clone(), v))).collect::<Option<Vec<_>>>().map(Type::Record)
        }
        _ if (a.is_optional() || b.is_optional()) && *a != null_t() && *b != null_t() => part(a, b),
        _ => None,
    }
}

/// Whether a type is a declared `fn` type: a function type of no lambda and not `dynamic` (8.4). An optional one, or
/// one inside a tuple or a record, is not: native code holds different closures there in no form (D-2573).
/// checker/typer.py's `declared_fn_in`.
fn declared_fn_in(t: &Type) -> bool {
    matches!(strip(t), Type::Fn { identity, dynamic, .. } if identity.is_empty() && !dynamic)
}

/// The lambdas' identities a type holds (8.4). checker/typer.py's `closure_ids_of`.
fn closure_ids_of(t: &Type, out: &mut BTreeSet<String>) {
    match strip(t) {
        Type::Fn { identity, dynamic, .. } => {
            if !identity.is_empty() && !dynamic {
                out.insert(identity.clone());
            }
        }
        Type::Optional(inner) => closure_ids_of(inner, out),
        Type::Tuple(items) => items.iter().for_each(|i| closure_ids_of(i, out)),
        Type::Record(fields) => fields.iter().for_each(|(_, v)| closure_ids_of(v, out)),
        Type::Named(n) => n.args.iter().for_each(|a| closure_ids_of(a, out)),
        _ => {}
    }
}
