//! The configuration loader's core (Platform 10.1; v0.3 R8, X-905), shared by the VM and native code and ported
//! from interpreter/config.py: the layers (field initialisers, `config/base.yaml`, `config/<stage>.yaml`, `.env`,
//! the `APP__` environment variables, the arguments), their key spellings, the secret rules and the failures, each
//! naming a key, its layer and a fixed reason and never a value. It knows nothing of any backend's values: it reads
//! a [`Schema`] of the configuration class and returns the [`Tree`] of what the layers set, and the backend builds
//! the class from it (an absent leaf takes its initialiser, or null).

/// One field of a configuration class, in declaration order.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    /// `T?`: absent without an initialiser is null
    pub optional: bool,
    /// the field has an initialiser
    pub default: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Bool,
    /// an integer type: its range intersected with the refinement
    Int { lo: i128, hi: i128 },
    /// `String`, with its `scalars:` refinement
    Str { lo: Option<i128>, hi: Option<i128> },
    /// `Secret[String]`
    Secret,
    /// a nested configuration class
    Section(Vec<Field>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub fields: Vec<Field>,
}

/// A configuration file as the FileSystem gives it.
#[derive(Clone, Debug, PartialEq)]
pub enum FileText {
    Missing,
    Text(String),
    /// present, but its bytes are not UTF-8 text
    NotText,
}

/// What a load reads: the process environment, the files below the FileSystem's root, whether `.env` can be read
/// by every user, and the arguments.
pub struct Inputs<'a> {
    pub environment: Vec<(String, String)>,
    pub read: &'a dyn Fn(&str) -> FileText,
    pub dotenv_world_readable: &'a dyn Fn() -> bool,
    pub args: Vec<String>,
}

/// A value a layer set, converted to the field's kind.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i128),
    Str(String),
    Secret(String),
    Section(Tree),
}

/// The leaves the layers set and the sections visited, in declaration order.
pub type Tree = Vec<(String, Value)>;

/// A load failure: `config.<what>` with the key, the layer and the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigFailure {
    pub code: &'static str,
    pub key: String,
    pub source: String,
    pub reason: String,
}

fn failure(code: &'static str, key: impl Into<String>, source: impl Into<String>, reason: impl Into<String>) -> ConfigFailure {
    ConfigFailure { code, key: key.into(), source: source.into(), reason: reason.into() }
}

type R<T> = Result<T, ConfigFailure>;

/// `poolSize` -> `pool_size`: an underscore before each uppercase ASCII letter that follows a lowercase ASCII letter
/// or a digit, then all lowercase.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if c.is_ascii_uppercase() && prev.map_or(false, |p| p.is_ascii_lowercase() || p.is_ascii_digit()) {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
        prev = Some(c);
    }
    out
}

fn kebab(name: &str) -> String {
    snake(name).replace('_', "-")
}

fn env_name(path: &[String]) -> String {
    let parts: Vec<String> = path.iter().map(|s| snake(s).to_ascii_uppercase()).collect();
    format!("APP__{}", parts.join("__"))
}

fn arg_name(path: &[String]) -> String {
    path.iter().map(|s| kebab(s)).collect::<Vec<_>>().join(".")
}

/// Whether a field's name names a credential: one of its words (split on case changes and underscores) is a
/// credential word, compared ASCII case-insensitively.
fn credential_name(name: &str) -> bool {
    snake(name).split('_').any(|w| matches!(w, "password" | "secret" | "token" | "key" | "credential" | "dsn"))
}

/// The text an initialiser gave the string field at `key` (no layer set it), which the backend's adapter evaluates
/// after the load: a URL carrying userinfo there is a credential too, `config.credential` with the layer
/// `initialiser` (Platform 10.1; X-953, D-1142). A credential-named field's initialiser is refused by the load itself.
pub fn initialised_text(key: &str, text: &str) -> Result<(), ConfigFailure> {
    if has_userinfo(text) {
        return Err(failure("config.credential", key, "initialiser", "carries a credential but is not a Secret"));
    }
    Ok(())
}

/// Whether a layer set the leaf at `path` (field names from the root) in the loader's tree.
pub fn set_at(tree: &Tree, path: &[&str]) -> bool {
    match path {
        [] => false,
        [last] => tree.iter().any(|(n, _)| n == last),
        [first, rest @ ..] => tree.iter().any(|(n, v)| n == first && matches!(v, Value::Section(t) if set_at(t, rest))),
    }
}

