//! The closed v0.4 HTML binding. Holes retain their identity throughout verification;
//! only the checked core expression, never substituted HTML source, reaches lowering.
use crate::typer::{ftok, Env, Typer};
use crate::types::*;
use fortis_diag::Json;
use fortis_syntax::view::N;
use fortis_syntax::Token;
use std::collections::{BTreeMap, BTreeSet};

fn has(set: &str, word: &str) -> bool {
    set.split_whitespace().any(|s| s == word)
}
const PHRASING: &str = "a abbr b bdi bdo br button cite code data del dfn em i img input ins kbd label mark meter output progress q s samp select small span strong sub sup textarea time u var wbr";
const FLOW: &str = "address article aside blockquote details div dl fieldset figure footer h1 h2 h3 h4 h5 h6 header hr main nav ol p pre listing section table ul";
const EXTRA: &str = "form li dt dd figcaption caption col colgroup tbody thead tfoot tr td th option optgroup legend summary";
const VOID: &str = "br hr img input wbr col";
const FLOW_PARENTS: &str = "address article aside blockquote details div dd fieldset figure figcaption footer header main nav section li td th form";
const TEXT_ONLY: &str = "textarea option";
const URL_ATTRS: &str = "href src action formaction poster cite longdesc";
const FORBIDDEN_ATTRS: &str = "style srcdoc srcset ping background xmlns xlink:href";
const INTERACTIVE: &str = "a button input select textarea details label";
const SCALARS: &str = "String StringView Bool Scalar Byte Int Int64 Int32 Int16 Int8 UInt UInt64 UInt32 UInt16 UInt8 Float Float32 Decimal BigInt Duration Timestamp Instant";
fn phrasing_parent(s: &str) -> bool {
    (has(PHRASING, s) && !has(VOID, s) && !has("select textarea", s))
        || has(
            "p h1 h2 h3 h4 h5 h6 pre listing dt legend summary caption",
            s,
        )
}
fn special(s: &str) -> Option<&'static str> {
    Some(match s {
        "ul" | "ol" => "li",
        "dl" => "dt dd",
        "table" => "caption colgroup thead tbody tfoot",
        "colgroup" => "col",
        "thead" | "tbody" | "tfoot" => "tr",
        "tr" => "td th",
        "select" => "option optgroup",
        "optgroup" => "option",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub code: &'static str,
    pub message: String,
    pub offset: usize,
}
type Result<T> = std::result::Result<T, Finding>;
#[derive(Clone, Debug)]
pub enum Part {
    Text(String),
    Hole {
        index: usize,
        mode: &'static str,
        ty: String,
    },
    Element {
        tag: String,
        opening: Vec<Part>,
        children: Vec<Part>,
    },
}
pub fn escape(text: &str, attribute: bool) -> String {
    let mut s = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\0', "\u{fffd}")
        .replace('\r', "&#13;");
    if attribute {
        s = s.replace('"', "&quot;").replace('\'', "&#39;");
    }
    s
}
fn entities() -> &'static BTreeMap<String, Json> {
    static TABLE: std::sync::OnceLock<BTreeMap<String, Json>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        match Json::parse(include_str!("../../../../reference/html/entities.json")).unwrap() {
            Json::Obj(t) => t,
            _ => unreachable!(),
        }
    })
}
/// HTML character references, including legacy semicolon-less names and numeric replacement characters.
pub fn unescape(text: &str) -> String {
    let cs: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] != '&' {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        if cs.get(i + 1) == Some(&'#') {
            let mut j = i + 2;
            let radix = if matches!(cs.get(j), Some('x' | 'X')) {
                j += 1;
                16
            } else {
                10
            };
            let start = j;
            while j < cs.len() && cs[j].is_digit(radix) {
                j += 1;
            }
            if j > start {
                let n = u32::from_str_radix(&cs[start..j].iter().collect::<String>(), radix)
                    .unwrap_or(0x110000);
                if cs.get(j) == Some(&';') {
                    j += 1;
                }
                i = j;
                let replacement = match n {
                    0 | 0xd800..=0xdfff | 0x110000..=u32::MAX => Some('\u{fffd}'),
                    0x80 => Some('€'),
                    0x82 => Some('‚'),
                    0x83 => Some('ƒ'),
                    0x84 => Some('„'),
                    0x85 => Some('…'),
                    0x86 => Some('†'),
                    0x87 => Some('‡'),
                    0x88 => Some('ˆ'),
                    0x89 => Some('‰'),
                    0x8a => Some('Š'),
                    0x8b => Some('‹'),
                    0x8c => Some('Œ'),
                    0x8e => Some('Ž'),
                    0x91 => Some('‘'),
                    0x92 => Some('’'),
                    0x93 => Some('“'),
                    0x94 => Some('”'),
                    0x95 => Some('•'),
                    0x96 => Some('–'),
                    0x97 => Some('—'),
                    0x98 => Some('˜'),
                    0x99 => Some('™'),
                    0x9a => Some('š'),
                    0x9b => Some('›'),
                    0x9c => Some('œ'),
                    0x9e => Some('ž'),
                    0x9f => Some('Ÿ'),
                    1..=8 | 11 | 14..=31 | 127 | 0xfdd0..=0xfdef => None,
                    n if n & 0xffff == 0xffff || n & 0xffff == 0xfffe => None,
                    _ => char::from_u32(n),
                };
                if let Some(c) = replacement {
                    out.push(c);
                }
                continue;
            }
        }
        let mut found = None;
        for j in (i + 2..=cs.len().min(i + 34)).rev() {
            let key = cs[i + 1..j].iter().collect::<String>();
            if let Some(v) = entities().get(&key) {
                found = Some((j, v.as_str().unwrap()));
                break;
            }
        }
        if let Some((j, v)) = found {
            out.push_str(v);
            i = j;
        } else {
            out.push('&');
            i += 1;
        }
    }
    out
}
fn wrapped(t: &str) -> Option<(&str, &str)> {
    if let Some(s) = t.strip_suffix('?') {
        Some(("optional", s))
    } else if let Some(s) = t.strip_prefix("List[").and_then(|s| s.strip_suffix(']')) {
        Some(("list", s))
    } else {
        None
    }
}
fn leaf(mut t: &str) -> &str {
    while let Some((_, inner)) = wrapped(t) {
        t = inner;
    }
    t
}
fn category(t: &str) -> Option<&str> {
    leaf(t).strip_prefix("Html[")?.strip_suffix(']')
}
fn safe_url(text: &str) -> bool {
    let s = text.replace(['\t', '\n', '\r'], "");
    let s = s.trim_start_matches(|c: char| c as u32 <= 32);
    if s.contains('\\') {
        return false;
    }
    if let Some((scheme, _)) = s.split_once(':') {
        if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        {
            return has("http https mailto", &scheme.to_ascii_lowercase());
        }
    }
    true
}
struct Verifier<'t> {
    text: Vec<char>,
    slots: BTreeMap<usize, usize>,
    types: &'t [String],
    category: &'t str,
    i: usize,
    stack: Vec<Part>,
    root: Vec<Part>,
}
impl<'t> Verifier<'t> {
    fn new(segments: &[String], types: &'t [String], category: &'t str) -> Self {
        let mut text = Vec::new();
        let mut slots = BTreeMap::new();
        for (i, s) in segments.iter().enumerate() {
            text.extend(s.chars());
            if i < types.len() {
                slots.insert(text.len(), i);
                text.push('\u{ffff}');
            }
        }
        Self {
            text,
            slots,
            types,
            category,
            i: 0,
            stack: vec![],
            root: vec![],
        }
    }
    fn bad<T>(&self, code: &'static str, message: impl Into<String>, offset: usize) -> Result<T> {
        Err(Finding {
            code,
            message: message.into(),
            offset,
        })
    }
    fn emit(&mut self, p: Part) {
        if let Some(Part::Element { children, .. }) = self.stack.last_mut() {
            children.push(p);
        } else {
            self.root.push(p);
        }
    }
    fn parents(&self) -> Vec<&str> {
        self.stack
            .iter()
            .map(|p| match p {
                Part::Element { tag, .. } => tag.as_str(),
                _ => unreachable!(),
            })
            .collect()
    }
    fn parent(&self) -> Option<&str> {
        self.stack.last().map(|p| match p {
            Part::Element { tag, .. } => tag.as_str(),
            _ => unreachable!(),
        })
    }
    fn text_allowed(&self) -> bool {
        self.parent()
            .map_or(has("Phrasing Flow Body", self.category), |p| {
                phrasing_parent(p) || has(FLOW_PARENTS, p) || has(TEXT_ONLY, p)
            })
    }
    fn hole(&self, index: usize, mut mode: &'static str, at: usize) -> Result<Part> {
        let t = &self.types[index];
        let l = leaf(t);
        let cat = category(t);
        let parent = self.parent();
        let ancestors = self.parents();
        if mode == "URL" {
            if t != "SafeUrl" {
                return self.bad(
                    "E-EMB-004",
                    "a URL attribute hole must be one SafeUrl value",
                    at,
                );
            }
        } else if mode == "attribute" {
            if !has(SCALARS, l) && l != "Never" {
                return self.bad(
                    "E-EMB-004",
                    "an attribute hole takes only scalars, strings, optionals and lists of them",
                    at,
                );
            }
        } else if let Some(cat) = cat {
            let allowed = match cat {
                "Items" => {
                    parent.is_some_and(|p| has("ul ol", p))
                        || (parent.is_none() && self.category == "Items")
                }
                "Rows" => {
                    parent.is_some_and(|p| has("tbody thead tfoot", p))
                        || (parent.is_none() && self.category == "Rows")
                }
                "Phrasing" => {
                    self.text_allowed()
                        && !parent.is_some_and(|p| has(TEXT_ONLY, p))
                        && !ancestors.iter().any(|p| has("a button label", p))
                }
                "Flow" | "Body" => {
                    (parent.is_some_and(|p| has(FLOW_PARENTS, p))
                        || (parent.is_none() && has("Flow Body", self.category)))
                        && !ancestors.iter().any(|p| has("a button p", p))
                        && (cat != "Body"
                            || (self.category == "Body" && !ancestors.contains(&"form")))
                }
                _ => false,
            };
            if !allowed || ancestors.iter().any(|p| has("a button label", p)) {
                return self.bad(
                    "E-EMB-004",
                    format!("Html[{cat}] is not insertion-stable in this content model"),
                    at,
                );
            }
            mode = "fragment";
        } else if l == "CsrfToken" {
            if t != "CsrfToken"
                || !self.text_allowed()
                || parent.is_some_and(|p| has(TEXT_ONLY, p))
                || ancestors.iter().any(|p| has("a button label", p))
            {
                return self.bad(
                    "E-EMB-003",
                    "a CsrfToken requires an input-admitting text context",
                    at,
                );
            }
            mode = "CSRF";
        } else if !self.text_allowed() {
            return self.bad("E-EMB-003", "this element admits no text hole", at);
        } else if !has(SCALARS, l) && l != "Never" {
            return self.bad("E-EMB-004","a text hole takes scalars, strings, optionals, lists, a fitting Html category or CsrfToken",at);
        }
        Ok(Part::Hole {
            index,
            mode,
            ty: t.clone(),
        })
    }
    fn child(&self, tag: &str, at: usize) -> Result<()> {
        let parent = self.parent();
        let ancestors = self.parents();
        let allowed = match parent {
            None => match self.category {
                "Items" => tag == "li",
                "Rows" => tag == "tr",
                "Phrasing" => has(PHRASING, tag),
                "Flow" => has(PHRASING, tag) || has(FLOW, tag),
                "Body" => has(PHRASING, tag) || has(FLOW, tag) || tag == "form",
                _ => false,
            },
            Some(p) if special(p).is_some() => has(special(p).unwrap(), tag),
            Some(p) if phrasing_parent(p) => has(PHRASING, tag),
            Some(p) if has(TEXT_ONLY, p) => false,
            Some(p) => {
                has(PHRASING, tag)
                    || has(FLOW, tag)
                    || (tag == "form" && self.category == "Body")
                    || (p == "details" && tag == "summary")
                    || (p == "fieldset" && tag == "legend")
                    || (p == "figure" && tag == "figcaption")
            }
        };
        if !allowed {
            return self.bad(
                "E-EMB-002",
                format!(
                    "<{tag}> is not admitted by {}",
                    parent.unwrap_or(self.category)
                ),
                at,
            );
        }
        if self.category == "Phrasing" && !has(PHRASING, tag) {
            return self.bad(
                "E-EMB-002",
                "Phrasing admits phrasing elements at every depth",
                at,
            );
        }
        if tag == "form" && (ancestors.contains(&"form") || self.category != "Body") {
            return self.bad(
                "E-EMB-002",
                "a form requires Body and cannot be nested in a form",
                at,
            );
        }
        if has("a button label", tag) && ancestors.contains(&tag) {
            return self.bad(
                "E-EMB-002",
                format!("<{tag}> cannot nest inside itself"),
                at,
            );
        }
        if has(INTERACTIVE, tag) && ancestors.contains(&"button") {
            return self.bad(
                "E-EMB-002",
                "a button cannot contain interactive content",
                at,
            );
        }
        if has(INTERACTIVE, tag) && ancestors.contains(&"a") {
            return self.bad(
                "E-EMB-002",
                "an anchor cannot contain interactive content",
                at,
            );
        }
        Ok(())
    }
    fn finish_element(&self, part: &Part, at: usize) -> Result<()> {
        let Part::Element { tag, children, .. } = part else {
            return Ok(());
        };
        let tags: Vec<&str> = children
            .iter()
            .filter_map(|p| {
                if let Part::Element { tag, .. } = p {
                    Some(tag.as_str())
                } else {
                    None
                }
            })
            .collect();
        let count = |name: &str| tags.iter().filter(|s| **s == name).count();
        let significant: Vec<&str> = children
            .iter()
            .filter_map(|p| match p {
                Part::Element { tag, .. } => Some(tag.as_str()),
                Part::Hole { .. } => Some("#text"),
                Part::Text(s) if !s.trim().is_empty() && !s.starts_with("<!--") => Some("#text"),
                _ => None,
            })
            .collect();
        if tag == "table" {
            let order = |s: &str| match s {
                "caption" => 0,
                "colgroup" => 1,
                "thead" => 2,
                "tbody" => 3,
                _ => 4,
            };
            if ["caption", "thead", "tfoot"].iter().any(|s| count(s) > 1)
                || tags.windows(2).any(|w| order(w[0]) > order(w[1]))
            {
                return self.bad("E-EMB-002","table children must be caption, colgroups, one thead, tbodies and one tfoot, in that order",at);
            }
        }
        for (owner, special) in [("details", "summary"), ("fieldset", "legend")] {
            if tag == owner
                && (count(special) > 1
                    || (tags.contains(&special) && significant.first() != Some(&special)))
            {
                return self.bad(
                    "E-EMB-002",
                    format!("{special} must be the first element, and occur at most once"),
                    at,
                );
            }
        }
        if tag == "figure"
            && (count("figcaption") > 1
                || (tags.contains(&"figcaption")
                    && significant.first() != Some(&"figcaption")
                    && significant.last() != Some(&"figcaption")))
        {
            return self.bad(
                "E-EMB-002",
                "figcaption occurs at most once, first or last",
                at,
            );
        }
        Ok(())
    }
    fn starts(&self, s: &str) -> bool {
        self.text[self.i..]
            .iter()
            .copied()
            .take(s.chars().count())
            .eq(s.chars())
    }
    fn whitespace(&mut self) {
        while self.i < self.text.len() && " \t\n\r\x0c".contains(self.text[self.i]) {
            self.i += 1;
        }
    }
    fn word(&mut self) -> Result<String> {
        let start = self.i;
        while self.i < self.text.len() && !" \t\n\r\x0c=/>".contains(self.text[self.i]) {
            if self.slots.contains_key(&self.i) {
                return self.bad(
                    "E-EMB-003",
                    "a hole cannot form a tag or attribute name",
                    self.i,
                );
            }
            self.i += 1;
        }
        let value: String = self.text[start..self.i].iter().collect();
        if !value.starts_with(|c: char| c.is_ascii_lowercase())
            || !value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return self.bad(
                "E-EMB-002",
                "element and attribute names use lower-case ASCII names",
                start,
            );
        }
        Ok(value)
    }
    fn attribute(&mut self, name: &str, at: usize) -> Result<Vec<Part>> {
        let end = self.i;
        self.whitespace();
        if self.text.get(self.i) != Some(&'=') {
            self.i = end;
            return Ok(vec![Part::Text(format!(" {name}"))]);
        }
        self.i += 1;
        self.whitespace();
        let quote = self
            .text
            .get(self.i)
            .copied()
            .filter(|c| "\"'".contains(*c));
        if quote.is_some() {
            self.i += 1;
        }
        let start = self.i;
        let mut value = vec![];
        let mut literal = String::new();
        while self.i < self.text.len() {
            let c = self.text[self.i];
            if quote == Some(c) || (quote.is_none() && " \t\n\r\x0c>".contains(c)) {
                break;
            }
            if let Some(index) = self.slots.get(&self.i) {
                if !literal.is_empty() {
                    value.push(Part::Text(escape(&unescape(&literal), true)));
                    literal.clear();
                }
                value.push(self.hole(
                    *index,
                    if has(URL_ATTRS, name) {
                        "URL"
                    } else {
                        "attribute"
                    },
                    self.i,
                )?);
            } else if quote.is_none() && "<`=\"'".contains(c) {
                return self.bad(
                    "E-EMB-002",
                    "invalid character in an attribute value",
                    self.i,
                );
            } else {
                literal.push(c);
            }
            self.i += 1;
        }
        if !literal.is_empty() {
            value.push(Part::Text(escape(&unescape(&literal), true)));
        }
        let end = self.i;
        if quote.is_some() {
            if self.i >= self.text.len() {
                return self.bad("E-EMB-002", "unclosed attribute value", at);
            }
            self.i += 1;
        } else if self.i == start {
            return self.bad("E-EMB-002", "missing attribute value", at);
        }
        let holes = value
            .iter()
            .filter(|p| matches!(p, Part::Hole { .. }))
            .count();
        if holes > 0 && quote.is_none() && (value.len() != 1 || holes != 1) {
            return self.bad(
                "E-EMB-003",
                "an unquoted hole must be the whole attribute value",
                start,
            );
        }
        if has(URL_ATTRS, name) {
            if holes > 0 && (value.len() != 1 || holes != 1) {
                return self.bad(
                    "E-EMB-003",
                    "a SafeUrl hole must be the whole URL attribute value",
                    start,
                );
            }
            if holes == 0 && !safe_url(&unescape(&self.text[start..end].iter().collect::<String>()))
            {
                return self.bad("E-EMB-002", "unsafe literal URL scheme", start);
            }
        }
        let mut out = vec![Part::Text(format!(" {name}=\""))];
        out.extend(value);
        out.push(Part::Text("\"".into()));
        Ok(out)
    }
    fn run(mut self) -> Result<Vec<Part>> {
        if !has("Phrasing Flow Body Items Rows", self.category) {
            return self.bad(
                "E-EMB-004",
                "a block needs Html[Phrasing], Html[Flow], Html[Body], Html[Items] or Html[Rows]",
                0,
            );
        }
        while self.i < self.text.len() {
            let start = self.i;
            let c = self.text[self.i];
            if let Some(index) = self.slots.get(&self.i) {
                self.emit(self.hole(*index, "text", self.i)?);
                self.i += 1;
            } else if self.starts("<!--") {
                let end = (self.i + 4..self.text.len())
                    .find(|j| self.text[*j..].iter().copied().take(3).eq("-->".chars()));
                let Some(end) = end else {
                    return self.bad("E-EMB-002", "unclosed HTML comment", self.i);
                };
                for j in self.i + 4..end {
                    if self.slots.contains_key(&j) {
                        return self.bad("E-EMB-003", "a hole cannot occur in a comment", j);
                    }
                }
                let body: String = self.text[self.i + 4..end].iter().collect();
                if body.contains("--")
                    || body.starts_with('>')
                    || body.starts_with("->")
                    || body.ends_with('-')
                {
                    return self.bad("E-EMB-002", "malformed HTML comment", self.i);
                }
                self.emit(Part::Text(self.text[self.i..end + 3].iter().collect()));
                self.i = end + 3;
            } else if self.starts("</") {
                self.i += 2;
                let tag = self.word()?;
                self.whitespace();
                if self.text.get(self.i) != Some(&'>') {
                    return self.bad("E-EMB-002", "malformed end tag", start);
                }
                if self.parent() != Some(tag.as_str()) {
                    return self.bad("E-EMB-002", "stray or mis-nested end tag", start);
                }
                let part = self.stack.pop().unwrap();
                self.finish_element(&part, start)?;
                self.emit(part);
                self.i += 1;
            } else if c == '<' {
                self.i += 1;
                let tag = self.word()?;
                if has("script style", &tag) {
                    let end = (self.i..self.text.len())
                        .find(|j| {
                            self.text[*j..]
                                .iter()
                                .copied()
                                .take(tag.chars().count() + 2)
                                .eq(format!("</{tag}").chars())
                        })
                        .unwrap_or(self.text.len());
                    if let Some(at) = (self.i..end).find(|j| self.slots.contains_key(j)) {
                        return self.bad("E-EMB-003", "a hole cannot occur in script or style", at);
                    }
                }
                if !has(PHRASING, &tag) && !has(FLOW, &tag) && !has(EXTRA, &tag) {
                    return self.bad(
                        "E-EMB-002",
                        format!("<{tag}> is outside the v0.4 element set"),
                        start,
                    );
                }
                self.child(&tag, start)?;
                let mut opening = vec![Part::Text(format!("<{tag}"))];
                let mut seen = BTreeSet::new();
                loop {
                    let old = self.i;
                    self.whitespace();
                    if self.i >= self.text.len() {
                        return self.bad("E-EMB-002", "unclosed start tag", start);
                    }
                    if self.text[self.i] == '>' {
                        self.i += 1;
                        break;
                    }
                    if self.starts("/>") {
                        if !has(VOID, &tag) {
                            return self.bad("E-EMB-002", "only void elements may use />", self.i);
                        }
                        self.i += 2;
                        break;
                    }
                    if self.i == old {
                        return self.bad(
                            "E-EMB-002",
                            "attributes must be separated by whitespace",
                            self.i,
                        );
                    }
                    let at = self.i;
                    let attr = self.word()?;
                    if !seen.insert(attr.clone()) {
                        return self.bad("E-EMB-002", "duplicate attribute", at);
                    }
                    if attr.starts_with("on") || has(FORBIDDEN_ATTRS, &attr) {
                        let end = (self.i..self.text.len())
                            .find(|j| self.text[*j] == '>')
                            .unwrap_or(self.text.len());
                        if let Some(j) = (self.i..end).find(|j| self.slots.contains_key(j)) {
                            return self.bad(
                                "E-EMB-003",
                                "a hole cannot occur in a script or style attribute",
                                j,
                            );
                        }
                        return self.bad(
                            "E-EMB-002",
                            "script and style attributes are outside the binding",
                            at,
                        );
                    }
                    opening.extend(self.attribute(&attr, at)?);
                }
                opening.push(Part::Text(">".into()));
                let part = Part::Element {
                    tag: tag.clone(),
                    opening,
                    children: vec![],
                };
                if has(VOID, &tag) {
                    self.emit(part);
                } else {
                    self.stack.push(part);
                }
            } else {
                while self.i < self.text.len()
                    && self.text[self.i] != '<'
                    && !self.slots.contains_key(&self.i)
                {
                    self.i += 1;
                }
                let raw: String = self.text[start..self.i].iter().collect();
                let value = unescape(&raw);
                if !self.text_allowed()
                    && !value.trim_matches(|c| " \t\n\r\x0c".contains(c)).is_empty()
                {
                    return self.bad(
                        "E-EMB-002",
                        "this content model admits no non-whitespace text",
                        start,
                    );
                }
                self.emit(Part::Text(escape(&value, false)));
            }
        }
        if let Some(tag) = self.parent() {
            return self.bad(
                "E-EMB-002",
                format!("unclosed element <{tag}>"),
                self.text.len(),
            );
        }
        Ok(self.root)
    }
}
pub fn verify(segments: &[String], types: &[String], category: &str) -> Result<Vec<Part>> {
    Verifier::new(segments, types, category).run()
}

