//! The canonical codec of the VM (Language Reference 6.10; DEL-38), a port of the definitional interpreter's
//! (interpreter/codec.py). Both formats are published in conformance/codec/FORMAT.md.
//!
//! Encoding follows the value; decoding follows the expected type (a descriptor built from the IR type and the
//! program's type definitions), running refinements and nominal validation, and yields a `codec.invalid`,
//! `codec.unknown_field` or refinement failure value instead of raising.

use fortis_mir::model::{Expr, Program, TypeKind};
use fortis_runtime::Decimal;
use fortis_types::types::Type;

use crate::machine::{dynamic, Frame, Vm, R};
use crate::sync::Rc;
use crate::value::{display, freeze, shared, EnumVal, FailureVal, Obj, OrderedMap, RecordVal, TupleVal, Value};

const MAGIC: &[u8; 4] = b"FTB\x01";

/// LEB128 lengths: an integer, count or code point takes at most 11 seven-bit groups (77 bits, past every integer
/// type); a `Decimal` coefficient has its own limit, 14 groups (98 bits), checked against 2^96 - 1 (FORMAT.md;
/// D-1686), as in the interpreter's codec.
const VARINT_GROUPS: u32 = 11;
const COEFF_GROUPS: u32 = 14;
const T_NULL: u8 = 0x00;
const T_FALSE: u8 = 0x01;
const T_TRUE: u8 = 0x02;
const T_INT: u8 = 0x03;
const T_FLOAT: u8 = 0x04;
const T_DECIMAL: u8 = 0x05;
const T_STRING: u8 = 0x06;
const T_BYTES: u8 = 0x07;
const T_LIST: u8 = 0x08;
const T_MAP: u8 = 0x09;
const T_RECORD: u8 = 0x0A;
const T_VARIANT: u8 = 0x0B;
const T_DURATION: u8 = 0x0C;
const T_TIMESTAMP: u8 = 0x0D;
const T_SCALAR: u8 = 0x0E;
const T_FLOAT32: u8 = 0x0F;
const T_SET: u8 = 0x10;
const T_TUPLE: u8 = 0x11;

/// A decoding failure: its code and detail become the failure value.
struct Invalid {
    code: &'static str,
    detail: String,
}

type D<T> = Result<T, Invalid>;

fn bad<T>(detail: impl Into<String>) -> D<T> {
    Err(Invalid { code: "codec.invalid", detail: detail.into() })
}

// ---------------------------------------------------------------------------------------------- shared helpers

fn float_text(x: f64) -> String {
    if x.is_nan() {
        return "\"NaN\"".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "\"Infinity\"".into() } else { "\"-Infinity\"".into() };
    }
    fortis_runtime::float::display(x)
}

pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Strict base64 (Python's `b64decode(validate=True)`): the standard alphabet, padding to a multiple of four.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&x| x == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (ci, chunk) in bytes.chunks(4).enumerate() {
        let last = ci == bytes.len() / 4 - 1;
        let pads = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pads > 2 || (pads > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if i >= 4 - pads { 0 } else { val(c)? };
            n = (n << 6) | v;
        }
        out.push((n >> 16) as u8);
        if pads < 2 {
            out.push((n >> 8) as u8);
        }
        if pads < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

fn varint(out: &mut Vec<u8>, mut n: u128) {
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            return;
        }
    }
}

fn zigzag(n: i128) -> u128 {
    if n >= 0 {
        (n as u128) << 1
    } else {
        (((-(n + 1)) as u128) << 1) + 1
    }
}

// ---------------------------------------------------------------------------------------------- encoding

/// The fields of a class value in declaration order.
fn class_fields(prog: &Program, o: &Obj) -> Vec<(String, Value)> {
    let decl = prog.types.iter().find(|t| t.name == *o.ty).and_then(|t| match &t.kind {
        TypeKind::Class { fields } => Some(fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>()),
        _ => None,
    });
    match decl {
        Some(names) => names.into_iter().filter_map(|n| o.get(&n).map(|v| (n, v.clone()))).collect(),
        None => o.fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
    }
}

/// A variant's payload in declaration order.
fn variant_fields(prog: &Program, e: &EnumVal) -> Vec<(String, Value)> {
    let decl = prog.types.iter().find(|t| t.name == *e.ty).and_then(|t| match &t.kind {
        TypeKind::Enum { variants } => variants.iter().find(|v| v.name == *e.variant).map(|v| v.fields.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>()),
        _ => None,
    });
    match decl {
        Some(names) => names.into_iter().filter_map(|n| e.fields.iter().find(|(k, _)| **k == *n).map(|(_, v)| (n.clone(), v.clone()))).collect(),
        None => e.fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
    }
}

fn variant_index(prog: &Program, e: &EnumVal) -> usize {
    prog.types
        .iter()
        .find(|t| t.name == *e.ty)
        .and_then(|t| match &t.kind {
            TypeKind::Enum { variants } => variants.iter().position(|v| v.name == *e.variant),
            _ => None,
        })
        .unwrap_or(0)
}

pub fn to_text(prog: &Program, v: &Value) -> R<String> {
    text_of(prog, v, false)
}

/// The JSON wire text of a value (Platform 4.5; X-903): the canonical text with the wire rules of
/// `fortis_runtime::json` and an enum variant with a payload written `{"kind": "Variant", ...}`.
pub fn to_json(prog: &Program, v: &Value) -> R<String> {
    text_of(prog, v, true)
}

fn text_of(prog: &Program, v: &Value, wire: bool) -> R<String> {
    Ok(match v {
        Value::Null => "null".into(),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Int(n) => if wire { fortis_runtime::json::int_text(*n) } else { n.to_string() },
        Value::Float(x) => float_text(*x),
        // the shortest digits that read back to the same binary32, as it displays (6.10; D-2003, D-2059)
        Value::F32(x) if x.is_finite() => fortis_runtime::float::display32(*x),
        Value::F32(x) => float_text(*x as f64),
        Value::Str(s) | Value::Scalar(s) => json_string(s),
        Value::Dec(d) => json_string(&d.to_string()),
        Value::Dur(ns) => if wire { fortis_runtime::json::int_text(*ns as i128) } else { ns.to_string() },
        Value::Time(ns) => json_string(&fortis_runtime::time::display_timestamp(*ns)),
        Value::Bytes(b) => json_string(&if wire { fortis_runtime::json::base64url_encode(b) } else { base64_encode(b) }),
        Value::Map(m) => {
            let parts: R<Vec<String>> = m.borrow().entries.iter().map(|(k, x)| Ok(format!("[{},{}]", text_of(prog, k, wire)?, text_of(prog, x, wire)?))).collect();
            format!("[{}]", parts?.join(","))
        }
        Value::Set(m) => {
            let parts: R<Vec<String>> = m.borrow().entries.iter().map(|(k, _)| text_of(prog, k, wire)).collect();
            format!("[{}]", parts?.join(","))
        }
        Value::List(items) | Value::Array(items) | Value::FixedList(items, _) => {
            let parts: R<Vec<String>> = items.borrow().iter().map(|x| text_of(prog, x, wire)).collect();
            format!("[{}]", parts?.join(","))
        }
        Value::Tuple(items) => {
            let parts: R<Vec<String>> = items.iter().map(|x| text_of(prog, x, wire)).collect();
            format!("[{}]", parts?.join(","))
        }
        Value::Record(fs) => {
            let parts: R<Vec<String>> = fs.borrow().iter().map(|(k, x)| Ok(format!("{}:{}", json_string(k), text_of(prog, x, wire)?))).collect();
            format!("{{{}}}", parts?.join(","))
        }
        Value::Obj(o) => {
            if o.borrow().ty.as_ref() == "PasswordHash" { return text_of(prog, &o.borrow().fields[0].1, wire); }
            let fs = class_fields(prog, &o.borrow());
            let parts: R<Vec<String>> = fs.iter().map(|(k, x)| Ok(format!("{}:{}", json_string(k), text_of(prog, x, wire)?))).collect();
            format!("{{{}}}", parts?.join(","))
        }
        Value::Enum(e) => {
            let fs = variant_fields(prog, e);
            if fs.is_empty() {
                json_string(&e.variant)
            } else if wire {
                let parts: R<Vec<String>> = fs.iter().map(|(k, x)| Ok(format!(",{}:{}", json_string(k), text_of(prog, x, wire)?))).collect();
                format!("{{\"kind\":{}{}}}", json_string(&e.variant), parts?.join(""))
            } else {
                let parts: R<Vec<String>> = fs.iter().map(|(k, x)| Ok(format!("{}:{}", json_string(k), text_of(prog, x, wire)?))).collect();
                format!("{{{}:{{{}}}}}", json_string(&e.variant), parts?.join(","))
            }
        }
        Value::Cell(c) => text_of(prog, &c.borrow(), wire)?,
        other => return dynamic(format!("{} is not Encodable", other.type_name())),
    })
}

