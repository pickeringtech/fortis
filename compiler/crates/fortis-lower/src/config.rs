//! `Config.load` lowered natively (Platform 10.1; v0.3 R8, X-905): the configuration class's schema as a Rust value,
//! the call of the runtime's loader (fortis-native's `config`, over fortis-runtime's core), and the class built
//! from the tree it returns: a set leaf converted to its Rust type, an absent field its initialiser or `None`, a
//! visited section built the same way.

use fortis_mir::config::{FieldKind, Leaf, Shape, ShapeField};
use fortis_mir::model::Arg;
use fortis_types::types::Type;

use crate::gen::{FnGen, Want};
use crate::types::ident;

fn int_ty(name: &str) -> &'static str {
    match name {
        "Int32" => "i32",
        "Int16" => "i16",
        "Int8" => "i8",
        "UInt" | "UInt64" => "u64",
        "UInt32" => "u32",
        "UInt16" => "u16",
        "UInt8" | "Byte" => "u8",
        _ => "i64",
    }
}

fn schema(fields: &[ShapeField]) -> String {
    let fs: Vec<String> = fields
        .iter()
        .map(|f| {
            let kind = match &f.kind {
                FieldKind::Leaf(Leaf::Bool) => "rt::config::Kind::Bool".to_string(),
                FieldKind::Leaf(Leaf::Int { lo, hi, .. }) => format!("rt::config::Kind::Int {{ lo: {lo}i128, hi: {hi}i128 }}"),
                FieldKind::Leaf(Leaf::Str { lo, hi }) => format!("rt::config::Kind::Str {{ lo: {lo:?}, hi: {hi:?} }}"),
                FieldKind::Leaf(Leaf::Secret) => "rt::config::Kind::Secret".to_string(),
                FieldKind::Section(s) => format!("rt::config::Kind::Section({})", schema(&s.fields)),
            };
            format!("rt::config::Field {{ name: {:?}.to_string(), kind: {kind}, optional: {}, default: {} }}", f.name, f.optional, f.default.is_some())
        })
        .collect();
    format!("vec![{}]", fs.join(", "))
}

/// The class from the tree bound to `__t` (a `&rt::config::Tree`).
fn build(g: &mut FnGen, shape: &Shape) -> String {
    let mut fields = Vec::with_capacity(shape.fields.len());
    for f in &shape.fields {
        let absent = match &f.default {
            Some(e) => g.expr(e, Want::Value),
            None if f.optional => "None".to_string(),
            None => "rt::config::absent()".to_string(),
        };
        let wrap = |v: String| if f.optional { format!("Some({v})") } else { v };
        let set = match &f.kind {
            FieldKind::Leaf(Leaf::Bool) => format!("Some(rt::config::V::Bool(__v)) => {}", wrap("*__v".into())),
            FieldKind::Leaf(Leaf::Int { ty, .. }) => format!("Some(rt::config::V::Int(__v)) => {}", wrap(format!("*__v as {}", int_ty(ty)))),
            FieldKind::Leaf(Leaf::Str { .. }) => format!("Some(rt::config::V::Str(__v)) => {}", wrap("__v.clone()".into())),
            FieldKind::Leaf(Leaf::Secret) => format!("Some(rt::config::V::Secret(__v)) => {}", wrap("rt::host::Secret::configured(__v.clone())".into())),
            FieldKind::Section(s) => format!("Some(rt::config::V::Section(__t)) => {{ let __t: &rt::config::Tree = __t; {} }}", build(g, s)),
        };
        fields.push(format!("{}: match rt::config::get(__t, {:?}) {{ {set}, _ => {absent} }}", ident(&f.name), f.name));
    }
    format!("{} {{ {} }}", ident(&shape.class), fields.join(", "))
}

/// The checks of the string fields an initialiser may have given text (X-953, D-1142), on the class built into
/// `value` (a place expression), each `?` in the closure that builds it, in declaration order.
fn initialised(shape: &Shape, value: &str, path: &mut Vec<String>, out: &mut Vec<String>) {
    for f in &shape.fields {
        path.push(f.name.clone());
        let place = format!("{value}.{}", ident(&f.name));
        let names = path.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>().join(", ");
        match &f.kind {
            FieldKind::Section(s) => initialised(s, &place, path, out),
            FieldKind::Leaf(Leaf::Str { .. }) if f.optional => {
                out.push(format!("if let Some(__x) = &{place} {{ rt::config::initialised(__t, &[{names}], __x)?; }}"));
            }
            FieldKind::Leaf(Leaf::Str { .. }) => out.push(format!("rt::config::initialised(__t, &[{names}], &{place})?;")),
            _ => {}
        }
        path.pop();
    }
}

/// `Config.load(environment, files, args)` of type `ty`, `Outcome[T]`.
pub fn lower(g: &mut FnGen, args: &[Arg], ty: &Type, line: u32) -> String {
    let shape = match fortis_mir::config::shape(g.prog, fortis_mir::config::target(ty)) {
        Ok(s) => s,
        Err(m) => return g.err_pub(line, m),
    };
    let operand = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "()".into());
    let env = operand(g, 0);
    let files = operand(g, 1);
    let list = operand(g, 2);
    let body = build(g, &shape);
    let mut checks = Vec::new();
    initialised(&shape, "__built", &mut vec![], &mut checks);
    format!(
        "{{ let __schema = rt::config::Schema {{ fields: {} }}; rt::config::load(&__schema, &{env}, &{files}, &{list}).and_then(|__tree| {{ let __t: &rt::config::Tree = &__tree; let __built = {body}; {} Ok(__built) }}) }}",
        schema(&shape.fields),
        checks.join(" ")
    )
}