pub fn string_literal(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('\0', "\\0")
            .replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
    )
}
fn joined(parts: Vec<String>) -> String {
    if parts.is_empty() {
        "String.empty()".into()
    } else {
        format!("String.join(List[String].of({}), \"\")", parts.join(", "))
    }
}
fn escaped(mut expr: String, attribute: bool) -> String {
    for (old, new) in [
        ("&", "&amp;"),
        ("<", "&lt;"),
        (">", "&gt;"),
        ("\0", "\u{fffd}"),
        ("\r", "&#13;"),
    ]
    .into_iter()
    .chain(if attribute {
        vec![("\"", "&quot;"), ("'", "&#39;")]
    } else {
        vec![]
    }) {
        expr.push_str(&format!(
            ".replace({}, {})",
            string_literal(old),
            string_literal(new)
        ));
    }
    expr
}
fn render_part(expr: &str, t: &str, mode: &str, depth: usize) -> String {
    if let Some((wrapper, inner)) = wrapped(t) {
        let var = format!("htmlPart{depth}");
        let rendered = render_part(&var, inner, mode, depth + 1);
        let mapped = format!("({expr}).map(fn({var}) => {rendered})");
        return if wrapper == "list" {
            format!("String.join({mapped}, \"\")")
        } else {
            format!("(match ({expr}) {{ null => String.empty()\n present({var}) => {rendered} }})")
        };
    }
    if t == "Never" {
        return "String.empty()".into();
    }
    if mode == "fragment" {
        return format!("\"${{({expr}).content}}\"");
    }
    if mode == "CSRF" {
        return format!("({expr}).markup()");
    }
    let expr = if mode == "URL" {
        format!("({expr}).value")
    } else {
        expr.into()
    };
    escaped(format!("\"${{{expr}}}\""), has("attribute URL", mode))
}
pub fn core_markup(nodes: &[Part], sources: &[String]) -> String {
    let mut parts = vec![];
    for node in nodes {
        match node {
            Part::Text(s) => parts.push(string_literal(s)),
            Part::Hole { index, .. } => parts.push(sources[*index].clone()),
            Part::Element {
                tag,
                opening,
                children,
            } => {
                parts.push(core_markup(opening, sources));
                if !has(VOID, tag) {
                    let mut content = core_markup(children, sources);
                    if has("pre listing textarea", tag) {
                        content=format!("(fn(htmlText: String) String => if htmlText.startsWith(\"\\n\") {{ give String.join(List[String].of(\"\\n\", copy htmlText), \"\") }} else {{ give copy htmlText }})({content})");
                    }
                    parts.push(content);
                    parts.push(string_literal(&format!("</{tag}>")));
                }
            }
        }
    }
    joined(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaping_is_ordered() {
        assert_eq!(escape("&<>\0\r\"'", true), "&amp;&lt;&gt;�&#13;&quot;&#39;");
    }
    #[test]
    fn entity_boundary_is_closed() {
        let p = verify(&["&".into(), "amp;".into()], &["String".into()], "Flow").unwrap();
        assert!(matches!(&p[0],Part::Text(s) if s=="&amp;"));
    }
    #[test]
    fn invalid_tree() {
        assert_eq!(
            verify(&["<p><div>x</div></p>".into()], &[], "Flow")
                .unwrap_err()
                .offset,
            3
        );
    }
    #[test]
    fn hole_contexts() {
        assert_eq!(
            verify(&["<ul>".into(), "</ul>".into()], &["String".into()], "Flow")
                .unwrap_err()
                .code,
            "E-EMB-003"
        );
    }
    #[test]
    fn forms_are_body_only() {
        assert!(verify(&["<form></form>".into()], &[], "Body").is_ok());
        assert!(verify(&["<form></form>".into()], &[], "Flow").is_err());
    }
    #[test]
    fn safe_url_scheme_decodes() {
        assert!(!safe_url(&unescape("java&#x73;cript:alert(1)")));
        assert_eq!(unescape("&lt;&amp;&#13;&#x1f600;"), "<&\r😀");
    }
}

impl<'a> Typer<'a> {
    fn html_finding(&mut self, code: &str, message: String, tok: &Token, tag: &str) {
        self.rec(
            code,
            message,
            "LANG-16-01",
            tok,
            Json::obj([
                ("binding", Json::str(tag)),
                ("context", Json::str("html block")),
            ]),
        );
    }
    fn html_descriptor(&self, t: &Type) -> String {
        let t = crate::literals::concrete(strip(t));
        match &t {
            Type::Optional(inner) => format!("{}?", self.html_descriptor(inner)),
            Type::Refined { base, .. } => self.html_descriptor(&base.as_type()),
            Type::Named(n) => {
                if self.dc.is_core_type(&t) && (has(SCALARS, &n.name) || n.name == "Never") {
                    return n.name.clone();
                }
                if self.dc.is_core_type(&t) && n.name == "List" && n.args.len() == 1 {
                    return format!("List[{}]", self.html_descriptor(&n.args[0]));
                }
                if let Some(d) = self.decl_of(&t) {
                    if d.module == "fortis.web.ssr" && n.name == "Html" && n.args.len() == 1 {
                        let arg = &n.args[0];
                        if let Some(cat) = self.decl_of(arg) {
                            if cat.module == "fortis.web.ssr"
                                && has("Phrasing Flow Body Items Rows", &cat.name)
                            {
                                return format!("Html[{}]", cat.name);
                            }
                        }
                    }
                    if d.module == "fortis.web.ssr" && n.name == "SafeUrl" {
                        return "SafeUrl".into();
                    }
                    if d.module == "fortis.http.server" && n.name == "CsrfToken" {
                        return "CsrfToken".into();
                    }
                }
                format!("unsupported {}", t.show())
            }
            _ => format!("unsupported {}", t.show()),
        }
    }
    /// The name the elaboration writes for a hole's or the block's type declaration `d`: a name the module's table
    /// already gives it, else one this adds to the table. The added name depends only on the declaration
    /// (`HtmlBlockType` and its name, numbered only where the table gives that name to another declaration), so a
    /// table that is built again for the module, in another check of the package, gives the cached elaboration's
    /// names the same declarations when `html_block` adds them again (D-2451).
    pub(crate) fn html_alias(&mut self, d: crate::decls::DeclRef<'a>) -> String {
        if let Some((key, _)) = self.dc.table.decls.iter().find(|(_, found)| {
            found.name == d.name
                && found.module == d.module
                && found.type_identity() == d.type_identity()
        }) {
            return key.clone();
        }
        let mut n = 0;
        loop {
            let key = if n == 0 { format!("HtmlBlockType{}", d.name) } else { format!("HtmlBlockType{}{n}", d.name) };
            if self.dc.table.get(&key).is_none() {
                self.dc.table.decls.insert(&key, d);
                return key;
            }
            n += 1;
        }
    }
    fn html_source_type(&mut self, t: &Type) -> String {
        let t = crate::literals::concrete(strip(t));
        match &t {
            Type::Optional(inner) => format!("{}?", self.html_source_type(inner)),
            Type::Refined { base, .. } => self.html_source_type(&base.as_type()),
            Type::Named(n) => {
                let name = if let Some(d) = self.decl_of(&t) {
                    self.html_alias(d)
                } else {
                    n.name.clone()
                };
                if n.args.is_empty() {
                    name
                } else {
                    format!(
                        "{name}[{}]",
                        n.args
                            .iter()
                            .map(|a| self.html_source_type(a))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            }
            _ => t.show(),
        }
    }
    pub fn html_block(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let tk = ftok(node);
        // The binding is provided by the SSR module import; local values never select a verifier.
        let block = match fortis_syntax::blocks::scan_block(&tk.text, 0, tk.line, tk.col) {
            Ok(b) => b,
            Err(_) => return unknown("malformed block"),
        };
        let Some(html_decl) = self.dc.decl_by_module("Html", "fortis.web.ssr", None) else {
            return unknown("Html declaration");
        };
        let saved_own = self.own.clone();
        let saved_flight = self.in_flight.clone();
        let saved_handing = self.handing.clone();
        let saved_facts = self.facts.clone();
        let saved_carried = self.carried.clone();
        let saved_drops = self.drops.clone();
        let saved_borrows = self.temporary_borrows.clone();
        let mut types = vec![];
        let mut descriptions = vec![];
        for (i, (source, line, col)) in block.holes.iter().enumerate() {
            let Some(parsed) = crate::typer::expr::hole_tree_at(tk, i, source) else {
                return unknown("malformed block hole");
            };
            // Each hole has its own effect set, regardless of earlier failures.
            // Preserve the other summary facts (writes, terms and authority).
            let before = self.eff.clone();
            for effect in before.effect_set() {
                self.eff.remove(&effect);
            }
            let t = self.infer(Some(N::new(&parsed.root, &parsed.toks)), env, None);
            let bad = self.eff.has("fail") || self.eff.has("suspend");
            self.eff.remove("fail");
            self.eff.remove("suspend");
            self.eff.imports(&before, None, &[]);
            self.eff.sites.extend(before.sites);
            if bad {
                let mut at = tk.clone();
                at.line = *line;
                at.col = *col;
                self.html_finding(
                    "E-EMB-004",
                    "a block hole is infallible and non-suspending".into(),
                    &at,
                    "html",
                );
            }
            descriptions.push(self.html_descriptor(&t));
            types.push(t);
        }
        // Hole synthesis establishes the context. The elaborated argument evaluation is the ordinary walk
        // that owns the values and their loans; restore the speculative ownership facts before it.
        self.own = saved_own;
        self.in_flight = saved_flight;
        self.handing = saved_handing;
        self.facts = saved_facts;
        self.carried = saved_carried;
        self.drops = saved_drops;
        self.temporary_borrows = saved_borrows;
        let mut want = expected.map(strip);
        while let Some(Type::Optional(inner)) = want {
            want = Some(strip(inner));
        }
        let inferred_category = want.is_none();
        let mut cat = if let Some(t) = want {
            let desc = self.html_descriptor(t);
            if let Some(cat) = desc.strip_prefix("Html[").and_then(|s| s.strip_suffix(']')) {
                cat.to_string()
            } else {
                self.html_finding(
                    "E-EMB-004",
                    "a block needs an Html category as its expected type".into(),
                    tk,
                    "html",
                );
                return unknown("HTML category");
            }
        } else {
            "Body".into()
        };
        let checked = verify(&block.segments, &descriptions, &cat);
        if inferred_category {
            fn contains_body(parts: &[Part]) -> bool {
                parts.iter().any(|part| match part {
                    Part::Hole { ty, .. } => category(ty) == Some("Body"),
                    Part::Element { tag, children, .. } => tag == "form" || contains_body(children),
                    Part::Text(_) => false,
                })
            }
            if checked.as_ref().is_ok_and(|nodes| !contains_body(nodes)) {
                cat = "Flow".into();
            }
        }
        let result = self
            .dc
            .decl_by_module(&cat, "fortis.web.ssr", None)
            .map(|d| {
                crate::decls::named_of_decl(
                    &html_decl,
                    vec![crate::decls::named_of_decl(&d, vec![])],
                )
            })
            .unwrap_or_else(|| unknown("HTML category"));
        let nodes = match checked {
            Ok(nodes) => nodes,
            Err(e) => {
                let mut positions = vec![];
                let mut cursor = 0;
                for (i, seg) in block.segments.iter().enumerate() {
                    let len = seg.chars().count();
                    positions.extend_from_slice(&block.positions[cursor..cursor + len]);
                    cursor += len;
                    if let Some((source, line, col)) = block.holes.get(i) {
                        positions.push(block.positions[cursor]);
                        if let Some(at) = block.positions.iter().position(|p| *p == (*line, *col)) {
                            cursor = at + source.chars().count() + 1;
                        }
                    }
                }
                positions.push(*block.positions.last().unwrap_or(&(tk.line, tk.col)));
                let (line, col) = positions
                    .get(e.offset)
                    .copied()
                    .unwrap_or((tk.line, tk.col));
                let mut at = tk.clone();
                at.line = line;
                at.col = col;
                self.html_finding(e.code, e.message, &at, "html");
                return result;
            }
        };
        if node.node.html_expansion.get().is_none() {
            fn modes(parts: &[Part], out: &mut [&'static str]) {
                for part in parts {
                    match part {
                        Part::Hole { index, mode, .. } => out[*index] = mode,
                        Part::Element {
                            opening, children, ..
                        } => {
                            modes(opening, out);
                            modes(children, out);
                        }
                        _ => {}
                    }
                }
            }
            let mut hole_modes = vec!["text"; types.len()];
            modes(&nodes, &mut hole_modes);
            let source_types: Vec<String> =
                types.iter().map(|t| self.html_source_type(t)).collect();
            let forbidden = format!("{} {}", block.text, source_types.join(" "));
            let mut serial = 0;
            let vars: Vec<String> = (0..types.len())
                .map(|_| loop {
                    let name = format!("htmlHoleSite{serial}");
                    serial += 1;
                    if !forbidden.contains(&name) {
                        break name;
                    }
                })
                .collect();
            let rendered: Vec<String> = types
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    format!(
                        "(fn(htmlValue: {}) String => {})({})",
                        source_types[i],
                        render_part("htmlValue", &descriptions[i], hole_modes[i], 0),
                        vars[i]
                    )
                })
                .collect();
            let result_source = self.html_source_type(&result);
            let template = format!(
                "{result_source}(content: {})",
                core_markup(&nodes, &rendered)
            );
            let template_chars: Vec<char> = template.chars().collect();
            let mut starts = vec![0];
            for (i, c) in template_chars.iter().enumerate() {
                if *c == '\n' {
                    starts.push(i + 1);
                }
            }
            let template_tokens = fortis_syntax::lex(&template).expect("generated HTML template");
            let mut sites: Vec<(usize, usize, usize)> = template_tokens
                .iter()
                .filter_map(|t| {
                    vars.iter()
                        .position(|v| v == &t.text)
                        .map(|i| (starts[t.line - 1] + t.col - 1, t.text.chars().count(), i))
                })
                .collect();
            sites.sort_by_key(|s| s.0);
            let mut chars = Vec::new();
            let mut ranges = vec![];
            let mut previous = 0;
            for (at, len, i) in sites {
                chars.extend_from_slice(&template_chars[previous..at]);
                let start = chars.len();
                chars.extend(block.holes[i].0.chars());
                ranges.push((start, chars.len(), i));
                previous = at + len;
            }
            chars.extend_from_slice(&template_chars[previous..]);
            let text: String = chars.into_iter().collect();
            let mut parsed = match fortis_syntax::parse_from(&text, "expr") {
                Ok(p) => p,
                Err(e) => {
                    self.html_finding(
                        "E-EMB-004",
                        format!("HTML elaboration could not form core code: {e:?}"),
                        tk,
                        "html",
                    );
                    return result;
                }
            };
            // Each hole becomes an owned escaped String immediately, before the next hole is evaluated.
            // Only generated tokens get provenance; exact original argument ranges remain ordinary source.
            let string_decl = self
                .dc
                .decl_by_module("String", "fortis.prelude", None)
                .unwrap();
            let list_decl = self
                .dc
                .decl_by_module("List", "fortis.prelude", None)
                .unwrap();
            let core_string = self.html_alias(string_decl);
            let core_list = self.html_alias(list_decl);
            let mut line_starts = vec![0];
            for (i, c) in text.chars().enumerate() {
                if c == '\n' {
                    line_starts.push(i + 1);
                }
            }
            for token in &mut parsed.toks {
                let at = line_starts[token.line - 1] + token.col - 1;
                let original = ranges
                    .iter()
                    .find(|(start, end, _)| *start <= at && at < *end);
                token.generated = if original.is_none() { Some("html") } else { None };
                if token.generated.is_some() {
                    if token.text == "String" {
                        token.text = core_string.clone();
                    }
                    if token.text == "List" {
                        token.text = core_list.clone();
                    }
                }
                let map = |line: usize, col: usize| {
                    let at = line_starts[line - 1] + col - 1;
                    if let Some((start, _, index)) = ranges
                        .iter()
                        .find(|(start, end, _)| *start <= at && at < *end)
                    {
                        (block.holes[*index].1, block.holes[*index].2 + at - start)
                    } else {
                        (
                            line + tk.line - 1,
                            col + if line == 1 { tk.col - 1 } else { 0 },
                        )
                    }
                };
                for (_, line, col) in &mut token.interps {
                    (*line, *col) = map(*line, *col);
                }
                (token.line, token.col) = map(token.line, token.col);
            }
            let _ = node.node.html_expansion.set(Box::new(parsed));
        } else {
            // The elaboration was made by an earlier check of this module, in a table of its own: the names it added
            // there for the hole types, the block's type, `String` and `List` are added to this one again, the same
            // names for the same declarations (`html_alias`), so that the cached core code reads the same types here
            // (D-2451: a second check of the pages module, through an application `main` starts, read
            // `Html[HtmlBlockType0]` as a type of its own).
            for t in &types {
                self.html_source_type(t);
            }
            self.html_source_type(&result);
            for name in ["String", "List"] {
                if let Some(d) = self.dc.decl_by_module(name, "fortis.prelude", None) {
                    self.html_alias(d);
                }
            }
        }
        let p = node.node.html_expansion.get().unwrap();
        // `closure` is the callable-summary scratch slot exposed by summaries_text. The original hole walk
        // has already recorded source-authored calls there. Internal rendering callbacks still undergo all
        // ordinary checks and import their effects, but do not replace that source-visible scratch summary.
        let source_closure = self.summaries.get("closure").cloned();
        // Provenance remains attached to the compiler-created tokens across every typing pass.
        self.infer(Some(N::new(&p.root, &p.toks)), env, Some(&result));
        if let Some(summary) = source_closure {
            self.summaries.insert("closure".into(), summary);
        } else {
            self.summaries.remove("closure");
        }
        crate::journal::elaboration(&self.dc.file, tk.line, tk.col, &tk.text, core_text(p));
        result
    }
}

/// The checked expression's core spelling, including nested block elaborations. This is shared by the
/// function IR and the human-readable elaboration command; it never serialises private-access grants.
pub fn core_text(parsed: &fortis_syntax::Parsed) -> String {
    fn collect(node: N<'_>, out: &mut Vec<String>) {
        if let Some(expanded) = node.node.html_expansion.get() {
            collect(N::new(&expanded.root, &expanded.toks), out);
            return;
        }
        for child in node.kids() {
            match child {
                fortis_syntax::view::C::N(n) => collect(n, out),
                fortis_syntax::view::C::T(t) if t.kind != fortis_syntax::Kind::Eof => out.push(t.text.clone()),
                _ => {}
            }
        }
    }
    let mut tokens = vec![];
    collect(N::new(&parsed.root, &parsed.toks), &mut tokens);
    tokens.join(" ")
}
/// The two category inclusions preserve the one opaque markup field. Nominal identity matters.
pub fn widens(have: &Type, want: &Type) -> bool {
    let (Type::Named(h), Type::Named(w)) = (strip(have), strip(want)) else {
        return false;
    };
    if h.name != "Html"
        || w.name != "Html"
        || h.origin != "fortis.web.ssr"
        || w.origin != "fortis.web.ssr"
        || !h.package.is_empty()
        || !w.package.is_empty()
        || h.args.len() != 1
        || w.args.len() != 1
    {
        return false;
    }
    let (Type::Named(hc), Type::Named(wc)) = (strip(&h.args[0]), strip(&w.args[0])) else {
        return false;
    };
    hc.origin == "fortis.web.ssr"
        && wc.origin == "fortis.web.ssr"
        && matches!(
            (hc.name.as_str(), wc.name.as_str()),
            ("Phrasing", "Flow" | "Body") | ("Flow", "Body")
        )
}

/// A human-readable core expression for each checked block. Provenance is deliberately not serialised:
/// the printed private constructor remains unavailable to authored source.
pub fn elaborate_source(source: &str, file: &str) -> (String, Vec<fortis_diag::Record>) {
    let Ok(parsed) = fortis_syntax::parse_module(source) else {
        return (source.to_string(), vec![]);
    };
    let records = crate::check::check_parsed(&parsed, file);
    fn collect(n: N<'_>, out: &mut Vec<(usize, usize, String, String)>) {
        if let Some(p) = n.node.html_expansion.get() {
            let token = n.first_token().unwrap();
            let text = core_text(p);
            out.push((token.line, token.col, token.text.clone(), text));
            return;
        }
        for c in n.kids() {
            if let Some(child) = c.node() {
                collect(child, out);
            }
        }
    }
    let mut edits = vec![];
    collect(N::new(&parsed.root, &parsed.toks), &mut edits);
    edits.sort_by_key(|(l, c, _, _)| (*l, *c));
    let mut chars: Vec<char> = source.chars().collect();
    let mut lines = vec![0];
    for (i, c) in chars.iter().enumerate() {
        if *c == '\n' {
            lines.push(i + 1);
        }
    }
    for (line, col, old, new) in edits.into_iter().rev() {
        let at = lines[line - 1] + col - 1;
        chars.splice(at..at + old.chars().count(), new.chars());
    }
    (chars.into_iter().collect(), records)
}

#[cfg(test)]
fn render(nodes: &[Part], values: &[Json]) -> String {
    fn hole(value: &Json, ty: &str, mode: &str) -> String {
        if let Some((wrapper, inner)) = wrapped(ty) {
            if wrapper == "optional" {
                return if matches!(value, Json::Null) {
                    String::new()
                } else {
                    hole(value, inner, mode)
                };
            }
            return value
                .as_arr()
                .unwrap()
                .iter()
                .map(|v| hole(v, inner, mode))
                .collect();
        }
        let text = match value {
            Json::Str(s) => s.clone(),
            Json::Null => String::new(),
            _ => value.to_line(),
        };
        if mode == "fragment" {
            return text;
        }
        if mode == "CSRF" {
            return format!(
                "<input type=\"hidden\" name=\"_csrf\" value=\"{}\">",
                escape(&text, true)
            );
        }
        escape(&text, has("attribute URL", mode))
    }
    let mut out = String::new();
    for p in nodes {
        match p {
            Part::Text(s) => out.push_str(s),
            Part::Hole { index, mode, ty } => out.push_str(&hole(&values[*index], ty, mode)),
            Part::Element {
                tag,
                opening,
                children,
            } => {
                out.push_str(&render(opening, values));
                if !has(VOID, tag) {
                    let text = render(children, values);
                    if has("pre listing textarea", tag) && text.starts_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&text);
                    out.push_str(&format!("</{tag}>"));
                }
            }
        }
    }
    out
}
#[cfg(test)]
mod shared_tests {
    use super::*;
    #[test]
    fn shared_html_cases() {
        for case in fortis_testkit::read_cases("html/blocks.json") {
            if case.input.get("segments").is_none() {
                continue;
            }
            let strings = |key| {
                case.input
                    .get(key)
                    .unwrap()
                    .as_arr()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            };
            let segments = strings("segments");
            let types = strings("types");
            let category = case.input.get("category").unwrap().as_str().unwrap();
            let expected = case.expect.get("codes").unwrap().as_arr().unwrap();
            match verify(&segments, &types, category) {
                Ok(nodes) => {
                    assert!(expected.is_empty(), "{}: unexpectedly accepted", case.name);
                    let values = case.input.get("values").unwrap().as_arr().unwrap();
                    assert_eq!(
                        render(&nodes, values),
                        case.expect.get("markup").unwrap().as_str().unwrap(),
                        "{}",
                        case.name
                    );
                }
                Err(e) => {
                    assert_eq!(
                        vec![e.code],
                        expected
                            .iter()
                            .map(|s| s.as_str().unwrap())
                            .collect::<Vec<_>>(),
                        "{}: {e:?}",
                        case.name
                    );
                    assert_eq!(
                        e.offset as i64,
                        case.expect.get("offset").unwrap().as_i64().unwrap(),
                        "{}",
                        case.name
                    );
                }
            }
        }
    }
}