/// Whether `[A-Za-z][A-Za-z0-9+.-]*://[^/?#@ \t\r\n\f\v]*@` is found anywhere in the text: a URL carrying userinfo,
/// wherever in the value it stands (X-953). A URL ends at white space, so a later `@` in the text is not its userinfo.
fn has_userinfo(text: &str) -> bool {
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find("://") {
        let colon = from + at;
        // a scheme ends here: a letter, then letters, digits, `+`, `.` or `-`, reading back from the colon
        let mut start = colon;
        while start > 0 && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'.' | b'-')) {
            start -= 1;
        }
        if b[start..colon].iter().any(u8::is_ascii_alphabetic) {
            let mut i = colon + 3;
            while i < b.len() && !matches!(b[i], b'/' | b'?' | b'#' | b'@' | b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0x0b) {
                i += 1;
            }
            if i < b.len() && b[i] == b'@' {
                return true;
            }
        }
        from = colon + 3;
    }
    false
}

fn bounds(lo: Option<i128>, hi: Option<i128>) -> String {
    format!("{}..{}", lo.map(|x| x.to_string()).unwrap_or_default(), hi.map(|x| x.to_string()).unwrap_or_default())
}

// ---- the schema's spellings ---------------------------------------------------------------------------------------

/// A field reached by a spelling: its path of indices and of names.
#[derive(Clone)]
struct Found<'s> {
    field: &'s Field,
    idx: Vec<usize>,
    path: Vec<String>,
}

fn walk<'s>(fields: &'s [Field], idx: &mut Vec<usize>, path: &mut Vec<String>, out: &mut Vec<Found<'s>>) {
    for (i, f) in fields.iter().enumerate() {
        idx.push(i);
        path.push(f.name.clone());
        out.push(Found { field: f, idx: idx.clone(), path: path.clone() });
        if let Kind::Section(sub) = &f.kind {
            walk(sub, idx, path, out);
        }
        idx.pop();
        path.pop();
    }
}

fn dotted(path: &[String]) -> String {
    path.join(".")
}

// ---- what the layers set ------------------------------------------------------------------------------------------

/// A leaf's value as a layer gave it: its text, whether YAML quoted it, and the layer.
#[derive(Clone, Debug)]
struct Given {
    text: String,
    quoted: bool,
    source: String,
}

struct State<'s> {
    all: Vec<Found<'s>>,
    set: Vec<(Vec<usize>, Given)>,
}

