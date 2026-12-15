//! The form schema read from checked field types, shared by VM and native lowering (v0.4 R5).
use fortis_diag::Json;
use fortis_types::types::{strip, Type};
use crate::model::{Program, TypeKind, FieldDef};

pub fn named<'a>(prog: &Program, ty: &'a Type, name: &str) -> Option<&'a fortis_types::types::NamedT> {
    let Type::Named(n) = strip(ty) else { return None };
    let module = if matches!(name, "Form" | "Shown" | "Upload") { "fortis.web.forms" } else { "fortis.web.ssr" };
    let d = prog.type_def(&n.name)?;
    (d.module == module && n.name.split('@').next() == Some(name)).then_some(n)
}
/// Whether a type is the kit's `Download`, a handler's file answer (Platform 4.2, Downloads; X-1408).
pub fn download(prog: &Program, ty: &Type) -> bool {
    let Type::Named(n) = strip(ty) else { return false };
    prog.type_def(&n.name).is_some_and(|d| d.module == "fortis.http.server" && n.name.split('@').next() == Some("Download"))
}
pub fn page(prog: &Program, ty: &Type) -> bool { named(prog, ty, "Page").is_some() || named(prog, ty, "Html").is_some() }
pub fn target(ty: &Type) -> &Type {
    match strip(ty) { Type::Named(n) if matches!(n.name.split('@').next(), Some("Form" | "Shown")) && n.args.len() == 1 => &n.args[0], _ => ty }
}
pub fn fields(prog: &Program, ty: &Type) -> Result<Vec<FieldDef>, String> {
    let Type::Named(n) = strip(target(ty)) else { return Err("form target is not a class".into()) };
    let d = prog.type_def(&n.name).ok_or_else(|| format!("form class {} is missing", n.name))?;
    let TypeKind::Class { fields } = &d.kind else { return Err("form target is not a class".into()) };
    fn substitute(t: &Type, params: &[String], args: &[Type]) -> Type {
        match t {
            Type::TypeParam(p) => params.iter().position(|n| n == p).and_then(|i| args.get(i)).cloned().unwrap_or_else(|| t.clone()),
            Type::Optional(t) => Type::Optional(Box::new(substitute(t, params, args))),
            Type::Named(n) => { let mut n = n.clone(); n.args = n.args.iter().map(|t| substitute(t, params, args)).collect(); Type::Named(n) }
            _ => t.clone(),
        }
    }
    Ok(fields.iter().map(|f| { let mut f = f.clone(); f.ty = substitute(&f.ty, &d.type_params, &n.args); f }).collect())
}
/// Whether a type is the kit's `Upload` (Platform 4.2, Uploads; X-1408).
pub fn is_upload(prog: &Program, ty: &Type) -> bool { named(prog, ty, "Upload").is_some() }
/// Whether a parameter's type is an upload form: a `Form[T]` whose class has an `Upload` or `Upload?` field.
pub fn upload_form(prog: &Program, ty: &Type) -> bool {
    named(prog, ty, "Form").is_some() && fields(prog, ty).is_ok_and(|fs| fs.iter().any(|f| is_upload(prog, match strip(&f.ty) { Type::Optional(i) => i, t => t })))
}
pub fn schema(prog: &Program, ty: &Type) -> Result<Json, String> {
    let mut out = vec![];
    for f in fields(prog, ty)? {
        let (t, optional) = match strip(&f.ty) { Type::Optional(i) => (strip(i), true), t => (t, false) };
        if is_upload(prog, t) {
            out.push(Json::obj(vec![("name", Json::str(&f.name)), ("optional", Json::Bool(optional)), ("kind", Json::str("upload"))]));
            continue;
        }
        let (n, mut lo, mut hi) = match t { Type::Named(n) => (n, None, None), Type::Refined { base, lo, hi, .. } => (base, *lo, *hi), _ => return Err("unsupported form field".into()) };
        if n.name == "Secret" {
            if let Some(Type::Refined { lo: l, hi: h, .. }) = n.args.first() { lo = *l; hi = *h; }
        }
        let mut row = vec![("name", Json::str(&f.name)), ("optional", Json::Bool(optional))];
        if let Some(l) = lo { row.push(("lo", Json::str(l.to_string()))); }
        if let Some(h) = hi { row.push(("hi", Json::str(h.to_string()))); }
        let kind = if let Some((l, h)) = crate::config::int_range(&n.name) {
            row.push(("min", Json::str(l.to_string()))); row.push(("max", Json::str(h.to_string()))); "int"
        } else { match n.name.as_str() {
            "String" => "string", "Bool" => "bool", "Secret" => "secret",
            _ => {
                let Some(TypeKind::Enum { variants }) = prog.type_def(&n.name).map(|d| &d.kind) else { return Err(format!("unsupported form field {}", f.name)) };
                row.push(("variants", Json::strs(variants.iter().map(|v| v.name.clone())))); "enum"
            }
        }};
        row.push(("kind", Json::str(kind))); out.push(Json::obj(row));
    }
    Ok(Json::Arr(out))
}
