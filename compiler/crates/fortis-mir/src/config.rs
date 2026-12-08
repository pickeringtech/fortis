//! The shape of a configuration class (Platform 10.1; v0.3 R8, X-905), read from the program's type definitions:
//! what `Config.load`'s backends need to describe it to the loader core (fortis-runtime's `config`) and to build
//! the class from what the layers set. Both checkers have already refused a type that is not a configuration
//! class; a shape that cannot be read here is an internal error.

use fortis_types::types::Type;

use crate::model::{Expr, Program, TypeKind};

/// A leaf field's kind, with its bounds.
#[derive(Clone, Debug, PartialEq)]
pub enum Leaf {
    Bool,
    /// the integer type's name (`Int`, `UInt8`, …) and its range intersected with the refinement
    Int { ty: String, lo: i128, hi: i128 },
    /// `String`, with its `scalars:` refinement
    Str { lo: Option<i128>, hi: Option<i128> },
    /// `Secret[String]`
    Secret,
}

#[derive(Clone, Debug)]
pub enum FieldKind {
    Leaf(Leaf),
    Section(Shape),
}

#[derive(Clone, Debug)]
pub struct ShapeField {
    pub name: String,
    pub kind: FieldKind,
    pub optional: bool,
    /// the field's initialiser
    pub default: Option<Expr>,
}

/// A configuration class: its name and fields in declaration order.
#[derive(Clone, Debug)]
pub struct Shape {
    pub class: String,
    pub fields: Vec<ShapeField>,
}

/// The range of an integer type, as the canonical codec's (LR 6.10).
pub fn int_range(name: &str) -> Option<(i128, i128)> {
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

fn strip(t: &Type) -> &Type {
    match t {
        Type::Loan { inner, .. } => strip(inner),
        _ => t,
    }
}

/// The success type of `Config.load`'s call: `T` of its `Outcome[T]`.
pub fn target(call_ty: &Type) -> &Type {
    match strip(call_ty) {
        Type::Named(n) if n.name == "Outcome" && n.args.len() == 1 => strip(&n.args[0]),
        t => t,
    }
}

fn leaf(t: &Type) -> Option<Leaf> {
    match strip(t) {
        Type::Refined { base, lo, hi, .. } => {
            if let Some((tlo, thi)) = int_range(&base.name) {
                return Some(Leaf::Int { ty: base.name.clone(), lo: lo.map_or(tlo, |l| l.max(tlo)), hi: hi.map_or(thi, |h| h.min(thi)) });
            }
            match base.name.as_str() {
                "String" => Some(Leaf::Str { lo: *lo, hi: *hi }),
                "Bool" => Some(Leaf::Bool),
                _ => None,
            }
        }
        Type::Named(n) => {
            if let Some((lo, hi)) = int_range(&n.name) {
                return Some(Leaf::Int { ty: n.name.clone(), lo, hi });
            }
            match n.name.as_str() {
                "Bool" => Some(Leaf::Bool),
                "String" => Some(Leaf::Str { lo: None, hi: None }),
                "Secret" if n.args.len() == 1 && matches!(strip(&n.args[0]), Type::Named(s) if s.name == "String") => Some(Leaf::Secret),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The shape of configuration class `t`.
pub fn shape(prog: &Program, t: &Type) -> Result<Shape, String> {
    shape_in(prog, t, &mut vec![])
}

fn shape_in(prog: &Program, t: &Type, seen: &mut Vec<String>) -> Result<Shape, String> {
    let name = match strip(t) {
        Type::Named(n) if n.args.is_empty() => n.name.clone(),
        other => return Err(format!("`Config.load` of {}, which is not a configuration class", other.show())),
    };
    if seen.contains(&name) {
        return Err(format!("configuration class {name} contains itself"));
    }
    let def = prog.type_def(&name).ok_or_else(|| format!("no configuration class {name}"))?;
    let TypeKind::Class { fields } = &def.kind else { return Err(format!("{name} is not a class")) };
    seen.push(name.clone());
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        let (inner, optional) = match strip(&f.ty) {
            Type::Optional(i) => (strip(i), true),
            other => (other, false),
        };
        let kind = match leaf(inner) {
            Some(l) => FieldKind::Leaf(l),
            None if !optional => FieldKind::Section(shape_in(prog, inner, seen)?),
            None => return Err(format!("field {} of {name} is not a configuration field", f.name)),
        };
        // an optional field initialised `null` holds no text: to the loader it has no initialiser (X-953)
        let null = optional && f.default.as_ref().is_some_and(|e| matches!(e.kind, crate::model::ExprKind::Const(crate::model::Const::Null)));
        out.push(ShapeField { name: f.name.clone(), kind, optional, default: if null { None } else { f.default.clone() } });
    }
    seen.pop();
    Ok(Shape { class: name, fields: out })
}
