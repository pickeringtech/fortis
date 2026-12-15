//! The `sqlite` binding's front end: one SQL statement checked against the visible models (LR 16.3; X-993, X-1406).
//!
//! The Python peer is `checker/sql_binding.py`; `tests/cases/data/blocks.json` holds both to the same records and
//! statements. The core is pure: the block's text segments, a type per hole, the visible tables and the expected
//! type go in; the statement the database runs (the text with each hole replaced by a placeholder, after a
//! `/*fortis.data …*/` header) or the first finding comes out, at a scalar offset in the text with one slot per
//! hole. Everything that is SQLite's own is one row of `DIALECTS`.
use fortis_diag::Json;
use std::collections::{BTreeMap, HashMap};

pub const CONTEXT: &str = "sqlite block";
const RAW_HINT: &str = "write it as a raw block (`RawQuery[R]` or `RawChange`), which runs with `RawSql`";
const TYPED_CONTEXT: &str = "a hole needs a typed context: compare it with a column, or `CAST(${x} AS INTEGER)`";
const NULL_CONTEXT: &str = "`NULL` needs a typed context: it may stand only where an optional value may";

pub struct Dialect {
    pub tag: &'static str,
    pub module: &'static str,
    pub functions: &'static [&'static str],
    /// SQLite gives NULL for a zero divisor; PostgreSQL raises an error.
    pub division_nullable: bool,
    /// SUM of an integer and AVG give PostgreSQL's numeric, which no column type holds.
    pub numeric_sums: bool,
    /// First keywords a block may not start with.
    pub raw_refused: &'static [&'static str],
}

impl Dialect {
    pub fn placeholder(&self, index: usize) -> String {
        if self.tag == "sqlite" { "?".into() } else { format!("${}", index + 1) }
    }
}

pub static DIALECTS: [Dialect; 2] = [
    Dialect {
        tag: "sqlite",
        module: "fortis.data.sqlite",
        functions: &["COUNT", "SUM", "TOTAL", "AVG", "MIN", "MAX", "COALESCE", "LOWER", "UPPER", "TRIM", "LENGTH", "ABS"],
        division_nullable: true,
        numeric_sums: false,
        raw_refused: &["PRAGMA", "ATTACH", "DETACH", "VACUUM", "BEGIN", "COMMIT", "END", "ROLLBACK", "SAVEPOINT", "RELEASE"],
    },
    // The PostgreSQL row (design-blocks B.4, design-data 1.7): installed by fortis.data.postgres when its adapter
    // ships; until then no module installs it, so a `postgres` block is E-EMB-001 in a program.
    Dialect {
        tag: "postgres",
        module: "fortis.data.postgres",
        functions: &["COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "LOWER", "UPPER", "TRIM", "LENGTH", "ABS"],
        division_nullable: false,
        numeric_sums: true,
        raw_refused: &[
            "BEGIN", "COMMIT", "END", "ROLLBACK", "SAVEPOINT", "RELEASE", "START", "SET", "RESET", "LISTEN", "UNLISTEN",
            "NOTIFY", "COPY", "PREPARE", "DEALLOCATE", "DISCARD", "LOCK", "VACUUM",
        ],
    },
];

/// The tags a later portable form keeps free (the owner's decision of 9 December).
pub const RESERVED_TAGS: &[&str] = &["sql"];

pub fn dialect(tag: &str) -> Option<&'static Dialect> {
    DIALECTS.iter().find(|d| d.tag == tag)
}

const AGGREGATES: &[&str] = &["COUNT", "SUM", "TOTAL", "AVG", "MIN", "MAX"];

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub code: String,
    pub message: String,
    /// A scalar offset in the slot text, or None for the block itself.
    pub offset: Option<usize>,
    pub fields: BTreeMap<String, Json>,
    pub status: String,
}

type R<T> = Result<T, Finding>;

fn finding(code: &str, message: String, offset: Option<usize>, fields: Vec<(&str, Json)>) -> Finding {
    Finding {
        code: code.into(),
        message,
        offset,
        fields: fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        status: String::new(),
    }
}

fn bad<T>(code: &str, message: String, at: usize, fields: Vec<(&str, Json)>) -> R<T> {
    Err(finding(code, message, Some(at), fields))
}

fn s(text: &str) -> Json {
    Json::str(text)
}

fn list(items: &[String]) -> Json {
    Json::Arr(items.iter().map(|i| Json::str(i.clone())).collect())
}

fn refinement(message: String, at: Option<usize>, required: String, proved: String, violated: bool) -> Finding {
    let mut f = finding(
        "E-REF-001",
        message,
        at,
        vec![("required_range", s(&required)), ("proved_interval", s(&proved)), ("widening_point", s(""))],
    );
    f.status = if violated { "violated" } else { "unproved" }.into();
    f
}

// ---- types -----------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeKind {
    Plain,
    Nominal,
    Enum,
    Password,
    Unsupported,
}

/// A column, hole or expression type. `ident` is its identity: a builtin's name, or a newtype's or enum's.
#[derive(Clone, Debug, PartialEq)]
pub struct SqlType {
    pub ident: String,
    /// Int, Float, Bool, String; empty for an unsupported type.
    pub base: String,
    pub kind: TypeKind,
    /// Refinement bounds: the value of an integer, the scalar count of a String.
    pub lo: Option<i128>,
    pub hi: Option<i128>,
    pub variants: Vec<String>,
    /// A newtype's or enum's declaration, when the checker knows it: two types of one name stay apart.
    pub key: String,
}

fn integer_range(name: &str) -> Option<(i128, i128)> {
    Some(match name {
        "Int" | "Int64" => (-(1i128 << 63), (1i128 << 63) - 1),
        "Int32" => (-(1i128 << 31), (1i128 << 31) - 1),
        "Int16" => (-(1i128 << 15), (1i128 << 15) - 1),
        "Int8" => (-128, 127),
        "UInt64" => (0, (1i128 << 64) - 1),
        "UInt32" => (0, (1i128 << 32) - 1),
        "UInt16" => (0, 65535),
        "UInt8" => (0, 255),
        _ => return None,
    })
}

impl SqlType {
    pub fn plain(ident: &str, base: &str) -> SqlType {
        SqlType { ident: ident.into(), base: base.into(), kind: TypeKind::Plain, lo: None, hi: None, variants: vec![], key: String::new() }
    }
    pub fn unsupported(ident: &str) -> SqlType {
        SqlType { ident: ident.into(), base: String::new(), kind: TypeKind::Unsupported, lo: None, hi: None, variants: vec![], key: String::new() }
    }
    pub fn identity(&self) -> &str {
        if self.key.is_empty() { &self.ident } else { &self.key }
    }
    fn int(lo: Option<i128>, hi: Option<i128>) -> SqlType {
        SqlType { lo, hi, ..SqlType::plain("Int", "Int") }
    }
    pub fn show(&self) -> String {
        if self.kind != TypeKind::Plain || (self.lo.is_none() && self.hi.is_none()) {
            return self.ident.clone();
        }
        let bounds = format!(
            "{}..{}",
            self.lo.map(|v| v.to_string()).unwrap_or_default(),
            self.hi.map(|v| v.to_string()).unwrap_or_default()
        );
        if self.base == "String" {
            format!("{}<scalars: {bounds}>", self.ident)
        } else {
            format!("{}<{bounds}>", self.ident)
        }
    }
    /// The interval a value of this type lies in: its refinement within its representation's range.
    pub fn bounds(&self) -> (Option<i128>, Option<i128>) {
        let mut natural = if self.kind == TypeKind::Plain {
            integer_range(&self.ident).map(|(a, b)| (Some(a), Some(b))).unwrap_or((None, None))
        } else {
            (None, None)
        };
        if self.base == "String" {
            natural = (Some(0), None);
        }
        (self.lo.or(natural.0), self.hi.or(natural.1))
    }
    /// Refinements and newtypes dropped, as arithmetic does.
    pub fn dropped(&self) -> SqlType {
        SqlType::plain(if self.base == "Int" { "Int" } else { &self.base }, &self.base)
    }
    fn is_enum(&self) -> bool {
        self.kind == TypeKind::Enum
    }
}

fn float() -> SqlType {
    SqlType::plain("Float", "Float")
}
fn boolean() -> SqlType {
    SqlType::plain("Bool", "Bool")
}
fn string() -> SqlType {
    SqlType::plain("String", "String")
}
fn count_type() -> SqlType {
    SqlType::int(Some(0), None)
}

pub fn admitted(t: &SqlType) -> bool {
    matches!(t.kind, TypeKind::Plain | TypeKind::Nominal | TypeKind::Enum) && matches!(t.base.as_str(), "Int" | "Float" | "Bool" | "String")
}

pub fn hint(t: &SqlType, nullable: bool) -> String {
    format!("{}{}", t.base, if nullable { "?" } else { "" })
}

pub fn show(t: &SqlType, nullable: bool) -> String {
    format!("{}{}", t.show(), if nullable { "?" } else { "" })
}

type Bounds = (Option<i128>, Option<i128>);

fn within(inner: Bounds, outer: Bounds) -> bool {
    let ((a, b), (c, d)) = (inner, outer);
    (c.is_none() || a.is_some_and(|a| a >= c.unwrap())) && (d.is_none() || b.is_some_and(|b| b <= d.unwrap()))
}

fn disjoint(inner: Bounds, outer: Bounds) -> bool {
    let ((a, b), (c, d)) = (inner, outer);
    matches!((b, c), (Some(b), Some(c)) if b < c) || matches!((a, d), (Some(a), Some(d)) if a > d)
}

fn interval(b: Bounds) -> String {
    match b {
        (None, None) => "?".into(),
        (lo, hi) => format!(
            "[{}, {}]",
            lo.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            hi.map(|v| v.to_string()).unwrap_or_else(|| "?".into())
        ),
    }
}

/// A type spelling, with the named types a table or test declares, to (type, optional).
pub fn parse_type(text: &str, named: &BTreeMap<String, Json>) -> (SqlType, bool) {
    let mut text = text.trim().to_string();
    let optional = text.ends_with('?');
    if optional {
        text = text[..text.len() - 1].trim().to_string();
        if text.ends_with('?') {
            return (SqlType::unsupported(&text), true);
        }
    }
    if let Some(d) = named.get(&text) {
        let kind = d.get("kind").and_then(|k| k.as_str()).unwrap_or("nominal");
        return match kind {
            "enum" => (
                SqlType {
                    kind: TypeKind::Enum,
                    variants: d.get("variants").and_then(|v| v.as_arr()).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default(),
                    ..SqlType::plain(&text, "String")
                },
                optional,
            ),
            "password" => (SqlType { kind: TypeKind::Password, ..SqlType::plain(&text, "String") }, optional),
            "unsupported" => (SqlType::unsupported(&text), optional),
            _ => {
                let (inner, inner_optional) = parse_type(d.get("type").and_then(|t| t.as_str()).unwrap_or(""), named);
                if inner_optional || !matches!(inner.kind, TypeKind::Plain | TypeKind::Nominal) {
                    return (SqlType::unsupported(&text), optional);
                }
                let (lo, hi) = if inner.base == "Int" { inner.bounds() } else { (inner.lo, inner.hi) };
                (SqlType { kind: TypeKind::Nominal, lo, hi, ..SqlType::plain(&text, &inner.base) }, optional)
            }
        };
    }
    // Name<lo..hi>, Name<lo..<hi>, String<scalars: lo..hi>
    let (name, refined) = match text.find('<') {
        Some(at) if text.ends_with('>') => (text[..at].trim().to_string(), Some(text[at + 1..text.len() - 1].to_string())),
        _ => (text.clone(), None),
    };
    let name = match name.as_str() {
        "Int64" => "Int".to_string(),
        "UInt" => "UInt64".to_string(),
        "Byte" => "UInt8".to_string(),
        _ => name,
    };
    let builtin = integer_range(&name).is_some() || matches!(name.as_str(), "Float" | "Bool" | "String" | "StringView");
    if !builtin || !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return (SqlType::unsupported(&text), optional);
    }
    let base = if integer_range(&name).is_some() { "Int" } else if name == "StringView" { "String" } else { name.as_str() }.to_string();
    let Some(inside) = refined else {
        // a view binds and compares as the String it shows
        let key = if name == "StringView" { "String".to_string() } else { String::new() };
        return (SqlType { key, ..SqlType::plain(&name, &base) }, optional);
    };
    let mut inside = inside.trim().to_string();
    let scalars = inside.starts_with("scalars:");
    if scalars {
        inside = inside["scalars:".len()..].trim().to_string();
    }
    if scalars != (base == "String") || !matches!(base.as_str(), "Int" | "String") {
        return (SqlType::unsupported(&text), optional);
    }
    let Some(dots) = inside.find("..") else {
        return (SqlType::unsupported(&text), optional);
    };
    let low = inside[..dots].trim();
    let mut high = inside[dots + 2..].trim();
    let exclusive = high.starts_with('<');
    if exclusive {
        high = high[1..].trim();
    }
    let number = |t: &str| -> Result<Option<i128>, ()> {
        if t.is_empty() {
            return Ok(None);
        }
        let digits = t.strip_prefix('-').unwrap_or(t);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(());
        }
        t.parse::<i128>().map(Some).map_err(|_| ())
    };
    let (Ok(lo), Ok(mut hi)) = (number(low), number(high)) else {
        return (SqlType::unsupported(&text), optional);
    };
    if exclusive {
        hi = hi.map(|h| h - 1);
    }
    (SqlType { lo, hi, ..SqlType::plain(&name, &base) }, optional)
}

// ---- schema and rows -------------------------------------------------------------------------------------------