impl<'s> State<'s> {
    fn give(&mut self, idx: &[usize], g: Given) {
        if let Some(slot) = self.set.iter_mut().find(|(i, _)| i == idx) {
            slot.1 = g;
        } else {
            self.set.push((idx.to_vec(), g));
        }
    }
    fn given(&self, idx: &[usize]) -> Option<&Given> {
        self.set.iter().find(|(i, _)| i == idx).map(|(_, g)| g)
    }
    fn any_set_below(&self, idx: &[usize]) -> bool {
        self.set.iter().any(|(i, _)| i.len() > idx.len() && i.starts_with(idx))
    }
    fn by(&self, spelling: impl Fn(&Found<'s>) -> String, key: &str) -> Option<Found<'s>> {
        self.all.iter().find(|f| spelling(f) == key).cloned()
    }

    /// One entry of an environment layer (process or `.env`), named `name`.
    fn env_entry(&mut self, name: &str, value: &str, source: &str) -> R<()> {
        let Some(f) = self.by(|f| env_name(&f.path), name) else {
            return Err(failure("config.unknown_key", name, source, "names no configuration field"));
        };
        if matches!(f.field.kind, Kind::Section(_)) {
            return Err(failure("config.invalid", dotted(&f.path), source, "is a section, not a value"));
        }
        self.give(&f.idx, Given { text: value.to_string(), quoted: false, source: source.to_string() });
        Ok(())
    }
}

// ---- YAML subset --------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum YValue {
    Null,
    Scalar { text: String, quoted: bool },
    /// a `key:` whose value is the mapping of the lines below it
    Map,
}

#[derive(Clone, Debug)]
struct YEntry {
    /// the keys as written, from the document's root
    path: Vec<String>,
    value: YValue,
}

fn syntax(source: &str, line: usize) -> ConfigFailure {
    failure("config.syntax", "", source, format!("line {line} is not a supported `key: value` line"))
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The value after `key:`, its comment removed: None for no value.
fn yaml_value(rest: &str, source: &str, line: usize) -> R<YValue> {
    let v = rest.trim_start_matches(' ');
    if v.is_empty() || v.starts_with('#') {
        return Ok(YValue::Null);
    }
    let after = |tail: &str| -> R<()> {
        let t = tail.trim_end_matches(' ');
        if t.is_empty() {
            return Ok(());
        }
        if tail.starts_with(' ') && tail.trim_start_matches(' ').starts_with('#') {
            return Ok(());
        }
        Err(syntax(source, line))
    };
    if let Some(body) = v.strip_prefix('"') {
        let mut text = String::new();
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    after(&body[i + 1..])?;
                    return Ok(YValue::Scalar { text, quoted: true });
                }
                '\\' => match chars.next().map(|(_, e)| e) {
                    Some('\\') => text.push('\\'),
                    Some('"') => text.push('"'),
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    _ => return Err(syntax(source, line)),
                },
                _ => text.push(c),
            }
        }
        return Err(syntax(source, line));
    }
    if let Some(body) = v.strip_prefix('\'') {
        let mut text = String::new();
        let mut chars = body.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                if chars.peek().map(|(_, n)| *n) == Some('\'') {
                    chars.next();
                    text.push('\'');
                    continue;
                }
                after(&body[i + 1..])?;
                return Ok(YValue::Scalar { text, quoted: true });
            }
            text.push(c);
        }
        return Err(syntax(source, line));
    }
    // a plain value: up to a `#` that follows a space
    let mut end = v.len();
    let bytes = v.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'#' && bytes[i - 1] == b' ' {
            end = i;
            break;
        }
    }
    let text = v[..end].trim_matches(' ');
    if text.starts_with(|c: char| "[]{}&*!|>%@`".contains(c)) || text.starts_with("- ") || text == "-" {
        return Err(syntax(source, line));
    }
    if text == "null" || text == "~" {
        return Ok(YValue::Null);
    }
    Ok(YValue::Scalar { text: text.to_string(), quoted: false })
}

/// The entries of a configuration file in document order. Two passes, as interpreter/config.py: every line's form
/// first (a tab in the indentation, `key:` missing), then, line by line, the indentation, a duplicate key, the
/// space after the colon and the value.
fn parse_yaml(text: &str, source: &str) -> R<Vec<YEntry>> {
    // (line, indent, key, rest after the colon)
    let mut lines: Vec<(usize, usize, &str, &str)> = Vec::new();
    for (n, raw) in text.split('\n').enumerate() {
        let line = n + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let content = raw.trim_start_matches([' ', '\t']);
        let indent = raw.len() - content.len();
        if raw[..indent].contains('\t') {
            return Err(syntax(source, line));
        }
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let klen = content.len() - content.trim_start_matches(key_char).len();
        if klen == 0 || !content[klen..].starts_with(':') {
            return Err(syntax(source, line));
        }
        lines.push((line, indent, &content[..klen], &content[klen + 1..]));
    }
    // (indent of the mapping's lines, its key path, its keys so far)
    let mut stack: Vec<(usize, Vec<String>, Vec<String>)> = Vec::new();
    let mut opener: Option<Vec<String>> = None;
    let mut entries: Vec<YEntry> = Vec::new();
    for (i, &(line, indent, key, rest)) in lines.iter().enumerate() {
        match (&opener, stack.last()) {
            (_, None) => {
                if indent != 0 {
                    return Err(syntax(source, line));
                }
                stack.push((0, vec![], vec![]));
            }
            (Some(p), Some(top)) if indent > top.0 => {
                let p = p.clone();
                stack.push((indent, p, vec![]));
            }
            _ => {
                while stack.last().map_or(false, |t| t.0 > indent) {
                    stack.pop();
                }
                if stack.last().map_or(true, |t| t.0 != indent) {
                    return Err(syntax(source, line));
                }
            }
        }
        opener = None;
        let top = stack.last_mut().unwrap();
        let mut path = top.1.clone();
        path.push(key.to_string());
        if top.2.iter().any(|k| k == key) {
            return Err(failure("config.duplicate", path.join("."), source, "is set twice"));
        }
        top.2.push(key.to_string());
        if !rest.is_empty() && !rest.starts_with(' ') {
            return Err(syntax(source, line));
        }
        let v = rest.trim_start_matches(' ');
        if v.is_empty() || v.starts_with('#') {
            // `key:` alone opens a mapping when the next line is deeper; otherwise it is null
            if lines.get(i + 1).map_or(false, |next| next.1 > indent) {
                opener = Some(path.clone());
                entries.push(YEntry { path, value: YValue::Map });
            } else {
                entries.push(YEntry { path, value: YValue::Null });
            }
            continue;
        }
        let value = yaml_value(rest, source, line)?;
        entries.push(YEntry { path, value });
    }
    Ok(entries)
}

