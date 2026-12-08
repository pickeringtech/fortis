//! Checked constructive property domains (LR 14, X-765).
use crate::decls::DeclChecker;
use crate::types::*;
use fortis_diag::Json;
use std::collections::BTreeMap;
const MAX_DEPTH: usize = 8;
const MAX_LENGTH: i128 = 4096;
fn leaf(k: &str) -> Json {
    Json::obj([("kind", Json::str(k))])
}
fn product(dc: &DeclChecker<'_>, fs: &[(String, Type)], depth: usize) -> Result<Json, String> {
    Ok(Json::obj([
        ("kind", Json::str("record")),
        (
            "fields",
            Json::Arr(
                fs.iter()
                    .map(|(n, t)| Ok(Json::Arr(vec![Json::str(n), domain(dc, t, depth + 1)?])))
                    .collect::<Result<_, String>>()?,
            ),
        ),
    ]))
}
pub fn domain(dc: &DeclChecker<'_>, t: &Type, depth: usize) -> Result<Json, String> {
    let child = |t: &Type| domain(dc, t, depth + 1);
    let n = match t {
        Type::Optional(i) => {
            return Ok(Json::obj([
                ("kind", Json::str("optional")),
                ("item", child(i)?),
            ]))
        }
        Type::Tuple(ts) => {
            return Ok(Json::obj([
                ("kind", Json::str("tuple")),
                (
                    "items",
                    Json::Arr(ts.iter().map(child).collect::<Result<_, _>>()?),
                ),
            ]))
        }
        Type::Record(fs) => return product(dc, fs, depth),
        Type::Named(n) | Type::Refined { base: n, .. } => n,
        _ => return Err(format!("no automatic generator for {}", t.show())),
    };
    if n.package.is_empty() {
        if let Some((lo, hi)) = int_bounds(t) {
            return Ok(Json::obj([
                ("kind", Json::str("int")),
                ("lo", Json::str(lo.to_string())),
                ("hi", Json::str(hi.to_string())),
            ]));
        }
        match n.name.as_str() {
            "Bool" => return Ok(leaf("bool")),
            "Void" => return Ok(leaf("unit")),
            "Never" => return Ok(leaf("empty")),
            "Float" | "Float32" => {
                return Ok(Json::obj([
                    ("kind", Json::str("float")),
                    ("representation", Json::str(&n.name)),
                ]))
            }
            "Decimal" | "Duration" | "Timestamp" | "Scalar" => {
                return Ok(Json::obj([
                    ("kind", Json::str("int")),
                    ("representation", Json::str(&n.name)),
                    (
                        "lo",
                        Json::str(if n.name == "Scalar" {
                            "0"
                        } else {
                            "-1000"
                        }),
                    ),
                    (
                        "hi",
                        Json::str(if n.name == "Scalar" { "127" } else { "1000" }),
                    ),
                ]))
            }
            "String" | "Bytes" | "List" | "Set" | "Array" => {
                let (mut lo, mut hi) = match t {
                    Type::Refined { lo, hi, .. } => (lo.unwrap_or(0), hi.unwrap_or(MAX_LENGTH)),
                    _ => (0, MAX_LENGTH),
                };
                if n.name == "Array" {
                    lo = n
                        .args
                        .get(1)
                        .and_then(|a| a.show().trim_start_matches('#').parse().ok())
                        .ok_or("Array requires a concrete size")?;
                    hi = lo;
                }
                if lo > MAX_LENGTH {
                    return Err(format!(
                        "minimum length {lo} exceeds generation bound {MAX_LENGTH}"
                    ));
                }
                let k = match n.name.as_str() {
                    "String" => "string",
                    "Bytes" => "bytes",
                    "Set" => "set",
                    _ => "list",
                };
                let mut fs = vec![
                    ("kind", Json::str(k)),
                    ("lo", Json::Int(lo as i64)),
                    ("hi", Json::Int(hi.min(MAX_LENGTH) as i64)),
                ];
                if n.name == "Array" { fs.push(("representation", Json::str("Array"))); }
                if matches!(k, "list" | "set") {
                    fs.push((
                        "item",
                        child(n.args.first().ok_or("missing element type")?)?,
                    ));
                }
                return Ok(Json::obj(fs));
            }
            "Map" | "OrderedMap" => {
                let mut fs = vec![("kind", Json::str("map"))];
                // an OrderedMap's runner builds it in key order (6.7; X-1174)
                if n.name == "OrderedMap" { fs.push(("representation", Json::str("OrderedMap"))); }
                fs.push(("key", child(&n.args[0])?));
                fs.push(("value", child(&n.args[1])?));
                return Ok(Json::obj(fs));
            }
            "Ordering" => {}
            _ => return Err(format!("no automatic generator for {}", t.show())),
        }
    }
    let d = dc
        .resolve_type(&n.as_type(), None)
        .ok_or_else(|| format!("no automatic generator for {}", t.show()))?;
    if !matches!(d.kind.as_str(), "class" | "enum" | "type")
        || d.has_cleanup
        || d.lifetime.is_some()
    {
        return Err(format!("no automatic generator for {}", t.show()));
    }
    if depth >= MAX_DEPTH {
        return Ok(leaf("empty"));
    }
    let sub: BTreeMap<_, _> = d
        .type_params
        .iter()
        .cloned()
        .zip(n.args.iter().cloned())
        .collect();
    if d.kind == "type" {
        return Ok(Json::obj([
            ("kind", Json::str("newtype")),
            ("name", Json::str(n.interface_key())),
            (
                "value",
                child(&dc.subst(d.alias.as_ref().ok_or("missing representation")?, &sub))?,
            ),
        ]));
    }
    if d.kind == "class" {
        if d.module != dc.module_name && d.fields.values().any(|(_, exported, _)| !exported) {
            return Err(format!(
                "the constructor of {} is not visible here",
                t.show()
            ));
        }
        let fs: Vec<_> = d
            .fields
            .iter()
            .map(|(n, (t, _, _))| (n.clone(), dc.subst(t, &sub)))
            .collect();
        let mut p = product(dc, &fs, depth)?;
        if let Json::Obj(m) = &mut p {
            m.insert("kind".into(), Json::str("class"));
            m.insert("name".into(), Json::str(n.interface_key()));
        }
        return Ok(p);
    }
    Ok(Json::obj([
        ("kind", Json::str("enum")),
        ("name", Json::str(n.interface_key())),
        (
            "variants",
            Json::Arr(
                d.variants
                    .iter()
                    .map(|(n, fs)| {
                        Ok(Json::Arr(vec![
                            Json::str(n),
                            product(
                                dc,
                                &fs.iter()
                                    .map(|(n, t)| (n.clone(), dc.subst(t, &sub)))
                                    .collect::<Vec<_>>(),
                                depth,
                            )?,
                        ]))
                    })
                    .collect::<Result<_, String>>()?,
            ),
        ),
    ]))
}
pub fn checked_domain(dc: &DeclChecker<'_>, t: &Type) -> Result<Json, String> {
    let d = domain(dc, t, 0)?;
    if !fortis_runtime::testing::inhabited(&d) {
        return Err(format!(
            "no inhabitant of {} within generation depth {MAX_DEPTH}",
            t.show()
        ));
    }
    if fortis_runtime::testing::minimum_size(&d) > fortis_runtime::testing::MAX_SIZE {
        return Err(format!(
            "minimum input size exceeds generation bound {}",
            fortis_runtime::testing::MAX_SIZE
        ));
    }
    Ok(d)
}

pub use fortis_runtime::testing::inhabited;

/// Only these core identities can be supplied by a test runner (LR 14, X-817); `Network`, limited to loopback, since
/// v0.3 (R13, X-932).
pub fn test_capability(dc: &DeclChecker<'_>, t: &Type) -> Option<String> {
    let Type::Named(n) = t else { return None };
    if !n.args.is_empty() || !matches!(n.name.as_str(), "Clock" | "Random" | "Console" | "FileSystem" | "Environment" | "Network") { return None; }
    dc.named_decl(t).filter(|d| d.module == "fortis.host").map(|_| n.name.clone())
}