pub fn storage_name(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii() {
            if i > 0 && c.is_ascii_uppercase() {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Column {
    /// The model's field.
    pub name: String,
    pub ty: SqlType,
    pub nullable: bool,
    pub key: bool,
    pub generated: bool,
    pub default: bool,
}

impl Column {
    pub fn storage(&self) -> String {
        storage_name(&self.name)
    }
}

#[derive(Clone, Debug)]
pub struct Table {
    /// The model's `table:`.
    pub name: String,
    pub model: String,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: SqlType,
    pub nullable: bool,
    pub init: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Model,
    Class,
    Scalar,
    Other,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub kind: RowKind,
    pub name: String,
    pub fields: Vec<Field>,
    /// A scalar row's type.
    pub ty: Option<SqlType>,
    pub nullable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpectedKind {
    None,
    Query,
    Change,
    Returning,
    RawQuery,
    RawChange,
    Other,
}

#[derive(Clone, Debug)]
pub struct Expected {
    pub kind: ExpectedKind,
    pub show: String,
    pub row: Option<Row>,
}

// ---- lexer -----------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TK {
    Word,
    QName,
    BqName,
    Str,
    Int,
    Real,
    Hole,
    Param,
    Op,
    Blob,
    Eof,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: TK,
    text: String,
    start: usize,
    int: i128,
    real: f64,
    value: String,
    hole: usize,
}

impl Tok {
    fn new(kind: TK, text: String, start: usize) -> Tok {
        Tok { kind, text, start, int: 0, real: 0.0, value: String::new(), hole: 0 }
    }
    fn upper(&self) -> Option<String> {
        (self.kind == TK::Word).then(|| self.text.to_ascii_uppercase())
    }
    fn is_word(&self, words: &[&str]) -> bool {
        self.kind == TK::Word && words.iter().any(|w| self.text.eq_ignore_ascii_case(w))
    }
    fn is_op(&self, op: &str) -> bool {
        self.kind == TK::Op && self.text == op
    }
}

const OPERATORS: &[&str] = &[
    "->>", "||", "<=", ">=", "<>", "!=", "==", "<<", ">>", "->", "::", "=", "<", ">", "+", "-", "*", "/", "%", "&", "|", "~", "(", ")",
    ",", ".", ";",
];

/// The block's text with one U+FFFF per hole, and the offsets those slots stand at.
pub fn slot_text(segments: &[String]) -> (Vec<char>, BTreeMap<usize, usize>) {
    let mut chars = vec![];
    let mut slots = BTreeMap::new();
    for (i, seg) in segments.iter().enumerate() {
        chars.extend(seg.chars());
        if i + 1 < segments.len() {
            slots.insert(chars.len(), i);
            chars.push('\u{ffff}');
        }
    }
    (chars, slots)
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn lex(text: &[char], slots: &BTreeMap<usize, usize>) -> R<Vec<Tok>> {
    let n = text.len();
    let mut toks = vec![];
    let mut i = 0;
    let inside = |start: usize, end: usize, what: &str| -> R<()> {
        if let Some((&j, _)) = slots.range(start..end.max(start)).next() {
            return bad("E-EMB-003", format!("a hole cannot stand inside {what}"), j, vec![]);
        }
        Ok(())
    };
    let starts = |at: usize, s: &str| -> bool {
        let s: Vec<char> = s.chars().collect();
        at + s.len() <= n && text[at..at + s.len()] == s[..]
    };
    while i < n {
        let c = text[i];
        if slots.contains_key(&i) {
            if i > 0 && (word_char(text[i - 1]) || text[i - 1] == '$') && !slots.contains_key(&(i - 1)) {
                return bad("E-EMB-003", "a hole cannot form part of a name or a number".into(), i, vec![]);
            }
            if i + 1 < n && word_char(text[i + 1]) && !slots.contains_key(&(i + 1)) {
                return bad("E-EMB-003", "a hole cannot form part of a name or a number".into(), i, vec![]);
            }
            let mut t = Tok::new(TK::Hole, "${…}".into(), i);
            t.hole = slots[&i];
            toks.push(t);
            i += 1;
        } else if matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c') {
            i += 1;
        } else if starts(i, "--") {
            let end = (i..n).find(|&j| text[j] == '\n').unwrap_or(n);
            inside(i, end, "a comment")?;
            i = end;
        } else if starts(i, "/*") {
            let end = (i + 2..n.saturating_sub(1)).find(|&j| text[j] == '*' && text[j + 1] == '/');
            match end {
                None => {
                    inside(i, n, "a comment")?;
                    return bad("E-EMB-002", "a comment is not closed".into(), i, vec![("construct", s("comment"))]);
                }
                Some(end) => {
                    inside(i, end + 2, "a comment")?;
                    i = end + 2;
                }
            }
        } else if matches!(c, '\'' | '"' | '`' | '[') {
            let close = match c {
                '[' => ']',
                other => other,
            };
            let mut j = i + 1;
            let mut value = String::new();
            loop {
                if j >= n {
                    let what = if c == '\'' { "a string literal" } else { "a quoted name" };
                    inside(i, n, what)?;
                    return bad(
                        "E-EMB-002",
                        format!("{} is not closed", &what[2..]),
                        i,
                        vec![("construct", s(if c == '\'' { "string" } else { "name" }))],
                    );
                }
                if text[j] == close {
                    if close != ']' && j + 1 < n && text[j + 1] == close {
                        value.push(close);
                        j += 2;
                        continue;
                    }
                    break;
                }
                value.push(text[j]);
                j += 1;
            }
            inside(i, j + 1, if c == '\'' { "a string literal" } else { "a quoted name" })?;
            let kind = match c {
                '\'' => TK::Str,
                '"' => TK::QName,
                _ => TK::BqName,
            };
            let mut t = Tok::new(kind, text[i..j + 1].iter().collect(), i);
            t.value = value;
            toks.push(t);
            i = j + 1;
        } else if (c == 'x' || c == 'X') && i + 1 < n && text[i + 1] == '\'' {
            let j = (i + 2..n).find(|&j| text[j] == '\'').unwrap_or(n - 1);
            inside(i, j + 1, "a string literal")?;
            toks.push(Tok::new(TK::Blob, text[i..j + 1].iter().collect(), i));
            i = j + 1;
        } else if c.is_ascii_digit() || (c == '.' && i + 1 < n && text[i + 1].is_ascii_digit()) {
            let mut end = i;
            let mut hex = false;
            if c == '0' && i + 2 < n + 0 && i + 1 < n && (text[i + 1] == 'x' || text[i + 1] == 'X') && i + 2 < n && text[i + 2].is_ascii_hexdigit() {
                end = i + 2;
                while end < n && text[end].is_ascii_hexdigit() {
                    end += 1;
                }
                hex = true;
            } else {
                while end < n && text[end].is_ascii_digit() {
                    end += 1;
                }
                if end < n && text[end] == '.' {
                    end += 1;
                    while end < n && text[end].is_ascii_digit() {
                        end += 1;
                    }
                }
                if end < n && (text[end] == 'e' || text[end] == 'E') {
                    let mut k = end + 1;
                    if k < n && (text[k] == '+' || text[k] == '-') {
                        k += 1;
                    }
                    if k < n && text[k].is_ascii_digit() {
                        while k < n && text[k].is_ascii_digit() {
                            k += 1;
                        }
                        end = k;
                    }
                }
            }
            if end < n && word_char(text[end]) && !slots.contains_key(&end) {
                return bad("E-EMB-002", "a malformed number".into(), i, vec![("construct", s("number"))]);
            }
            let word: String = text[i..end].iter().collect();
            let digits_only = !hex && word.chars().all(|c| c.is_ascii_digit());
            let value: Option<u128> = if hex {
                u128::from_str_radix(&word[2..], 16).ok().or(Some(u128::MAX))
            } else if digits_only {
                word.parse::<u128>().ok().or(Some(u128::MAX))
            } else {
                None
            };
            match value {
                Some(v) if v < (1u128 << 63) => {
                    let mut t = Tok::new(TK::Int, word, i);
                    t.int = v as i128;
                    toks.push(t);
                }
                _ => {
                    // SQLite reads an integer past Int64 as a real (a hexadecimal one is refused when run)
                    let real = if hex { value.map(|v| v as f64).unwrap_or(f64::INFINITY) } else { word.parse::<f64>().unwrap_or(f64::INFINITY) };
                    let mut t = Tok::new(TK::Real, word, i);
                    t.real = real;
                    toks.push(t);
                }
            }
            i = end;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut j = i + 1;
            while j < n && (word_char(text[j]) || text[j] == '$') {
                j += 1;
            }
            toks.push(Tok::new(TK::Word, text[i..j].iter().collect(), i));
            i = j;
        } else if c == '?' || (matches!(c, ':' | '@' | '$') && i + 1 < n && (text[i + 1].is_ascii_alphabetic() || text[i + 1] == '_')) {
            let mut j = i + 1;
            while j < n && (word_char(text[j]) || text[j] == '$') {
                j += 1;
            }
            toks.push(Tok::new(TK::Param, text[i..j].iter().collect(), i));
            i = j;
        } else {
            let Some(op) = OPERATORS.iter().find(|o| starts(i, o)) else {
                return bad("E-EMB-002", format!("an unexpected character `{c}`"), i, vec![("construct", s(&c.to_string()))]);
            };
            toks.push(Tok::new(TK::Op, op.to_string(), i));
            i += op.len();
        }
    }
    toks.push(Tok::new(TK::Eof, String::new(), n));
    Ok(toks)
}

// ---- syntax tree -----------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NK {
    Lit,
    Null,
    Bool,
    Hole,
    Col,
    Unary,
    Binary,
    Like,
    In,
    Between,
    Is,
    Case,
    Cast,
    Call,
    Paren,
}

#[derive(Clone, Debug)]
struct Node {
    kind: NK,
    at: usize,
    args: Vec<Node>,
    /// The operator; a literal's kind (int, real, str); a cast's target; `*` in COUNT(*).
    op: String,
    int: i128,
    real: f64,
    text: String,
    truth: bool,
    hole: usize,
    /// A column's name, a function's name, a number's spelling.
    name: String,
    qualifier: String,
    quoted: bool,
    negated: bool,
    distinct: bool,
    /// A column's name offset.
    name_at: usize,
    case: Option<Box<CaseParts>>,
}

#[derive(Clone, Debug)]
struct CaseParts {
    base: Option<Node>,
    arms: Vec<(Node, Node)>,
    otherwise: Option<Node>,
}

impl Node {
    fn new(kind: NK, at: usize) -> Node {
        Node {
            kind,
            at,
            args: vec![],
            op: String::new(),
            int: 0,
            real: 0.0,
            text: String::new(),
            truth: false,
            hole: 0,
            name: String::new(),
            qualifier: String::new(),
            quoted: false,
            negated: false,
            distinct: false,
            name_at: 0,
            case: None,
        }
    }
    fn with(kind: NK, at: usize, args: Vec<Node>, op: &str) -> Node {
        Node { args, op: op.into(), ..Node::new(kind, at) }
    }
}

#[derive(Clone, Debug)]
struct ResultColumn {
    at: usize,
    expr: Option<Node>,
    star: bool,
    qualifier: String,
    alias: String,
    alias_at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Join {
    From,
    Inner,
    Left,
}

#[derive(Clone, Debug)]
struct TableRef {
    name: String,
    at: usize,
    alias: String,
    join: Join,
    on: Option<Node>,
    table: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SK {
    Select,
    Insert,
    Update,
    Delete,
}

#[derive(Clone, Debug)]
struct Statement {
    kind: SK,
    columns: Vec<ResultColumn>,
    tables: Vec<TableRef>,
    where_: Option<Node>,
    group: Vec<Node>,
    having: Option<Node>,
    order: Vec<Node>,
    limit: Option<Node>,
    offset: Option<Node>,
    /// INSERT's column names and offsets.
    names: Vec<(String, usize)>,
    /// UPDATE's assignments.
    sets: Vec<(String, usize, Node)>,
    rows: Vec<Vec<Node>>,
    returning: bool,
}

const CLAUSE_WORDS: &[&str] = &[
    "FROM", "WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "OFFSET", "JOIN", "INNER", "LEFT", "ON", "AS", "SET", "VALUES", "RETURNING", "AND",
    "OR", "NOT", "IS", "IN", "LIKE", "BETWEEN", "CASE", "WHEN", "THEN", "ELSE", "END", "NULL", "TRUE", "FALSE", "CAST", "DISTINCT", "ASC",
    "DESC", "NULLS", "INTO", "SELECT", "INSERT", "UPDATE", "DELETE", "BY", "OUTER", "FIRST", "LAST",
];

fn other_word(u: &str) -> Option<&'static str> {
    Some(match u {
        "UNION" => "`UNION`",
        "INTERSECT" => "`INTERSECT`",
        "EXCEPT" => "`EXCEPT`",
        "GLOB" => "`GLOB`",
        "REGEXP" => "`REGEXP`",
        "MATCH" => "`MATCH`",
        "ESCAPE" => "`ESCAPE`",
        "COLLATE" => "`COLLATE`",
        "ISNULL" => "`ISNULL`",
        "NOTNULL" => "`NOTNULL`",
        "EXISTS" => "`EXISTS`",
        "WINDOW" | "OVER" => "a window function",
        "FILTER" => "`FILTER`",
        "USING" | "NATURAL" | "CROSS" | "RIGHT" | "FULL" => "another join form",
        "INDEXED" => "`INDEXED BY`",
        "RAISE" => "`RAISE`",
        "ILIKE" => "`ILIKE`",
        _ => return None,
    })
}

const CONSTANT_WORDS: &[&str] = &["CURRENT_TIME", "CURRENT_DATE", "CURRENT_TIMESTAMP"];

fn clause_word(t: &Tok) -> bool {
    t.kind == TK::Word && CLAUSE_WORDS.iter().any(|w| t.text.eq_ignore_ascii_case(w))
}

fn semicolon<T>(t: &Tok) -> R<T> {
    bad("E-EMB-002", "a block holds one statement, with no `;`".into(), t.start, vec![("construct", s(";"))])
}

fn refused_first_word(t: &Tok, dialect: &Dialect) -> R<()> {
    if let Some(u) = t.upper() {
        if dialect.raw_refused.contains(&u.as_str()) {
            return bad(
                "E-EMB-002",
                format!("`{u}` cannot run in a block: the data kit manages connections, transactions and the database's settings"),
                t.start,
                vec![("construct", s(&u))],
            );
        }
    }
    Ok(())
}

struct Parser<'d> {
    toks: Vec<Tok>,
    i: usize,
    dialect: &'d Dialect,
}

impl<'d> Parser<'d> {
    fn tok(&self) -> &Tok {
        &self.toks[self.i]
    }
    fn peek(&self, k: usize) -> &Tok {
        &self.toks[(self.i + k).min(self.toks.len() - 1)]
    }
    fn word(&self, words: &[&str]) -> bool {
        self.tok().is_word(words)
    }
    fn take(&mut self, words: &[&str]) -> Option<Tok> {
        if self.word(words) {
            let t = self.tok().clone();
            self.i += 1;
            return Some(t);
        }
        None
    }
    fn take_op(&mut self, op: &str) -> Option<Tok> {
        if self.tok().is_op(op) {
            let t = self.tok().clone();
            self.i += 1;
            return Some(t);
        }
        None
    }
    fn found(t: &Tok) -> String {
        match t.kind {
            TK::Eof => "the end of the statement".into(),
            TK::Hole => "a hole".into(),
            _ => format!("`{}`", t.text),
        }
    }
    fn unsupported<T>(&self, construct: &str, at: usize) -> R<T> {
        bad(
            "E-EMB-002",
            format!("{construct} is outside the {} binding: {RAW_HINT}", self.dialect.tag),
            at,
            vec![("construct", s(&construct.replace('`', "")))],
        )
    }
    /// Refuse a token the inventory does not have, naming its construct.
    fn other(&self, t: &Tok) -> R<()> {
        match t.kind {
            TK::Param => {
                return bad(
                    "E-EMB-002",
                    format!("a parameter written by hand (`{}`): write `${{value}}`", t.text),
                    t.start,
                    vec![("construct", s("parameter"))],
                )
            }
            TK::BqName => return self.unsupported("a name in backticks or brackets", t.start),
            TK::Blob => return self.unsupported("a blob literal", t.start),
            TK::Op => match t.text.as_str() {
                ";" => return semicolon(t),
                "->" | "->>" => return self.unsupported("a JSON operator", t.start),
                "::" => return self.unsupported("a `::` cast", t.start),
                "&" | "|" | "~" | "<<" | ">>" => return self.unsupported(&format!("the bitwise operator `{}`", t.text), t.start),
                _ => {}
            },
            TK::Word => {
                let u = t.upper().unwrap();
                if let Some(w) = other_word(&u) {
                    return self.unsupported(w, t.start);
                }
                if u == "WITH" {
                    return self.unsupported("`WITH`", t.start);
                }
                if CONSTANT_WORDS.contains(&u.as_str()) {
                    return self.unsupported(&format!("`{u}`"), t.start);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn expect_word(&mut self, what: &str, words: &[&str]) -> R<Tok> {
        if let Some(t) = self.take(words) {
            return Ok(t);
        }
        self.expect_failed(what)
    }
    fn expect_op(&mut self, what: &str, op: &str) -> R<Tok> {
        if let Some(t) = self.take_op(op) {
            return Ok(t);
        }
        self.expect_failed(what)
    }
    fn expect_failed<T>(&self, what: &str) -> R<T> {
        let t = self.tok().clone();
        self.other(&t)?;
        if t.kind == TK::Hole && (what.starts_with("a name") || what.starts_with("a table") || what.starts_with("a column")) {
            return bad("E-EMB-003", "a hole cannot stand where a name or keyword must".into(), t.start, vec![]);
        }
        bad("E-EMB-002", format!("expected {what}, found {}", Self::found(&t)), t.start, vec![("construct", s(&t.text))])
    }
    fn name(&mut self, what: &str) -> R<(String, usize, bool)> {
        let t = self.tok().clone();
        if t.kind == TK::Word && !clause_word(&t) {
            self.i += 1;
            return Ok((t.text, t.start, false));
        }
        if t.kind == TK::QName {
            self.i += 1;
            return Ok((t.value, t.start, true));
        }
        if t.kind == TK::Hole {
            return bad("E-EMB-003", "a hole cannot stand where a name or keyword must".into(), t.start, vec![]);
        }
        self.other(&t)?;
        bad("E-EMB-002", format!("expected {what}, found {}", Self::found(&t)), t.start, vec![("construct", s(&t.text))])
    }

    // -- statements
    fn statement(&mut self) -> R<Statement> {
        let t = self.tok().clone();
        if t.kind == TK::Eof {
            return bad("E-EMB-002", "a block needs one statement".into(), t.start, vec![("construct", s("empty"))]);
        }
        let st = if self.word(&["SELECT"]) {
            self.select()?
        } else if self.word(&["INSERT"]) {
            self.insert()?
        } else if self.word(&["UPDATE"]) {
            self.update()?
        } else if self.word(&["DELETE"]) {
            self.delete()?
        } else {
            self.other(&t)?;
            refused_first_word(&t, self.dialect)?;
            if t.is_word(&["REPLACE"]) {
                return self.unsupported("`REPLACE`", t.start);
            }
            if t.is_word(&["VALUES"]) {
                return self.unsupported("a `VALUES` statement", t.start);
            }
            let construct = if t.kind == TK::Word { format!("`{}`", t.text.to_ascii_uppercase()) } else { Self::found(&t) };
            return bad(
                "E-EMB-002",
                format!(
                    "{construct} is outside the {} binding, which takes one SELECT, INSERT, UPDATE or DELETE: {RAW_HINT}",
                    self.dialect.tag
                ),
                t.start,
                vec![("construct", s(&if t.kind == TK::Word { t.text.to_ascii_uppercase() } else { t.text.clone() }))],
            );
        };
        if self.tok().kind != TK::Eof {
            let t = self.tok().clone();
            self.other(&t)?;
            return bad(
                "E-EMB-002",
                format!("expected the end of the statement, found {}", Self::found(&t)),
                t.start,
                vec![("construct", s(&t.text))],
            );
        }
        Ok(st)
    }

    fn alias_follows(&self) -> bool {
        let t = self.tok();
        matches!(t.kind, TK::Word | TK::QName)
            && !(t.kind == TK::Word && (clause_word(t) || other_word(&t.text.to_ascii_uppercase()).is_some() || t.is_word(&["WITH"])))
    }

    fn result_columns(&mut self, st: &mut Statement) -> R<()> {
        loop {
            let at = self.tok().start;
            if self.take_op("*").is_some() {
                st.columns.push(ResultColumn { at, expr: None, star: true, qualifier: String::new(), alias: String::new(), alias_at: 0 });
            } else if matches!(self.tok().kind, TK::Word | TK::QName) && self.peek(1).is_op(".") && self.peek(2).is_op("*") {
                let (qualifier, _, _) = self.name("a table")?;
                self.i += 2;
                st.columns.push(ResultColumn { at, expr: None, star: true, qualifier, alias: String::new(), alias_at: 0 });
            } else {
                let expr = self.expr()?;
                let mut rc = ResultColumn { at, expr: Some(expr), star: false, qualifier: String::new(), alias: String::new(), alias_at: 0 };
                if self.take(&["AS"]).is_some() {
                    rc.alias_at = self.tok().start;
                    rc.alias = self.name("a column alias")?.0;
                } else if self.alias_follows() {
                    rc.alias_at = self.tok().start;
                    rc.alias = self.name("a column alias")?.0;
                }
                st.columns.push(rc);
            }
            if self.take_op(",").is_none() {
                return Ok(());
            }
        }
    }

    fn table(&mut self, join: Join) -> R<TableRef> {
        if let Some(open) = self.take_op("(") {
            if self.word(&["SELECT"]) {
                return self.unsupported("a subquery", open.start);
            }
            return self.unsupported("a parenthesised join", open.start);
        }
        let (name, at, _) = self.name("a table")?;
        if self.tok().is_op(".") {
            return self.unsupported("a schema-qualified table", self.tok().start);
        }
        if self.tok().is_op("(") {
            return self.unsupported("a table-valued function", self.tok().start);
        }
        let mut r = TableRef { name, at, alias: String::new(), join, on: None, table: 0 };
        if self.take(&["AS"]).is_some() {
            r.alias = self.name("a table alias")?.0;
        } else if self.alias_follows() {
            r.alias = self.name("a table alias")?.0;
        }
        if self.word(&["INDEXED"]) || (self.word(&["NOT"]) && self.peek(1).is_word(&["INDEXED"])) {
            return self.unsupported("`INDEXED BY`", self.tok().start);
        }
        Ok(r)
    }

    fn empty(kind: SK) -> Statement {
        Statement {
            kind,
            columns: vec![],
            tables: vec![],
            where_: None,
            group: vec![],
            having: None,
            order: vec![],
            limit: None,
            offset: None,
            names: vec![],
            sets: vec![],
            rows: vec![],
            returning: false,
        }
    }

    fn select(&mut self) -> R<Statement> {
        let mut st = Self::empty(SK::Select);
        self.i += 1;
        if self.take(&["DISTINCT"]).is_none() && self.word(&["ALL"]) {
            return self.unsupported("`SELECT ALL`", self.tok().start);
        }
        self.result_columns(&mut st)?;
        self.expect_word("`FROM`", &["FROM"])?;
        st.tables.push(self.table(Join::From)?);
        loop {
            if self.tok().is_op(",") {
                return self.unsupported("another join form", self.tok().start);
            }
            let kind = if self.take(&["JOIN"]).is_some() {
                Join::Inner
            } else if self.take(&["INNER"]).is_some() {
                self.expect_word("`JOIN`", &["JOIN"])?;
                Join::Inner
            } else if self.take(&["LEFT"]).is_some() {
                self.take(&["OUTER"]);
                self.expect_word("`JOIN`", &["JOIN"])?;
                Join::Left
            } else {
                break;
            };
            let mut r = self.table(kind)?;
            if self.word(&["USING"]) {
                return self.unsupported("another join form", self.tok().start);
            }
            self.expect_word("`ON`", &["ON"])?;
            r.on = Some(self.expr()?);
            st.tables.push(r);
        }
        if self.take(&["WHERE"]).is_some() {
            st.where_ = Some(self.expr()?);
        }
        if self.take(&["GROUP"]).is_some() {
            self.expect_word("`BY`", &["BY"])?;
            st.group.push(self.expr()?);
            while self.take_op(",").is_some() {
                st.group.push(self.expr()?);
            }
            if self.take(&["HAVING"]).is_some() {
                st.having = Some(self.expr()?);
            }
        } else if self.word(&["HAVING"]) {
            return bad("E-EMB-002", "`HAVING` needs `GROUP BY`".into(), self.tok().start, vec![("construct", s("HAVING"))]);
        }
        if self.word(&["WINDOW"]) {
            return self.unsupported("a window function", self.tok().start);
        }
        if self.word(&["UNION", "INTERSECT", "EXCEPT"]) {
            let t = self.tok().clone();
            self.other(&t)?;
        }
        if self.take(&["ORDER"]).is_some() {
            self.expect_word("`BY`", &["BY"])?;
            loop {
                let at = self.tok().start;
                if self.tok().kind == TK::Int {
                    return bad("E-EMB-002", "a column position in `ORDER BY`: name the column".into(), at, vec![("construct", s("position"))]);
                }
                let e = self.expr()?;
                if self.take(&["ASC"]).is_none() {
                    self.take(&["DESC"]);
                }
                if self.take(&["NULLS"]).is_some() {
                    self.expect_word("`FIRST` or `LAST`", &["FIRST", "LAST"])?;
                }
                st.order.push(e);
                if self.take_op(",").is_none() {
                    break;
                }
            }
        }
        if self.take(&["LIMIT"]).is_some() {
            st.limit = Some(self.expr()?);
            if self.tok().is_op(",") {
                return self.unsupported("`LIMIT offset, count`", self.tok().start);
            }
            if self.take(&["OFFSET"]).is_some() {
                st.offset = Some(self.expr()?);
            }
        }
        Ok(st)
    }

    fn returning(&mut self, st: &mut Statement) -> R<()> {
        if self.take(&["RETURNING"]).is_some() {
            st.returning = true;
            self.result_columns(st)?;
        }
        Ok(())
    }

    fn or_clause(&self) -> R<()> {
        if self.word(&["OR"]) {
            let next = self.peek(1);
            let word = if next.kind == TK::Word { next.text.to_ascii_uppercase() } else { "…".into() };
            return self.unsupported(&format!("`OR {word}`"), self.tok().start);
        }
        Ok(())
    }

    fn target(&mut self, what: &str) -> R<(String, usize)> {
        let (name, at, _) = self.name("a table")?;
        if self.tok().is_op(".") {
            return self.unsupported("a schema-qualified table", self.tok().start);
        }
        if self.word(&["AS"]) {
            return self.unsupported(&format!("an alias in `{what}`"), self.tok().start);
        }
        Ok((name, at))
    }

    fn insert(&mut self) -> R<Statement> {
        let mut st = Self::empty(SK::Insert);
        self.i += 1;
        self.or_clause()?;
        self.expect_word("`INTO`", &["INTO"])?;
        let (name, at) = self.target("INSERT")?;
        st.tables.push(TableRef { name: name.clone(), at, alias: String::new(), join: Join::From, on: None, table: 0 });
        if self.word(&["DEFAULT"]) {
            return self.unsupported("`DEFAULT VALUES`", self.tok().start);
        }
        if self.word(&["SELECT", "VALUES"]) {
            return bad(
                "E-EMB-002",
                format!("`INSERT` names its columns: `INSERT INTO {name} (column, …) VALUES (…)`"),
                self.tok().start,
                vec![("construct", s("columns"))],
            );
        }
        self.expect_op("`(`", "(")?;
        loop {
            let (column, at, _) = self.name("a column")?;
            st.names.push((column, at));
            if self.take_op(",").is_none() {
                break;
            }
        }
        self.expect_op("`)`", ")")?;
        if self.word(&["SELECT"]) {
            return self.unsupported("`INSERT … SELECT`", self.tok().start);
        }
        if self.word(&["DEFAULT"]) {
            return self.unsupported("`DEFAULT VALUES`", self.tok().start);
        }
        self.expect_word("`VALUES`", &["VALUES"])?;
        loop {
            self.expect_op("`(`", "(")?;
            let mut row = vec![self.expr()?];
            while self.take_op(",").is_some() {
                row.push(self.expr()?);
            }
            self.expect_op("`)`", ")")?;
            st.rows.push(row);
            if self.take_op(",").is_none() {
                break;
            }
        }
        if self.word(&["ON"]) {
            return self.unsupported("`ON CONFLICT`", self.tok().start);
        }
        self.returning(&mut st)?;
        Ok(st)
    }

    fn update(&mut self) -> R<Statement> {
        let mut st = Self::empty(SK::Update);
        self.i += 1;
        self.or_clause()?;
        let (name, at) = self.target("UPDATE")?;
        st.tables.push(TableRef { name, at, alias: String::new(), join: Join::From, on: None, table: 0 });
        self.expect_word("`SET`", &["SET"])?;
        loop {
            if self.tok().is_op("(") {
                return self.unsupported("a column list in `SET`", self.tok().start);
            }
            let (column, at, _) = self.name("a column")?;
            self.expect_op("`=`", "=")?;
            let e = self.expr()?;
            st.sets.push((column, at, e));
            if self.take_op(",").is_none() {
                break;
            }
        }
        if self.word(&["FROM"]) {
            return self.unsupported("`UPDATE … FROM`", self.tok().start);
        }
        if self.take(&["WHERE"]).is_some() {
            st.where_ = Some(self.expr()?);
        }
        self.returning(&mut st)?;
        if self.word(&["ORDER", "LIMIT"]) {
            return self.unsupported(&format!("`{}` in `UPDATE`", self.tok().text.to_ascii_uppercase()), self.tok().start);
        }
        Ok(st)
    }

    fn delete(&mut self) -> R<Statement> {
        let mut st = Self::empty(SK::Delete);
        self.i += 1;
        self.expect_word("`FROM`", &["FROM"])?;
        let (name, at) = self.target("DELETE")?;
        st.tables.push(TableRef { name, at, alias: String::new(), join: Join::From, on: None, table: 0 });
        if self.take(&["WHERE"]).is_some() {
            st.where_ = Some(self.expr()?);
        }
        self.returning(&mut st)?;
        if self.word(&["ORDER", "LIMIT"]) {
            return self.unsupported(&format!("`{}` in `DELETE`", self.tok().text.to_ascii_uppercase()), self.tok().start);
        }
        Ok(st)
    }

    // -- expressions, by SQLite's precedence: OR, AND, NOT, equality, comparison, + -, * / %, ||, unary
    fn expr(&mut self) -> R<Node> {
        self.or_expr()
    }
    fn or_expr(&mut self) -> R<Node> {
        let mut left = self.and_expr()?;
        while self.take(&["OR"]).is_some() {
            let right = self.and_expr()?;
            left = Node::with(NK::Binary, left.at, vec![left, right], "OR");
        }
        Ok(left)
    }
    fn and_expr(&mut self) -> R<Node> {
        let mut left = self.not_expr()?;
        while self.take(&["AND"]).is_some() {
            let right = self.not_expr()?;
            left = Node::with(NK::Binary, left.at, vec![left, right], "AND");
        }
        Ok(left)
    }
    fn not_expr(&mut self) -> R<Node> {
        if let Some(t) = self.take(&["NOT"]) {
            let operand = self.not_expr()?;
            return Ok(Node::with(NK::Unary, t.start, vec![operand], "NOT"));
        }
        self.equality()
    }
    fn equality(&mut self) -> R<Node> {
        let mut left = self.comparison()?;
        loop {
            let mut t = self.tok().clone();
            let mut negated = false;
            if t.kind == TK::Op && matches!(t.text.as_str(), "=" | "==" | "!=" | "<>") {
                self.i += 1;
                let right = self.comparison()?;
                left = Node::with(NK::Binary, left.at, vec![left, right], &t.text);
                continue;
            }
            if t.is_word(&["IS"]) {
                self.i += 1;
                if self.take(&["NOT"]).is_some() {
                    negated = true;
                }
                if self.word(&["DISTINCT"]) {
                    return self.unsupported("`IS DISTINCT FROM`", self.tok().start);
                }
                let right = self.comparison()?;
                left = Node { negated, ..Node::with(NK::Is, left.at, vec![left, right], "") };
                continue;
            }
            if t.is_word(&["NOT"]) && self.peek(1).is_word(&["LIKE", "IN", "BETWEEN", "GLOB", "REGEXP", "MATCH", "NULL"]) {
                if self.peek(1).is_word(&["NULL"]) {
                    return self.unsupported("`NOT NULL` as an operator", t.start);
                }
                self.i += 1;
                negated = true;
                t = self.tok().clone();
            }
            if t.is_word(&["LIKE"]) {
                self.i += 1;
                let right = self.comparison()?;
                if self.word(&["ESCAPE"]) {
                    return self.unsupported("`ESCAPE`", self.tok().start);
                }
                left = Node { negated, ..Node::with(NK::Like, left.at, vec![left, right], "") };
                continue;
            }
            if t.is_word(&["IN"]) {
                self.i += 1;
                self.expect_op("`(`", "(")?;
                if self.word(&["SELECT"]) {
                    return self.unsupported("a subquery", self.tok().start);
                }
                if self.tok().is_op(")") {
                    return bad("E-EMB-002", "`IN` needs at least one value".into(), self.tok().start, vec![("construct", s("IN"))]);
                }
                let mut items = vec![left];
                items.push(self.expr()?);
                while self.take_op(",").is_some() {
                    items.push(self.expr()?);
                }
                self.expect_op("`)`", ")")?;
                let at = items[0].at;
                left = Node { negated, ..Node::with(NK::In, at, items, "") };
                continue;
            }
            if t.is_word(&["BETWEEN"]) {
                self.i += 1;
                let lo = self.comparison()?;
                self.expect_word("`AND`", &["AND"])?;
                let hi = self.comparison()?;
                let at = left.at;
                left = Node { negated, ..Node::with(NK::Between, at, vec![left, lo, hi], "") };
                continue;
            }
            if t.is_word(&["GLOB", "REGEXP", "MATCH", "ISNULL", "NOTNULL", "COLLATE", "ESCAPE", "ILIKE"]) {
                self.other(&t)?;
            }
            return Ok(left);
        }
    }
    fn comparison(&mut self) -> R<Node> {
        let mut left = self.additive()?;
        loop {
            let t = self.tok().clone();
            if t.kind == TK::Op && matches!(t.text.as_str(), "<" | "<=" | ">" | ">=") {
                self.i += 1;
                let right = self.additive()?;
                left = Node::with(NK::Binary, left.at, vec![left, right], &t.text);
            } else {
                return Ok(left);
            }
        }
    }
    fn additive(&mut self) -> R<Node> {
        let mut left = self.multiplicative()?;
        loop {
            let t = self.tok().clone();
            if t.kind == TK::Op && matches!(t.text.as_str(), "+" | "-") {
                self.i += 1;
                let right = self.multiplicative()?;
                left = Node::with(NK::Binary, left.at, vec![left, right], &t.text);
            } else {
                break;
            }
        }
        let t = self.tok().clone();
        if t.kind == TK::Op && matches!(t.text.as_str(), "&" | "|" | "<<" | ">>") {
            self.other(&t)?;
        }
        Ok(left)
    }
    fn multiplicative(&mut self) -> R<Node> {
        let mut left = self.concat()?;
        loop {
            let t = self.tok().clone();
            if t.kind == TK::Op && matches!(t.text.as_str(), "*" | "/" | "%") {
                self.i += 1;
                let right = self.concat()?;
                left = Node::with(NK::Binary, left.at, vec![left, right], &t.text);
            } else {
                return Ok(left);
            }
        }
    }
    fn concat(&mut self) -> R<Node> {
        let mut left = self.unary()?;
        loop {
            let t = self.tok().clone();
            if t.is_op("||") {
                self.i += 1;
                let right = self.unary()?;
                left = Node::with(NK::Binary, left.at, vec![left, right], "||");
            } else if t.kind == TK::Op && matches!(t.text.as_str(), "->" | "->>" | "::") {
                self.other(&t)?;
            } else if t.is_word(&["COLLATE"]) {
                self.other(&t)?;
            } else {
                return Ok(left);
            }
        }
    }
    fn unary(&mut self) -> R<Node> {
        let t = self.tok().clone();
        if t.kind == TK::Op && (t.text == "-" || t.text == "+") {
            self.i += 1;
            let operand = self.unary()?;
            if operand.kind == NK::Lit && (operand.op == "int" || operand.op == "real") {
                // a signed number is one literal, so `-5` is checked against a column as `5` is
                let minus = t.text == "-";
                return Ok(Node {
                    int: if minus { -operand.int } else { operand.int },
                    real: if minus { -operand.real } else { operand.real },
                    name: format!("{}{}", if minus { "-" } else { "" }, operand.name),
                    ..Node::with(NK::Lit, t.start, vec![], &operand.op)
                });
            }
            return Ok(Node::with(NK::Unary, t.start, vec![operand], &t.text));
        }
        if t.is_op("~") {
            self.other(&t)?;
        }
        self.primary()
    }
    fn primary(&mut self) -> R<Node> {
        let t = self.tok().clone();
        match t.kind {
            TK::Hole => {
                self.i += 1;
                return Ok(Node { hole: t.hole, ..Node::new(NK::Hole, t.start) });
            }
            TK::Int | TK::Real => {
                self.i += 1;
                return Ok(Node {
                    int: t.int,
                    real: t.real,
                    name: t.text.clone(),
                    ..Node::with(NK::Lit, t.start, vec![], if t.kind == TK::Int { "int" } else { "real" })
                });
            }
            TK::Str => {
                self.i += 1;
                return Ok(Node { text: t.value.clone(), ..Node::with(NK::Lit, t.start, vec![], "str") });
            }
            TK::Op if t.text == "(" => {
                self.i += 1;
                if self.word(&["SELECT"]) {
                    return self.unsupported("a subquery", self.tok().start);
                }
                let inner = self.expr()?;
                if self.tok().is_op(",") {
                    return self.unsupported("a row value", self.tok().start);
                }
                self.expect_op("`)`", ")")?;
                return Ok(Node::with(NK::Paren, t.start, vec![inner], ""));
            }
            _ => {}
        }
        if t.kind == TK::Word {
            let u = t.text.to_ascii_uppercase();
            if u == "NULL" {
                self.i += 1;
                return Ok(Node::new(NK::Null, t.start));
            }
            if u == "TRUE" || u == "FALSE" {
                self.i += 1;
                return Ok(Node { truth: u == "TRUE", ..Node::new(NK::Bool, t.start) });
            }
            if u == "CASE" {
                return self.case();
            }
            if u == "CAST" {
                return self.cast();
            }
            if u == "EXISTS" || u == "SELECT" {
                return self.unsupported("a subquery", t.start);
            }
            if CONSTANT_WORDS.contains(&u.as_str()) {
                return self.unsupported(&format!("`{u}`"), t.start);
            }
            if self.peek(1).is_op("(") {
                return self.call();
            }
        }
        if matches!(t.kind, TK::Word | TK::QName) && !clause_word(&t) {
            let (first, at, quoted) = self.name("a column")?;
            if self.tok().is_op(".") {
                self.i += 1;
                let (second, at2, quoted2) = self.name("a column")?;
                if self.tok().is_op(".") {
                    return self.unsupported("a schema-qualified column", self.tok().start);
                }
                return Ok(Node { name: second, qualifier: first, quoted: quoted2, name_at: at2, ..Node::new(NK::Col, at) });
            }
            return Ok(Node { name: first, quoted, name_at: at, ..Node::new(NK::Col, at) });
        }
        self.other(&t)?;
        bad("E-EMB-002", format!("expected an expression, found {}", Self::found(&t)), t.start, vec![("construct", s(&t.text))])
    }
    fn case(&mut self) -> R<Node> {
        let t = self.tok().clone();
        self.i += 1;
        let base = if self.word(&["WHEN"]) { None } else { Some(self.expr()?) };
        let mut arms = vec![];
        while self.take(&["WHEN"]).is_some() {
            let condition = self.expr()?;
            self.expect_word("`THEN`", &["THEN"])?;
            arms.push((condition, self.expr()?));
        }
        if arms.is_empty() {
            let t = self.tok().clone();
            return bad("E-EMB-002", format!("expected `WHEN`, found {}", Self::found(&t)), t.start, vec![("construct", s(&t.text))]);
        }
        let otherwise = if self.take(&["ELSE"]).is_some() { Some(self.expr()?) } else { None };
        self.expect_word("`END`", &["END"])?;
        Ok(Node { case: Some(Box::new(CaseParts { base, arms, otherwise })), ..Node::new(NK::Case, t.start) })
    }
    fn cast(&mut self) -> R<Node> {
        let t = self.tok().clone();
        self.i += 1;
        self.expect_op("`(`", "(")?;
        let inner = self.expr()?;
        self.expect_word("`AS`", &["AS"])?;
        let target = self.tok().clone();
        if !target.is_word(&["INTEGER", "REAL", "TEXT"]) {
            if target.kind == TK::Word {
                return self.unsupported(&format!("`CAST` to `{}`", target.text.to_ascii_uppercase()), target.start);
            }
            return bad(
                "E-EMB-002",
                format!("expected `INTEGER`, `REAL` or `TEXT`, found {}", Self::found(&target)),
                target.start,
                vec![("construct", s(&target.text))],
            );
        }
        self.i += 1;
        self.expect_op("`)`", ")")?;
        Ok(Node::with(NK::Cast, t.start, vec![inner], &target.text.to_ascii_uppercase()))
    }
    fn call(&mut self) -> R<Node> {
        let t = self.tok().clone();
        let name = t.text.to_ascii_uppercase();
        if !self.dialect.functions.contains(&name.as_str()) {
            return self.unsupported(&format!("the function `{name}`"), t.start);
        }
        self.i += 2;
        let mut node = Node { name: name.clone(), ..Node::new(NK::Call, t.start) };
        if name == "COUNT" && self.tok().is_op("*") {
            self.i += 1;
            node.op = "*".into();
        } else {
            if let Some(d) = self.take(&["DISTINCT"]) {
                if name != "COUNT" {
                    return self.unsupported(&format!("`DISTINCT` in `{name}`"), d.start);
                }
                node.distinct = true;
            }
            if self.tok().is_op(")") {
                return bad("E-EMB-002", format!("`{name}` needs an argument"), self.tok().start, vec![("construct", s(&name))]);
            }
            node.args.push(self.expr()?);
            while self.take_op(",").is_some() {
                node.args.push(self.expr()?);
            }
        }
        self.expect_op("`)`", ")")?;
        if self.word(&["OVER", "FILTER"]) {
            let t = self.tok().clone();
            self.other(&t)?;
        }
        let arity = node.args.len();
        if matches!(name.as_str(), "COUNT" | "SUM" | "TOTAL" | "AVG" | "LOWER" | "UPPER" | "TRIM" | "LENGTH" | "ABS") && arity > 1 {
            return self.unsupported(&format!("`{name}` of {arity} arguments"), t.start);
        }
        if name == "COALESCE" && arity < 2 {
            return bad("E-EMB-002", "`COALESCE` needs at least two arguments".into(), t.start, vec![("construct", s(&name))]);
        }
        Ok(node)
    }
}

// ---- the checker -----------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Typed<'n> {
    t: Option<SqlType>,
    nullable: bool,
    node: &'n Node,
    aggregate: bool,
}

fn typed<'n>(t: SqlType, nullable: bool, node: &'n Node, aggregate: bool) -> Typed<'n> {
    Typed { t: Some(t), nullable, node, aggregate }
}

fn literal_text(node: &Node) -> String {
    match node.kind {
        NK::Bool => format!("`{}`", if node.truth { "TRUE" } else { "FALSE" }),
        NK::Null => "`NULL`".into(),
        _ if node.op == "str" => format!("`'{}'`", node.text.replace('\'', "''")),
        _ => format!("`{}`", node.name),
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Candidates within two edits, nearest first; ties keep their order.
fn nearest(name: &str, options: &[String]) -> Vec<String> {
    let lower = name.to_lowercase();
    let mut scored: Vec<(usize, usize, &String)> = options
        .iter()
        .enumerate()
        .filter(|(_, o)| o.to_lowercase() != lower)
        .map(|(k, o)| (levenshtein(&lower, &o.to_lowercase()), k, o))
        .collect();
    scored.sort_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)));
    scored.into_iter().filter(|(d, _, _)| *d <= 2).map(|(_, _, o)| o.clone()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Res {
    /// A column: the scope entry (an index into the statement's tables) and the column.
    Col(usize, usize),
    /// A result column's alias (an index into the statement's columns).
    Alias(usize),
}

/// One result column, typed: (label, type, nullable, result column, star column).
struct Output {
    label: String,
    t: SqlType,
    nullable: bool,
    rc: usize,
    star: Option<(usize, usize)>,
}

struct Checker<'a> {
    dialect: &'static Dialect,
    holes: &'a [(SqlType, bool)],
    tables: &'a [Table],
    /// (label, table reference)
    scope: Vec<(String, usize)>,
    refs: Vec<(usize, Join)>,
    grouped: bool,
    clause: &'static str,
    in_aggregate: bool,
    res: HashMap<usize, Res>,
    rc_types: Vec<Option<(SqlType, bool)>>,
}

impl<'a> Checker<'a> {
    fn table_of(&self, entry: usize) -> &'a Table {
        let tables: &'a [Table] = self.tables;
        &tables[self.refs[entry].0]
    }
    fn column_of(table: &Table, name: &str) -> Option<usize> {
        table.columns.iter().position(|c| c.storage().to_lowercase() == name.to_lowercase())
    }
    fn hole(&self, node: &Node) -> (SqlType, bool) {
        self.holes[node.hole].clone()
    }
    fn describe(&self, node: &Node) -> String {
        match node.kind {
            NK::Lit | NK::Bool | NK::Null => literal_text(node),
            NK::Hole => format!("hole of type {}", { let (t, o) = self.hole(node); show(&t, o) }),
            NK::Col => format!("column `{}{}`", if node.qualifier.is_empty() { String::new() } else { format!("{}.", node.qualifier) }, node.name),
            NK::Paren => self.describe(&node.args[0]),
            _ => "an expression".into(),
        }
    }

    // -- names
    fn find_table(&self, r: &TableRef) -> R<usize> {
        if let Some(found) = self.tables.iter().position(|t| t.name.to_lowercase() == r.name.to_lowercase()) {
            return Ok(found);
        }
        let names: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
        let close = nearest(&r.name, &names);
        let hint = match close.first() {
            Some(c) => format!("; did you mean `{c}`?"),
            None => "; import the model that declares it".into(),
        };
        bad(
            "E-NAM-001",
            format!("no model this module sees has table `{}`{hint}", r.name),
            r.at,
            vec![("name", s(&r.name)), ("candidates", list(&close))],
        )
    }

    fn unsupported_quoted<T>(node: &Node, at: usize) -> R<T> {
        bad(
            "E-EMB-002",
            format!("the double-quoted name `\"{}\"` names nothing (SQLite would read it as a string): write a string in single quotes", node.name),
            at,
            vec![("construct", s("a double-quoted name that names nothing"))],
        )
    }

    fn resolve(&mut self, node: &Node, aliases: &[(usize, &ResultColumn)]) -> R<()> {
        let at = node.name_at;
        if !node.qualifier.is_empty() {
            let Some(&(_, entry)) = self.scope.iter().find(|(label, _)| label.to_lowercase() == node.qualifier.to_lowercase()) else {
                let labels: Vec<String> = self.scope.iter().map(|(l, _)| l.clone()).collect();
                return bad(
                    "E-NAM-001",
                    format!("no table or alias `{}` in this statement", node.qualifier),
                    node.at,
                    vec![("name", s(&node.qualifier)), ("candidates", list(&nearest(&node.qualifier, &labels)))],
                );
            };
            let table = self.table_of(entry);
            let Some(column) = Self::column_of(table, &node.name) else {
                let storages: Vec<String> = table.columns.iter().map(|c| c.storage()).collect();
                let close = nearest(&node.name, &storages);
                if node.quoted {
                    return Self::unsupported_quoted(node, at);
                }
                let hint = close.first().map(|c| format!("; did you mean `{c}`?")).unwrap_or_default();
                return bad(
                    "E-NAM-001",
                    format!("no column `{}` in `{}`{hint}", node.name, table.name),
                    at,
                    vec![("name", s(&node.name)), ("candidates", list(&close))],
                );
            };
            self.res.insert(node.at, Res::Col(entry, column));
            return Ok(());
        }
        let matches: Vec<(String, usize, usize)> = self
            .scope
            .iter()
            .filter_map(|(label, entry)| Self::column_of(self.table_of(*entry), &node.name).map(|c| (label.clone(), *entry, c)))
            .collect();
        if matches.len() > 1 {
            let options: Vec<String> =
                matches.iter().map(|(label, entry, c)| format!("{label}.{}", self.table_of(*entry).columns[*c].storage())).collect();
            return bad(
                "E-NAM-001",
                format!(
                    "column `{}` is in more than one table: qualify it as {}",
                    node.name,
                    options.iter().map(|o| format!("`{o}`")).collect::<Vec<_>>().join(" or ")
                ),
                at,
                vec![("name", s(&node.name)), ("candidates", list(&options))],
            );
        }
        if let Some((_, entry, column)) = matches.first() {
            self.res.insert(node.at, Res::Col(*entry, *column));
            return Ok(());
        }
        if let Some((index, _)) = aliases.iter().find(|(_, rc)| !rc.alias.is_empty() && rc.alias.to_lowercase() == node.name.to_lowercase()) {
            self.res.insert(node.at, Res::Alias(*index));
            return Ok(());
        }
        if node.quoted {
            return Self::unsupported_quoted(node, at);
        }
        let mut options: Vec<String> = vec![];
        for (_, entry) in &self.scope {
            options.extend(self.table_of(*entry).columns.iter().map(|c| c.storage()));
        }
        options.extend(aliases.iter().filter(|(_, rc)| !rc.alias.is_empty()).map(|(_, rc)| rc.alias.clone()));
        let close = nearest(&node.name, &options);
        let place = if self.scope.is_empty() {
            "this clause, which sees no table".to_string()
        } else {
            self.scope.iter().map(|(_, e)| format!("`{}`", self.table_of(*e).name)).collect::<Vec<_>>().join(" and ")
        };
        let hint = close.first().map(|c| format!("; did you mean `{c}`?")).unwrap_or_default();
        bad(
            "E-NAM-001",
            format!("no column `{}` in {place}{hint}", node.name),
            at,
            vec![("name", s(&node.name)), ("candidates", list(&close))],
        )
    }

    fn walk<'n>(node: &'n Node, out: &mut Vec<&'n Node>) {
        if node.kind == NK::Col {
            out.push(node);
        }
        if let Some(case) = &node.case {
            if let Some(b) = &case.base {
                Self::walk(b, out);
            }
            for (c, r) in &case.arms {
                Self::walk(c, out);
                Self::walk(r, out);
            }
            if let Some(o) = &case.otherwise {
                Self::walk(o, out);
            }
        }
        for a in &node.args {
            Self::walk(a, out);
        }
    }

    fn resolve_all(&mut self, nodes: &[&Node], aliases: &[(usize, &ResultColumn)]) -> R<()> {
        let mut refs = vec![];
        for n in nodes {
            Self::walk(n, &mut refs);
        }
        refs.sort_by_key(|r| r.at);
        for r in refs {
            self.resolve(r, aliases)?;
        }
        Ok(())
    }

    fn password(column: &Column, at: usize) -> R<()> {
        if column.ty.kind == TypeKind::Password {
            let storage = column.storage();
            return bad(
                "E-EMB-004",
                format!("column `{storage}` holds a PasswordHash: read and write it through its model"),
                at,
                vec![("column", s(&storage))],
            );
        }
        Ok(())
    }

    // -- typing helpers
    fn same_family(a: &SqlType, b: &SqlType) -> bool {
        if matches!(a.kind, TypeKind::Nominal | TypeKind::Enum) || matches!(b.kind, TypeKind::Nominal | TypeKind::Enum) {
            return a.kind == b.kind && a.identity() == b.identity();
        }
        if matches!(a.base.as_str(), "Int" | "Float") && matches!(b.base.as_str(), "Int" | "Float") {
            return true;
        }
        a.base == b.base
    }

    fn check_hole_family(&self, node: &Node, want: &SqlType, wanted: &Node, allow_optional: bool) -> R<()> {
        let (t, optional) = self.hole(node);
        if optional && !allow_optional {
            return bad(
                "E-EMB-004",
                "a NULL is never equal: compare an optional value with IS".into(),
                node.at,
                vec![("expected", s(&want.show())), ("found", s(&show(&t, optional)))],
            );
        }
        if !Self::same_family(&t, want) {
            return bad(
                "E-EMB-004",
                format!("{} compared with {} of type {}", self.describe(node), self.describe(wanted), want.show()),
                node.at,
                vec![("expected", s(&want.show())), ("found", s(&show(&t, optional)))],
            );
        }
        Ok(())
    }

    fn literal_type(node: &Node) -> SqlType {
        if node.kind == NK::Bool {
            return boolean();
        }
        match node.op.as_str() {
            "int" => SqlType::plain("Int", "Int"),
            "real" => float(),
            _ => string(),
        }
    }

    fn literal_fits_compare(&self, node: &Node, want: &SqlType, other: &Node) -> R<()> {
        let kind = if node.kind == NK::Lit { node.op.as_str() } else { "bool" };
        if want.is_enum() && kind == "str" {
            if !want.variants.contains(&node.text) {
                return bad(
                    "E-EMB-004",
                    format!("{} is not a variant of {} ({})", literal_text(node), want.ident, want.variants.join(", ")),
                    node.at,
                    vec![("expected", s(&want.show())), ("found", s(literal_text(node).trim_matches('`')))],
                );
            }
            return Ok(());
        }
        let mismatch = || {
            bad(
                "E-EMB-004",
                format!("{} compared with {} of type {}", literal_text(node), self.describe(other), want.show()),
                node.at,
                vec![("expected", s(&want.show())), ("found", s(&Self::literal_type(node).show()))],
            )
        };
        if want.is_enum() {
            return mismatch();
        }
        let mut ok = match kind {
            "int" => matches!(want.base.as_str(), "Int" | "Float"),
            "real" => matches!(want.base.as_str(), "Int" | "Float") && want.kind == TypeKind::Plain,
            "str" => want.base == "String",
            _ => want.base == "Bool",
        };
        if want.kind == TypeKind::Nominal && kind == "real" {
            ok = false;
        }
        if !ok {
            return mismatch();
        }
        Ok(())
    }

    fn bare(node: &Node) -> &Node {
        let mut node = node;
        while node.kind == NK::Paren {
            node = &node.args[0];
        }
        node
    }

    fn settle(&self, x: &Typed, want: &SqlType, other: &Node, allow_optional: bool) -> R<()> {
        let node = Self::bare(x.node);
        match node.kind {
            NK::Hole => self.check_hole_family(node, want, other, allow_optional),
            NK::Null if !allow_optional => bad(
                "E-EMB-004",
                "a NULL is never equal: write `IS NULL`".into(),
                node.at,
                vec![("expected", s(&want.show())), ("found", s("NULL"))],
            ),
            NK::Lit | NK::Bool => self.literal_fits_compare(node, want, other),
            _ => Ok(()),
        }
    }

    /// A pending operand with no context: a literal takes its own type; a hole or NULL has none.
    fn default<'n>(&self, x: &Typed<'n>) -> R<Typed<'n>> {
        let node = Self::bare(x.node);
        match node.kind {
            NK::Lit | NK::Bool => Ok(typed(Self::literal_type(node), false, x.node, false)),
            NK::Hole => bad("E-EMB-003", TYPED_CONTEXT.into(), node.at, vec![]),
            _ => bad("E-EMB-004", NULL_CONTEXT.into(), node.at, vec![("found", s("NULL"))]),
        }
    }

    fn is_literal(node: &Node) -> bool {
        matches!(Self::bare(node).kind, NK::Lit | NK::Bool)
    }

    fn hole_optional(&self, node: &Node) -> bool {
        let node = Self::bare(node);
        node.kind == NK::Null || (node.kind == NK::Hole && self.hole(node).1)
    }

    /// Check two operands are of one family; return whether the result may be NULL.
    fn compare<'n>(&self, a: &Typed<'n>, b: &Typed<'n>, allow_optional: bool) -> R<bool> {
        let (mut a, mut b) = (a.clone(), b.clone());
        if a.t.is_none() && b.t.is_none() {
            let (la, lb) = (Self::is_literal(a.node), Self::is_literal(b.node));
            if la {
                a = self.default(&a)?;
            } else if lb {
                b = self.default(&b)?;
            } else if Self::bare(a.node).kind == NK::Hole {
                self.default(&a)?;
            } else if Self::bare(b.node).kind == NK::Hole {
                self.default(&b)?;
            } else {
                self.default(&a)?;
            }
        }
        if a.t.is_none() {
            let bt = b.t.clone().unwrap();
            self.settle(&a, &bt, b.node, allow_optional)?;
            return Ok(b.nullable || self.hole_optional(a.node));
        }
        if b.t.is_none() {
            let at = a.t.clone().unwrap();
            self.settle(&b, &at, a.node, allow_optional)?;
            return Ok(a.nullable || self.hole_optional(b.node));
        }
        let (at, bt) = (a.t.as_ref().unwrap(), b.t.as_ref().unwrap());
        if !Self::same_family(at, bt) {
            return bad(
                "E-EMB-004",
                format!("{} of type {} compared with {} of type {}", self.describe(a.node), at.show(), self.describe(b.node), bt.show()),
                b.node.at,
                vec![("expected", s(&at.show())), ("found", s(&bt.show()))],
            );
        }
        Ok(a.nullable || b.nullable)
    }

    fn need_bool<'n>(&self, x: Typed<'n>, what: &str) -> R<Typed<'n>> {
        let mut x = x;
        if x.t.is_none() {
            let node = Self::bare(x.node);
            if node.kind == NK::Hole {
                return bad("E-EMB-003", TYPED_CONTEXT.into(), node.at, vec![]);
            }
            x = self.default(&x)?;
        }
        let t = x.t.clone().unwrap();
        if t.base != "Bool" || t.kind != TypeKind::Plain {
            return bad(
                "E-EMB-004",
                format!("{what} takes a Bool; found {} of type {}", self.describe(x.node), t.show()),
                x.node.at,
                vec![("expected", s("Bool")), ("found", s(&t.show()))],
            );
        }
        Ok(x)
    }

    /// An arithmetic operand: an integer type, or Float; a hole beside a typed number.
    fn number<'n>(&self, x: Typed<'n>, op: &str, other: Option<&Typed<'n>>) -> R<Typed<'n>> {
        let mut x = x;
        if x.t.is_none() {
            let node = Self::bare(x.node);
            if node.kind == NK::Hole {
                let (t, optional) = self.hole(node);
                let Some(other) = other.filter(|o| o.t.is_some()) else {
                    return bad("E-EMB-003", TYPED_CONTEXT.into(), node.at, vec![]);
                };
                let ot = other.t.as_ref().unwrap();
                if (t.base == "Float" && ot.base != "Float") || !matches!(t.base.as_str(), "Int" | "Float") || t.is_enum() {
                    return bad(
                        "E-EMB-004",
                        format!("`{op}` takes numbers: an integer type, or Float beside a Float; found {}", self.describe(node)),
                        node.at,
                        vec![("expected", s(&ot.dropped().show())), ("found", s(&show(&t, optional)))],
                    );
                }
                return Ok(Typed { t: Some(t), nullable: optional, node: x.node, aggregate: false });
            }
            if node.kind == NK::Null {
                return bad("E-EMB-004", NULL_CONTEXT.into(), node.at, vec![("found", s("NULL"))]);
            }
            x = self.default(&x)?;
        }
        let t = x.t.clone().unwrap();
        if !matches!(t.base.as_str(), "Int" | "Float") || t.is_enum() {
            return bad(
                "E-EMB-004",
                format!("`{op}` takes numbers; found {} of type {}", self.describe(x.node), t.show()),
                x.node.at,
                vec![("expected", s("Int")), ("found", s(&t.show()))],
            );
        }
        Ok(x)
    }

    fn text<'n>(&self, x: Typed<'n>, op: &str) -> R<Typed<'n>> {
        let mut x = x;
        if x.t.is_none() {
            let node = Self::bare(x.node);
            if node.kind == NK::Hole {
                let (t, optional) = self.hole(node);
                if t.base != "String" || t.kind != TypeKind::Plain {
                    return bad(
                        "E-EMB-004",
                        format!("`{op}` takes text: a hole here is a String or StringView; found {}", self.describe(node)),
                        node.at,
                        vec![("expected", s("String")), ("found", s(&show(&t, optional)))],
                    );
                }
                return Ok(Typed { t: Some(t), nullable: optional, node: x.node, aggregate: false });
            }
            if node.kind == NK::Null {
                return bad("E-EMB-004", NULL_CONTEXT.into(), node.at, vec![("found", s("NULL"))]);
            }
            x = self.default(&x)?;
        }
        let t = x.t.clone().unwrap();
        if t.base != "String" {
            return bad(
                "E-EMB-004",
                format!("`{op}` takes text; found {} of type {}", self.describe(x.node), t.show()),
                x.node.at,
                vec![("expected", s("String")), ("found", s(&t.show()))],
            );
        }
        Ok(x)
    }

    /// The common type of CASE results and of COALESCE, MIN and MAX arguments.
    fn common(&self, items: &[Typed], what: &str) -> R<SqlType> {
        let mut concrete: Vec<Typed> = items.iter().filter(|x| x.t.is_some()).cloned().collect();
        let from_literal = concrete.is_empty();
        if from_literal {
            match items.iter().find(|x| Self::is_literal(x.node)) {
                Some(literal) => concrete = vec![self.default(literal)?],
                None => {
                    let first = items.iter().find(|x| Self::bare(x.node).kind == NK::Hole).unwrap_or(&items[0]);
                    self.default(first)?;
                    unreachable!("a hole or NULL with no context is refused");
                }
            }
        }
        let t = concrete[0].t.clone().unwrap();
        let (mut lo, mut hi) = if matches!(t.base.as_str(), "Int" | "String") && t.kind == TypeKind::Plain { t.bounds() } else { (None, None) };
        let mut bounded = t.kind == TypeKind::Plain && (t.lo.is_some() || t.hi.is_some());
        let first = Self::bare(concrete[0].node);
        if from_literal && matches!(t.base.as_str(), "Int" | "String") && first.kind == NK::Lit {
            // only literals: their hull, so `CASE … THEN 1 ELSE 3 END` is Int<1..3>
            let v = if t.base == "Int" { first.int } else { first.text.chars().count() as i128 };
            lo = Some(v);
            hi = Some(v);
            bounded = true;
        }
        let hull = |lo: Option<i128>, hi: Option<i128>, xl: Option<i128>, xh: Option<i128>| {
            (lo.zip(xl).map(|(a, b)| a.min(b)), hi.zip(xh).map(|(a, b)| a.max(b)))
        };
        for x in &concrete[1..] {
            let xt = x.t.as_ref().unwrap();
            if xt.identity() != t.identity() || xt.kind != t.kind {
                return bad(
                    "E-EMB-004",
                    format!("the {what} have different types: {} and {}", t.show(), xt.show()),
                    x.node.at,
                    vec![("expected", s(&t.show())), ("found", s(&xt.show()))],
                );
            }
            if t.kind == TypeKind::Plain {
                if xt.lo.is_none() && xt.hi.is_none() {
                    bounded = false;
                }
                let (xl, xh) = xt.bounds();
                (lo, hi) = hull(lo, hi, xl, xh);
            }
        }
        for x in items {
            if x.t.is_some() {
                continue;
            }
            let node = Self::bare(x.node);
            self.settle(x, &t, concrete[0].node, true)?;
            if node.kind == NK::Lit && node.op == "real" && t.base == "Int" {
                return bad(
                    "E-EMB-004",
                    format!("the {what} have different types: {} and Float", t.show()),
                    node.at,
                    vec![("expected", s(&t.show())), ("found", s("Float"))],
                );
            }
            if node.kind == NK::Lit && t.kind == TypeKind::Nominal && (node.op == "int" || node.op == "str") {
                let measure = if node.op == "int" { node.int } else { node.text.chars().count() as i128 };
                if !within((Some(measure), Some(measure)), t.bounds()) {
                    return Err(refinement(
                        format!("{} is not within {}", literal_text(node), t.show()),
                        Some(node.at),
                        t.show(),
                        interval((Some(measure), Some(measure))),
                        true,
                    ));
                }
            }
            if node.kind == NK::Lit && t.kind == TypeKind::Plain && t.base == "Int" && node.op == "int" {
                lo = lo.map(|l| l.min(node.int));
                hi = hi.map(|h| h.max(node.int));
            } else if node.kind == NK::Lit && t.kind == TypeKind::Plain && t.base == "String" {
                let n = node.text.chars().count() as i128;
                lo = lo.map(|l| l.min(n));
                hi = hi.map(|h| h.max(n));
            } else if node.kind == NK::Hole && t.kind == TypeKind::Plain {
                let (ht, _) = self.hole(node);
                if ht.identity() != t.identity() {
                    return bad(
                        "E-EMB-004",
                        format!("the {what} have different types: {} and {}", t.show(), ht.show()),
                        node.at,
                        vec![("expected", s(&t.show())), ("found", s(&ht.show()))],
                    );
                }
                if ht.lo.is_none() && ht.hi.is_none() {
                    bounded = false;
                }
                let (hl, hh) = ht.bounds();
                (lo, hi) = hull(lo, hi, hl, hh);
            }
        }
        if t.kind == TypeKind::Plain {
            if !bounded {
                return Ok(SqlType::plain(&t.ident, &t.base));
            }
            let natural = SqlType::plain(&t.ident, &t.base).bounds();
            return Ok(SqlType {
                lo: if lo == natural.0 { None } else { lo },
                hi: if hi == natural.1 { None } else { hi },
                ..SqlType::plain(&t.ident, &t.base)
            });
        }
        Ok(t)
    }

    // -- expressions
    fn infer<'n>(&mut self, node: &'n Node) -> R<Typed<'n>> {
        let pending = |node: &'n Node| Typed { t: None, nullable: false, node, aggregate: false };
        match node.kind {
            NK::Hole | NK::Lit | NK::Bool | NK::Null => Ok(pending(node)),
            NK::Paren => {
                let inner = self.infer(&node.args[0])?;
                Ok(Typed { node: if inner.t.is_none() { node } else { inner.node }, ..inner })
            }
            NK::Col => match self.res.get(&node.at).copied() {
                Some(Res::Alias(index)) => {
                    let (t, nullable) = self.rc_types[index].clone().expect("a result column is typed before ORDER BY");
                    Ok(typed(t, nullable, node, false))
                }
                Some(Res::Col(entry, column)) => {
                    let c = &self.table_of(entry).columns[column];
                    Self::password(c, node.name_at)?;
                    let nullable = c.nullable || self.refs[entry].1 == Join::Left;
                    Ok(typed(c.ty.clone(), nullable, node, false))
                }
                None => unreachable!("every column is resolved before typing"),
            },
            NK::Unary => {
                let operand = self.infer(&node.args[0])?;
                let aggregate = operand.aggregate;
                if node.op == "NOT" {
                    let x = self.need_bool(operand, "`NOT`")?;
                    return Ok(typed(boolean(), x.nullable, node, aggregate));
                }
                if operand.t.is_none() {
                    self.default(&operand)?;
                }
                let x = self.number(operand, &node.op, None)?;
                Ok(typed(x.t.unwrap().dropped(), x.nullable, node, aggregate))
            }
            NK::Binary => {
                let a = self.infer(&node.args[0])?;
                let b = self.infer(&node.args[1])?;
                let aggregate = a.aggregate || b.aggregate;
                let op = node.op.as_str();
                if op == "AND" || op == "OR" {
                    let a = self.need_bool(a, &format!("`{op}`"))?;
                    let b = self.need_bool(b, &format!("`{op}`"))?;
                    return Ok(typed(boolean(), a.nullable || b.nullable, node, aggregate));
                }
                if matches!(op, "=" | "==" | "!=" | "<>" | "<" | "<=" | ">" | ">=") {
                    let nullable = self.compare(&a, &b, false)?;
                    return Ok(typed(boolean(), nullable, node, aggregate));
                }
                if op == "||" {
                    let a2 = self.text(a, "||")?;
                    let b2 = self.text(b, "||")?;
                    return Ok(typed(string(), a2.nullable || b2.nullable, node, aggregate));
                }
                // arithmetic: a literal takes its own type; a hole needs a number beside it
                let (mut a, mut b) = (a, b);
                if a.t.is_none() && Self::is_literal(a.node) {
                    a = self.default(&a)?;
                }
                if b.t.is_none() && Self::is_literal(b.node) {
                    b = self.default(&b)?;
                }
                if a.t.is_none() && b.t.is_none() {
                    self.default(&a)?;
                }
                if a.t.is_none() {
                    b = self.number(b, op, None)?;
                    a = self.number(a, op, Some(&b))?;
                } else if b.t.is_none() {
                    a = self.number(a, op, None)?;
                    b = self.number(b, op, Some(&a))?;
                } else {
                    a = self.number(a, op, None)?;
                    b = self.number(b, op, None)?;
                }
                let (at, bt) = (a.t.as_ref().unwrap(), b.t.as_ref().unwrap());
                let base = if at.base == "Float" || bt.base == "Float" { "Float" } else { "Int" };
                let mut nullable = a.nullable || b.nullable;
                if (op == "/" || op == "%") && self.dialect.division_nullable {
                    let divisor = Self::bare(b.node);
                    let (mut lo, mut hi) = if bt.base == "Int" { bt.bounds() } else { (None, None) };
                    if divisor.kind == NK::Lit {
                        lo = Some(divisor.int);
                        hi = Some(divisor.int);
                    }
                    let nonzero = if divisor.kind == NK::Lit && divisor.op == "real" {
                        divisor.real != 0.0
                    } else {
                        lo.is_some_and(|l| l > 0) || hi.is_some_and(|h| h < 0)
                    };
                    nullable = nullable || !nonzero;
                }
                Ok(typed(SqlType::plain(base, base), nullable, node, aggregate))
            }
            NK::Like => {
                let a = self.infer(&node.args[0])?;
                let b = self.infer(&node.args[1])?;
                for x in [&a, &b] {
                    let bare = Self::bare(x.node);
                    if bare.kind == NK::Hole && self.hole(bare).1 {
                        let (t, o) = self.hole(bare);
                        return bad(
                            "E-EMB-004",
                            "a NULL never matches: compare an optional value with IS".into(),
                            bare.at,
                            vec![("expected", s("String")), ("found", s(&show(&t, o)))],
                        );
                    }
                }
                let aggregate = a.aggregate || b.aggregate;
                let a2 = self.text(a, "LIKE")?;
                let b2 = self.text(b, "LIKE")?;
                Ok(typed(boolean(), a2.nullable || b2.nullable, node, aggregate))
            }
            NK::In | NK::Between => {
                let left = self.infer(&node.args[0])?;
                let mut nullable = false;
                let mut aggregate = left.aggregate;
                for item in &node.args[1..] {
                    let x = self.infer(item)?;
                    nullable = self.compare(&left, &x, false)? || nullable;
                    aggregate = aggregate || x.aggregate;
                }
                Ok(typed(boolean(), nullable, node, aggregate))
            }
            NK::Is => {
                let a = self.infer(&node.args[0])?;
                let b = self.infer(&node.args[1])?;
                if Self::bare(b.node).kind == NK::Null {
                    if a.t.is_none() && Self::bare(a.node).kind == NK::Hole {
                        self.default(&a)?;
                    }
                    return Ok(typed(boolean(), false, node, a.aggregate));
                }
                self.compare(&a, &b, true)?;
                Ok(typed(boolean(), false, node, a.aggregate || b.aggregate))
            }
            NK::Case => {
                let case = node.case.as_ref().unwrap();
                let mut aggregate = false;
                if let Some(base) = &case.base {
                    let b = self.infer(base)?;
                    aggregate = b.aggregate;
                    for (condition, _) in &case.arms {
                        let c = self.infer(condition)?;
                        aggregate = aggregate || c.aggregate;
                        if b.t.is_none() && c.t.is_none() {
                            self.default(&b)?;
                        }
                        self.compare(&b, &c, false)?;
                    }
                } else {
                    for (condition, _) in &case.arms {
                        let c = self.infer(condition)?;
                        let c = self.need_bool(c, "`WHEN`")?;
                        aggregate = aggregate || c.aggregate;
                    }
                }
                let mut results = vec![];
                for (_, r) in &case.arms {
                    results.push(self.infer(r)?);
                }
                if let Some(o) = &case.otherwise {
                    results.push(self.infer(o)?);
                }
                let t = self.common(&results, "results of `CASE`")?;
                let nullable = case.otherwise.is_none() || results.iter().any(|r| r.nullable || self.hole_optional(r.node));
                Ok(typed(t, nullable, node, aggregate || results.iter().any(|r| r.aggregate)))
            }
            NK::Cast => {
                let inner = self.infer(&node.args[0])?;
                let target = match node.op.as_str() {
                    "INTEGER" => SqlType::plain("Int", "Int"),
                    "REAL" => float(),
                    _ => string(),
                };
                let mut inner = inner;
                if inner.t.is_none() {
                    let bare = Self::bare(inner.node);
                    if bare.kind == NK::Hole {
                        let (t, optional) = self.hole(bare);
                        let ok = (node.op == "INTEGER" && t.base == "Int" && !t.is_enum())
                            || (node.op == "REAL" && matches!(t.base.as_str(), "Int" | "Float") && !t.is_enum())
                            || node.op == "TEXT";
                        if !ok {
                            return bad(
                                "E-EMB-004",
                                format!(
                                    "`CAST(… AS {})` takes {}; found {}",
                                    node.op,
                                    if node.op == "INTEGER" { "an integer" } else { "a number" },
                                    self.describe(bare)
                                ),
                                bare.at,
                                vec![("expected", s(&target.show())), ("found", s(&show(&t, optional)))],
                            );
                        }
                        return Ok(typed(target, optional, node, false));
                    }
                    if bare.kind == NK::Null {
                        return Ok(typed(target, true, node, false));
                    }
                    inner = self.default(&inner)?;
                }
                let it = inner.t.clone().unwrap();
                if (node.op == "INTEGER" || node.op == "REAL") && (!matches!(it.base.as_str(), "Int" | "Float") || it.is_enum()) {
                    return bad(
                        "E-EMB-004",
                        format!("`CAST(… AS {})` takes a number; found {} of type {}", node.op, self.describe(inner.node), it.show()),
                        inner.node.at,
                        vec![("expected", s(&target.show())), ("found", s(&it.show()))],
                    );
                }
                Ok(typed(target, inner.nullable, node, inner.aggregate))
            }
            NK::Call => self.call(node),
        }
    }

    fn clause_text(&self) -> String {
        match self.clause {
            "where" => "`WHERE`",
            "on" => "`ON`",
            "group" => "`GROUP BY`",
            "limit" => "`LIMIT` or `OFFSET`",
            "set" => "`SET`",
            "values" => "`VALUES`",
            "returning" => "`RETURNING`",
            other => other,
        }
        .into()
    }

    fn call<'n>(&mut self, node: &'n Node) -> R<Typed<'n>> {
        let name = node.name.as_str();
        if AGGREGATES.contains(&name) && (!matches!(name, "MIN" | "MAX") || node.args.len() == 1) {
            if !matches!(self.clause, "result" | "having" | "order") {
                return bad(
                    "E-EMB-002",
                    format!(
                        "an aggregate (`{name}`) in {}: aggregates stand in the result columns, `HAVING` and `ORDER BY`",
                        self.clause_text()
                    ),
                    node.at,
                    vec![("construct", s("aggregate"))],
                );
            }
            if self.in_aggregate {
                return bad("E-EMB-002", format!("an aggregate (`{name}`) inside another"), node.at, vec![("construct", s("aggregate"))]);
            }
            self.in_aggregate = true;
            let result = self.aggregate(node);
            self.in_aggregate = false;
            return result;
        }
        let mut args = vec![];
        for a in &node.args {
            args.push(self.infer(a)?);
        }
        let aggregate = args.iter().any(|a| a.aggregate);
        if name == "MIN" || name == "MAX" {
            let t = self.common(&args, &format!("arguments of `{name}`"))?;
            let nullable = args.iter().any(|a| a.nullable || self.hole_optional(a.node));
            return Ok(typed(t, nullable, node, aggregate));
        }
        if name == "COALESCE" {
            let t = self.common(&args, "arguments of `COALESCE`")?;
            let nullable = args.iter().all(|a| a.nullable || self.hole_optional(a.node));
            return Ok(typed(t, nullable, node, aggregate));
        }
        let x = args.swap_remove(0);
        if matches!(name, "LOWER" | "UPPER" | "TRIM" | "LENGTH") {
            let x = self.text(x, name)?;
            return Ok(typed(if name == "LENGTH" { count_type() } else { string() }, x.nullable, node, aggregate));
        }
        // ABS
        if x.t.is_none() && Self::bare(x.node).kind == NK::Hole {
            let (t, optional) = self.hole(Self::bare(x.node));
            if !matches!(t.base.as_str(), "Int" | "Float") || t.is_enum() {
                return bad(
                    "E-EMB-004",
                    format!("`ABS` takes a number; found {}", self.describe(Self::bare(x.node))),
                    x.node.at,
                    vec![("expected", s("Int")), ("found", s(&show(&t, optional)))],
                );
            }
            return Ok(typed(t.dropped(), optional, node, aggregate));
        }
        let x = self.number(x, "ABS", None)?;
        Ok(typed(x.t.unwrap().dropped(), x.nullable, node, aggregate))
    }

    fn aggregate<'n>(&mut self, node: &'n Node) -> R<Typed<'n>> {
        let name = node.name.as_str();
        if node.op == "*" {
            return Ok(typed(count_type(), false, node, true));
        }
        let mut x = self.infer(&node.args[0])?;
        if x.t.is_none() {
            if Self::is_literal(x.node) {
                x = self.default(&x)?;
            } else {
                self.default(&x)?;
            }
        }
        if name == "COUNT" {
            return Ok(typed(count_type(), false, node, true));
        }
        let xt = x.t.clone().unwrap();
        let nullable = x.nullable || !self.grouped;
        if matches!(name, "SUM" | "AVG" | "TOTAL") {
            if !matches!(xt.base.as_str(), "Int" | "Float") || xt.is_enum() {
                return bad(
                    "E-EMB-004",
                    format!("`{name}` takes a number; found {} of type {}", self.describe(x.node), xt.show()),
                    x.node.at,
                    vec![("expected", s("Int")), ("found", s(&xt.show()))],
                );
            }
            if self.dialect.numeric_sums && (name == "AVG" || xt.base == "Int") {
                return bad(
                    "E-EMB-004",
                    format!("`{name}` of {} gives numeric on {}, which no Fortis column type holds", xt.show(), self.dialect.tag),
                    node.at,
                    vec![("expected", s("Int")), ("found", s("numeric"))],
                );
            }
            if name == "SUM" {
                return Ok(typed(xt.dropped(), nullable, node, true));
            }
            return Ok(typed(float(), if name == "TOTAL" { false } else { nullable }, node, true));
        }
        Ok(typed(xt, nullable, node, true))
    }

    fn typed_in<'n>(&mut self, node: &'n Node, clause: &'static str) -> R<Typed<'n>> {
        self.clause = clause;
        self.infer(node)
    }

    // -- writes
    /// A value written into a column: a hole or literal fits as to a `let`; a computed value by family.
    fn assign(&mut self, node: &Node, column: &Column) -> R<()> {
        let want = &column.ty;
        let bare = Self::bare(node);
        let storage = column.storage();
        let name = format!("`{storage}`");
        match bare.kind {
            NK::Hole => {
                let (t, optional) = self.hole(bare);
                if optional && !column.nullable {
                    return bad(
                        "E-EMB-004",
                        format!("{} may be null; column {name} is {}", self.describe(bare), want.show()),
                        bare.at,
                        vec![("column", s(&storage)), ("expected", s(&want.show())), ("found", s(&show(&t, optional)))],
                    );
                }
                let same = (t.kind == want.kind && t.identity() == want.identity())
                    || (t.kind == TypeKind::Plain && want.kind == TypeKind::Plain && t.base == "String" && want.base == "String");
                if !same {
                    return bad(
                        "E-EMB-004",
                        format!("{} does not fit column {name} of type {}", self.describe(bare), show(want, column.nullable)),
                        bare.at,
                        vec![("column", s(&storage)), ("expected", s(&show(want, column.nullable))), ("found", s(&show(&t, optional)))],
                    );
                }
                if want.kind == TypeKind::Plain && !within(t.bounds(), want.bounds()) {
                    return Err(refinement(
                        format!(
                            "{} is not proved within column {name}'s {}: narrow it first, `value as {} or fail`",
                            self.describe(bare),
                            want.show(),
                            want.show()
                        ),
                        Some(bare.at),
                        want.show(),
                        interval(t.bounds()),
                        disjoint(t.bounds(), want.bounds()),
                    ));
                }
                Ok(())
            }
            NK::Null => {
                if !column.nullable {
                    return bad(
                        "E-EMB-004",
                        format!("`NULL` into column {name}, which is not optional"),
                        bare.at,
                        vec![("column", s(&storage)), ("expected", s(&want.show())), ("found", s("NULL"))],
                    );
                }
                Ok(())
            }
            NK::Lit | NK::Bool => {
                let kind = if bare.kind == NK::Lit { bare.op.as_str() } else { "bool" };
                if want.is_enum() {
                    if kind != "str" || !want.variants.contains(&bare.text) {
                        return bad(
                            "E-EMB-004",
                            format!("{} is not a variant of {} ({})", literal_text(bare), want.ident, want.variants.join(", ")),
                            bare.at,
                            vec![("column", s(&storage)), ("expected", s(&want.show())), ("found", s(literal_text(bare).trim_matches('`')))],
                        );
                    }
                    return Ok(());
                }
                let ok = match kind {
                    "int" => matches!(want.base.as_str(), "Int" | "Float"),
                    "real" => want.base == "Float",
                    "str" => want.base == "String",
                    _ => want.base == "Bool",
                };
                if !ok {
                    return bad(
                        "E-EMB-004",
                        format!("{} does not fit column {name} of type {}", literal_text(bare), want.show()),
                        bare.at,
                        vec![("column", s(&storage)), ("expected", s(&want.show())), ("found", s(&Self::literal_type(bare).show()))],
                    );
                }
                if matches!(want.base.as_str(), "Int" | "String") && (kind == "int" || kind == "str") {
                    let measure = if kind == "int" { bare.int } else { bare.text.chars().count() as i128 };
                    if !within((Some(measure), Some(measure)), want.bounds()) {
                        return Err(refinement(
                            format!("{} is not within column {name}'s {}", literal_text(bare), want.show()),
                            Some(bare.at),
                            want.show(),
                            interval((Some(measure), Some(measure))),
                            true,
                        ));
                    }
                }
                Ok(())
            }
            _ => {
                let mut x = self.infer(node)?;
                if x.t.is_none() {
                    x = self.default(&x)?;
                }
                let xt = x.t.clone().unwrap();
                if x.nullable && !column.nullable {
                    return bad(
                        "E-EMB-004",
                        format!("{} may be NULL; column {name} is {}", self.describe(x.node), want.show()),
                        x.node.at,
                        vec![("column", s(&storage)), ("expected", s(&want.show())), ("found", s(&show(&xt, true)))],
                    );
                }
                let mut fits = want.base == xt.base || (want.base == "Float" && xt.base == "Int");
                if matches!(want.kind, TypeKind::Nominal | TypeKind::Enum) && matches!(xt.kind, TypeKind::Nominal | TypeKind::Enum) {
                    fits = want.identity() == xt.identity();
                }
                if !fits {
                    return bad(
                        "E-EMB-004",
                        format!(
                            "{} of type {} does not fit column {name} of type {}",
                            self.describe(x.node),
                            xt.show(),
                            show(want, column.nullable)
                        ),
                        x.node.at,
                        vec![("column", s(&storage)), ("expected", s(&show(want, column.nullable))), ("found", s(&show(&xt, x.nullable)))],
                    );
                }
                Ok(())
            }
        }
    }

    fn limit(&mut self, e: &Node) -> R<()> {
        self.clause = "limit";
        let bare = Self::bare(e);
        let want: Bounds = (Some(0), None);
        if bare.kind == NK::Hole {
            let (t, optional) = self.hole(bare);
            if optional || t.base != "Int" || t.is_enum() {
                return bad(
                    "E-EMB-004",
                    format!("`LIMIT` and `OFFSET` take Int<0..>; found {}", self.describe(bare)),
                    bare.at,
                    vec![("expected", s("Int<0..>")), ("found", s(&show(&t, optional)))],
                );
            }
            if !within(t.bounds(), want) {
                return Err(refinement(
                    format!("{} is not proved within Int<0..>: narrow it first, `n as Int<0..> or fail`", self.describe(bare)),
                    Some(bare.at),
                    "Int<0..>".into(),
                    interval(t.bounds()),
                    disjoint(t.bounds(), want),
                ));
            }
            return Ok(());
        }
        let mut x = self.infer(e)?;
        if x.t.is_none() {
            x = self.default(&x)?;
        }
        let xt = x.t.clone().unwrap();
        if xt.base != "Int" || xt.is_enum() || x.nullable {
            return bad(
                "E-EMB-004",
                format!("`LIMIT` and `OFFSET` take Int<0..>; found {} of type {}", self.describe(x.node), show(&xt, x.nullable)),
                x.node.at,
                vec![("expected", s("Int<0..>")), ("found", s(&show(&xt, x.nullable)))],
            );
        }
        if bare.kind == NK::Lit && bare.int < 0 {
            return Err(refinement(
                format!("`{}` is not within Int<0..>", bare.name),
                Some(bare.at),
                "Int<0..>".into(),
                interval((Some(bare.int), Some(bare.int))),
                true,
            ));
        }
        if bare.kind == NK::Unary && bare.op == "-" && Self::bare(&bare.args[0]).kind == NK::Lit {
            let inner = Self::bare(&bare.args[0]);
            let v = -inner.int;
            if v < 0 {
                return Err(refinement(
                    format!("`-{}` is not within Int<0..>", inner.name),
                    Some(bare.at),
                    "Int<0..>".into(),
                    interval((Some(v), Some(v))),
                    true,
                ));
            }
        }
        Ok(())
    }

    fn same_tree(&self, a: &Node, b: &Node) -> bool {
        let (a, b) = (Self::bare(a), Self::bare(b));
        if a.kind != b.kind {
            return false;
        }
        if a.kind == NK::Col {
            return self.res.get(&a.at) == self.res.get(&b.at);
        }
        if a.kind == NK::Case {
            return false;
        }
        let value_same = match a.kind {
            NK::Lit => a.int == b.int && a.real.to_bits() == b.real.to_bits() && a.text == b.text,
            NK::Bool => a.truth == b.truth,
            NK::Hole => a.hole == b.hole,
            _ => true,
        };
        value_same
            && a.op == b.op
            && a.name == b.name
            && a.negated == b.negated
            && a.distinct == b.distinct
            && a.args.len() == b.args.len()
            && a.args.iter().zip(&b.args).all(|(x, y)| self.same_tree(x, y))
    }

    fn grouped_visit(&self, st: &Statement, node: &Node) -> R<()> {
        if st.group.iter().any(|g| self.same_tree(node, g)) {
            return Ok(());
        }
        let n = Self::bare(node);
        if n.kind == NK::Call && AGGREGATES.contains(&n.name.as_str()) && (!matches!(n.name.as_str(), "MIN" | "MAX") || n.args.len() == 1) {
            return Ok(());
        }
        if n.kind == NK::Col {
            if matches!(self.res.get(&n.at), Some(Res::Alias(_))) {
                return Ok(());
            }
            let label = format!("{}{}", if n.qualifier.is_empty() { String::new() } else { format!("{}.", n.qualifier) }, n.name);
            return bad(
                "E-EMB-002",
                format!("column `{label}` stands outside an aggregate and outside `GROUP BY`: group by it, or aggregate it"),
                n.name_at,
                vec![("construct", s("ungrouped column"))],
            );
        }
        if let Some(case) = &n.case {
            let mut parts: Vec<&Node> = vec![];
            if let Some(b) = &case.base {
                parts.push(b);
            }
            if let Some(o) = &case.otherwise {
                parts.push(o);
            }
            for (c, r) in &case.arms {
                parts.push(c);
                parts.push(r);
            }
            for p in parts {
                self.grouped_visit(st, p)?;
            }
        }
        for a in &n.args {
            self.grouped_visit(st, a)?;
        }
        Ok(())
    }

    fn check_grouping(&self, st: &Statement, outputs: &[Output]) -> R<()> {
        for o in outputs {
            let rc = &st.columns[o.rc];
            if rc.star {
                let (entry, column) = o.star.unwrap();
                let grouped = st.group.iter().any(|g| {
                    let g = Self::bare(g);
                    g.kind == NK::Col && self.res.get(&g.at) == Some(&Res::Col(entry, column))
                });
                if !grouped {
                    return bad(
                        "E-EMB-002",
                        format!("column `{}` stands outside an aggregate and outside `GROUP BY`: group by it, or aggregate it", o.label),
                        rc.at,
                        vec![("construct", s("ungrouped column"))],
                    );
                }
            } else {
                self.grouped_visit(st, rc.expr.as_ref().unwrap())?;
            }
        }
        if let Some(h) = &st.having {
            self.grouped_visit(st, h)?;
        }
        for o in &st.order {
            self.grouped_visit(st, o)?;
        }
        Ok(())
    }

    fn outputs(&mut self, st: &Statement, clause: &'static str) -> R<(Vec<Output>, bool)> {
        let mut out = vec![];
        let mut aggregate = false;
        for (index, rc) in st.columns.iter().enumerate() {
            if rc.star {
                for (label, entry) in self.scope.clone() {
                    if !rc.qualifier.is_empty() && label.to_lowercase() != rc.qualifier.to_lowercase() {
                        continue;
                    }
                    let left = self.refs[entry].1 == Join::Left;
                    for (k, c) in self.table_of(entry).columns.iter().enumerate() {
                        Self::password(c, rc.at)?;
                        out.push(Output { label: c.storage(), t: c.ty.clone(), nullable: c.nullable || left, rc: index, star: Some((entry, k)) });
                    }
                }
            } else {
                let expr = rc.expr.as_ref().unwrap();
                let mut x = self.typed_in(expr, clause)?;
                if x.t.is_none() {
                    x = self.default(&x)?;
                }
                aggregate = aggregate || x.aggregate;
                let bare = Self::bare(expr);
                let label = if !rc.alias.is_empty() {
                    rc.alias.clone()
                } else if bare.kind == NK::Col {
                    match self.res.get(&bare.at) {
                        Some(Res::Col(entry, column)) => self.table_of(*entry).columns[*column].storage(),
                        _ => String::new(),
                    }
                } else {
                    String::new()
                };
                let t = x.t.clone().unwrap();
                self.rc_types[index] = Some((t.clone(), x.nullable));
                out.push(Output { label, t, nullable: x.nullable, rc: index, star: None });
            }
        }
        Ok((out, aggregate))
    }

    fn run(&mut self, st: &mut Statement) -> R<Vec<Output>> {
        // names: the tables, in order, then every column reference in order
        for k in 0..st.tables.len() {
            let found = self.find_table(&st.tables[k])?;
            st.tables[k].table = found;
        }
        self.refs = st.tables.iter().map(|r| (r.table, r.join)).collect();
        self.rc_types = vec![None; st.columns.len()];
        let st: &Statement = st;
        if st.kind == SK::Select {
            let mut seen: Vec<String> = vec![];
            for r in &st.tables {
                let label = if r.alias.is_empty() { r.name.clone() } else { r.alias.clone() };
                if seen.contains(&label.to_lowercase()) {
                    return bad(
                        "E-EMB-002",
                        format!("two tables in this statement are named `{label}`: give one an alias"),
                        r.at,
                        vec![("construct", s("duplicate table"))],
                    );
                }
                seen.push(label.to_lowercase());
            }
            self.scope = st.tables.iter().enumerate().map(|(k, r)| (if r.alias.is_empty() { r.name.clone() } else { r.alias.clone() }, k)).collect();
        } else {
            self.scope = vec![(st.tables[0].name.clone(), 0)];
        }
        let tables: &'a [Table] = self.tables;
        let target = &tables[st.tables[0].table];
        let missing = |column: &str, at: usize| -> Finding {
            let storages: Vec<String> = target.columns.iter().map(|c| c.storage()).collect();
            let close = nearest(column, &storages);
            let hint = close.first().map(|c| format!("; did you mean `{c}`?")).unwrap_or_default();
            finding(
                "E-NAM-001",
                format!("no column `{column}` in `{}`{hint}", target.name),
                Some(at),
                vec![("name", s(column)), ("candidates", list(&close))],
            )
        };
        if st.kind == SK::Insert {
            let mut names: Vec<String> = vec![];
            for (column, at) in &st.names {
                let Some(c) = Self::column_of(target, column) else {
                    return Err(missing(column, *at));
                };
                let c = &target.columns[c];
                if names.contains(&c.storage()) {
                    return bad(
                        "E-EMB-002",
                        format!("column `{}` is named twice", c.storage()),
                        *at,
                        vec![("construct", s("a column named twice"))],
                    );
                }
                Self::password(c, *at)?;
                names.push(c.storage());
            }
            let saved = std::mem::take(&mut self.scope);
            let values: Vec<&Node> = st.rows.iter().flatten().collect();
            self.resolve_all(&values, &[])?;
            self.scope = saved;
        }
        if st.kind == SK::Update {
            let mut names: Vec<String> = vec![];
            for (column, at, _) in &st.sets {
                let Some(c) = Self::column_of(target, column) else {
                    return Err(missing(column, *at));
                };
                let storage = target.columns[c].storage();
                if names.contains(&storage) {
                    return bad(
                        "E-EMB-002",
                        format!("column `{storage}` is assigned twice"),
                        *at,
                        vec![("construct", s("a column assigned twice"))],
                    );
                }
                names.push(storage);
            }
            let values: Vec<&Node> = st.sets.iter().map(|(_, _, e)| e).collect();
            self.resolve_all(&values, &[])?;
        }
        let mut exprs: Vec<&Node> = st.columns.iter().filter_map(|rc| rc.expr.as_ref()).collect();
        exprs.extend(st.tables.iter().filter_map(|r| r.on.as_ref()));
        exprs.extend(st.where_.iter());
        exprs.extend(st.group.iter());
        exprs.extend(st.having.iter());
        self.resolve_all(&exprs, &[])?;
        for rc in &st.columns {
            if rc.star && !rc.qualifier.is_empty() && !self.scope.iter().any(|(l, _)| l.to_lowercase() == rc.qualifier.to_lowercase()) {
                let labels: Vec<String> = self.scope.iter().map(|(l, _)| l.clone()).collect();
                return bad(
                    "E-NAM-001",
                    format!("no table or alias `{}` in this statement", rc.qualifier),
                    rc.at,
                    vec![("name", s(&rc.qualifier)), ("candidates", list(&nearest(&rc.qualifier, &labels)))],
                );
            }
        }
        let aliases: Vec<(usize, &ResultColumn)> = st.columns.iter().enumerate().filter(|(_, rc)| !rc.star).collect();
        let order: Vec<&Node> = st.order.iter().collect();
        self.resolve_all(&order, &aliases)?;
        for e in [&st.limit, &st.offset].into_iter().flatten() {
            let saved = std::mem::take(&mut self.scope);
            self.resolve_all(&[e], &[])?;
            self.scope = saved;
        }
        // types, clause by clause in source order
        self.grouped = !st.group.is_empty();
        if st.kind == SK::Select {
            let (outputs, mut aggregate_query) = self.outputs(st, "result")?;
            aggregate_query = aggregate_query || !st.group.is_empty();
            for r in &st.tables {
                if let Some(on) = &r.on {
                    let x = self.typed_in(on, "on")?;
                    self.need_bool(x, "`ON`")?;
                }
            }
            if let Some(w) = &st.where_ {
                let x = self.typed_in(w, "where")?;
                self.need_bool(x, "`WHERE`")?;
            }
            for g in &st.group {
                let x = self.typed_in(g, "group")?;
                if x.t.is_none() {
                    self.default(&x)?;
                }
            }
            if let Some(h) = &st.having {
                let x = self.typed_in(h, "having")?;
                self.need_bool(x, "`HAVING`")?;
                aggregate_query = true;
            }
            for o in &st.order {
                let x = self.typed_in(o, "order")?;
                if x.t.is_none() {
                    self.default(&x)?;
                }
                aggregate_query = aggregate_query || x.aggregate;
            }
            for e in [&st.limit, &st.offset].into_iter().flatten() {
                self.limit(e)?;
            }
            if aggregate_query {
                self.check_grouping(st, &outputs)?;
            }
            return Ok(outputs);
        }
        if st.kind == SK::Insert {
            let columns: Vec<&Column> =
                st.names.iter().map(|(n, _)| &target.columns[Self::column_of(target, n).unwrap()]).collect();
            self.clause = "values";
            for row in &st.rows {
                if row.len() != columns.len() {
                    return bad(
                        "E-EMB-002",
                        format!(
                            "`VALUES` gives {} value{} for {} column{}",
                            row.len(),
                            if row.len() == 1 { "" } else { "s" },
                            columns.len(),
                            if columns.len() == 1 { "" } else { "s" }
                        ),
                        row[0].at,
                        vec![("construct", s("VALUES"))],
                    );
                }
                for (e, c) in row.iter().zip(&columns) {
                    self.assign(e, c)?;
                }
            }
            if let Some(c) = target
                .columns
                .iter()
                .find(|c| !columns.iter().any(|n| n.name == c.name) && !c.nullable && !c.default && !c.generated)
            {
                return bad(
                    "E-EMB-004",
                    format!(
                        "`INSERT` into `{}` leaves out `{}`, which is not optional, has no default and is not a generated key",
                        target.name,
                        c.storage()
                    ),
                    st.tables[0].at,
                    vec![("column", s(&c.storage()))],
                );
            }
        }
        if st.kind == SK::Update {
            self.clause = "set";
            for (column, at, e) in &st.sets {
                let c = &target.columns[Self::column_of(target, column).unwrap()];
                if c.key {
                    return Err(finding(
                        "E-DATA-007",
                        format!(
                            "`SET` assigns the key `{}` of model {}: a model key is fixed when its row is made",
                            c.storage(),
                            target.model
                        ),
                        Some(*at),
                        vec![("model", s(&target.model)), ("entry", s(&c.name)), ("candidates", Json::Arr(vec![]))],
                    ));
                }
                Self::password(c, *at)?;
                self.assign(e, c)?;
            }
        }
        if let Some(w) = &st.where_ {
            let x = self.typed_in(w, "where")?;
            self.need_bool(x, "`WHERE`")?;
        }
        let (outputs, _) = self.outputs(st, "returning")?;
        Ok(outputs)
    }
}