pub fn to_bytes(prog: &Program, v: &Value) -> R<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    enc(prog, v, &mut out)?;
    Ok(out)
}

fn enc(prog: &Program, v: &Value, out: &mut Vec<u8>) -> R<()> {
    match v {
        Value::Null => out.push(T_NULL),
        Value::Bool(b) => out.push(if *b { T_TRUE } else { T_FALSE }),
        Value::Int(n) => {
            out.push(T_INT);
            varint(out, zigzag(*n));
        }
        Value::Float(x) => {
            out.push(T_FLOAT);
            out.extend_from_slice(&x.to_le_bytes());
        }
        Value::F32(x) => {
            out.push(T_FLOAT32);
            out.extend_from_slice(&x.to_le_bytes());
        }
        Value::Str(s) => {
            out.push(T_STRING);
            varint(out, s.len() as u128);
            out.extend_from_slice(s.as_bytes());
        }
        Value::Scalar(s) => {
            out.push(T_SCALAR);
            varint(out, s.chars().next().map_or(0, |c| c as u128));
        }
        Value::Dec(d) => {
            out.push(T_DECIMAL);
            out.push(if d.neg { 1 } else { 0 });
            out.push(d.scale as u8);
            varint(out, d.coeff);
        }
        Value::Dur(ns) => {
            out.push(T_DURATION);
            varint(out, zigzag(*ns as i128));
        }
        Value::Time(ns) => {
            out.push(T_TIMESTAMP);
            varint(out, zigzag(*ns as i128));
        }
        Value::Bytes(b) => {
            out.push(T_BYTES);
            varint(out, b.len() as u128);
            out.extend_from_slice(b);
        }
        Value::Map(m) => {
            out.push(T_MAP);
            let m = m.borrow();
            varint(out, m.entries.len() as u128);
            for (k, x) in &m.entries {
                enc(prog, k, out)?;
                enc(prog, x, out)?;
            }
        }
        Value::Set(m) => {
            out.push(T_SET);
            let m = m.borrow();
            varint(out, m.entries.len() as u128);
            for (k, _) in &m.entries {
                enc(prog, k, out)?;
            }
        }
        Value::List(items) | Value::Array(items) | Value::FixedList(items, _) => {
            out.push(T_LIST);
            let items = items.borrow();
            varint(out, items.len() as u128);
            for x in items.iter() {
                enc(prog, x, out)?;
            }
        }
        Value::Tuple(items) => {
            out.push(T_TUPLE);
            varint(out, items.len() as u128);
            for x in items.iter() {
                enc(prog, x, out)?;
            }
        }
        Value::Record(fs) => {
            out.push(T_RECORD);
            let fs = fs.borrow();
            varint(out, fs.len() as u128);
            for (_, x) in fs.iter() {
                enc(prog, x, out)?;
            }
        }
        Value::Obj(o) => {
            if o.borrow().ty.as_ref() == "PasswordHash" { return enc(prog, &o.borrow().fields[0].1, out); }
            out.push(T_RECORD);
            let fs = class_fields(prog, &o.borrow());
            varint(out, fs.len() as u128);
            for (_, x) in &fs {
                enc(prog, x, out)?;
            }
        }
        Value::Enum(e) => {
            out.push(T_VARIANT);
            varint(out, variant_index(prog, e) as u128);
            let fs = variant_fields(prog, e);
            varint(out, fs.len() as u128);
            for (_, x) in &fs {
                enc(prog, x, out)?;
            }
        }
        Value::Cell(c) => enc(prog, &c.borrow(), out)?,
        other => return dynamic(format!("{} is not Encodable", other.type_name())),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------- descriptors

#[derive(Clone, Debug)]
enum Desc {
    /// type range, then a refinement's range
    Int(Option<i128>, Option<i128>, Option<i128>, Option<i128>),
    Bool,
    Float,
    Float32,
    Decimal,
    /// a scalar-count refinement
    Str(Option<i128>, Option<i128>),
    Scalar,
    Bytes,
    Duration,
    Timestamp,
    List(Box<Desc>),
    Array(Box<Desc>, usize),
    FixedList(Box<Desc>, usize),
    FixedMap(Box<Desc>, Box<Desc>, usize),
    Set(Box<Desc>),
    Map(Box<Desc>, Box<Desc>),
    /// an `OrderedMap`: a `Map`'s pairs, decoded into key order by `compare` (6.7; X-1174)
    OrderedMap(Box<Desc>, Box<Desc>),
    Opt(Box<Desc>),
    Tuple(Vec<Desc>),
    Record(Vec<(String, Desc)>),
    Class(String, Vec<(String, Desc, Option<Expr>)>),
    Enum(String, Vec<(String, Vec<(String, Desc)>)>),
    /// a length refinement on a collection
    Sized(Box<Desc>, Option<i128>, Option<i128>),
    /// a class or enum without type parameters reached again through an indirection (a `List`, an optional) while its
    /// own description is being built: described where a value of it is read, as native code decodes it (D-2720);
    /// native code does not yet decode one reached through a generic wrapper (`List[Box[Tree]]`, D-3050)
    Lazy(Type, Vec<(String, Desc)>),
}

fn int_range(name: &str) -> Option<(i128, i128)> {
    Some(match name {
        "Int" | "Int64" => (i64::MIN as i128, i64::MAX as i128),
        "Int32" => (i32::MIN as i128, i32::MAX as i128),
        "Int16" => (i16::MIN as i128, i16::MAX as i128),
        "Int8" => (-128, 127),
        "UInt" | "UInt64" => (0, u64::MAX as i128),
        "UInt32" => (0, u32::MAX as i128),
        "UInt16" => (0, u16::MAX as i128),
        "UInt8" | "Byte" => (0, 255),
        _ => return None,
    })
}

/// The capacity `N` of an `Array[T, N]`, `FixedList[T, N]` or `FixedMap[K, V, N]` at type argument `at`: the integer
/// its spelling names (`#2`, `#0x10`, `#1_000`; LR 3.5, 6.2), read as the checkers read it, or why the type is not
/// Decodable. Never a substitute: a capacity read as zero decoded `Array[Decimal, 2]` with no elements (D-2002).
fn capacity(n: &fortis_types::types::NamedT, at: usize) -> Result<usize, String> {
    n.args
        .get(at)
        .and_then(fortis_types::literals::capacity_value)
        .and_then(|c| usize::try_from(c).ok())
        .filter(|c| *c as i128 <= fortis_types::literals::MAX_CAPACITY)
        .ok_or_else(|| format!("{} has no literal capacity, so it is not Decodable", Type::Named(n.clone()).show()))
}

fn desc(prog: &Program, t: &Type, tenv: &[(String, Desc)], depth: usize) -> Result<Desc, String> {
    desc_in(prog, t, tenv, depth, &mut Vec::new())
}

/// `desc`, with the classes and enums whose descriptions are being built (`building`, each by its name and type
/// arguments): one reached again is a `Desc::Lazy` (D-2720).
fn desc_in(prog: &Program, t: &Type, tenv: &[(String, Desc)], depth: usize, building: &mut Vec<String>) -> Result<Desc, String> {
    if depth > 40 {
        return Err("a recursive type without indirection is outside the codec".into());
    }
    let building = std::cell::RefCell::new(building);
    let d = |t: &Type| desc_in(prog, t, tenv, depth + 1, &mut building.borrow_mut());
    Ok(match t {
        Type::Optional(i) => Desc::Opt(Box::new(d(i)?)),
        Type::Tuple(ts) => Desc::Tuple(ts.iter().map(d).collect::<Result<_, _>>()?),
        Type::Record(fs) => Desc::Record(fs.iter().map(|(n, t)| Ok((n.clone(), d(t)?))).collect::<Result<_, String>>()?),
        Type::Loan { inner, .. } => d(inner)?,
        Type::TypeParam(n) => match tenv.iter().find(|(p, _)| p == n) {
            Some((_, x)) => x.clone(),
            None => return Err(format!("type parameter {n} is not Decodable")),
        },
        Type::Refined { base, lo, hi, .. } => {
            let name = base.name.as_str();
            if let Some((tlo, thi)) = int_range(name) {
                Desc::Int(Some(tlo), Some(thi), *lo, *hi)
            } else if name == "String" || name == "StringView" {
                Desc::Str(*lo, *hi)
            } else if matches!(name, "List" | "ListView" | "Set" | "Map") {
                Desc::Sized(Box::new(d(&Type::Named(base.clone()))?), *lo, *hi)
            } else {
                d(&Type::Named(base.clone()))?
            }
        }
        Type::Named(n) => {
            let name = n.name.as_str();
            let arg = |i: usize| n.args.get(i).map(d).unwrap_or(Ok(Desc::Bool));
            if let Some((p, x)) = tenv.iter().find(|(p, _)| p == name) {
                let _ = p;
                return Ok(x.clone());
            }
            if let Some((tlo, thi)) = int_range(name) {
                return Ok(Desc::Int(Some(tlo), Some(thi), None, None));
            }
            match name {
                "Bool" => Desc::Bool,
                "Float" => Desc::Float,
                "Float32" => Desc::Float32,
                "Decimal" => Desc::Decimal,
                "String" | "StringView" => Desc::Str(None, None),
                "Scalar" => Desc::Scalar,
                "Bytes" | "BytesView" => Desc::Bytes,
                "Duration" => Desc::Duration,
                "Timestamp" => Desc::Timestamp,
                "List" | "ListView" => Desc::List(Box::new(arg(0)?)),
                "Set" => Desc::Set(Box::new(arg(0)?)),
                "Map" => Desc::Map(Box::new(arg(0)?), Box::new(arg(1)?)),
                "OrderedMap" => Desc::OrderedMap(Box::new(arg(0)?), Box::new(arg(1)?)),
                "FixedList" => Desc::FixedList(Box::new(arg(0)?), capacity(n, 1)?),
                "FixedMap" => Desc::FixedMap(Box::new(arg(0)?), Box::new(arg(1)?), capacity(n, 2)?),
                "Array" => Desc::Array(Box::new(arg(0)?), capacity(n, 1)?),
                _ => {
                    let td = match prog.types.iter().find(|t| t.name == name) {
                        Some(t) => t,
                        None => return Err(format!("{name} is not Decodable")),
                    };
                    // the host's capabilities are classes without fields, and no data makes one (LR 11.6; D-2331)
                    if td.module == "fortis.host" && td.implements.iter().any(|i| i == "Authority") {
                        return Err(format!("{name} is not Decodable"));
                    }
                    let args: Vec<Desc> = n.args.iter().map(d).collect::<Result<_, _>>()?;
                    let key = format!("{name}{args:?}");
                    // one without type parameters, as native code decodes it; a generic one stays outside the codec
                    if n.args.is_empty() && matches!(td.kind, TypeKind::Class { .. } | TypeKind::Enum { .. }) && building.borrow().contains(&key) {
                        return Ok(Desc::Lazy(t.clone(), tenv.to_vec()));
                    }
                    let env: Vec<(String, Desc)> = td.type_params.iter().cloned().zip(args).collect();
                    building.borrow_mut().push(key);
                    let d2 = |t: &Type| desc_in(prog, t, &env, depth + 1, &mut building.borrow_mut());
                    let made = match &td.kind {
                        TypeKind::Class { fields } => fields.iter().map(|f| Ok((f.name.clone(), d2(&f.ty)?, f.default.clone()))).collect::<Result<_, String>>().map(|fs| Desc::Class(td.name.clone(), fs)),
                        TypeKind::Enum { variants } => variants
                            .iter()
                            .map(|v| Ok((v.name.clone(), v.fields.iter().map(|(f, t)| Ok((f.clone(), d2(t)?))).collect::<Result<_, String>>()?)))
                            .collect::<Result<_, String>>()
                            .map(|vs| Desc::Enum(td.name.clone(), vs)),
                        TypeKind::Newtype { repr } => d2(repr),
                        _ => Err(format!("{name} is not Decodable")),
                    };
                    building.borrow_mut().pop();
                    made?
                }
            }
        }
        other => return Err(format!("{} is not Decodable", other.show())),
    })
}

fn wire<T>(r: Result<T, fortis_runtime::json::Invalid>) -> D<T> {
    r.map_err(|e| Invalid { code: e.code, detail: e.detail })
}

fn bounds(lo: Option<i128>, hi: Option<i128>) -> String {
    format!("{}..{}", lo.map_or(String::new(), |n| n.to_string()), hi.map_or(String::new(), |n| n.to_string()))
}

fn check_int(d: &Desc, n: Option<i128>, shown: &str) -> D<i128> {
    let (tlo, thi, rlo, rhi) = match d {
        Desc::Int(a, b, c, e) => (*a, *b, *c, *e),
        _ => (None, None, None, None),
    };
    let n = match n {
        Some(n) => n,
        None => return bad(format!("{} does not fit {}..{}", fortis_runtime::json::integer_text(shown), tlo.map_or(String::new(), |x| x.to_string()), thi.map_or(String::new(), |x| x.to_string()))),
    };
    if tlo.map_or(false, |l| n < l) || thi.map_or(false, |h| n > h) {
        return bad(format!("{n} does not fit {}..{}", tlo.map_or(String::new(), |x| x.to_string()), thi.map_or(String::new(), |x| x.to_string())));
    }
    if rlo.map_or(false, |l| n < l) || rhi.map_or(false, |h| n > h) {
        return Err(Invalid { code: "refinement.out_of_range", detail: format!("integer outside {}", bounds(rlo, rhi)) });
    }
    Ok(n)
}

fn sized(lo: Option<i128>, hi: Option<i128>, v: Value) -> D<Value> {
    let n = match &v {
        Value::List(i) | Value::Array(i) | Value::FixedList(i, _) => i.borrow().len(),
        Value::Set(m) | Value::Map(m) => m.borrow().entries.len(),
        _ => 0,
    } as i128;
    if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
        return Err(Invalid { code: "refinement.out_of_range", detail: format!("{n} elements outside {}", bounds(lo, hi)) });
    }
    Ok(v)
}

fn str_count(lo: Option<i128>, hi: Option<i128>, s: &str) -> D<()> {
    let n = s.chars().count() as i128;
    if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
        return Err(Invalid { code: "refinement.out_of_range", detail: format!("string of {n} scalars outside {}", bounds(lo, hi)) });
    }
    Ok(())
}

