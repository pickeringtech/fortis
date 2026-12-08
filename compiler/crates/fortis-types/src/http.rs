//! The HTTP kit's route rules over plain data (Platform 4.1; v0.3 R5, R10; X-900, X-901): route templates, the
//! one place each handler parameter is bound from, the path-type domain and route conflicts. The typer's side is
//! `typer/http.rs`; the Python peer is `checker/http.py`, and the shared case tables in `tests/cases/http/` drive both.

/// Platform 4.1: the literal proof, also rechecked by the IR validator before private construction.
pub fn local_path_text(s: &str) -> bool {
    s.starts_with('/') && !s.starts_with("//")
        && !s.chars().any(|c| c == '\\' || c <= ' ' || ('\u{7f}'..='\u{9f}').contains(&c))
        && s.as_bytes().iter().enumerate().all(|(i, c)| *c != b'%'
            || s.as_bytes().get(i+1).is_some_and(u8::is_ascii_hexdigit)
                && s.as_bytes().get(i+2).is_some_and(u8::is_ascii_hexdigit))
}

pub type Int = i128;

/// A segment of a route template.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Literal(String),
    Param(String),
}

/// The path-type domain of a parameter (Platform 4.1); `None` bounds are open.
#[derive(Clone, Debug, PartialEq)]
pub enum Domain {
    Int(Option<Int>, Option<Int>),
    Bool,
    Enum(Vec<String>),
    Str(Option<Int>, Option<Int>),
}

/// A segment of a route as conflicts see it: literal text, or a parameter's domain.
#[derive(Clone, Debug, PartialEq)]
pub enum RouteSeg {
    Literal(String),
    Domain(Domain),
}

/// A route template's segments, or the problem that makes it no template (see `checker/http.py`).
pub fn parse_template(path: &str) -> Result<Vec<Segment>, String> {
    if !path.starts_with('/') {
        return Err("a route template starts with `/`".into());
    }
    if path == "/" {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for seg in path[1..].split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("the segment `{seg}` can never match a normalised request path"));
        }
        if seg.starts_with('{') && seg.ends_with('}') && seg.len() >= 2 {
            let pn = &seg[1..seg.len() - 1];
            let ok = pn.chars().next().map_or(false, |c| c.is_lowercase()) && pn.chars().all(|c| c.is_alphanumeric() || c == '_');
            if !ok {
                return Err(format!("`{seg}` is not a parameter segment `{{name}}`"));
            }
            if seen.iter().any(|s| s == pn) {
                return Err(format!("the template names `{pn}` twice"));
            }
            seen.push(pn.to_string());
            out.push(Segment::Param(pn.to_string()));
        } else if seg.chars().any(|c| "/?#%{}".contains(c)) {
            return Err(format!("the literal segment `{seg}` holds a character a decoded segment cannot (`/ ? # % {{ }}`)"));
        } else {
            out.push(Segment::Literal(seg.to_string()));
        }
    }
    Ok(out)
}

/// The place each parameter is bound from (`context`, `path`, `query` or `body`), and the problems, as
/// (code, parameter, message). `params` is [(name, is server context)].
pub fn bind(method: &str, template: &[Segment], params: &[(String, bool)]) -> (Vec<(String, &'static str)>, Vec<(&'static str, String, String)>) {
    let named: Vec<&String> = template.iter().filter_map(|s| if let Segment::Param(n) = s { Some(n) } else { None }).collect();
    let mut problems = Vec::new();
    for n in &named {
        match params.iter().find(|(p, _)| p == *n) {
            None => problems.push(("E-HTTP-003", n.to_string(), format!("the template names `{{{n}}}`, but the handler has no parameter `{n}`"))),
            Some((_, true)) => problems.push(("E-HTTP-004", n.to_string(), format!("the template names `{{{n}}}`, a server-context parameter the request never supplies"))),
            _ => {}
        }
    }
    let mut places = Vec::new();
    for (n, context) in params {
        let place = if *context {
            "context"
        } else if named.iter().any(|m| *m == n) {
            "path"
        } else if method == "GET" || method == "DELETE" {
            "query"
        } else {
            "body"
        };
        places.push((n.clone(), place));
    }
    (places, problems)
}