// ---- rows ------------------------------------------------------------------------------------------------------

fn check_rows(outputs: &[Output], st: &Statement, expected: &Expected) -> R<Vec<(String, String)>> {
    let row = expected.row.as_ref().unwrap();
    let mut fields = vec![];
    match row.kind {
        RowKind::Scalar => {
            if outputs.len() != 1 {
                return bad(
                    "E-EMB-004",
                    format!("a row of {} takes one result column; this statement has {}", row.name, outputs.len()),
                    st.columns[outputs[1].rc].at,
                    vec![("expected", s(&row.name)), ("found", s(&format!("{} columns", outputs.len())))],
                );
            }
            let o = &outputs[0];
            fit(&o.t, o.nullable, row.ty.as_ref().unwrap(), row.nullable, &o.label, "", &row.name, st.columns[o.rc].at)?;
            return Ok(fields);
        }
        RowKind::Other => {
            return Err(finding(
                "E-EMB-004",
                format!("a row type is a model, a class that derives Codec, or one column type; found {}", row.name),
                None,
                vec![("expected", s("a model, a class that derives Codec, or a column type")), ("found", s(&row.name))],
            ))
        }
        _ => {}
    }
    let mut labels: Vec<String> = vec![];
    for o in outputs {
        let rc = &st.columns[o.rc];
        if labels.contains(&o.label.to_lowercase()) {
            return bad(
                "E-EMB-004",
                format!("two result columns are labelled `{}`: give one an alias with `AS`", o.label),
                rc.at,
                vec![("column", s(&o.label))],
            );
        }
        labels.push(o.label.to_lowercase());
        let position = if rc.alias.is_empty() { rc.at } else { rc.alias_at };
        let Some(f) = row
            .fields
            .iter()
            .find(|f| f.name.to_lowercase() == o.label.to_lowercase() || storage_name(&f.name).to_lowercase() == o.label.to_lowercase())
        else {
            return bad(
                "E-EMB-004",
                format!("column `{}` matches no field of {}", o.label, row.name),
                position,
                vec![("column", s(&o.label)), ("expected", s(&row.name))],
            );
        };
        fit(&o.t, o.nullable, &f.ty, f.nullable, &o.label, &f.name, &row.name, position)?;
        fields.push((o.label.clone(), f.name.clone()));
    }
    for f in &row.fields {
        if !fields.iter().any(|(_, name)| name == &f.name) && !f.init {
            return Err(finding(
                "E-EMB-004",
                format!(
                    "field `{}` of {} has no column: select `{}`, or give the field an initialiser",
                    f.name,
                    row.name,
                    storage_name(&f.name)
                ),
                None,
                vec![("field", s(&f.name)), ("expected", s(&row.name))],
            ));
        }
    }
    Ok(fields)
}