fn new_set() -> OrderedMap {
    OrderedMap { capacity: None, index: Default::default(), entries: vec![], sorted: false }
}

/// Add to a decoded set or map; false for a duplicate key.
fn insert_unique(m: &mut OrderedMap, key: Value, v: Value) -> D<bool> {
    let k = match freeze(&key) {
        Ok(k) => k,
        Err(e) => return bad(e),
    };
    if m.get(&k).is_some() {
        return Ok(false);
    }
    m.insert(k, key, v);
    Ok(true)
}

// ---------------------------------------------------------------------------------------------- text decoding

#[derive(Clone, Debug)]
enum J {
    Obj(Vec<(String, J)>),
    Arr(Vec<J>),
    Str(String),
    Bool(bool),
    Null,
    /// an integer literal (None: outside i128)
    Int(Option<i128>, String),
    /// a number with a fraction or an exponent, kept as its text: a `Float` and a `Float32` each round it once (D-2133)
    Float(String),
}

struct Reader<'s> {
    s: &'s [char],
    i: usize,
    /// the arrays and objects open here, at most fortis-runtime's `MAX_NESTING` (D-1162)
    depth: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], ' ' | '\t' | '\r' | '\n') {
            self.i += 1;
        }
    }
    fn starts(&self, w: &str) -> bool {
        let w: Vec<char> = w.chars().collect();
        self.s.len() >= self.i + w.len() && self.s[self.i..self.i + w.len()] == w[..]
    }
    fn at(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn value(&mut self) -> D<J> {
        self.ws();
        let c = match self.at() {
            Some(c) => c,
            None => return bad("unexpected end of input"),
        };
        match c {
            '{' => self.nested(Self::obj),
            '[' => self.nested(Self::arr),
            '"' => Ok(J::Str(self.string()?)),
            _ if self.starts("true") => {
                self.i += 4;
                Ok(J::Bool(true))
            }
            _ if self.starts("false") => {
                self.i += 5;
                Ok(J::Bool(false))
            }
            _ if self.starts("null") => {
                self.i += 4;
                Ok(J::Null)
            }
            _ => self.number(),
        }
    }
    /// An array or object, nested at most `MAX_NESTING` deep: a deeper text is `codec.invalid`, not a recursion
    /// as deep as the text (D-1162).
    fn nested(&mut self, open: fn(&mut Self) -> D<J>) -> D<J> {
        if self.depth >= fortis_runtime::json::MAX_NESTING {
            return bad(format!("nested more than {} deep", fortis_runtime::json::MAX_NESTING));
        }
        self.depth += 1;
        let v = open(self);
        self.depth -= 1;
        v
    }
    fn obj(&mut self) -> D<J> {
        self.i += 1;
        let mut out = vec![];
        self.ws();
        if self.at() == Some('}') {
            self.i += 1;
            return Ok(J::Obj(out));
        }
        loop {
            self.ws();
            let k = self.string()?;
            self.ws();
            if self.at() != Some(':') {
                return bad(format!("expected ':' at {}", self.i));
            }
            self.i += 1;
            out.push((k, self.value()?));
            self.ws();
            let c = self.at();
            self.i += 1;
            match c {
                Some('}') => return Ok(J::Obj(out)),
                Some(',') => {}
                _ => return bad(format!("expected ',' or '}}' at {}", self.i - 1)),
            }
        }
    }
    fn arr(&mut self) -> D<J> {
        self.i += 1;
        let mut out = vec![];
        self.ws();
        if self.at() == Some(']') {
            self.i += 1;
            return Ok(J::Arr(out));
        }
        loop {
            out.push(self.value()?);
            self.ws();
            let c = self.at();
            self.i += 1;
            match c {
                Some(']') => return Ok(J::Arr(out)),
                Some(',') => {}
                _ => return bad(format!("expected ',' or ']' at {}", self.i - 1)),
            }
        }
    }
    /// Exactly four hexadecimal digits (from_str_radix alone also takes a sign).
    fn hex4(&self, at: usize) -> Option<u32> {
        let h = self.s.get(at..at + 4)?;
        if !h.iter().all(char::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(&h.iter().collect::<String>(), 16).ok()
    }
    fn string(&mut self) -> D<String> {
        if self.at() != Some('"') {
            return bad(format!("expected a string at {}", self.i));
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = match self.at() {
                Some(c) => c,
                None => return bad("unterminated string"),
            };
            if c == '"' {
                self.i += 1;
                return Ok(out);
            }
            if c == '\\' {
                let e = self.s.get(self.i + 1).copied();
                let m = match e {
                    Some('"') => Some('"'),
                    Some('\\') => Some('\\'),
                    Some('/') => Some('/'),
                    Some('b') => Some('\u{8}'),
                    Some('f') => Some('\u{c}'),
                    Some('n') => Some('\n'),
                    Some('r') => Some('\r'),
                    Some('t') => Some('\t'),
                    _ => None,
                };
                if let Some(x) = m {
                    out.push(x);
                    self.i += 2;
                } else if e == Some('u') {
                    let mut cp = match self.hex4(self.i + 2) {
                        Some(cp) => cp,
                        None => return bad("bad \\u escape"),
                    };
                    self.i += 6;
                    // a high surrogate pairs only with a low one; any other surrogate is no scalar (X-951)
                    if (0xD800..0xDC00).contains(&cp) && self.starts("\\u") {
                        if let Some(lo) = self.hex4(self.i + 2).filter(|lo| (0xDC00..0xE000).contains(lo)) {
                            cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                            self.i += 6;
                        }
                    }
                    match char::from_u32(cp) {
                        Some(ch) => out.push(ch),
                        None => return bad("bad \\u escape"),
                    }
                } else {
                    return bad("bad escape");
                }
            } else if (c as u32) < 0x20 {
                return bad("control character in string");
            } else {
                out.push(c);
                self.i += 1;
            }
        }
    }
    fn number(&mut self) -> D<J> {
        let mut j = self.i;
        while j < self.s.len() && "+-0123456789.eE".contains(self.s[j]) {
            j += 1;
        }
        let t: String = self.s[self.i..j].iter().collect();
        if t.is_empty() {
            return bad(format!("unexpected {} at {}", fortis_runtime::json::quoted(&self.s[self.i].to_string()), self.i));
        }
        self.i = j;
        // RFC 8259's grammar, one for every backend: `01`, `+1`, `1.` and `.5` are malformed (D-1805)
        if !fortis_runtime::json::number_ok(&t) {
            return bad(format!("bad number {}", fortis_runtime::json::quoted(&t)));
        }
        if t.contains(['.', 'e', 'E']) {
            return match fortis_runtime::float::of_text(&t) {
                Some(_) => Ok(J::Float(t)),
                None => bad(format!("bad number {}", fortis_runtime::json::quoted(&t))),
            };
        }
        // an integer of any size: one past i128 still decodes as a number that does not fit its type
        let digits = t.trim_start_matches(['+', '-']);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) || t[..t.len() - digits.len()].len() > 1 {
            return bad(format!("bad number {}", fortis_runtime::json::quoted(&t)));
        }
        Ok(J::Int(t.parse::<i128>().ok(), t))
    }
}