fn int_text(seg: &str) -> Option<Int> {
    let body = seg.strip_prefix('-').unwrap_or(seg);
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit()) || (body.len() > 1 && body.starts_with('0')) || seg == "-0" {
        return None;
    }
    seg.parse::<Int>().ok()
}

fn within(v: Int, lo: Option<Int>, hi: Option<Int>) -> bool {
    lo.map_or(true, |l| v >= l) && hi.map_or(true, |h| v <= h)
}

/// Does the literal segment parse as a value of the domain?
pub fn matches(domain: &Domain, seg: &str) -> bool {
    match domain {
        Domain::Int(lo, hi) => int_text(seg).map_or(false, |v| within(v, *lo, *hi)),
        Domain::Bool => seg == "true" || seg == "false",
        Domain::Enum(vs) => vs.iter().any(|v| v == seg),
        Domain::Str(lo, hi) => within(seg.chars().count() as Int, *lo, *hi),
    }
}

/// The fewest and most scalars in the canonical text of an integer in [lo, hi] (None: no most).
pub fn int_lengths(lo: Option<Int>, hi: Option<Int>) -> (Int, Option<Int>) {
    let len = |v: Int| v.to_string().chars().count() as Int;
    match (lo, hi) {
        (Some(l), Some(h)) => {
            let most = len(l).max(len(h));
            if l <= 0 && 0 <= h {
                (1, Some(most))
            } else {
                (len(if l > 0 { l } else { h }), Some(most))
            }
        }
        _ => (1, None),
    }
}

/// Is there one segment (at least one scalar) that parses as a value of both domains?
pub fn overlap(a: &Domain, b: &Domain) -> bool {
    let (a, b) = if matches!(b, Domain::Str(..)) && !matches!(a, Domain::Str(..)) { (b, a) } else { (a, b) };
    match (a, b) {
        (Domain::Str(lo, hi), Domain::Str(blo, bhi)) => {
            let n = 1.max(lo.unwrap_or(1)).max(blo.unwrap_or(1));
            within(n, None, *hi) && within(n, None, *bhi)
        }
        (Domain::Str(lo, hi), Domain::Bool) => ["true", "false"].iter().any(|t| within(t.len() as Int, *lo, *hi)),
        (Domain::Str(lo, hi), Domain::Enum(vs)) => vs.iter().any(|v| within(v.chars().count() as Int, *lo, *hi)),
        (Domain::Str(lo, hi), Domain::Int(ilo, ihi)) => {
            let (short, longest) = int_lengths(*ilo, *ihi);
            within(short, None, *hi) && (longest.is_none() || lo.is_none() || longest.unwrap() >= lo.unwrap())
        }
        (Domain::Int(alo, ahi), Domain::Int(blo, bhi)) => {
            let los: Vec<Int> = [*alo, *blo].into_iter().flatten().collect();
            let his: Vec<Int> = [*ahi, *bhi].into_iter().flatten().collect();
            los.is_empty() || his.is_empty() || los.iter().max() <= his.iter().min()
        }
        (Domain::Bool, Domain::Bool) => true,
        (Domain::Enum(x), Domain::Enum(y)) => x.iter().any(|v| y.contains(v)),
        _ => false,
    }
}

/// Do two routes (method, segments) match one request?
pub fn conflict(a: (&str, &[RouteSeg]), b: (&str, &[RouteSeg])) -> bool {
    if a.0 != b.0 || a.1.len() != b.1.len() {
        return false;
    }
    for (x, y) in a.1.iter().zip(b.1.iter()) {
        let ok = match (x, y) {
            // literals compare as the server compares them, in NFC (Platform 4.1; LR 6.6)
            (RouteSeg::Literal(p), RouteSeg::Literal(q)) => p == q || fortis_runtime::normalise::nfc(p) == fortis_runtime::normalise::nfc(q),
            (RouteSeg::Literal(l), RouteSeg::Domain(d)) | (RouteSeg::Domain(d), RouteSeg::Literal(l)) => matches(d, &fortis_runtime::normalise::nfc(l)),
            (RouteSeg::Domain(p), RouteSeg::Domain(q)) => overlap(p, q),
        };
        if !ok {
            return false;
        }
    }
    true
}
