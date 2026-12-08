//! Native page/form adapters; validation and markup are fortis-runtime's shared functions.
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};
use crate::types::{ident, rust_ty, name_of};
use crate::gen::{FnGen, Want};

fn construct(prog: &Program, ty: &Type, mut fields: Vec<String>) -> String {
    let n = name_of(ty).unwrap_or("");
    if prog.type_def(n).is_some_and(|d| crate::phantom_ty(prog, d).is_some()) { fields.push("__phantom: std::marker::PhantomData".into()); }
    format!("{{ let __web: {} = {} {{ {} }}; __web }}", rust_ty(ty, prog), ident(n), fields.join(", "))
}
fn schema(prog: &Program, ty: &Type) -> Result<String, String> {
    Ok(format!("rt::web::schema({:?})", fortis_mir::web::schema(prog, ty)?.to_line()))
}
pub fn intrinsic(g: &mut FnGen, name: &str, args: &[Arg], ty: &Type, line: u32) -> String {
    let get = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "None".into());
    match name {
        "Shown.blank" => {
            let s = match schema(g.prog, ty) { Ok(s) => s, Err(m) => return g.err_pub(line, m) };
            construct(g.prog, ty, vec![format!("state: rt::web::blank(&{s})")])
        }
        "LocalPath.parse" | "SafeUrl.parse" => {
            let s = get(g, 0);
            let target = fortis_mir::config::target(ty);
            let made = construct(g.prog, target, vec!["value: __text.to_string()".into()]);
            let parser = if name == "LocalPath.parse" { "local_path" } else { "safe_url" };
            format!("{{ let __text = &{s}; if rt::web::{parser}(__text) {{ Ok({made}) }} else {{ Err(rt::Failure::new(\"path.invalid\", {:?})) }} }}", crate::gen::source_name(g.f))
        }
        "Page.html" => {
            let body = get(g, 0);
            let title_type = Type::Optional(Box::new(fortis_types::types::named("String")));
            let title = args.get(1).map(|a| g.arg(a, Some(&title_type))).unwrap_or_else(|| "None".into());
            construct(g.prog, ty, vec![format!("body: ({body}).content.clone()"), format!("title: ({title}).map(|s: &str| s.to_string())"), "location: None".into()])
        }
        "Page.redirect" => {
            let path = get(g, 0);
            construct(g.prog, ty, vec!["body: String::new()".into(), "title: None".into(), format!("location: Some(rt::web::location(&({path}).value))")])
        }
        "Shown.text" | "Shown.error" => {
            let receiver = get(g, 0); let field = get(g, 1);
            let call = format!("rt::web::shown_get(&({receiver}).state, &{field}, {})", name == "Shown.error");
            if name == "Shown.text" { format!("{call}.unwrap_or_default()") } else { call }
        }
        "Shown.input" => {
            let receiver = get(g, 0); let field = get(g, 1); let label = get(g, 2);
            construct(g.prog, ty, vec![format!("content: rt::web::input_markup(&({receiver}).state, &{field}, &{label})")])
        }
        _ => g.err_pub(line, "unknown web intrinsic"),
    }
}
pub fn decode(prog: &Program, ty: &Type) -> Result<String, String> {
    let schema = schema(prog, ty)?;
    let target = fortis_mir::web::target(ty);
    let fields = fortis_mir::web::fields(prog, ty)?;
    let mut values = vec![];
    for (i, f) in fields.iter().enumerate() {
        let (inner, optional) = match strip(&f.ty) { Type::Optional(t) => (strip(t), true), t => (t, false) };
        let n = name_of(inner).unwrap_or("");
        let v = format!("__values[{i}]");
        let value = if fortis_mir::config::int_range(n).is_some() {
            format!("{v}.as_str().unwrap().parse::<{}>().unwrap()", rust_ty(inner, prog))
        } else { match n {
            "Bool" => format!("{v}.as_bool().unwrap()"),
            "String" => format!("{v}.as_str().unwrap().to_string()"),
            "Secret" => format!("rt::host::Secret::configured({v}.as_str().unwrap().to_string())"),
            _ => {
                let Some(TypeKind::Enum { variants }) = prog.type_def(n).map(|d| &d.kind) else { return Err(format!("unsupported form field {}", f.name)) };
                let arms = variants.iter().map(|variant| format!("{:?} => {}::{},", variant.name, ident(n), ident(&variant.name))).collect::<Vec<_>>().join(" ");
                format!("match {v}.as_str().unwrap() {{ {arms} _ => unreachable!() }}")
            }
        }};
        values.push(format!("{}: {}", ident(&f.name), if optional { format!("if {v}.as_str().is_none() && {v}.as_bool().is_none() {{ None }} else {{ Some({value}) }}") } else { value }));
    }
    let valid = construct(prog, target, values);
    let shown = Type::Named(fortis_types::types::NamedT { name: "Shown".into(), package: "fortis.web.forms".into(), args: vec![target.clone()], origin: "fortis.web.forms".into(), failures: None, deferred: None });
    let invalid = construct(prog, &shown, vec!["state: __decoded.state".into()]);
    let form = ident(name_of(ty).unwrap_or("Form"));
    Ok(format!("{{ let __schema = {schema}; let __decoded = rt::web::decode(&__schema, json).map_err(|code| rt::http::Invalid {{ code, detail: String::new() }})?; let __form: {} = if __decoded.valid() {{ let __values = __decoded.values.as_arr().unwrap(); {form}::{} {{ value: {valid} }} }} else {{ {form}::{} {{ shown: {invalid} }} }}; Ok(__form) }}", rust_ty(ty, prog), ident("Valid"), ident("Invalid")))
}
pub fn encode(prog: &Program, ret: &Type, var: &str, app: &str) -> String {
    if fortis_mir::web::named(prog, ret, "Page").is_some() {
        format!("rt::http::Body {{ problem: false, variant: None, json: Some(rt::web::document(&{var}.body, {var}.title.as_deref().unwrap_or({app:?}))), html: true, location: {var}.location.clone() }}")
    } else {
        format!("rt::http::Body {{ problem: false, variant: None, json: Some(rt::web::document(&{var}.content, {app:?})), html: true, location: None }}")
    }
}