/// Whether `text` is one JSON value as this decoder reads it, before any type is applied: None, or the failure's code
/// (tests/cases/json/nesting.json, D-1162).
pub fn read_code(text: &str) -> Option<&'static str> {
    let chars: Vec<char> = text.chars().collect();
    let mut rd = Reader { s: &chars, i: 0, depth: 0 };
    match rd.value() {
        Ok(_) => {
            rd.ws();
            (rd.i != chars.len()).then_some("codec.invalid")
        }
        Err(e) => Some(e.code),
    }
}

/// Values the decoder builds need the VM (class defaults are constant expressions).
struct Builder<'v, 'p> {
    vm: &'v mut Vm<'p>,
    /// the JSON wire format of Platform 4.5 (X-903), not the canonical text
    wire: bool,
    /// object keys the type does not declare are ignored, at any depth (the `http` property `lenient`)
    lenient: bool,
}

impl Builder<'_, '_> {
    /// Add a decoded pair to an `OrderedMap` at its place in key order, which `compare` gives, so the pairs may come
    /// in any order; false for a key already there (6.7; X-1174).
    /// A `FixedMap`'s entry (6.7; X-1176): its keys are found by equality alone, in first-insertion order; false when
    /// the key is already present.
    fn fixed_insert(&mut self, m: &crate::value::Shared<OrderedMap>, key: Value, v: Value) -> D<bool> {
        {
            let fm = m.borrow();
            for (k, _) in &fm.entries {
                if self.vm.equal(k, &key).map_err(|_| Invalid { code: "codec.invalid", detail: "key equality failed".into() })? {
                    return Ok(false);
                }
            }
        }
        m.borrow_mut().entries.push((key, v));
        Ok(true)
    }