/// A column read into a field, as into a `let` of the field's type.
#[allow(clippy::too_many_arguments)]
fn fit(t: &SqlType, nullable: bool, want: &SqlType, optional: bool, label: &str, field_name: &str, row: &str, at: usize) -> R<()> {
    let column = if label.is_empty() { "the result column".to_string() } else { format!("column `{label}`") };
    let target = if field_name.is_empty() { format!("the row type {row}") } else { format!("field `{field_name}` of {row}") };
    let mut fields = vec![("column", s(label)), ("expected", s(&show(want, optional))), ("found", s(&show(t, nullable)))];
    if !field_name.is_empty() {
        fields.push(("field", s(field_name)));
    }
    if nullable && !optional {
        return bad("E-EMB-004", format!("{column} may be NULL; {target} is not optional"), at, fields);
    }
    let same = (t.kind == want.kind && t.identity() == want.identity())
        || (t.kind == TypeKind::Plain && want.kind == TypeKind::Plain && t.base == "String" && want.base == "String");
    if !same {
        return bad(
            "E-EMB-004",
            format!("{column} of type {} does not fit {target}, of type {}", t.show(), show(want, optional)),
            at,
            fields,
        );
    }
    if want.kind == TypeKind::Plain && !within(t.bounds(), want.bounds()) {
        return Err(refinement(
            format!(
                "{column} of type {} is not proved within {target}, of type {}: declare it `{}`, or narrow the column",
                t.show(),
                want.show(),
                want.ident
            ),
            Some(at),
            want.show(),
            interval(t.bounds()),
            disjoint(t.bounds(), want.bounds()),
        ));
    }
    Ok(())
}

