//! The files an application serves (the head's `files:`; Platform 2.3, 4.2; X-1366): reading the folder, once, when the
//! program is built or before it starts (`read`), and the fixed table a request is looked up in (`Table`). A request
//! names a path and never a file: nothing here opens a file for one. The Python peer is `interpreter/files.py`, step for
//! step, and the case table `tests/cases/http/files.json` drives every host.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::dispatch::{self, Response, Route};
use crate::json;
use crate::test_capabilities::{self, HeldDir, Refusal};

/// The route label of every file and redirect in access records, metrics and traces: never the path.
pub const LABEL: &str = "files";
/// How many files one folder may hold, and how many bytes in all.
pub const MAX_FILES: usize = 10_000;
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// The one folder whose name may start with `.`, directly inside (RFC 8615).
pub const WELL_KNOWN: &str = ".well-known";
const INDEX: &str = "index.html";
const NOT_FOUND: &str = "404.html";

/// One file of the folder: its path from there, with `/` and in NFC, the SHA-256 of its content in hexadecimal, and
/// where its content is in the folder's.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub path: String,
    pub digest: String,
    pub start: usize,
    pub length: usize,
}

/// A folder as it was read: its files, in the order of their paths, and their content, one after another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub files: Vec<File>,
    pub content: Vec<u8>,
}

/// Why a folder cannot be served: the path at fault, from beside project.yaml, and the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub path: String,
    pub reason: String,
}

impl Fault {
    /// The message of the record that stops the build, the run or the test (`E-APP-001`).
    pub fn message(&self, folder: &str) -> String {
        format!("the folder of `files: \"{folder}\"` cannot be served: {}: {} (Platform 4.2; X-1366)", self.path, self.reason)
    }
}

/// The bounds of `read`; a test makes them small.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub files: usize,
    pub bytes: u64,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds { files: MAX_FILES, bytes: MAX_BYTES }
    }
}

fn fault(path: &str, reason: impl Into<String>) -> Fault {
    Fault { path: path.to_string(), reason: reason.into() }
}

const A_PACKAGE: &str = "it holds a project.yaml, so it is a package and its source would be published";
const A_LINK: &str = "it is a symbolic link, which is never followed: copy what it leads to";

/// What the confined open's refusal means here: a link that another process put in an entry's place after the look at it, or
/// an entry that went away or cannot be read.
fn refused(path: &str) -> impl Fn(Refusal) -> Fault + '_ {
    move |r| match r {
        Refusal::Outside => fault(path, A_LINK),
        Refusal::Unsupported => fault(path, "this host gives no way to open it without following links (D-1783)"),
        Refusal::NotFound | Refusal::NotAFile => fault(path, "it cannot be read"),
    }
}

/// Read the folder `folder` (names joined by `/`, as the head's schema accepts them) beside `base`'s manifest or file. Each
/// name is looked at to say what is wrong with it, and then opened from the handle of the folder that holds it, through no
/// link, as the confined `FileSystem` opens one (`HeldDir`; D-1305, D-1785): what another process puts in its place
/// meanwhile is refused and never read.
pub fn read(base: &Path, folder: &str, bounds: Bounds) -> Result<Folder, Fault> {
    let first = folder.split('/').next().unwrap_or(folder);
    let base = if base.as_os_str().is_empty() { Path::new(".") } else { base };
    let mut at = fortis_diag::paths::canonical(base).map_err(|_| fault(first, "there is no such folder"))?;
    let mut held = test_capabilities::open_dir(&at).map_err(refused(first))?;
    let mut shown = String::new();
    for name in folder.split('/') {
        at.push(name);
        shown.push_str(if shown.is_empty() { "" } else { "/" });
        shown.push_str(name);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err(fault(&shown, A_LINK)),
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(fault(&shown, "it is not a folder")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(fault(&shown, "there is no such folder")),
            Err(_) => return Err(fault(&shown, "it cannot be read")),
        }
        held = held.enter(OsStr::new(name)).map_err(refused(&shown))?;
        not_a_package(&held.names().map_err(refused(&shown))?, &shown)?;
    }
    let mut out = Folder::default();
    walk(&held, &at, &shown, "", bounds, &mut out)?;
    Ok(out)
}