    /// Whether a `Map`'s or `FixedMap`'s decoded key is there already, so its value is not read (D-2004).
    fn has_key(&mut self, d: &Desc, m: &crate::value::Shared<OrderedMap>, key: &Value) -> D<bool> {
        if matches!(d, Desc::FixedMap(..)) {
            let fm = m.borrow();
            for (k, _) in &fm.entries {
                if self.vm.equal(k, key).map_err(|_| Invalid { code: "codec.invalid", detail: "key equality failed".into() })? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let k = match freeze(key) {
            Ok(k) => k,
            Err(e) => return bad(e),
        };
        Ok(m.borrow().get(&k).is_some())
    }

    fn ordered_insert(&mut self, m: &crate::value::Shared<OrderedMap>, key: Value, v: Value) -> D<bool> {
        let at = crate::intrinsics::ordered_find(self.vm, m, &key).map_err(|_| Invalid { code: "codec.invalid", detail: "map keys that do not compare".into() })?;
        match at {
            Ok(_) => Ok(false),
            Err(i) => {
                m.borrow_mut().entries.insert(i, (key, v));
                Ok(true)
            }
        }
    }

    fn default_of(&mut self, e: &Expr) -> D<Value> {
        let mut fr = Frame { locals: vec![], func: 0, consumed: None, lent: std::collections::HashSet::new(), owned: std::collections::HashSet::new(), ret_lent: true, live: Vec::new(), held: Default::default() };
        self.vm.eval(&mut fr, e).map_err(|_| Invalid { code: "codec.invalid", detail: "a field default could not be evaluated".into() })
    }

    fn fields(&mut self, fields: &[(String, Desc, Option<Expr>)], t: &J) -> D<Vec<(String, Value)>> {
        let items = match t {
            J::Obj(items) => items,
            _ => return bad("expected an object"),
        };
        let mut got: Vec<(String, Value)> = vec![];
        for (key, val) in items {
            let fd = match fields.iter().find(|(n, _, _)| n == key) {
                Some(f) => f,
                None if self.lenient => continue,
                None => return Err(Invalid { code: "codec.unknown_field", detail: key.clone() }),
            };
            if got.iter().any(|(n, _)| n == key) {
                return bad(format!("duplicate field {}", fortis_runtime::json::quoted(key)));
            }
            let v = self.text(&fd.1, val)?;
            got.push((key.clone(), v));
        }
        let mut out = vec![];
        for (name, fd, default) in fields {
            if let Some(i) = got.iter().position(|(n, _)| n == name) {
                out.push(got.remove(i));
            } else if let Some(e) = default {
                let v = self.default_of(e)?;
                out.push((name.clone(), v));
            } else if matches!(fd, Desc::Opt(_)) {
                out.push((name.clone(), Value::Null));
            } else {
                return bad(format!("missing field {}", fortis_runtime::json::quoted(name)));
            }
        }
        Ok(out)
    }

    fn text(&mut self, d: &Desc, t: &J) -> D<Value> {
        match d {
            Desc::Lazy(ty, env) => {
                // a type reached again through an indirection, described where a value of it is read (D-2720)
                let d = match desc(self.vm.prog, ty, env, 0) {
                    Ok(d) => d,
                    Err(m) => return bad(m),
                };
                return self.text(&d, t);
            }
            Desc::Sized(inner, lo, hi) => {
                let v = self.text(inner, t)?;
                return sized(*lo, *hi, v);
            }
            Desc::Opt(inner) => {
                return if matches!(t, J::Null) { Ok(Value::Null) } else { self.text(inner, t) };
            }
            _ => {}
        }
        if matches!(t, J::Null) {
            return bad("null where a value is expected");
        }
        Ok(match d {
            Desc::Int(tlo, thi, _, _) if self.wire => match t {
                J::Int(n, shown) => Value::Int(check_int(d, Some(wire(fortis_runtime::json::int_from_number(*n, shown))?), shown)?),
                J::Str(s) => Value::Int(check_int(d, Some(wire(fortis_runtime::json::int_from_string(s, fortis_runtime::json::is_wide(*tlo, *thi)))?), s)?),
                _ => return bad("expected an integer"),
            },
            Desc::Int(..) => match t {
                J::Int(n, shown) => Value::Int(check_int(d, *n, shown)?),
                _ => return bad("expected an integer"),
            },
            Desc::Bool => match t {
                J::Bool(b) => Value::Bool(*b),
                _ => return bad("expected true or false"),
            },
            Desc::Float | Desc::Float32 => {
                // a number of any size is rounded once from its digits into the type, a signed infinity past it
                // (LR 6.5, 6.10; D-2132, D-2133); the non-finite values are strings
                let x = match t {
                    J::Float(s) | J::Int(_, s) => {
                        let v = if matches!(d, Desc::Float) {
                            fortis_runtime::float::of_text(s).map(Value::Float)
                        } else {
                            fortis_runtime::float::of_text32(s).map(Value::F32)
                        };
                        return v.map_or_else(|| bad(format!("bad number {}", fortis_runtime::json::quoted(s))), Ok);
                    }
                    J::Str(s) if s == "NaN" => f64::NAN,
                    J::Str(s) if s == "Infinity" => f64::INFINITY,
                    J::Str(s) if s == "-Infinity" => f64::NEG_INFINITY,
                    _ => return bad("expected a number"),
                };
                if matches!(d, Desc::Float) {
                    Value::Float(fortis_runtime::float::canon(x))
                } else {
                    Value::F32(fortis_runtime::float::canon32(x as f32))
                }
            }
            Desc::Decimal => match t {
                // the canonical text only, the grammar of `as Decimal` (LR 6.13; D-1689)
                J::Str(s) => match fortis_runtime::convert::canonical_decimal(s) {
                    Some(dv) => Value::Dec(dv),
                    None => return bad(format!("bad decimal {}", fortis_runtime::json::quoted(s))),
                },
                _ => return bad("expected a decimal string"),
            },
            Desc::Str(lo, hi) => match t {
                J::Str(s) => {
                    str_count(*lo, *hi, s)?;
                    Value::str(s)
                }
                _ => return bad("expected a string"),
            },
            Desc::Scalar => match t {
                J::Str(s) if s.chars().count() == 1 => Value::Scalar(Rc::from(s.as_str())),
                _ => return bad("expected a one-scalar string"),
            },
            Desc::Bytes if self.wire => match t {
                J::Str(s) => match fortis_runtime::json::base64url_decode(s) {
                    Some(b) => Value::Bytes(Rc::new(b)),
                    None => return bad("bad base64url"),
                },
                _ => return bad("expected base64 text"),
            },
            Desc::Bytes => match t {
                J::Str(s) => match base64_decode(s) {
                    Some(b) => Value::Bytes(Rc::new(b)),
                    None => return bad("bad base64"),
                },
                _ => return bad("expected base64 text"),
            },
            Desc::Duration if self.wire => {
                let n = match t {
                    J::Int(n, shown) => wire(fortis_runtime::json::int_from_number(*n, shown))?,
                    J::Str(s) => wire(fortis_runtime::json::int_from_string(s, true))?,
                    _ => return bad("expected nanoseconds"),
                };
                match i64::try_from(n) {
                    Ok(ns) => Value::Dur(ns),
                    Err(_) => return Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
                }
            }
            Desc::Duration => match t {
                J::Int(Some(n), _) => match i64::try_from(*n) {
                    Ok(ns) => Value::Dur(ns),
                    Err(_) => return Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
                },
                J::Int(None, _) => return Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
                _ => return bad("expected nanoseconds"),
            },
            Desc::Timestamp => match t {
                J::Str(s) => Value::Time(parse_rfc3339(s)?),
                _ => return bad("expected an RFC 3339 string"),
            },
            Desc::List(inner) | Desc::FixedList(inner, _) | Desc::Array(inner, _) | Desc::Set(inner) => {
                let xs = match t {
                    J::Arr(xs) => xs,
                    _ => return bad("expected an array"),
                };
                let items: Vec<Value> = xs.iter().map(|x| self.text(inner, x)).collect::<D<_>>()?;
                match d {
                    Desc::FixedList(_, n) => {
                        if items.len() > *n { return bad("fixed capacity exceeded"); }
                        Value::FixedList(shared(items), *n)
                    }
                    Desc::Array(_, n) => {
                        if items.len() != *n {
                            return bad(format!("expected {n} elements"));
                        }
                        Value::Array(shared(items))
                    }
                    Desc::Set(_) => {
                        let mut s = new_set();
                        for x in items {
                            if !insert_unique(&mut s, x, Value::Void)? {
                                return bad("duplicate set element");
                            }
                        }
                        Value::Set(shared(s))
                    }
                    _ => Value::list(items),
                }
            }
            Desc::Map(kd, vd) | Desc::OrderedMap(kd, vd) | Desc::FixedMap(kd, vd, _) => {
                let pairs = match t {
                    J::Arr(xs) => xs,
                    _ => return bad("expected an array of pairs"),
                };
                // a fixed map refuses more pairs than it holds before reading any, as the interpreter does (D-2004)
                if let Desc::FixedMap(_, _, n) = d {
                    if pairs.len() > *n {
                        return bad("fixed capacity exceeded");
                    }
                }
                let ordered = matches!(d, Desc::OrderedMap(..));
                let mut m = new_set();
                m.sorted = ordered;
                let m = shared(m);
                for p in pairs {
                    let (k, v) = match p {
                        J::Arr(kv) if kv.len() == 2 => (&kv[0], &kv[1]),
                        _ => return bad("expected a [key, value] pair"),
                    };
                    let key = self.text(kd, k)?;
                    // a `Map`'s or `FixedMap`'s key twice is refused before its value is read (D-2004)
                    if !ordered && self.has_key(d, &m, &key)? {
                        return bad("duplicate map key");
                    }
                    let val = self.text(vd, v)?;
                    let fresh = if ordered {
                        self.ordered_insert(&m, key, val)?
                    } else if matches!(d, Desc::FixedMap(..)) {
                        self.fixed_insert(&m, key, val)?
                    } else {
                        insert_unique(&mut m.borrow_mut(), key, val)?
                    };
                    if !fresh {
                        return bad("duplicate map key");
                    }
                }
                if let Desc::FixedMap(_, _, n) = d {
                    let mut fm = m.borrow_mut();
                    if fm.len() > *n { return bad("fixed capacity exceeded"); }
                    fm.capacity = Some(*n);
                }
                Value::Map(m)
            }
            Desc::Tuple(ds) => match t {
                J::Arr(xs) if xs.len() == ds.len() => Value::Tuple(Rc::new(TupleVal::from(ds.iter().zip(xs).map(|(d, x)| self.text(d, x)).collect::<D<Vec<_>>>()?))),
                _ => return bad(format!("expected {} elements", ds.len())),
            },
            Desc::Record(fs) => {
                let fields: Vec<(String, Desc, Option<Expr>)> = fs.iter().map(|(n, d)| (n.clone(), d.clone(), None)).collect();
                let vals = self.fields(&fields, t)?;
                Value::Record(shared(RecordVal::from(vals.into_iter().map(|(k, v)| (Rc::from(k.as_str()), v)).collect::<Vec<_>>())))
            }
            Desc::Class(name, fs) => {
                let vals = if name == "PasswordHash" { vec![("value".into(), self.text(&fs[0].1, t)?)] } else { self.fields(fs, t)? };
                Value::Obj(shared(Obj::new(Rc::from(name.as_str()), vals.into_iter().map(|(k, v)| (Rc::from(k.as_str()), v)).collect())))
            }
            Desc::Enum(name, variants) if self.wire && matches!(t, J::Obj(_)) => {
                // `{"kind": "Variant", field: ...}` (Platform 4.5)
                let items = match t {
                    J::Obj(items) => items,
                    _ => unreachable!(),
                };
                let kinds: Vec<&J> = items.iter().filter(|(k, _)| k == "kind").map(|(_, v)| v).collect();
                let vname = match kinds.as_slice() {
                    [J::Str(v)] => v.clone(),
                    _ => return bad("a variant with a payload names its variant in one `kind` string"),
                };
                let fs = match variants.iter().find(|(n, fs)| *n == vname && !fs.is_empty()) {
                    Some((_, fs)) => fs,
                    None => return bad(format!("no variant with a payload {}", fortis_runtime::json::quoted(&vname))),
                };
                let fields: Vec<(String, Desc, Option<Expr>)> = fs.iter().map(|(n, d)| (n.clone(), d.clone(), None)).collect();
                let rest = J::Obj(items.iter().filter(|(k, _)| k != "kind").map(|(k, v)| (k.clone(), v.clone())).collect());
                let vals = self.fields(&fields, &rest)?;
                Value::Enum(Rc::new(EnumVal { ty: Rc::from(name.as_str()), variant: Rc::from(vname.as_str()), fields: vals.into_iter().map(|(k, v)| (Rc::from(k.as_str()), v)).collect() }))
            }
            Desc::Enum(name, variants) => match t {
                J::Str(v) => match variants.iter().find(|(n, _)| n == v) {
                    Some((_, fs)) if fs.is_empty() => Value::Enum(Rc::new(EnumVal { ty: Rc::from(name.as_str()), variant: Rc::from(v.as_str()), fields: vec![] })),
                    _ => return bad(format!("no payload-free variant {}", fortis_runtime::json::quoted(v))),
                },
                J::Obj(items) if items.len() == 1 && !self.wire => {
                    let (vname, body) = &items[0];
                    let fs = match variants.iter().find(|(n, _)| n == vname) {
                        Some((_, fs)) => fs,
                        None => return bad(format!("no variant {}", fortis_runtime::json::quoted(vname))),
                    };
                    let fields: Vec<(String, Desc, Option<Expr>)> = fs.iter().map(|(n, d)| (n.clone(), d.clone(), None)).collect();
                    let vals = self.fields(&fields, body)?;
                    Value::Enum(Rc::new(EnumVal { ty: Rc::from(name.as_str()), variant: Rc::from(vname.as_str()), fields: vals.into_iter().map(|(k, v)| (Rc::from(k.as_str()), v)).collect() }))
                }
                _ => return bad("expected a variant"),
            },
            Desc::Sized(..) | Desc::Opt(_) | Desc::Lazy(..) => unreachable!(),
        })
    }

    // ---- binary ---------------------------------------------------------------------------------------------

    fn bin(&mut self, d: &Desc, r: &mut Bin) -> D<Value> {
        Ok(match d {
            Desc::Lazy(ty, env) => {
                // a type reached again through an indirection, described where a value of it is read (D-2720)
                let d = match desc(self.vm.prog, ty, env, 0) {
                    Ok(d) => d,
                    Err(m) => return bad(m),
                };
                self.bin(&d, r)?
            }
            Desc::Sized(inner, lo, hi) => {
                let v = self.bin(inner, r)?;
                sized(*lo, *hi, v)?
            }
            Desc::Opt(inner) => {
                if r.peek() == Some(T_NULL) {
                    r.i += 1;
                    Value::Null
                } else {
                    self.bin(inner, r)?
                }
            }
            Desc::Int(..) => {
                r.expect(T_INT, "an integer")?;
                let n = r.zigzag()?;
                Value::Int(check_int(d, n, "the integer")?)
            }
            Desc::Bool => match r.byte()? {
                T_FALSE => Value::Bool(false),
                T_TRUE => Value::Bool(true),
                _ => return bad("expected a boolean"),
            },
            Desc::Float => {
                r.expect(T_FLOAT, "a float")?;
                let b = r.take(8)?;
                Value::Float(fortis_runtime::float::canon(f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])))
            }
            Desc::Float32 => {
                r.expect(T_FLOAT32, "a float32")?;
                let b = r.take(4)?;
                Value::F32(fortis_runtime::float::canon32(f32::from_le_bytes([b[0], b[1], b[2], b[3]])))
            }
            Desc::Decimal => {
                r.expect(T_DECIMAL, "a decimal")?;
                let neg = r.byte()?;
                let scale = r.byte()?;
                let coeff = r.coefficient()?;
                match (neg <= 1, coeff.and_then(|c| Decimal::new(neg == 1, c, scale as u32).ok())) {
                    (true, Some(dv)) => Value::Dec(dv),
                    _ => return bad("bad decimal"),
                }
            }
            Desc::Str(lo, hi) => {
                r.expect(T_STRING, "a string")?;
                let n = r.len()?;
                let raw = r.take(n)?;
                let s = match std::str::from_utf8(raw) {
                    Ok(s) => s.to_string(),
                    Err(_) => return bad("invalid UTF-8"),
                };
                str_count(*lo, *hi, &s)?;
                Value::str(&s)
            }
            Desc::Scalar => {
                r.expect(T_SCALAR, "a scalar")?;
                match r.varint()?.and_then(|cp| u32::try_from(cp).ok()).and_then(char::from_u32) {
                    Some(c) => Value::Scalar(Rc::from(c.to_string().as_str())),
                    None => return bad("not a Unicode scalar"),
                }
            }
            Desc::Bytes => {
                r.expect(T_BYTES, "bytes")?;
                let n = r.len()?;
                Value::Bytes(Rc::new(r.take(n)?.to_vec()))
            }
            Desc::Duration => {
                r.expect(T_DURATION, "a duration")?;
                match r.zigzag()?.and_then(|n| i64::try_from(n).ok()) {
                    Some(ns) => Value::Dur(ns),
                    None => return Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
                }
            }
            Desc::Timestamp => {
                r.expect(T_TIMESTAMP, "a timestamp")?;
                match r.zigzag()?.and_then(|n| i64::try_from(n).ok()) {
                    Some(ns) => Value::Time(ns),
                    None => return bad("timestamp out of range"),
                }
            }
            Desc::List(inner) | Desc::FixedList(inner, _) | Desc::Array(inner, _) => {
                r.expect(T_LIST, "a list")?;
                let n = r.len()?;
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.bin(inner, r)?);
                }
                match d {
                    Desc::FixedList(_, n) => {
                        if items.len() > *n { return bad("fixed capacity exceeded"); }
                        Value::FixedList(shared(items), *n)
                    }
                    Desc::Array(_, k) => {
                        if items.len() != *k {
                            return bad(format!("expected {k} elements"));
                        }
                        Value::Array(shared(items))
                    }
                    _ => Value::list(items),
                }
            }
            Desc::Set(inner) => {
                r.expect(T_SET, "a set")?;
                let n = r.len()?;
                let mut s = new_set();
                for _ in 0..n {
                    let x = self.bin(inner, r)?;
                    if !insert_unique(&mut s, x, Value::Void)? {
                        return bad("duplicate set element");
                    }
                }
                Value::Set(shared(s))
            }
            Desc::Map(kd, vd) | Desc::OrderedMap(kd, vd) | Desc::FixedMap(kd, vd, _) => {
                r.expect(T_MAP, "a map")?;
                let n = r.len()?;
                if let Desc::FixedMap(_, _, cap) = d {
                    if n > *cap {
                        return bad("fixed capacity exceeded");
                    }
                }
                let ordered = matches!(d, Desc::OrderedMap(..));
                let mut m = new_set();
                m.sorted = ordered;
                let m = shared(m);
                for _ in 0..n {
                    let key = self.bin(kd, r)?;
                    if !ordered && self.has_key(d, &m, &key)? {
                        return bad("duplicate map key");
                    }
                    let val = self.bin(vd, r)?;
                    let fresh = if ordered {
                        self.ordered_insert(&m, key, val)?
                    } else if matches!(d, Desc::FixedMap(..)) {
                        self.fixed_insert(&m, key, val)?
                    } else {
                        insert_unique(&mut m.borrow_mut(), key, val)?
                    };
                    if !fresh {
                        return bad("duplicate map key");
                    }
                }
                if let Desc::FixedMap(_, _, n) = d {
                    let mut fm = m.borrow_mut();
                    if fm.len() > *n { return bad("fixed capacity exceeded"); }
                    fm.capacity = Some(*n);
                }
                Value::Map(m)
            }
            Desc::Tuple(ds) => {
                r.expect(T_TUPLE, "a tuple")?;
                if r.len()? != ds.len() {
                    return bad("wrong tuple arity");
                }
                Value::Tuple(Rc::new(TupleVal::from(ds.iter().map(|d| self.bin(d, r)).collect::<D<Vec<_>>>()?)))
            }
            Desc::Record(fs) => {
                r.expect(T_RECORD, "a record")?;
                if r.len()? != fs.len() {
                    return bad("wrong field count");
                }
                let vals: Vec<(Rc<str>, Value)> = fs.iter().map(|(n, d)| Ok((Rc::from(n.as_str()), self.bin(d, r)?))).collect::<D<_>>()?;
                Value::Record(shared(RecordVal::from(vals)))
            }
            Desc::Class(name, fs) if name == "PasswordHash" => {
                let value = self.bin(&fs[0].1, r)?;
                Value::Obj(shared(Obj::new(Rc::from(name.as_str()), vec![(Rc::from("value"), value)])))
            }
            Desc::Class(name, fs) => {
                r.expect(T_RECORD, "a record")?;
                if r.len()? != fs.len() {
                    return bad("wrong field count");
                }
                let vals: Vec<(Rc<str>, Value)> = fs.iter().map(|(n, d, _)| Ok((Rc::from(n.as_str()), self.bin(d, r)?))).collect::<D<_>>()?;
                Value::Obj(shared(Obj::new(Rc::from(name.as_str()), vals)))
            }
            Desc::Enum(name, variants) => {
                r.expect(T_VARIANT, "a variant")?;
                let idx = r.len()?;
                let (vname, fs) = match variants.get(idx) {
                    Some(v) => v,
                    None => return bad("variant index out of range"),
                };
                if r.len()? != fs.len() {
                    return bad("wrong payload count");
                }
                let vals: Vec<(Rc<str>, Value)> = fs.iter().map(|(n, d)| Ok((Rc::from(n.as_str()), self.bin(d, r)?))).collect::<D<_>>()?;
                Value::Enum(Rc::new(EnumVal { ty: Rc::from(name.as_str()), variant: Rc::from(vname.as_str()), fields: vals }))
            }
        })
    }
}