// ---- the binding -----------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementKind {
    Query,
    Change,
    Returning,
    RawQuery,
    RawChange,
}

#[derive(Clone, Debug)]
pub struct Elaboration {
    pub kind: StatementKind,
    /// The statement with placeholders, without its header.
    pub text: String,
    pub header: String,
    pub params: Vec<String>,
    pub columns: Vec<String>,
    /// (label, field)
    pub fields: Vec<(String, String)>,
    pub scalar: bool,
    pub raw: bool,
}

impl Elaboration {
    pub fn statement(&self) -> String {
        format!("{} {}", self.header, self.text)
    }
}

/// JSON text as Python's `json.dumps` writes it (ASCII only), so both checkers spell headers alike.
pub fn json_text(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|i| json_text(i)).collect::<Vec<_>>().join(","))
}

fn json_pairs(items: &[(String, String)]) -> String {
    format!("{{{}}}", items.iter().map(|(k, v)| format!("{}:{}", json_text(k), json_text(v))).collect::<Vec<_>>().join(","))
}

pub fn header(
    dialect: &str,
    params: &[String],
    columns: &[String],
    fields: Option<&[(String, String)]>,
    hints: Option<&[(String, String)]>,
    scalar: bool,
    raw: bool,
) -> String {
    let mut parts = vec![
        format!("\"dialect\":{}", json_text(dialect)),
        format!("\"params\":{}", json_list(params)),
        format!("\"columns\":{}", json_list(columns)),
    ];
    if let Some(f) = fields {
        parts.push(format!("\"fields\":{}", json_pairs(f)));
    }
    if let Some(h) = hints {
        parts.push(format!("\"hints\":{}", json_pairs(h)));
    }
    if scalar {
        parts.push("\"scalar\":true".into());
    }
    if raw {
        parts.push("\"raw\":true".into());
    }
    format!("/*fortis.data {{{}}}*/", parts.join(","))
}