/// A folder that holds a `project.yaml` is a package, whose source is not for publishing, whether it is on the way to the served
/// folder or inside it. The name counts in any letter case, on every host alike, since a file system may not tell them apart.
fn not_a_package(names: &[std::ffi::OsString], shown: &str) -> Result<(), Fault> {
    if names.iter().any(|n| n.eq_ignore_ascii_case("project.yaml")) { Err(fault(shown, A_PACKAGE)) } else { Ok(()) }
}

/// The files of one folder, `dir`, which is held by `held`, in the order of their names' bytes.
fn walk(held: &HeldDir, dir: &Path, shown: &str, inside: &str, bounds: Bounds, out: &mut Folder) -> Result<(), Fault> {
    let mut names = held.names().map_err(refused(shown))?;
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    not_a_package(&names, shown)?;
    let mut seen = HashSet::new();
    for entry in names {
        let path = dir.join(&entry);
        let here = format!("{shown}/{}", fortis_diag::paths::shown(&entry));
        let Some(name) = entry.to_str() else { return Err(fault(&here, "its name is not UTF-8")) };
        let kind = std::fs::symlink_metadata(&path).map_err(|_| fault(&here, "it cannot be read"))?;
        let well_known = inside.is_empty() && name == WELL_KNOWN && (kind.is_dir() || kind.file_type().is_symlink());
        if name.starts_with('.') && !well_known {
            return Err(fault(&here, "its name starts with `.`, and such a file is never published: move it out of the folder"));
        }
        if kind.file_type().is_symlink() {
            return Err(fault(&here, A_LINK));
        }
        // the router compares a request's segments in NFC (Platform 4.1), so the table's paths are in NFC
        let segment = crate::normalise::nfc(name);
        if !seen.insert(segment.clone()) {
            return Err(fault(&here, "another name beside it has the same address"));
        }
        if kind.is_dir() {
            let below = held.enter(&entry).map_err(refused(&here))?;
            walk(&below, &path, &here, &format!("{inside}{segment}/"), bounds, out)?;
        } else if kind.is_file() {
            if out.files.len() == bounds.files {
                return Err(fault(&here, format!("the folder holds more than {} files", bounds.files)));
            }
            let start = out.content.len();
            let left = bounds.bytes - start as u64;
            let too_large = || fault(&here, format!("the folder's files are more than {} bytes in all", bounds.bytes));
            let opened = held.read(&entry).map_err(refused(&here))?;
            // the size the open file says it has, before a byte is read: a sparse file may say terabytes
            if opened.metadata().map_err(|_| fault(&here, "it cannot be read"))?.len() > left {
                return Err(too_large());
            }
            opened.take(left + 1).read_to_end(&mut out.content).map_err(|_| fault(&here, "it cannot be read"))?;
            let length = out.content.len() - start;
            if length as u64 > left {
                return Err(too_large());
            }
            let digest = crate::telemetry::sha256(&out.content[start..]).iter().map(|b| format!("{b:02x}")).collect();
            out.files.push(File { path: format!("{inside}{segment}"), digest, start, length });
        } else {
            return Err(fault(&here, "it is neither a regular file nor a folder"));
        }
    }
    Ok(())
}