fn parse_rfc3339(t: &str) -> D<i64> {
    let b = t.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> {
        let s = t.get(a..a + n)?;
        if s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse().ok()
        } else {
            None
        }
    };
    let shape = b.len() >= 20 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' && b[b.len() - 1] == b'Z';
    let parts = (num(0, 4), num(5, 2), num(8, 2), num(11, 2), num(14, 2), num(17, 2));
    let (y, mo, da, h, mi, s) = match (shape, parts) {
        (true, (Some(y), Some(mo), Some(da), Some(h), Some(mi), Some(s))) => (y, mo, da, h, mi, s),
        _ => return bad(format!("not an RFC 3339 UTC timestamp: {}", fortis_runtime::json::quoted(t))),
    };
    let frac = &t[19..t.len() - 1];
    let frac_ns = if frac.is_empty() {
        0
    } else if frac.len() >= 2 && frac.len() <= 10 && frac.starts_with('.') && frac[1..].bytes().all(|c| c.is_ascii_digit()) {
        format!("{:0<9}", &frac[1..]).parse::<i64>().unwrap_or(0)
    } else {
        return bad(format!("not an RFC 3339 UTC timestamp: {}", fortis_runtime::json::quoted(t)));
    };
    let leap = |y: i64| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=9999).contains(&y) || !(1..=12).contains(&mo) || da < 1 || da > dim[(mo - 1) as usize] || h > 23 || mi > 59 || s > 59 {
        return bad(format!("bad date {}", fortis_runtime::json::quoted(t)));
    }
    // days from the civil date (Howard Hinnant's algorithm)
    let (yy, m) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * m + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + s;
    // an instant outside the signed 64-bit nanosecond range is no Timestamp, as in the binary form (D-2135)
    i64::try_from(secs as i128 * 1_000_000_000 + frac_ns as i128).or_else(|_| bad("timestamp out of range"))
}