pub fn placeholders(segments: &[String], dialect: &Dialect) -> String {
    let mut out = String::new();
    for (i, seg) in segments.iter().enumerate() {
        out.push_str(seg);
        if i + 1 < segments.len() {
            out.push_str(&dialect.placeholder(i));
        }
    }
    out
}

/// Check one block (LR 16.3, the checker's rules 2 to 9) and give its statement, or the first finding.
pub fn verify(tag: &str, segments: &[String], holes: &[(SqlType, bool)], tables: &[Table], expected: &Expected) -> R<Elaboration> {
    let dialect = dialect(tag).expect("a known dialect");
    let (text, slots) = slot_text(segments);
    let hole_at: Vec<usize> = slots.keys().copied().collect();
    // 2. holes: each a type a column may have
    for (k, (t, optional)) in holes.iter().enumerate() {
        if !admitted(t) {
            return bad(
                "E-EMB-004",
                format!(
                    "a hole of type {}: a block hole takes an integer type, Float, Bool, String or StringView, a refinement or newtype of one, a payload-free enum, or one optional layer of these",
                    show(t, *optional)
                ),
                hole_at[k],
                vec![("found", s(&show(t, *optional)))],
            );
        }
    }
    // 3. mode, 4. lex
    let raw = matches!(expected.kind, ExpectedKind::RawQuery | ExpectedKind::RawChange);
    let toks = lex(&text, &slots)?;
    let params: Vec<String> = holes.iter().map(|(t, o)| hint(t, *o)).collect();
    if raw {
        return verify_raw(dialect, segments, &toks, expected, params);
    }
    // 6. parse
    let mut st = Parser { toks, i: 0, dialect }.statement()?;
    // 7, 8. names and types
    let mut checker = Checker {
        dialect,
        holes,
        tables,
        scope: vec![],
        refs: vec![],
        grouped: false,
        clause: "",
        in_aggregate: false,
        res: HashMap::new(),
        rc_types: vec![],
    };
    let outputs = checker.run(&mut st)?;
    // 9. the result
    let kind = match st.kind {
        SK::Select => StatementKind::Query,
        _ if st.returning => StatementKind::Returning,
        _ => StatementKind::Change,
    };
    let name_of = |k: StatementKind| match k {
        StatementKind::Query => "Query[R]",
        StatementKind::Change => "Change",
        _ => "ChangeReturning[R]",
    };
    let wanted = match expected.kind {
        ExpectedKind::None => None,
        ExpectedKind::Query => Some(StatementKind::Query),
        ExpectedKind::Change => Some(StatementKind::Change),
        ExpectedKind::Returning => Some(StatementKind::Returning),
        _ => Some(StatementKind::RawQuery),
    };
    if wanted.is_none() && kind != StatementKind::Change {
        let what = if kind == StatementKind::Query { "a SELECT block" } else { "a block with RETURNING" };
        return Err(finding(
            "E-EMB-004",
            format!("{what} needs its row type: annotate the binding, `let rows: {} = …`", name_of(kind).replace("[R]", "[Row]")),
            None,
            vec![("expected", s(name_of(kind)))],
        ));
    }
    if wanted.is_some_and(|w| w != kind) {
        let mut statement = match st.kind {
            SK::Select => "a SELECT",
            SK::Insert => "an INSERT",
            SK::Update => "an UPDATE",
            SK::Delete => "a DELETE",
        }
        .to_string();
        if kind == StatementKind::Returning {
            statement.push_str(" with RETURNING");
        }
        let found = if expected.show.is_empty() { format!("{:?}", expected.kind).to_lowercase() } else { expected.show.clone() };
        return Err(finding(
            "E-EMB-004",
            format!("{statement} block is {}, not {found}", name_of(kind)),
            None,
            vec![("expected", s(name_of(kind))), ("found", s(&found))],
        ));
    }
    let scalar_row = expected.row.as_ref().is_some_and(|r| r.kind == RowKind::Scalar);
    for o in &outputs {
        let rc = &st.columns[o.rc];
        if !rc.star && rc.alias.is_empty() && Checker::bare(rc.expr.as_ref().unwrap()).kind != NK::Col && !(scalar_row && outputs.len() == 1) {
            return bad(
                "E-EMB-002",
                "a computed result column needs a label: write `AS name`".into(),
                rc.at,
                vec![("construct", s("unlabelled column"))],
            );
        }
    }
    let mut fields = None;
    let mut scalar = false;
    if matches!(kind, StatementKind::Query | StatementKind::Returning) {
        fields = Some(check_rows(&outputs, &st, expected)?);
        scalar = scalar_row;
    }
    let columns: Vec<String> = outputs.iter().map(|o| hint(&o.t, o.nullable)).collect();
    let header = header(dialect.tag, &params, &columns, if scalar { None } else { fields.as_deref() }, None, scalar, false);
    Ok(Elaboration {
        kind,
        text: placeholders(segments, dialect),
        header,
        params,
        columns,
        fields: fields.unwrap_or_default(),
        scalar,
        raw: false,
    })
}