/// The `Content-Type` of a path, by its name's extension.
pub fn content_type(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    match extension.as_str() {
        "html" => crate::web::HTML,
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "svg" => "image/svg+xml; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// The policy of a file a browser opens as a document: a page's (`web::HEADERS`) without its `default-src`, since a file
/// may hold the inline script or style that a checked page cannot.
pub const DOCUMENT: [(&str, &str); 2] =
    [("Content-Security-Policy", "base-uri 'none'; frame-ancestors 'none'; form-action 'self'"), ("Referrer-Policy", "same-origin")];

/// The content of every file, in the executable or in memory.
#[derive(Clone, Debug)]
pub enum Content {
    Static(&'static [u8]),
    Shared(Arc<Vec<u8>>),
}

impl Content {
    fn bytes(&self) -> &[u8] {
        match self {
            Content::Static(b) => b,
            Content::Shared(b) => b,
        }
    }
}

/// One file's content, as a response's body: a place in the table's, never a copy of it.
#[derive(Clone, Debug)]
pub struct Piece {
    pub content: Content,
    pub start: usize,
    pub length: usize,
}

impl Piece {
    pub fn bytes(&self) -> &[u8] {
        &self.content.bytes()[self.start..self.start + self.length]
    }
}

#[derive(Clone, Debug)]
struct Entry {
    etag: String,
    start: usize,
    length: usize,
}

/// The files an application serves, by path.
#[derive(Clone, Debug)]
pub struct Table {
    files: HashMap<String, Entry>,
    content: Content,
}

/// What the table has for a path that no route's template matches.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// the file at this path
    File(String),
    /// the folder whose index the path lacks the `/` for: the `Location`
    Redirect(String),
    /// a file or a redirect, asked for by another method than GET and HEAD
    Method,
    Missing,
}

/// A request the table answers: the response without the file's content, that content, the route's label and the
/// failure's code.
pub struct Reply {
    pub response: Response,
    pub body: Option<Piece>,
    pub route: &'static str,
    pub failure: Option<String>,
}

impl Table {
    /// The table, once every file is known to be inside the content: a request can then never reach past its end.
    pub fn new(files: impl IntoIterator<Item = File>, content: Content) -> Result<Table, String> {
        let held = content.bytes().len();
        let mut table = HashMap::new();
        for f in files {
            if f.start.checked_add(f.length).is_none_or(|end| end > held) {
                return Err(format!("the file {} is not inside the {held} bytes the program holds", f.path));
            }
            table.insert(f.path, Entry { etag: format!("\"{}\"", f.digest), start: f.start, length: f.length });
        }
        Ok(Table { files: table, content })
    }

    /// What the table has for a request; None when a route's template matches its path, for any method, or when the
    /// router refuses the path: the dispatcher answers those as it does without files.
    pub fn find(&self, routes: &[Route], method: &str, target: &str) -> Option<Found> {
        let path = target.split(['?', '#']).next().unwrap_or("");
        let path = if path.is_empty() { "/" } else { path };
        // one `/` at the end names a folder; the rest is the router's path, decoded once, by its rule (Platform 4.1)
        let (named, folder) = match path.strip_suffix('/') {
            Some("") => ("/", true),
            Some("/") => return None,
            Some(rest) => (rest, true),
            None => (path, false),
        };
        let segments = dispatch::normalise(named)?;
        if (!folder || segments.is_empty()) && dispatch::path_matches(routes, &segments) {
            return None;
        }
        let key = segments.join("/");
        let index = if key.is_empty() { INDEX.to_string() } else { format!("{key}/{INDEX}") };
        let found = if folder {
            self.files.contains_key(&index).then(|| Found::File(index))
        } else if self.files.contains_key(&key) {
            Some(Found::File(key))
        } else if self.files.contains_key(&index) {
            Some(Found::Redirect(location(&segments)))
        } else {
            None
        };
        Some(match found {
            None => Found::Missing,
            Some(_) if !matches!(method, "GET" | "HEAD") => Found::Method,
            Some(f) => f,
        })
    }

    fn piece(&self, e: &Entry) -> Piece {
        Piece { content: self.content.clone(), start: e.start, length: e.length }
    }

    /// The response to a request `find` answered.
    pub fn reply(&self, found: &Found, headers: &[(String, String)], request_id: &str) -> Reply {
        let own = |k: &str, v: &str| (k.to_string(), v.to_string());
        let cache = || own("Cache-Control", "no-cache");
        let finish = |status: u16, mut sent: Vec<(String, String)>, body: Option<Piece>, route: &'static str, failure: Option<&str>| {
            sent.push(own("X-Request-Id", request_id));
            Reply { response: Response { status, headers: sent, body: String::new() }, body, route, failure: failure.map(str::to_string) }
        };
        let file = |path: &str| {
            let mut sent = vec![own("Content-Type", content_type(path)), own("X-Content-Type-Options", "nosniff"), cache()];
            if sent[0].1.starts_with(crate::web::HTML) || sent[0].1.starts_with("image/svg") {
                sent.extend(DOCUMENT.iter().map(|(k, v)| own(k, v)));
            }
            sent
        };
        let problem = |status: u16, code: &str, extra: Vec<(String, String)>| {
            let sent = std::iter::once(own("Content-Type", "application/problem+json")).chain(extra).collect();
            let mut r = finish(status, sent, None, dispatch::UNMATCHED, Some(code));
            r.response.body = json::problem(status, code, request_id, None);
            r
        };
        match found {
            Found::File(path) => {
                let Some(e) = self.files.get(path) else { return problem(404, "http.not_found", vec![]) };
                let etag = own("ETag", &e.etag);
                if unchanged(headers, &e.etag) {
                    return finish(304, vec![etag, cache()], None, LABEL, None);
                }
                let mut sent = file(path);
                sent.push(etag);
                finish(200, sent, Some(self.piece(e)), LABEL, None)
            }
            Found::Redirect(to) => finish(308, vec![own("Location", to), cache()], None, LABEL, None),
            Found::Method => problem(405, "http.method_not_allowed", vec![own("Allow", "GET, HEAD")]),
            Found::Missing => match self.files.get(NOT_FOUND) {
                Some(e) => finish(404, file(NOT_FOUND), Some(self.piece(e)), dispatch::UNMATCHED, Some("http.not_found")),
                None => problem(404, "http.not_found", vec![]),
            },
        }
    }
}

/// The address of a folder, written from its own names: it starts with one `/` and a name, every byte that is not
/// unreserved (RFC 3986 2.3) percent-encoded, so it is always a path on the same host.
fn location(segments: &[String]) -> String {
    let mut out = String::from("/");
    for s in segments {
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(char::from(b));
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out.push('/');
    }
    out
}

/// Whether `If-None-Match` names the entity tag `etag` (RFC 9110 13.1.2): `*`, or a list whose tags are compared without
/// regard to `W/`. Repeated fields are one list. A field that is not such a list matches nothing.
fn unchanged(headers: &[(String, String)], etag: &str) -> bool {
    let fields: Vec<&str> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("if-none-match")).map(|(_, v)| v.as_str()).collect();
    if fields.is_empty() {
        return false;
    }
    let list = fields.join(",");
    let space = |c: char| c == ' ' || c == '\t';
    let mut rest = list.trim_matches(space);
    if rest == "*" {
        return true;
    }
    let mut matched = false;
    loop {
        // an empty element is allowed (RFC 9110 5.6.1.2)
        rest = rest.trim_start_matches(|c| space(c) || c == ',');
        if rest.is_empty() {
            return matched;
        }
        let tag = rest.strip_prefix("W/").unwrap_or(rest);
        let Some(end) = tag.strip_prefix('"').and_then(|t| t.find('"')) else { return false };
        let (tag, after) = tag.split_at(end + 2);
        if tag[1..end + 1].bytes().any(|b| b <= b' ' || b == 0x7f) {
            return false;
        }
        matched |= tag == etag;
        rest = after.trim_start_matches(space);
        if !rest.is_empty() && !rest.starts_with(',') {
            return false;
        }
    }
}