// ---- .env and arguments -------------------------------------------------------------------------------------------

fn parse_dotenv(text: &str) -> R<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (n, raw) in text.split('\n').enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let t = raw.trim_matches(' ');
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let bad = || failure("config.syntax", "", ".env", format!("line {} is not `NAME=value`", n + 1));
        let line = raw.trim_start_matches(' ');
        let Some(eq) = line.find('=') else { return Err(bad()) };
        let name = &line[..eq];
        let ok = name.chars().next().map_or(false, |c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok {
            return Err(bad());
        }
        let mut value = &line[eq + 1..];
        if value.len() >= 2 {
            let q = value.as_bytes()[0];
            if (q == b'"' || q == b'\'') && value.as_bytes()[value.len() - 1] == q {
                value = &value[1..value.len() - 1];
            }
        }
        if out.iter().any(|(k, _)| k == name) {
            return Err(failure("config.duplicate", name, ".env", "is set twice"));
        }
        out.push((name.to_string(), value.to_string()));
    }
    Ok(out)
}

fn parse_args(args: &[String]) -> R<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let bad = || failure("config.syntax", "", "arguments", format!("argument {} is not `--key=value` or `--key value`", i + 1));
        let Some(flag) = args[i].strip_prefix("--") else { return Err(bad()) };
        let (key, value, step) = match flag.find('=') {
            Some(eq) => (&flag[..eq], flag[eq + 1..].to_string(), 1),
            None => match args.get(i + 1) {
                Some(v) if !v.starts_with("--") => (flag, v.clone(), 2),
                _ => return Err(bad()),
            },
        };
        if key.is_empty() {
            return Err(bad());
        }
        if out.iter().any(|(k, _)| k == key) {
            return Err(failure("config.duplicate", format!("--{key}"), "arguments", "is set twice"));
        }
        out.push((key.to_string(), value));
        i += step;
    }
    Ok(out)
}

// ---- converting a leaf --------------------------------------------------------------------------------------------

fn integer(text: &str) -> Option<Option<i128>> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.parse::<i128>().ok())
}

fn convert(f: &Field, path: &[String], g: &Given) -> R<Value> {
    let key = dotted(path);
    let bad = |reason: String| failure("config.invalid", key.clone(), g.source.clone(), reason);
    match &f.kind {
        Kind::Int { lo, hi } => {
            let n = if g.quoted { None } else { integer(&g.text) };
            match n {
                None => Err(bad("is not an integer".into())),
                Some(Some(n)) if n >= *lo && n <= *hi => Ok(Value::Int(n)),
                Some(_) => Err(bad(format!("is outside {}", bounds(Some(*lo), Some(*hi))))),
            }
        }
        Kind::Bool => match (g.quoted, g.text.as_str()) {
            (false, "true") => Ok(Value::Bool(true)),
            (false, "false") => Ok(Value::Bool(false)),
            _ => Err(bad("is not true or false".into())),
        },
        Kind::Str { lo, hi } => {
            let n = g.text.chars().count() as i128;
            if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
                return Err(bad(format!("must have {} scalars", bounds(*lo, *hi))));
            }
            if credential_name(&f.name) || has_userinfo(&g.text) {
                return Err(failure("config.credential", key, g.source.clone(), "carries a credential but is not a Secret"));
            }
            Ok(Value::Str(g.text.clone()))
        }
        Kind::Secret => Ok(Value::Secret(g.text.clone())),
        Kind::Section(_) => Err(bad("is a section, not a value".into())),
    }
}

