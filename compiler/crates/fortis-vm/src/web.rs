//! Value adapters for the shared page/form runtime (v0.4 P1).
use crate::machine::*;
use crate::value::*;
use crate::sync::Rc;
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};
use fortis_runtime::web;

pub fn object(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Obj(shared(Obj::new(Rc::from(name), fields.into_iter().map(|(k,v)| (Rc::from(k),v)).collect())))
}
pub fn field(v: &Value, name: &str) -> Value {
    if let Value::Obj(o) = v.deref() { o.borrow().fields.iter().find(|(k,_)| &**k == name).map(|(_,v)| v.clone()).unwrap_or(Value::Null) } else { Value::Null }
}
fn text(v: &Value) -> String { if let Value::Str(s) = v.deref() { s.to_string() } else { String::new() } }
pub fn blank(prog: &Program, ty: &Type) -> R<Value> {
    let schema = fortis_mir::web::schema(prog, ty).map_err(|m| Exit::Halt(Halt::Dynamic(m)))?;
    Ok(object("Shown", vec![("state", Value::str(&web::blank(&schema)))]))
}
pub fn decode(prog: &Program, ty: &Type, body: &str) -> R<Value> {
    let schema = fortis_mir::web::schema(prog, ty).map_err(|m| Exit::Halt(Halt::Dynamic(m)))?;
    let got = web::decode(&schema, body).map_err(|m| Exit::Halt(Halt::Dynamic(m.into())))?;
    let (variant, key, value) = if !got.valid() {
        ("Invalid", "shown", object("Shown", vec![("state", Value::str(&got.state))]))
    } else {
        let fields = fortis_mir::web::fields(prog, ty).unwrap();
        let mut values = vec![];
        for (f, v) in fields.iter().zip(got.values.as_arr().unwrap()) {
            let inner = match strip(&f.ty) { Type::Optional(t) => strip(t), t => t };
            let n = match inner { Type::Named(n) | Type::Refined { base:n, .. } => n.name.as_str(), _ => "" };
            let value = if matches!(v, fortis_diag::Json::Null) { Value::Null }
                else if fortis_mir::config::int_range(n).is_some() { Value::Int(v.as_str().unwrap().parse().unwrap()) }
                else { match n {
                    "Bool" => Value::Bool(v.as_bool().unwrap()), "String" => Value::str(v.as_str().unwrap()),
                    "Secret" => Value::Secret(Rc::new(Value::str(v.as_str().unwrap()))),
                    _ => Value::Enum(Rc::new(EnumVal { ty: Rc::from(n), variant: Rc::from(v.as_str().unwrap()), fields: vec![] })),
                }};
            values.push((f.name.as_str(), value));
        }
        let target = fortis_mir::web::target(ty);
        let Type::Named(n) = strip(target) else { unreachable!() };
        ("Valid", "value", object(&n.name, values))
    };
    Ok(Value::Enum(Rc::new(EnumVal { ty: Rc::from("Form"), variant: Rc::from(variant), fields: vec![(Rc::from(key), value)] })))
}
pub fn call(name: &str, a: &[Value]) -> R<Value> {
    match name {
        "LocalPath.parse" | "SafeUrl.parse" => {
            let s = text(&a[0]); let local = name == "LocalPath.parse";
            if if local { web::local_path(&s) } else { web::safe_url(&s) } {
                Ok(object(if local { "LocalPath" } else { "SafeUrl" }, vec![("value", Value::str(&s))]))
            } else { Ok(crate::intrinsics::failure("path.invalid", vec![])) }
        }
        "Page.html" => Ok(object("Page", vec![("body", field(&a[0], "content")), ("title", a.get(1).cloned().unwrap_or(Value::Null)), ("location", Value::Null)])),
        "Page.redirect" => Ok(object("Page", vec![("body", Value::str("")), ("title", Value::Null), ("location", Value::str(&web::location(&text(&field(&a[0], "value")))))])),
        "Shown.text" | "Shown.error" => Ok(web::shown_get(&text(&field(&a[0], "state")), &text(&a[1]), name == "Shown.error").map_or(Value::Null, |s| Value::str(&s))),
        "Shown.input" => Ok(object("Html", vec![("content", Value::str(&web::input_markup(&text(&field(&a[0], "state")), &text(&a[1]), &text(&a[2]))))])),
        _ => dynamic("unimplemented web intrinsic"),
    }
}
pub fn body(v: &Value, app_name: &str) -> fortis_runtime::dispatch::Body {
    let (body, title, location) = if let Value::Obj(o) = v.deref() {
        if &*o.borrow().ty == "Page" { (text(&field(v,"body")), field(v,"title"), field(v,"location")) }
        else { (text(&field(v,"content")), Value::Null, Value::Null) }
    } else { unreachable!() };
    let title = if matches!(title, Value::Null) { app_name.to_string() } else { text(&title) };
    fortis_runtime::dispatch::Body { problem: false, variant: None, json: Some(web::document(&body, &title)), html: true,
        location: if matches!(location, Value::Null) { None } else { Some(text(&location)) } }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_use_the_title_or_application_name_and_redirects_keep_the_path() {
        let fragment = object("Html", vec![("content", Value::str("<p>Body</p>"))]);
        for title in [Value::Null, Value::str("<&\0\r")] {
            let page = call("Page.html", &[fragment.clone(), title.clone()]).unwrap();
            let expected = if matches!(title, Value::Null) { "Shop" } else { "<&\0\r" };
            assert_eq!(body(&page, "Shop").json, Some(web::document("<p>Body</p>", expected)));
        }
        let path = call("LocalPath.parse", &[Value::str("/next")]).unwrap();
        let page = call("Page.redirect", &[path]).unwrap();
        assert_eq!(body(&page, "Shop").location.as_deref(), Some("/next"));
        assert!(call("SafeUrl.parse", &[Value::str("JaVaScRiPt:x")]).unwrap().is_failure());
    }
}
