//! Pages and forms (Platform 4.2, v0.4 R4/R5), shared by the VM and native adapters.
//! Private display state never contains a password. The case table is shared with interpreter/web.py.
use fortis_diag::Json;

pub const HTML: &str = "text/html; charset=utf-8";
pub const HEADERS: [(&str, &str); 3] = [
    ("Content-Security-Policy", "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
    ("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "same-origin"),
];
pub fn escape(s: &str, attribute: bool) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"),
            '\0' => out.push('\u{fffd}'), '\r' => out.push_str("&#13;"),
            '"' if attribute => out.push_str("&quot;"), '\'' if attribute => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
/// Location is ASCII on the wire; preserve existing URI syntax and percent escapes.
pub fn location(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() { if b.is_ascii() { out.push(char::from(b)); } else { out.push_str(&format!("%{b:02X}")); } }
    out
}
pub fn document(body: &str, title: &str) -> String {
    format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title></head><body>{body}</body></html>", escape(title, false))
}
pub fn error_document(status: u16, code: &str) -> String {
    document(&format!("<h1>{status}</h1><p>{}</p>", escape(code, false)), &status.to_string())
}
fn url_text(s: &str) -> bool {
    if s.chars().any(|c| c <= ' ' || ('\u{7f}'..='\u{9f}').contains(&c) || c == '\\') { return false; }
    let b = s.as_bytes();
    b.iter().enumerate().all(|(i, c)| *c != b'%' || b.get(i+1).is_some_and(u8::is_ascii_hexdigit) && b.get(i+2).is_some_and(u8::is_ascii_hexdigit))
}
pub fn local_path(s: &str) -> bool { s.starts_with('/') && !s.starts_with("//") && url_text(s) }
pub fn safe_url(s: &str) -> bool {
    if !url_text(s) { return false; }
    let first = s.split(['/', '?', '#']).next().unwrap_or("");
    first.split_once(':').map_or(true, |(scheme, _)| matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "mailto"))
}
pub fn media_type(headers: &[(String, String)]) -> bool {
    let vs: Vec<_> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).collect();
    if vs.len() != 1 { return false; }
    let ps: Vec<_> = vs[0].1.split(';').map(|s| s.trim().to_ascii_lowercase()).collect();
    ps[0] == "application/x-www-form-urlencoded" && ps[1..].iter().all(|s| matches!(s.as_str(), "charset=utf-8" | "charset=\"utf-8\""))
}
pub fn pairs(body: &str) -> Option<Vec<(String, String)>> { crate::dispatch::query_pairs(&body.replace('+', " ")) }
fn string<'a>(j: &'a Json, key: &str) -> &'a str { j.get(key).and_then(Json::as_str).unwrap_or("") }
fn flag(j: &Json, key: &str) -> bool { j.get(key).and_then(Json::as_bool).unwrap_or(false) }
fn bound(j: &Json, key: &str) -> Option<i128> { j.get(key).and_then(Json::as_str).and_then(|s| s.parse().ok()) }
fn array(j: &Json) -> &[Json] { j.as_arr().map(Vec::as_slice).unwrap_or(&[]) }
fn within(n: i128, lo: Option<i128>, hi: Option<i128>) -> bool { lo.map_or(true, |l| n >= l) && hi.map_or(true, |h| n <= h) }
pub fn message(f: &Json) -> String {
    let k = string(f, "kind");
    if k == "upload" { return "Choose a file".into(); }
    let lo = f.get("lo").and_then(Json::as_str);
    let hi = f.get("hi").and_then(Json::as_str);
    if k == "int" {
        return match (lo, hi) {
            (Some(l), Some(h)) => format!("Enter a whole number from {l} to {h}"),
            (Some(l), None) => format!("Enter a whole number of at least {l}"),
            (None, Some(h)) => format!("Enter a whole number of at most {h}"),
            _ => "Enter a whole number".into(),
        };
    }
    if k == "enum" { return format!("Choose {}", f.get("variants").map(array).unwrap_or(&[]).iter().filter_map(Json::as_str).collect::<Vec<_>>().join(" or ")); }
    if k == "bool" { return "Choose this checkbox".into(); }
    match (lo, hi) {
        (Some(l), Some(h)) => format!("Enter {l} to {h} characters"),
        (Some(l), None) => format!("Enter at least {l} characters"),
        (None, Some(h)) => format!("Enter at most {h} characters"),
        _ => if k == "secret" { "Enter a password" } else { "Enter text" }.into(),
    }
}
pub fn blank(fields: &Json) -> String {
    Json::Arr(vec![fields.clone(), Json::Arr(vec![Json::str(""); array(fields).len()]), Json::Arr(vec![Json::Null; array(fields).len()])]).to_line()
}
pub struct Decoded {
    pub values: Json, pub text: Json, pub errors: Json, pub state: String,
    /// an upload form's files, by field: the `Upload` of a valid file field, else None (X-1408)
    pub files: Vec<Option<Upload>>,
}

