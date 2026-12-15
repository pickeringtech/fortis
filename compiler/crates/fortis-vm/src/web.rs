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
    form(prog, ty, got)
}
/// An upload form from a multipart body (Platform 4.2, Uploads; X-1408).
pub fn decode_upload(prog: &Program, ty: &Type, body: &fortis_runtime::multipart::FormBody) -> R<Value> {
    let schema = fortis_mir::web::schema(prog, ty).map_err(|m| Exit::Halt(Halt::Dynamic(m)))?;
    let Some(parts) = body.parts() else { return dynamic("an upload body that does not parse") };
    form(prog, ty, web::decode_parts(&schema, &parts, body.file_limit))
}
fn form(prog: &Program, ty: &Type, got: web::Decoded) -> R<Value> {
    let (variant, key, value) = if !got.valid() {
        ("Invalid", "shown", object("Shown", vec![("state", Value::str(&got.state))]))
    } else {
        let fields = fortis_mir::web::fields(prog, ty).unwrap();
        let mut values = vec![];
        for ((f, v), file) in fields.iter().zip(got.values.as_arr().unwrap()).zip(&got.files) {
            let inner = match strip(&f.ty) { Type::Optional(t) => strip(t), t => t };
            if fortis_mir::web::is_upload(prog, inner) {
                values.push((f.name.as_str(), file.as_ref().map_or(Value::Null, upload)));
                continue;
            }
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
/// The kit's `Upload` of a bound file: its name, media type and content (X-1408).
fn upload(u: &web::Upload) -> Value {
    object("Upload", vec![("name", Value::str(&u.name)), ("mediaType", Value::str(&u.media_type)), ("bytes", Value::Bytes(Rc::new(u.bytes.clone())))])
}
fn bytes(v: &Value) -> Vec<u8> { if let Value::Bytes(b) = v.deref() { b.to_vec() } else { Vec::new() } }
pub fn call(name: &str, a: &[Value]) -> R<Value> {
    match name {
        // an upload's size and the type its first bytes show (Platform 4.2, Uploads; X-1408)
        "Upload.size" => Ok(Value::Int(bytes(&field(&a[0], "bytes")).len() as i128)),
        "Upload.detectedType" => Ok(fortis_runtime::multipart::detected_type(&bytes(&field(&a[0], "bytes"))).map_or(Value::Null, |t| Value::str(t).present())),
        // one part of the multipart form `postForm` sends (Platform 4.6; X-1408)
        // a handler's file answer (Platform 4.2, Downloads; X-1408)
        "Download.of" => Ok(object("Download", vec![("bytes", Value::Bytes(Rc::new(bytes(&a[0])))), ("mediaType", Value::str(&text(&a[1]))),
            ("name", match a.get(2).map(Value::deref) { None | Some(Value::Null) => Value::Null, Some(n) => Value::str(&text(&n.optional_value())).present() })])),
        "FormPart.text" => Ok(object("FormPart", vec![("name", Value::str(&text(&a[0]))), ("fileName", Value::Null), ("mediaType", Value::str("")), ("bytes", Value::Bytes(Rc::new(text(&a[1]).into_bytes())))])),
        "FormPart.file" => Ok(object("FormPart", vec![("name", Value::str(&text(&a[0]))), ("fileName", Value::str(&text(&a[1])).present()), ("mediaType", Value::str(&text(&a[2]))), ("bytes", Value::Bytes(Rc::new(bytes(&a[3]))))])),
        "LocalPath.parse" | "SafeUrl.parse" => {
            let s = text(&a[0]); let local = name == "LocalPath.parse";
            if if local { web::local_path(&s) } else { web::safe_url(&s) } {
                Ok(object(if local { "LocalPath" } else { "SafeUrl" }, vec![("value", Value::str(&s))]))
            } else { Ok(crate::intrinsics::failure("path.invalid", vec![])) }
        }
        "Page.html" => Ok(object("Page", vec![("body", field(&a[0], "content")), ("title", a.get(1).cloned().unwrap_or(Value::Null)), ("location", Value::Null), ("cookie", Value::Null)])),
        "Page.redirect" => Ok(object("Page", vec![("body", Value::str("")), ("title", Value::Null), ("location", Value::str(&web::location(&text(&field(&a[0], "value"))))), ("cookie", Value::Null)])),
        "Shown.text" | "Shown.error" => Ok(web::shown_get(&text(&field(&a[0], "state")), &text(&a[1]), name == "Shown.error").map_or(Value::Null, |s| Value::str(&s))),
        "Shown.input" => Ok(object("Html", vec![("content", Value::str(&web::input_markup(&text(&field(&a[0], "state")), &text(&a[1]), &text(&a[2]))))])),
        _ => dynamic("unimplemented web intrinsic"),
    }
}
/// A `Download` result as the dispatcher's body (Platform 4.2, Downloads; X-1408).
pub fn download(v: &Value) -> fortis_runtime::dispatch::Body {
    let name = match field(v, "name").deref() { Value::Null => None, n => Some(text(&n.optional_value())) };
    let d = fortis_runtime::dispatch::Download { bytes: bytes(&field(v, "bytes")), media_type: text(&field(v, "mediaType")), name };
    fortis_runtime::dispatch::Body { download: Some(d), ..Default::default() }
}
pub fn body(v: &Value, app_name: &str) -> fortis_runtime::dispatch::Body {
    let (body, title, location, cookie) = if let Value::Obj(o) = v.deref() {
        if &*o.borrow().ty == "Page" { (text(&field(v,"body")), field(v,"title"), field(v,"location"), field(v,"cookie")) }
        else { (text(&field(v,"content")), Value::Null, Value::Null, Value::Null) }
    } else { unreachable!() };
    let title = if matches!(title, Value::Null) { app_name.to_string() } else { text(&title) };
    let given = |v: Value| if matches!(v, Value::Null) { None } else { Some(text(&v)) };
    // a sign-in's binding cookie, beside the kit's redirect to an issuer (Platform 8.4; X-1418)
    fortis_runtime::dispatch::Body { problem: false, variant: None, json: Some(web::document(&body, &title)), html: true, download: None,
        location: given(location), cookie: given(cookie) }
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