/// A section no layer reached takes the initialiser of the field that holds it: a credential-named string leaf below
/// that holds text there (one that is not optional, or has an initialiser of its own) is a credential an initialiser
/// supplies (X-953).
fn initialised_credential(fields: &[Field], path: &mut Vec<String>) -> R<()> {
    for f in fields {
        path.push(f.name.clone());
        let r = match &f.kind {
            Kind::Section(sub) => initialised_credential(sub, path),
            Kind::Str { .. } if credential_name(&f.name) && (f.default || !f.optional) => {
                Err(failure("config.credential", dotted(path), "initialiser", "carries a credential but is not a Secret"))
            }
            _ => Ok(()),
        };
        path.pop();
        r?;
    }
    Ok(())
}

fn build(fields: &[Field], idx: &mut Vec<usize>, path: &mut Vec<String>, st: &State) -> R<Tree> {
    let mut out = Tree::new();
    for (i, f) in fields.iter().enumerate() {
        idx.push(i);
        path.push(f.name.clone());
        let r = (|| -> R<Option<Value>> {
            if let Kind::Section(sub) = &f.kind {
                if st.any_set_below(idx) || !f.default {
                    return Ok(Some(Value::Section(build(sub, idx, path, st)?)));
                }
                initialised_credential(sub, path)?;
                return Ok(None);
            }
            match st.given(idx) {
                Some(g) => Ok(Some(convert(f, path, g)?)),
                // an initialiser's text is a value too: a credential-named field takes it only as a Secret (X-953)
                None if f.default && matches!(f.kind, Kind::Str { .. }) && credential_name(&f.name) => {
                    Err(failure("config.credential", dotted(path), "initialiser", "carries a credential but is not a Secret"))
                }
                None if f.default || f.optional => Ok(None),
                None => Err(failure("config.missing", dotted(path), "", "is required and no layer sets it")),
            }
        })();
        let name = f.name.clone();
        idx.pop();
        path.pop();
        if let Some(v) = r? {
            out.push((name, v));
        }
    }
    Ok(out)
}

// ---- the load -----------------------------------------------------------------------------------------------------