/// A file a form bound (Platform 4.2, Uploads; X-1408): its name made safe, its media type normalised, its content.
#[derive(Clone, Debug, PartialEq)]
pub struct Upload { pub name: String, pub media_type: String, pub bytes: Vec<u8> }

/// A multipart request's boundary, or the problem's status and code (Platform 4.2, Uploads; X-1408).
pub fn multipart_form(headers: &[(String, String)]) -> Result<Vec<u8>, (u16, &'static str)> {
    use crate::multipart::{boundary, NoBoundary};
    boundary(headers).map_err(|e| match e { NoBoundary::Unsupported => (415, "http.unsupported_media_type"), NoBoundary::Bad => (400, "http.bad_body") })
}

/// An upload form's fields from a multipart body's parts: text parts decode as URL-encoded values do, taken literally;
/// a file part binds an `Upload` field (X-1408).
pub fn decode_parts(fields: &Json, parts: &[crate::multipart::Part<'_>], file_limit: Option<usize>) -> Decoded {
    let ps: Vec<(String, String)> = parts.iter().filter_map(|p| p.text.as_ref().filter(|_| p.file_name.is_none()).map(|t| (p.name.clone(), t.clone()))).collect();
    let files: Vec<&crate::multipart::Part<'_>> = parts.iter().filter(|p| p.file_name.is_some() && !p.absent()).collect();
    decode_pairs(fields, &ps, &files, file_limit)
}
impl Decoded { pub fn valid(&self) -> bool { array(&self.errors).iter().all(|e| matches!(e, Json::Null)) } }
pub fn decode(fields: &Json, body: &str) -> Result<Decoded, &'static str> {
    let ps = pairs(body).ok_or("http.bad_body")?;
    Ok(decode_pairs(fields, &ps, &[], None))
}
fn decode_pairs(fields: &Json, ps: &[(String, String)], files: &[&crate::multipart::Part<'_>], file_limit: Option<usize>) -> Decoded {
    let mut values = vec![]; let mut texts = vec![]; let mut errors = vec![];
    let mut schemas = vec![]; let mut uploads = vec![];
    for f in array(fields) {
        let vs: Vec<_> = ps.iter().filter(|(n, _)| n == string(f, "name")).map(|(_, v)| v.as_str()).collect();
        let fs: Vec<_> = files.iter().filter(|p| p.name == string(f, "name")).collect();
        let s = vs.first().copied().unwrap_or("");
        let k = string(f, "kind");
        texts.push(Json::str(if k == "secret" || k == "upload" { "" } else { s }));
        let mut error = None; let mut value = Json::Null; let mut upload = None;
        if vs.len() + fs.len() > 1 { error = Some("Enter this field once".to_string()); }
        else if k == "upload" {
            if !vs.is_empty() { error = Some(message(f)); }
            else if let Some(p) = fs.first() {
                if file_limit.is_some_and(|l| p.data.len() > l) { error = Some(format!("Choose a file of at most {}", crate::multipart::limit_text(file_limit.unwrap_or(0)))); }
                else {
                    use crate::multipart::{file_name, media_type};
                    upload = Some(Upload { name: file_name(p.file_name.as_deref().unwrap_or("")), media_type: media_type(p.content_type.as_deref()), bytes: p.data.to_vec() });
                }
            }
            else if !flag(f, "optional") { error = Some(message(f)); }
        }
        else if !fs.is_empty() { error = Some(message(f)); }
        else if flag(f, "optional") && s.is_empty() { }
        else if k == "bool" { value = Json::Bool(!vs.is_empty()); }
        else if vs.is_empty() { error = Some(message(f)); }
        else if k == "int" {
            let n = crate::dispatch::int_value(s);
            if let Some(n) = n.filter(|n| within(*n, bound(f, "min").or(Some(i64::MIN as i128)), bound(f, "max").or(Some(i64::MAX as i128))) && within(*n, bound(f, "lo"), bound(f, "hi"))) { value = Json::str(n.to_string()); }
            else { error = Some(message(f)); }
        } else if k == "enum" {
            if f.get("variants").map(array).unwrap_or(&[]).iter().any(|v| v.as_str() == Some(s)) { value = Json::str(s); }
            else { error = Some(message(f)); }
        } else if within(s.chars().count() as i128, bound(f, "lo"), bound(f, "hi")) { value = Json::str(s); }
        else { error = Some(message(f)); }
        values.push(value);
        uploads.push(upload);
        errors.push(error.map(Json::str).unwrap_or(Json::Null));
        let checked = !vs.is_empty() && !(flag(f, "optional") && s.is_empty());
        let mut f = f.clone();
        if k == "bool" { if let Json::Obj(ref mut items) = f { items.insert("checked".into(), Json::Bool(checked)); } }
        schemas.push(f);
    }
    let text = Json::Arr(texts); let errors = Json::Arr(errors);
    let state = Json::Arr(vec![Json::Arr(schemas), text.clone(), errors.clone()]).to_line();
    Decoded { values: Json::Arr(values), text, errors, state, files: uploads }
}
pub fn shown_get(state: &str, field: &str, error: bool) -> Option<String> {
    let j = Json::parse(state).expect("trusted Shown state"); let a = array(&j);
    let i = array(&a[0]).iter().position(|f| string(f, "name") == field).expect("checked field name");
    array(&a[if error { 2 } else { 1 }])[i].as_str().map(str::to_string)
}
pub fn input_markup(state: &str, field: &str, label: &str) -> String {
    let j = Json::parse(state).expect("trusted Shown state"); let a = array(&j);
    let i = array(&a[0]).iter().position(|f| string(f, "name") == field).expect("checked field name");
    let f = &array(&a[0])[i]; let s = array(&a[1])[i].as_str().unwrap_or(""); let err = array(&a[2])[i].as_str();
    let n = escape(field, true);
    let mut out = format!("<label for=\"{n}\">{}</label>", escape(label, false));
    let common = format!(" id=\"{n}\" name=\"{n}\"");
    let mut flags = if flag(f, "optional") || string(f, "kind") == "bool" { String::new() } else { " required".into() };
    if err.is_some() { flags.push_str(&format!(" aria-invalid=\"true\" aria-describedby=\"{n}-error\"")); }
    let k = string(f, "kind");
    if k == "enum" {
        out.push_str(&format!("<select{common}{flags}><option value=\"\"{}></option>", if s.is_empty() { " selected" } else { "" }));
        for v in f.get("variants").map(array).unwrap_or(&[]) {
            let v = v.as_str().unwrap_or("");
            out.push_str(&format!("<option value=\"{}\"{}>{}</option>", escape(v, true), if v == s { " selected" } else { "" }, escape(v, false)));
        }
        out.push_str("</select>");
    } else {
        let typ = match k { "int" => "number", "bool" => "checkbox", "secret" => "password", "upload" => "file", _ => "text" };
        out.push_str(&format!("<input{common} type=\"{typ}\""));
        if k == "bool" { if flag(f, "checked") { out.push_str(" checked"); } }
        else if k != "secret" && k != "upload" { out.push_str(&format!(" value=\"{}\"", escape(s, true))); }
        out.push_str(&format!("{flags}>"));
    }
    if let Some(err) = err { out.push_str(&format!("<span id=\"{n}-error\">{}</span>", escape(err, false))); }
    out
}

/// A compiler-emitted, checked schema.
pub fn schema(text: &str) -> Json { Json::parse(text).expect("checked form schema") }

/// `Upload.detectedType()`: the media type the content's first bytes show, from a fixed table, or None (X-1408).
pub fn detected_type(bytes: &[u8]) -> Option<String> { crate::multipart::detected_type(bytes).map(str::to_string) }

/// What a download sends besides its content (Platform 4.2, Downloads; X-1408).
pub const DOWNLOAD: [(&str, &str); 3] = [("X-Content-Type-Options", "nosniff"), ("Content-Security-Policy", "sandbox; default-src 'none'"), ("Cache-Control", "private, no-cache")];

/// A download's headers: its type, when the `files:` table knows it (otherwise `application/octet-stream`), an
/// attachment with its name made safe, and a policy no browser runs it under as a page of the site. The interpreter's
/// peer is `web.download_headers`.
pub fn download_headers(media_type: &str, name: Option<&str>) -> Vec<(String, String)> {
    use crate::multipart::{file_name, media_type as normal, OCTET_STREAM};
    const EXTENSIONS: [&str; 22] = ["html", "css", "js", "json", "txt", "md", "xml", "svg", "webmanifest", "png", "jpg", "gif", "webp", "avif", "ico", "woff", "woff2", "ttf", "pdf", "wasm", "mp4", "webm"];
    let kind = normal(Some(media_type));
    let known = EXTENSIONS.iter().map(|e| crate::files::content_type(&format!("x.{e}"))).find(|t| t.split(';').next() == Some(kind.as_str())).unwrap_or(OCTET_STREAM);
    let mut disposition = String::from("attachment");
    let safe = name.map(file_name).unwrap_or_default();
    if !safe.is_empty() {
        let plain: String = safe.chars().map(|c| if (' '..='~').contains(&c) && c != '"' && c != '\\' { c } else { '_' }).collect();
        disposition.push_str(&format!("; filename=\"{plain}\""));
        if plain != safe {
            disposition.push_str("; filename*=UTF-8''");
            for b in safe.bytes() {
                if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) { disposition.push(char::from(b)); } else { disposition.push_str(&format!("%{b:02X}")); }
            }
        }
    }
    let mut out = vec![("Content-Type".to_string(), known.to_string()), ("Content-Disposition".to_string(), disposition)];
    out.extend(DOWNLOAD.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    out
}