/// A raw block: checked only as text (LR 16.3, "Raw blocks").
fn verify_raw(dialect: &'static Dialect, segments: &[String], toks: &[Tok], expected: &Expected, params: Vec<String>) -> R<Elaboration> {
    let words: Vec<&Tok> = toks.iter().filter(|t| t.kind != TK::Eof).collect();
    if words.is_empty() {
        return bad("E-EMB-002", "a block needs one statement".into(), toks.last().unwrap().start, vec![("construct", s("empty"))]);
    }
    refused_first_word(words[0], dialect)?;
    for (i, t) in words.iter().enumerate() {
        if t.kind == TK::Param {
            return bad(
                "E-EMB-002",
                format!("a parameter written by hand (`{}`): write `${{value}}`", t.text),
                t.start,
                vec![("construct", s("parameter"))],
            );
        }
        if t.is_op(";") {
            return semicolon(t);
        }
        if t.kind == TK::Hole {
            let before = if i > 0 { Some(words[i - 1]) } else { None };
            let after = words.get(i + 1);
            let name_before = before.is_some_and(|b| {
                b.is_word(&["FROM", "JOIN", "INTO", "UPDATE", "TABLE", "AS", "INDEX", "VIEW", "TRIGGER"]) || b.is_op(".")
            });
            let name_after = after.is_some_and(|a| a.is_op(".") || a.is_op("("));
            if name_before || name_after {
                return bad("E-EMB-003", "a hole cannot stand where a name or keyword must".into(), t.start, vec![]);
            }
        }
    }
    let text = placeholders(segments, dialect);
    if expected.kind == ExpectedKind::RawChange {
        return Ok(Elaboration {
            kind: StatementKind::RawChange,
            text,
            header: header(dialect.tag, &params, &[], None, None, false, true),
            params,
            columns: vec![],
            fields: vec![],
            scalar: false,
            raw: true,
        });
    }
    let row = match &expected.row {
        Some(r) if r.kind != RowKind::Other => r,
        other => {
            let name = other.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| "?".into());
            return Err(finding(
                "E-EMB-004",
                format!("a row type is a model, a class that derives Codec, or one column type; found {name}"),
                None,
                vec![("expected", s("a model, a class that derives Codec, or a column type")), ("found", s(&name))],
            ));
        }
    };
    if row.kind == RowKind::Scalar {
        let columns = vec![hint(row.ty.as_ref().unwrap(), row.nullable)];
        return Ok(Elaboration {
            kind: StatementKind::RawQuery,
            text,
            header: header(dialect.tag, &params, &columns, None, None, true, true),
            params,
            columns,
            fields: vec![],
            scalar: true,
            raw: true,
        });
    }
    if let Some(secret) = row.fields.iter().find(|f| f.ty.kind == TypeKind::Password) {
        return Err(finding(
            "E-EMB-004",
            format!("field `{}` of {} holds a PasswordHash: read and write it through its model", secret.name, row.name),
            None,
            vec![("field", s(&secret.name)), ("expected", s(&row.name))],
        ));
    }
    let mut fields = vec![];
    let mut hints = vec![];
    for f in &row.fields {
        fields.push((f.name.clone(), f.name.clone()));
        let storage = storage_name(&f.name);
        if storage != f.name {
            fields.push((storage, f.name.clone()));
        }
        hints.push((f.name.clone(), hint(&f.ty, f.nullable)));
    }
    Ok(Elaboration {
        kind: StatementKind::RawQuery,
        text,
        header: header(dialect.tag, &params, &[], Some(&fields), Some(&hints), false, true),
        params,
        columns: vec![],
        fields,
        scalar: false,
        raw: true,
    })
}

// ---- shared-table entry point ----------------------------------------------------------------------------------

fn obj_map(j: Option<&Json>) -> BTreeMap<String, Json> {
    match j {
        Some(Json::Obj(m)) => m.clone(),
        _ => BTreeMap::new(),
    }
}