/// Loads the configuration the schema describes from the layers, lowest first; the first failure is the result.
pub fn load(schema: &Schema, inputs: &Inputs) -> Result<Tree, ConfigFailure> {
    let mut all = Vec::new();
    walk(&schema.fields, &mut vec![], &mut vec![], &mut all);
    let mut st = State { all, set: vec![] };

    // 1. the stage
    let stage = match inputs.environment.iter().find(|(k, _)| k == "FORTIS_STAGE") {
        None => "development".to_string(),
        Some((_, v)) => {
            let ok = v.chars().next().map_or(false, |c| c.is_ascii_lowercase())
                && v.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if !ok {
                return Err(failure("config.invalid", "FORTIS_STAGE", "environment", "is not a stage name"));
            }
            v.clone()
        }
    };

    // 2. the configuration files
    for source in ["config/base.yaml".to_string(), format!("config/{stage}.yaml")] {
        let text = match (inputs.read)(&source) {
            FileText::Missing => continue,
            FileText::NotText => return Err(failure("config.syntax", "", source.as_str(), "cannot be read as UTF-8 text")),
            FileText::Text(t) => t,
        };
        for e in parse_yaml(&text, &source)? {
            let found = st.all.iter().find(|f| f.path.len() == e.path.len() && f.path.iter().zip(&e.path).all(|(a, b)| snake(a) == *b)).cloned();
            let Some(f) = found else {
                return Err(failure("config.unknown_key", e.path.join("."), source.as_str(), "names no configuration field"));
            };
            let section = matches!(f.field.kind, Kind::Section(_));
            match (&e.value, section) {
                (YValue::Scalar { .. }, true) => return Err(failure("config.invalid", dotted(&f.path), source.as_str(), "is a section, not a value")),
                (YValue::Map, false) => return Err(failure("config.invalid", dotted(&f.path), source.as_str(), "is a value, not a section")),
                _ => {}
            }
            if let YValue::Scalar { text, quoted } = &e.value {
                if f.field.kind == Kind::Secret {
                    return Err(failure("config.secret_source", dotted(&f.path), source.as_str(), "is a secret and cannot be set in a configuration file"));
                }
                st.give(&f.idx, Given { text: text.clone(), quoted: *quoted, source: source.clone() });
            }
        }
    }

    // 3. `.env`, in development and test only
    match (inputs.read)(".env") {
        FileText::Missing => {}
        present => {
            if stage != "development" && stage != "test" {
                return Err(failure("config.env_file", "", ".env", format!("is present in stage {stage}; `.env` is read only in development and test")));
            }
            if (inputs.dotenv_world_readable)() {
                return Err(failure("config.env_file", "", ".env", "is readable by every user"));
            }
            let FileText::Text(text) = present else {
                return Err(failure("config.syntax", "", ".env", "cannot be read as UTF-8 text"));
            };
            for (name, value) in parse_dotenv(&text)? {
                if name.starts_with("APP__") {
                    st.env_entry(&name, &value, ".env")?;
                }
            }
        }
    }

    // 4. the process environment, by name
    let mut vars: Vec<&(String, String)> = inputs.environment.iter().filter(|(k, _)| k.starts_with("APP__")).collect();
    vars.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (name, value) in vars {
        st.env_entry(name, value, "environment")?;
    }

    // 5. the arguments
    for (key, value) in parse_args(&inputs.args)? {
        let Some(f) = st.by(|f| arg_name(&f.path), &key) else {
            return Err(failure("config.unknown_key", format!("--{key}"), "arguments", "names no configuration field"));
        };
        match f.field.kind {
            Kind::Section(_) => return Err(failure("config.invalid", dotted(&f.path), "arguments", "is a section, not a value")),
            Kind::Secret => return Err(failure("config.secret_source", dotted(&f.path), "arguments", "is a secret and cannot be set on the command line")),
            _ => {}
        }
        st.give(&f.idx, Given { text: value, quoted: false, source: "arguments".into() });
    }

    // 6. every leaf, in declaration order
    build(&schema.fields, &mut vec![], &mut vec![], &st)
}

/// The process environment as text pairs (a variable whose name or value is not text is left out).
pub fn process_environment() -> Vec<(String, String)> {
    std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect()
}

/// Whether every user of the host can read the file at `path`, below the file system's `root` (POSIX; X-943,
/// D-1058): the file has the world-read bit and every directory from `root` down to it the world-search bit, so a
/// `.env` inside a root that only its owner can enter, as a test's file system is, is not. False elsewhere or when
/// it cannot be inspected; interpreter/config.py's `world_readable` is the same rule.
pub fn world_readable(path: &std::path::Path, root: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.permissions().mode()).ok();
        if !mode(path).is_some_and(|m| m & 0o004 != 0) {
            return false;
        }
        let (Ok(root), Ok(file)) = (fortis_diag::paths::canonical(root), fortis_diag::paths::canonical(path)) else { return false };
        let mut dir = file.parent();
        while let Some(d) = dir {
            if !mode(d).is_some_and(|m| m & 0o001 != 0) {
                return false;
            }
            if d == root {
                break;
            }
            dir = d.parent();
        }
        true
    }
    #[cfg(not(unix))]
    {
        let _ = (path, root);
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::world_readable;
    use std::os::unix::fs::PermissionsExt;

    /// A fresh directory with `mode`, holding `.env` with `file`, below a parent every user may search.
    fn layout(tag: &str, mode: u32, file: u32) -> (std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("fortis-readable-{}-{tag}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
        let env = root.join(".env");
        std::fs::write(&env, "APP__TOKEN=t\n").unwrap();
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(file)).unwrap();
        (root, env)
    }

    #[test]
    fn a_dotenv_every_user_can_reach_and_read_is_world_readable() {
        let (root, env) = layout("open", 0o755, 0o644);
        assert!(world_readable(&env, &root));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn a_private_file_or_a_private_root_is_not() {
        let (root, env) = layout("private-file", 0o755, 0o600);
        assert!(!world_readable(&env, &root));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
        // a test's file system: its root is the owner's alone (X-943, D-1058)
        let (root, env) = layout("private-root", 0o700, 0o644);
        assert!(!world_readable(&env, &root));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }
}