struct Bin<'b> {
    d: &'b [u8],
    i: usize,
}

impl Bin<'_> {
    fn peek(&self) -> Option<u8> {
        self.d.get(self.i).copied()
    }
    fn byte(&mut self) -> D<u8> {
        match self.d.get(self.i) {
            Some(b) => {
                self.i += 1;
                Ok(*b)
            }
            None => bad("truncated input"),
        }
    }
    fn take(&mut self, n: usize) -> D<&[u8]> {
        if self.i + n > self.d.len() {
            return bad("truncated input");
        }
        let out = &self.d[self.i..self.i + n];
        self.i += n;
        Ok(out)
    }
    /// A varint; None when it exceeds the integers the codec represents.
    fn varint(&mut self) -> D<Option<u128>> {
        self.varint_groups(VARINT_GROUPS)
    }
    /// A `Decimal` coefficient: its own limit of 14 groups, then 2^96 - 1 (D-1686).
    fn coefficient(&mut self) -> D<Option<u128>> {
        Ok(self.varint_groups(COEFF_GROUPS)?.filter(|c| *c <= fortis_runtime::decimal::MAX_COEFF))
    }
    /// An unsigned LEB128 of at most `groups` seven-bit groups; None when it exceeds the integers the codec represents.
    fn varint_groups(&mut self, groups: u32) -> D<Option<u128>> {
        let (mut n, mut shift, mut over) = (0u128, 0u32, false);
        loop {
            let b = self.byte()?;
            if shift < 128 {
                let part = ((b & 0x7F) as u128).checked_shl(shift).unwrap_or(0);
                if shift > 121 && (b & 0x7F) as u128 >> (128 - shift) != 0 {
                    over = true;
                }
                n |= part;
            } else if b & 0x7F != 0 {
                over = true;
            }
            if b & 0x80 == 0 {
                return Ok(if over { None } else { Some(n) });
            }
            shift += 7;
            if shift >= 7 * groups {
                return bad("varint too long");
            }
        }
    }
    fn len(&mut self) -> D<usize> {
        match self.varint()?.and_then(|n| usize::try_from(n).ok()) {
            Some(n) => Ok(n),
            None => bad("length out of range"),
        }
    }
    fn zigzag(&mut self) -> D<Option<i128>> {
        Ok(self.varint()?.map(|n| if n & 1 == 0 { (n >> 1) as i128 } else { -(((n + 1) >> 1) as i128) }))
    }
    fn expect(&mut self, tag: u8, what: &str) -> D<()> {
        let b = self.byte()?;
        if b != tag {
            return bad(format!("expected {what} (tag {tag:#04x}), found tag {b:#04x}"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------- the entry

impl<'p> Vm<'p> {
    /// `T.fromJson(s)`: the value the JSON wire text describes (Platform 4.5; X-903), or a codec failure value.
    pub fn decode_json(&mut self, target: &Type, data: &Value) -> R<Value> {
        let s = match data.deref() {
            Value::Str(s) => s.to_string(),
            other => return dynamic(format!("fromJson of {}", display(&other))),
        };
        self.decode_json_text(target, &s, false)
    }

    /// The value of `target` the JSON wire text describes, or a codec failure value; `lenient` ignores keys the type
    /// does not declare (the `http` property `lenient`).
    pub fn decode_json_text(&mut self, target: &Type, s: &str, lenient: bool) -> R<Value> {
        let r = self.json_value(target, s, lenient)?;
        Ok(self.codec_outcome(r))
    }

    fn json_value(&mut self, target: &Type, s: &str, lenient: bool) -> R<D<Value>> {
        let d = match desc(self.prog, target, &[], 0) {
            Ok(d) => d,
            Err(m) => return dynamic(m),
        };
        let chars: Vec<char> = s.chars().collect();
        let mut rd = Reader { s: &chars, i: 0, depth: 0 };
        Ok(match rd.value() {
            Ok(tree) => {
                rd.ws();
                if rd.i != chars.len() {
                    bad("trailing characters after the value")
                } else {
                    Builder { vm: self, wire: true, lenient }.text(&d, &tree)
                }
            }
            Err(e) => Err(e),
        })
    }

    /// A handler parameter's value from its JSON wire text (Platform 4.5; X-923): the value, or the code and detail of
    /// the codec failure that the dispatcher answers with a 422 problem.
    pub fn decode_param(&mut self, target: &Type, s: &str, lenient: bool) -> R<Result<Value, (&'static str, String)>> {
        Ok(self.json_value(target, s, lenient)?.map_err(|e| (e.code, e.detail)))
    }

    /// A request body decoded into a handler's body-bound parameters (Platform 4.1, 4.5; X-904): each `(name, type,
    /// optional, whole, lenient)`; the values in order (null for an absent optional), or the failure's code and the
    /// parameter it concerns, which the server answers with a 422 problem (`fortis_runtime::json::problem`).
    pub fn decode_body(&mut self, text: &str, params: &[(String, Type, bool, bool, bool)]) -> R<Result<Vec<Value>, (String, Option<String>)>> {
        let shape: Vec<fortis_runtime::json::BodyParam> = params.iter().map(|(n, _, optional, whole, _)| fortis_runtime::json::BodyParam { name: n.clone(), optional: *optional, whole: *whole }).collect();
        let raw = match fortis_runtime::json::bind_body(text, &shape) {
            Ok(raw) => raw,
            Err(e) => return Ok(Err((e.code.to_string(), None))),
        };
        let mut out = Vec::new();
        for ((name, ty, _, _, lenient), (_, slice)) in params.iter().zip(raw) {
            match slice {
                None => out.push(Value::Null),
                Some(s) => match self.json_value(ty, &s, *lenient)? {
                    Ok(v) => out.push(v),
                    Err(e) => return Ok(Err((e.code.to_string(), Some(name.clone())))),
                },
            }
        }
        Ok(Ok(out))
    }

    fn codec_outcome(&self, r: D<Value>) -> Value {
        match r {
            Ok(v) => v,
            Err(inv) => {
                let origin = self.stack.last().cloned().unwrap_or_else(|| "main".into());
                Value::Failure(shared(FailureVal { identity: Rc::from(""),
                    code: Rc::from(inv.code),
                    payload: vec![(Rc::from("detail"), Value::str(&inv.detail))],
                    origin: Rc::from(origin.as_str()),
                    module: Rc::from(""),
                    line: 0,
                    message: Rc::from(""),
                    cause: None,
                    annotations: vec![],
                }))
            }
        }
    }

    /// `T.fromText(s)` / `T.fromBytes(b)`: the decoded value, or a codec failure value (6.10).
    pub fn decode(&mut self, text: bool, target: &Type, data: &Value) -> R<Value> {
        let d = match desc(self.prog, target, &[], 0) {
            Ok(d) => d,
            Err(m) => return dynamic(m),
        };
        let r = if text {
            let s = match data.deref() {
                Value::Str(s) => s.to_string(),
                other => return dynamic(format!("fromText of {}", display(&other))),
            };
            let chars: Vec<char> = s.chars().collect();
            let mut rd = Reader { s: &chars, i: 0, depth: 0 };
            match rd.value() {
                Ok(tree) => {
                    rd.ws();
                    if rd.i != chars.len() {
                        bad("trailing characters after the value")
                    } else {
                        Builder { vm: self, wire: false, lenient: false }.text(&d, &tree)
                    }
                }
                Err(e) => Err(e),
            }
        } else {
            let bytes = match data.deref() {
                Value::Bytes(b) => b.to_vec(),
                other => return dynamic(format!("fromBytes of {}", display(&other))),
            };
            if bytes.len() < 4 || &bytes[..4] != MAGIC {
                bad("missing canonical binary header FTB\\x01")
            } else {
                let mut rd = Bin { d: &bytes, i: 4 };
                match (Builder { vm: self, wire: false, lenient: false }).bin(&d, &mut rd) {
                    Ok(v) if rd.i != bytes.len() => {
                        drop(v);
                        bad("trailing bytes after the value")
                    }
                    other => other,
                }
            }
        };
        Ok(match r {
            Ok(v) => v,
            Err(inv) => {
                let origin = self.stack.last().cloned().unwrap_or_else(|| "main".into());
                Value::Failure(shared(FailureVal { identity: Rc::from(""),
                    code: Rc::from(inv.code),
                    payload: vec![(Rc::from("detail"), Value::str(&inv.detail))],
                    origin: Rc::from(origin.as_str()),
                    module: Rc::from(""),
                    line: 0,
                    message: Rc::from(""),
                    cause: None,
                    annotations: vec![],
                }))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-2002: a capacity is the number its spelling names, as the checkers read it, and a type argument that names no
    /// number is not Decodable; nothing decodes with a capacity of zero it did not spell.
    #[test]
    fn capacities_are_read_as_spelled() {
        let named = |name: &str, args: Vec<Type>| match fortis_types::types::named_args(name, args) {
            Type::Named(n) => n,
            _ => unreachable!(),
        };
        let int = fortis_types::types::named("Int");
        for (spelling, want) in [("#2", 2usize), ("#0x10", 16), ("#1_000", 1000), ("#0b11", 3), ("#0o7", 7), ("#0", 0), ("#65535", 65535)] {
            let n = named("Array", vec![int.clone(), fortis_types::types::named(spelling)]);
            assert_eq!(capacity(&n, 1), Ok(want), "{spelling}");
        }
        for bad in [Type::TypeParam("N".into()), fortis_types::types::named("N"), fortis_types::types::named("#65536")] {
            assert!(capacity(&named("FixedList", vec![int.clone(), bad.clone()]), 1).is_err(), "{}", bad.show());
        }
        assert!(capacity(&named("Array", vec![int.clone()]), 1).is_err());
    }

    #[test]
    fn shared_refinement_details() {
        use fortis_testkit::{read_cases, Json};
        for row in read_cases("codec/refinement_details.json") {
            let input = &row.input;
            let lo = input.get("lo").and_then(Json::as_i64).map(i128::from);
            let hi = input.get("hi").and_then(Json::as_i64).map(i128::from);
            let value = input.get("value").unwrap();
            let result = match input.get("kind").and_then(Json::as_str).unwrap() {
                "int" => check_int(&Desc::Int(None, None, lo, hi), value.as_i64().map(i128::from), "").map(|_| ()),
                "string" => str_count(lo, hi, value.as_str().unwrap()),
                "length" => sized(lo, hi, Value::List(shared(vec![Value::Int(0); value.as_i64().unwrap() as usize]))).map(|_| ()),
                _ => unreachable!(),
            };
            let error = result.err().expect("refinement must fail");
            assert_eq!(error.code, "refinement.out_of_range", "{}", row.name);
            assert_eq!(error.detail, row.expect.as_str().unwrap(), "{}", row.name);
        }
    }



    #[test]
    fn base64_round_trips_and_rejects_bad_padding() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
            assert_eq!(base64_decode(&base64_encode(data)).as_deref(), Some(data));
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert!(base64_decode("Zm9").is_none());
        assert!(base64_decode("Z=9v").is_none());
        assert!(base64_decode("Zm9v!A==").is_none());
    }

    #[test]
    fn zigzag_and_varint_match_the_format() {
        let mut out = vec![];
        varint(&mut out, zigzag(-1));
        varint(&mut out, zigzag(1));
        varint(&mut out, zigzag(300));
        assert_eq!(out, vec![1, 2, 0xD8, 0x04]);
        let mut r = Bin { d: &out, i: 0 };
        assert_eq!(r.zigzag().ok().flatten(), Some(-1));
        assert_eq!(r.zigzag().ok().flatten(), Some(1));
        assert_eq!(r.zigzag().ok().flatten(), Some(300));
    }

    /// D-1686: a `Decimal` coefficient reads up to 14 groups and 2^96 - 1; every other varint keeps 11 groups.
    #[test]
    fn a_decimal_coefficient_has_its_own_limit() {
        let coeff = |n: u128| {
            let mut out = vec![];
            varint(&mut out, n);
            out
        };
        let max = fortis_runtime::decimal::MAX_COEFF;
        for n in [0u128, 1, (1 << 77) - 1, 1 << 77, 1 << 90, max] {
            let bytes = coeff(n);
            assert_eq!(Bin { d: &bytes, i: 0 }.coefficient().ok().flatten(), Some(n), "{n}");
        }
        assert_eq!(coeff(max).len(), 14);
        let over = coeff(max + 1);
        assert_eq!(over.len(), 14);
        assert_eq!(Bin { d: &over, i: 0 }.coefficient().ok(), Some(None), "2^96 is past the coefficient");
        let fifteen = [0x80u8; 14].iter().copied().chain([0x01]).collect::<Vec<u8>>();
        assert!(Bin { d: &fifteen, i: 0 }.coefficient().is_err(), "a fifteenth group is too long");
        let twelve = coeff(1 << 77);
        assert!(Bin { d: &twelve, i: 0 }.varint().is_err(), "an integer or a length keeps the 11-group limit");
    }

    /// D-1689: the canonical text only, the grammar of `as Decimal`, for every `Decimal` row of the shared table.
    #[test]
    fn decimal_text_is_the_canonical_grammar() {
        for row in fortis_testkit::read_cases("runtime/numeric_text.json") {
            if row.input.get("target").and_then(fortis_testkit::Json::as_str) != Some("Decimal") {
                continue;
            }
            let text = row.input.get("value").and_then(fortis_testkit::Json::as_str).unwrap();
            let want = row.expect.as_str();
            let got = fortis_runtime::convert::canonical_decimal(text).map(|d| d.to_string());
            assert_eq!(got.as_deref(), want, "{}", row.name);
        }
    }

    #[test]
    fn rfc3339_epoch_and_fractions() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z").ok(), Some(0));
        assert_eq!(parse_rfc3339("2000-02-29T12:00:00.5Z").ok(), Some(951_825_600_500_000_000));
        assert!(parse_rfc3339("2001-02-29T00:00:00Z").is_err());
        assert!(parse_rfc3339("1970-01-01 00:00:00Z").is_err());
    }

    #[test]
    fn json_strings_escape_controls() {
        assert_eq!(json_string("a\"b\\\n\u{1}"), "\"a\\\"b\\\\\\n\\u0001\"");
    }
}