fn str_of<'j>(j: &'j Json, key: &str) -> &'j str {
    j.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn bool_of(j: &Json, key: &str) -> bool {
    j.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn tables_from_json(schema: &Json) -> Vec<Table> {
    let named = obj_map(schema.get("types"));
    schema
        .get("tables")
        .and_then(|t| t.as_arr())
        .map(|tables| {
            tables
                .iter()
                .map(|t| Table {
                    name: str_of(t, "table").into(),
                    model: str_of(t, "model").into(),
                    columns: t
                        .get("columns")
                        .and_then(|c| c.as_arr())
                        .map(|cs| {
                            cs.iter()
                                .map(|c| {
                                    let (ty, nullable) = parse_type(str_of(c, "type"), &named);
                                    Column {
                                        name: str_of(c, "name").into(),
                                        ty,
                                        nullable,
                                        key: bool_of(c, "key"),
                                        generated: bool_of(c, "generated"),
                                        default: bool_of(c, "default"),
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A case's expected type: `Query[R]`, `ChangeReturning[R]`, `RawQuery[R]`, `Change`, `RawChange`, another type's
/// name, or absent. R is a model, a row class of the schema, or a scalar type.
pub fn expected_from_spelling(spec: Option<&str>, schema: &Json, tables: &[Table]) -> Expected {
    let Some(spec) = spec else {
        return Expected { kind: ExpectedKind::None, show: String::new(), row: None };
    };
    let named = obj_map(schema.get("types"));
    for (prefix, kind) in [("Query[", ExpectedKind::Query), ("ChangeReturning[", ExpectedKind::Returning), ("RawQuery[", ExpectedKind::RawQuery)] {
        if let Some(inner) = spec.strip_prefix(prefix).and_then(|r| r.strip_suffix(']')) {
            let row = if let Some(t) = tables.iter().find(|t| t.model == inner) {
                Row {
                    kind: RowKind::Model,
                    name: inner.into(),
                    fields: t.columns.iter().map(|c| Field { name: c.name.clone(), ty: c.ty.clone(), nullable: c.nullable, init: c.default }).collect(),
                    ty: None,
                    nullable: false,
                }
            } else if let Some(fields) = schema.get("rows").and_then(|r| r.get(inner)).and_then(|f| f.as_arr()) {
                Row {
                    kind: RowKind::Class,
                    name: inner.into(),
                    fields: fields
                        .iter()
                        .map(|f| {
                            let (ty, nullable) = parse_type(str_of(f, "type"), &named);
                            Field { name: str_of(f, "name").into(), ty, nullable, init: bool_of(f, "init") }
                        })
                        .collect(),
                    ty: None,
                    nullable: false,
                }
            } else {
                let (ty, nullable) = parse_type(inner, &named);
                if admitted(&ty) {
                    Row { kind: RowKind::Scalar, name: show(&ty, nullable), fields: vec![], ty: Some(ty), nullable }
                } else {
                    Row { kind: RowKind::Other, name: inner.into(), fields: vec![], ty: None, nullable: false }
                }
            };
            return Expected { kind, show: spec.into(), row: Some(row) };
        }
    }
    let kind = match spec {
        "Change" => ExpectedKind::Change,
        "RawChange" => ExpectedKind::RawChange,
        _ => ExpectedKind::Other,
    };
    Expected { kind, show: spec.into(), row: None }
}

/// The `expect` object of a `tests/cases/data/blocks.json` case: the statement, or the finding.
pub fn case_outcome(data: &Json, schemas: &BTreeMap<String, Json>) -> Json {
    let schema = &schemas[str_of(data, "schema")];
    let named = obj_map(schema.get("types"));
    let tables = tables_from_json(schema);
    let holes: Vec<(SqlType, bool)> =
        data.get("holes").and_then(|h| h.as_arr()).map(|h| h.iter().map(|t| parse_type(t.as_str().unwrap_or(""), &named)).collect()).unwrap_or_default();
    let expected = expected_from_spelling(data.get("expected").and_then(|e| e.as_str()), schema, &tables);
    let segments: Vec<String> =
        data.get("segments").and_then(|s| s.as_arr()).map(|s| s.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let tag = data.get("dialect").and_then(|d| d.as_str()).unwrap_or("sqlite");
    match verify(tag, &segments, &holes, &tables, &expected) {
        Ok(e) => Json::obj([("statement", Json::str(e.statement()))]),
        Err(f) => {
            let mut out = vec![
                ("code", Json::str(&f.code)),
                ("offset", f.offset.map(|o| Json::Int(o as i64)).unwrap_or(Json::Null)),
                ("message", Json::str(&f.message)),
                ("fields", Json::Obj(f.fields.clone())),
            ];
            if !f.status.is_empty() {
                out.push(("status", Json::str(&f.status)));
            }
            Json::obj(out)
        }
    }
}

// ---- the binding in the checker (LR 16.3; the checker's rules 1 to 10) ---------------------------------------------

use crate::typer::{ftok, Env, Typer};
use crate::types::{known, strip, unknown, Type};
use fortis_syntax::lexer::Token;
use fortis_syntax::view::N;

const KIT: &str = "fortis.data";
const RULE: &str = "LANG-16-03";
const SCALAR_NAMES: &[&str] =
    &["Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte", "Float", "Bool", "String", "StringView"];

fn kit_name(kind: StatementKind) -> &'static str {
    match kind {
        StatementKind::Query => "Query",
        StatementKind::Change => "Change",
        StatementKind::Returning => "ChangeReturning",
        StatementKind::RawQuery => "RawQuery",
        StatementKind::RawChange => "RawChange",
    }
}

fn block_kind(name: &str) -> Option<ExpectedKind> {
    Some(match name {
        "Query" => ExpectedKind::Query,
        "ChangeReturning" => ExpectedKind::Returning,
        "RawQuery" => ExpectedKind::RawQuery,
        "Change" => ExpectedKind::Change,
        "RawChange" => ExpectedKind::RawChange,
        _ => return None,
    })
}

/// A Fortis string literal (LR 3.5): its escapes, and `$` escaped so no interpolation starts.
pub fn fortis_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '$' => out.push_str("\\$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn encoder(k: usize, t: &SqlType, optional: bool, string: &str) -> String {
    let hole = format!("fortisDataHole{k}");
    let text = |v: &str| if t.ident == "StringView" { format!("{string}.from({v}).toText()") } else { format!("({v}).toText()") };
    if optional {
        format!("(match {hole} {{\nnull => \"null\"\npresent(fortisDataValue) => {}\n}})", text("fortisDataValue"))
    } else {
        text(&hole)
    }
}

impl<'a> Typer<'a> {
    /// A checker type as the binding sees it: (type, optional).
    pub fn sql_type(&self, t: &Type) -> (SqlType, bool) {
        let t = crate::literals::concrete(strip(t));
        match &t {
            Type::Optional(inner) => {
                let inner = crate::literals::concrete(strip(inner));
                if matches!(inner, Type::Optional(_)) {
                    return (SqlType::unsupported(&format!("{}?", inner.show())), true);
                }
                (self.sql_type_of(&inner), true)
            }
            _ => (self.sql_type_of(&t), false),
        }
    }

    fn sql_type_of(&self, t: &Type) -> SqlType {
        let (named, lo, hi) = match t {
            Type::Refined { base, lo, hi, .. } => (base.clone(), *lo, *hi),
            Type::Named(n) => (n.clone(), None, None),
            other => return SqlType::unsupported(&other.show()),
        };
        let as_type = Type::Named(named.clone());
        if !named.args.is_empty() {
            return SqlType::unsupported(&t.show());
        }
        if self.dc.is_core_type(&as_type) && SCALAR_NAMES.contains(&named.name.as_str()) {
            let name = match named.name.as_str() {
                "Int64" => "Int",
                "UInt" => "UInt64",
                "Byte" => "UInt8",
                other => other,
            };
            let base = if integer_range(name).is_some() { "Int" } else if name == "StringView" { "String" } else { name };
            let key = if name == "StringView" { "String".to_string() } else { String::new() };
            return SqlType { lo, hi, key, ..SqlType::plain(name, base) };
        }
        let Some(d) = self.decl_of(&as_type) else {
            return SqlType::unsupported(&t.show());
        };
        let key = format!("{}/{}.{}", d.package, d.module, d.name);
        if d.module == "fortis.security" && d.name == "PasswordHash" {
            return SqlType { kind: TypeKind::Password, key, ..SqlType::plain(&d.name, "String") };
        }
        if d.kind == "enum" && d.type_params.is_empty() && !d.variants.is_empty() && d.variants.values().all(|p| p.is_empty()) {
            return SqlType { kind: TypeKind::Enum, variants: d.variants.keys().cloned().collect(), key, ..SqlType::plain(&d.name, "String") };
        }
        if d.kind == "type" && d.type_params.is_empty() {
            if let Some(alias) = d.alias.clone() {
                let (inner, inner_optional) = self.sql_type(&alias);
                if inner_optional || inner.kind != TypeKind::Plain {
                    return SqlType { key, ..SqlType::unsupported(&d.name) };
                }
                let (lo, hi) = if inner.base == "Int" { inner.bounds() } else { (inner.lo, inner.hi) };
                return SqlType { kind: TypeKind::Nominal, lo, hi, key, ..SqlType::plain(&d.name, &inner.base) };
            }
        }
        SqlType { key, ..SqlType::unsupported(&d.name) }
    }

    /// The tables of the models this module declares or imports (the owner's decision of 9 December), with this
    /// checker's own field types, and each model's declaration as (module, name).
    fn sql_tables(&self) -> (Vec<Table>, Vec<(String, String)>) {
        let mut tables = vec![];
        let mut decls = vec![];
        for m in fortis_di::models::visible_models(&self.dc.file) {
            let Some(d) = self.dc.table.get(&m.name) else { continue };
            if d.kind != "class" {
                continue;
            }
            let mut columns = vec![];
            for c in &m.columns {
                let Some((ft, _, _)) = d.fields.get(&c.name) else { continue };
                let (ty, nullable) = self.sql_type(ft);
                columns.push(Column { name: c.name.clone(), ty, nullable, key: c.key, generated: c.generated, default: c.default.is_some() });
            }
            tables.push(Table { name: m.table.clone(), model: d.name.clone(), columns });
            decls.push((d.module.clone(), d.name.clone()));
        }
        (tables, decls)
    }

    fn sql_row(&self, t: &Type, tables: &[Table], decls: &[(String, String)]) -> Row {
        let t = crate::literals::concrete(strip(t));
        let (ty, nullable) = self.sql_type(&t);
        if admitted(&ty) {
            return Row { kind: RowKind::Scalar, name: show(&ty, nullable), fields: vec![], ty: Some(ty), nullable };
        }
        if let Some(d) = self.decl_of(&t) {
            if let Some(i) = decls.iter().position(|(m, n)| m == &d.module && n == &d.name) {
                let table = &tables[i];
                return Row {
                    kind: RowKind::Model,
                    name: d.name.clone(),
                    fields: table.columns.iter().map(|c| Field { name: c.name.clone(), ty: c.ty.clone(), nullable: c.nullable, init: c.default }).collect(),
                    ty: None,
                    nullable: false,
                };
            }
            if d.kind == "class" && d.type_params.is_empty() && matches!(t, Type::Named(_)) {
                let visible = d.fields.iter().all(|(_, (_, exported, _))| *exported || d.module == self.module);
                if !visible || !self.dc.implements(&t, "Decodable") {
                    return Row { kind: RowKind::Other, name: t.show(), fields: vec![], ty: None, nullable: false };
                }
                let fields = d
                    .fields
                    .iter()
                    .map(|(name, (ft, _, has_default))| {
                        let (ty, nullable) = self.sql_type(ft);
                        Field { name: name.clone(), ty, nullable, init: *has_default }
                    })
                    .collect();
                return Row { kind: RowKind::Class, name: d.name.clone(), fields, ty: None, nullable: false };
            }
        }
        Row { kind: RowKind::Other, name: t.show(), fields: vec![], ty: None, nullable: false }
    }

    fn sql_expected(&self, expected: Option<&Type>, tables: &[Table], decls: &[(String, String)]) -> (Expected, Option<Type>) {
        let Some(expected) = expected else {
            return (Expected { kind: ExpectedKind::None, show: String::new(), row: None }, None);
        };
        let t = crate::literals::concrete(strip(expected));
        if let (Type::Named(n), Some(d)) = (&t, self.decl_of(&t)) {
            if d.module == KIT {
                if let Some(kind) = block_kind(&d.name) {
                    if matches!(kind, ExpectedKind::Query | ExpectedKind::Returning | ExpectedKind::RawQuery) {
                        let Some(arg) = n.args.first() else {
                            return (Expected { kind: ExpectedKind::Other, show: t.show(), row: None }, None);
                        };
                        let row = self.sql_row(arg, tables, decls);
                        return (Expected { kind, show: t.show(), row: Some(row) }, Some(arg.clone()));
                    }
                    return (Expected { kind, show: t.show(), row: None }, None);
                }
            }
        }
        (Expected { kind: ExpectedKind::Other, show: t.show(), row: None }, None)
    }

    fn sql_record(&mut self, f: &Finding, tok: &Token, tag: &str) {
        let mut fields = f.fields.clone();
        if f.code.starts_with("E-EMB-") {
            fields.insert("binding".into(), Json::str(tag));
            fields.insert("context".into(), Json::str(format!("{tag} block")));
        } else if f.code == "E-NAM-001" {
            fields.insert("binding".into(), Json::str(tag));
        }
        self.rec(&f.code, f.message.clone(), RULE, tok, Json::Obj(fields));
        if !f.status.is_empty() {
            if let Some(r) = self.dc.records.last_mut() {
                r.status = if f.status == "violated" { "violated" } else { "unproved" };
            }
        }
    }

    fn sql_alias(&mut self, d: crate::decls::DeclRef<'a>) -> String {
        if let Some((key, _)) = self
            .dc
            .table
            .decls
            .iter()
            .find(|(_, found)| found.name == d.name && found.module == d.module && found.type_identity() == d.type_identity())
        {
            return key.clone();
        }
        let mut n = 0;
        loop {
            let key = format!("SqlBlockType{n}");
            if self.dc.table.get(&key).is_none() {
                self.dc.table.decls.insert(&key, d);
                return key;
            }
            n += 1;
        }
    }

    /// The spelling of a type in generated code: each declaration by a name this module resolves to it.
    fn sql_source_type(&mut self, t: &Type) -> String {
        let t = crate::literals::concrete(strip(t));
        match &t {
            Type::Optional(inner) => format!("{}?", self.sql_source_type(inner)),
            Type::Refined { base, lo, hi, kind } => {
                let name = self.sql_source_type(&base.as_type());
                let bounds = format!(
                    "{}..{}",
                    lo.map(|v| v.to_string()).unwrap_or_default(),
                    hi.map(|v| v.to_string()).unwrap_or_default()
                );
                if kind == "range" { format!("{name}<{bounds}>") } else { format!("{name}<{kind}: {bounds}>") }
            }
            Type::Named(n) => {
                let name = match self.decl_of(&t) {
                    Some(d) => self.sql_alias(d),
                    None => n.name.clone(),
                };
                if n.args.is_empty() {
                    name
                } else {
                    let args: Vec<String> = n.args.iter().map(|a| self.sql_source_type(a)).collect();
                    format!("{name}[{}]", args.join(", "))
                }
            }
            _ => t.show(),
        }
    }

    fn sql_core(&mut self, name: &str, module: &str) -> String {
        match self.dc.decl_by_module(name, module, None) {
            Some(d) => self.sql_alias(d),
            None => name.into(),
        }
    }

    pub fn sql_block(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let tk = ftok(node);
        let Ok(block) = fortis_syntax::blocks::scan_block(&tk.text, 0, tk.line, tk.col) else {
            return unknown("malformed block");
        };
        let tag = block.tag.clone();
        let saved_own = self.own.clone();
        let saved_flight = self.in_flight.clone();
        let saved_handing = self.handing.clone();
        let saved_facts = self.facts.clone();
        let saved_carried = self.carried.clone();
        let saved_drops = self.drops.clone();
        let saved_borrows = self.temporary_borrows.clone();
        let mut holes = vec![];
        for (i, (source, line, col)) in block.holes.iter().enumerate() {
            let Some(parsed) = crate::typer::expr::hole_tree_at(tk, i, source) else {
                return unknown("malformed block hole");
            };
            let before = self.eff.clone();
            for effect in before.effect_set() {
                self.eff.remove(&effect);
            }
            let t = self.infer(Some(N::new(&parsed.root, &parsed.toks)), env, None);
            let bad = self.eff.has("fail") || self.eff.has("suspend");
            self.eff.remove("fail");
            self.eff.remove("suspend");
            self.eff.imports(&before, None, &[]);
            self.eff.sites.extend(before.sites);
            if bad {
                let mut at = tk.clone();
                at.line = *line;
                at.col = *col;
                let f = finding("E-EMB-004", "a block hole is infallible and non-suspending".into(), None, vec![]);
                self.sql_record(&f, &at, &tag);
                return unknown("fallible hole");
            }
            holes.push(self.sql_type(&t));
        }
        // The hole walk established the holes' types; the elaborated call is the ordinary walk that owns the values
        // and their loans, so the speculative ownership facts are restored before it.
        self.own = saved_own;
        self.in_flight = saved_flight;
        self.handing = saved_handing;
        self.facts = saved_facts;
        self.carried = saved_carried;
        self.drops = saved_drops;
        self.temporary_borrows = saved_borrows;
        let (tables, decls) = self.sql_tables();
        let (wanted, row_type) = self.sql_expected(expected, &tables, &decls);
        let elab = match verify(&tag, &block.segments, &holes, &tables, &wanted) {
            Ok(e) => e,
            Err(f) => {
                let mut positions = vec![];
                let mut cursor = 0;
                for (i, seg) in block.segments.iter().enumerate() {
                    let len = seg.chars().count();
                    positions.extend_from_slice(&block.positions[cursor..cursor + len]);
                    cursor += len;
                    if let Some((source, line, col)) = block.holes.get(i) {
                        positions.push(block.positions[cursor]);
                        if let Some(at) = block.positions.iter().position(|p| *p == (*line, *col)) {
                            cursor = at + source.chars().count() + 1;
                        }
                    }
                }
                positions.push(*block.positions.last().unwrap_or(&(tk.line, tk.col)));
                let (line, col) = f.offset.and_then(|o| positions.get(o).copied()).unwrap_or((tk.line, tk.col));
                let mut at = tk.clone();
                at.line = line;
                at.col = col;
                self.sql_record(&f, &at, &tag);
                return unknown("invalid SQL");
            }
        };
        let Some(kit_decl) = self.dc.decl_by_module(kit_name(elab.kind), KIT, None) else {
            return unknown("the data kit's block types");
        };
        let result = crate::decls::named_of_decl(&kit_decl, row_type.iter().cloned().collect());
        if node.node.html_expansion.get().is_none() {
            let string = self.sql_core("String", "fortis.prelude");
            let list = self.sql_core("List", "fortis.prelude");
            let view = self.sql_core("StringView", "fortis.prelude");
            let outcome = self.sql_core("Outcome", "fortis.prelude");
            let kit = self.sql_alias(kit_decl);
            let params: Vec<String> = holes.iter().enumerate().map(|(k, (t, optional))| encoder(k, t, *optional, &string)).collect();
            let fields = format!("statement: {}, params: {list}[{string}].of({})", fortis_string(&elab.statement()), params.join(", "));
            let template = match (&wanted.row, &row_type) {
                (Some(row), Some(rt)) => {
                    let (inner, outer) = if row.kind == RowKind::Scalar && row.nullable {
                        let inner = self.sql_source_type(&match crate::literals::concrete(strip(rt)) {
                            Type::Optional(i) => *i,
                            other => other,
                        });
                        (inner.clone(), format!("{inner}?"))
                    } else {
                        let s = self.sql_source_type(rt);
                        (s.clone(), s)
                    };
                    let decode = if row.kind == RowKind::Scalar && row.nullable {
                        format!(
                            "pure fn(fortisDataText: {view}) {outcome}[{outer}] => if fortisDataText == \"null\" {{\ngive {outcome}[{outer}].success(null)\n}} else {{\ngive match {inner}.fromText(fortisDataText) {{\nsuccess(fortisDataValue) => {outcome}[{outer}].success(move fortisDataValue)\nfailure(fortisDataFailure) => {outcome}[{outer}].failure(move fortisDataFailure)\n}}\n}}"
                        )
                    } else {
                        format!("pure fn(fortisDataText: {view}) {outcome}[{inner}] => {inner}.fromText(fortisDataText)")
                    };
                    format!("{kit}[{outer}]({fields}, decode: {decode})")
                }
                _ => format!("{kit}({fields})"),
            };
            // splice each hole's own source text in place of its placeholder, keeping the ranges it came from
            let template_chars: Vec<char> = template.chars().collect();
            let mut starts = vec![0];
            for (i, c) in template_chars.iter().enumerate() {
                if *c == '\n' {
                    starts.push(i + 1);
                }
            }
            let template_tokens = fortis_syntax::lex(&template).expect("generated SQL template");
            let mut sites: Vec<(usize, usize, usize)> = template_tokens
                .iter()
                .filter_map(|t| {
                    t.text
                        .strip_prefix("fortisDataHole")
                        .and_then(|k| k.parse::<usize>().ok())
                        .map(|i| (starts[t.line - 1] + t.col - 1, t.text.chars().count(), i))
                })
                .collect();
            sites.sort_by_key(|s| s.0);
            let mut chars = Vec::new();
            let mut ranges = vec![];
            let mut previous = 0;
            for (at, len, i) in sites {
                chars.extend_from_slice(&template_chars[previous..at]);
                let start = chars.len();
                chars.extend(block.holes[i].0.chars());
                ranges.push((start, chars.len(), i));
                previous = at + len;
            }
            chars.extend_from_slice(&template_chars[previous..]);
            let text: String = chars.into_iter().collect();
            let mut parsed = match fortis_syntax::parse_from(&text, "expr") {
                Ok(p) => p,
                Err(e) => {
                    let f = finding("E-EMB-004", format!("SQL elaboration could not form core code: {e:?}"), None, vec![]);
                    self.sql_record(&f, tk, &tag);
                    return result;
                }
            };
            let mut line_starts = vec![0];
            for (i, c) in text.chars().enumerate() {
                if c == '\n' {
                    line_starts.push(i + 1);
                }
            }
            for token in &mut parsed.toks {
                let at = line_starts[token.line - 1] + token.col - 1;
                let original = ranges.iter().find(|(start, end, _)| *start <= at && at < *end);
                token.generated = if original.is_none() { Some("sqlite") } else { None };
                let map = |line: usize, col: usize| {
                    let at = line_starts[line - 1] + col - 1;
                    if let Some((start, _, index)) = ranges.iter().find(|(start, end, _)| *start <= at && at < *end) {
                        (block.holes[*index].1, block.holes[*index].2 + at - start)
                    } else {
                        // each generated token keeps a place of its own, counted from the block's, as html's do: a
                        // lambda's closure identity and effect summary follow its place (8.4)
                        (line + tk.line - 1, col + if line == 1 { tk.col - 1 } else { 0 })
                    }
                };
                for (_, line, col) in &mut token.interps {
                    (*line, *col) = map(*line, *col);
                }
                (token.line, token.col) = map(token.line, token.col);
            }
            let _ = node.node.html_expansion.set(Box::new(parsed));
        }
        let p = node.node.html_expansion.get().unwrap();
        let source_closure = self.summaries.get("closure").cloned();
        let root = N::new(&p.root, &p.toks);
        let made = self.infer(Some(root), env, Some(&result));
        // the value the expansion makes is the block's: whoever takes the block takes it, so it is not a temporary the
        // statement destroys (7.9, 11.3)
        self.hand_on(Some(root));
        if let Some(summary) = source_closure {
            self.summaries.insert("closure".into(), summary);
        } else {
            self.summaries.remove("closure");
        }
        crate::journal::elaboration(&self.dc.file, tk.line, tk.col, &tk.text, crate::html::core_text(p));
        // the constructed value's type carries what destroying its decoder does (a pure closure's nothing), which the
        // declared type cannot (11.3, X-881)
        if known(&made) { made } else { result }
    }
}
