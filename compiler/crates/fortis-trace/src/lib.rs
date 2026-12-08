//! `fortis trace [FEATURE...]`, `fortis view --spec ID [DIR]` and `fortis view --why FILE:LINE` (v0.9 R11; X-349;
//! PROG-PRD-45; LR 4.1): feature tracing from the manifest's `specs:` and `features:`, spec items and the `implements`
//! and `verifies` lines of documentation comments. It reads; nothing here writes.
//!
//! - **Spec items** (X-1208): a Markdown heading, outside fenced code and HTML comments (D-1748), whose first word is an ID
//!   (`[A-Z][A-Z0-9]*(-[A-Z0-9]+)+`). Its text runs to the next heading of the same or a higher level.
//! - **Links** (X-1208): a line of a declaration's documentation run (the comment lines directly above it or its
//!   aspects, a member's included: a method, a field or a constant; and between them; D-1752, D-1926) that is
//!   `implements` or `verifies`, then IDs
//!   separated by commas or spaces. A line whose first word does not look like an ID (an upper-case letter and a `-`)
//!   is prose, not a link.
//! - **Records** (X-1209): `E-TRC-001` a link word that names no item; `E-TRC-002` an item of a traced feature's spec
//!   that nothing implements (warning); `E-TRC-003` an exported top-level declaration of a traced feature's modules
//!   that neither it nor a member explains with an `implements` line (warning); `E-TRC-004` a missing spec file or
//!   directory, a module prefix matching no module, a duplicate item ID, `verifies` on a declaration that is not a test,
//!   `implements` on a test, or a link line that no documentation run holds (above an enum's variant, in an error's
//!   body or a function's, or apart from every declaration: X-1294). Errors cover the whole package; warnings cover
//!   the traced features.
//! - **Views** (X-1210): a spec item with its code and tests, and the declaration at a line with its items and features.
//!
//! conformance/tools/trace_check.py holds an independent implementation over the reference parser, and compares.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fortis_diag::{Json, Record};
use fortis_names::project::{read_manifest, trace_settings, with_test_modules, Feature, Package, TraceSettings};

/// The requirement every tracing record cites.
pub const RULE: &str = "PROG-PRD-45";

/// Whether `word` is a spec item ID: `[A-Z][A-Z0-9]*(-[A-Z0-9]+)+`.
pub fn is_id(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.len() >= 2
        && parts[0].chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
}

/// One spec item: its ID, the rest of its heading, its heading level, its heading's line and its text's last line.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub level: usize,
    pub line: usize,
    pub end_line: usize,
}

/// A Markdown text's lines, without line ends (a final empty piece after the last line end is kept, as a blank line).
fn text_lines(text: &str) -> Vec<String> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect()
}

/// The opening run of a fence (three or more backticks or tildes after at most three spaces): its character and length.
fn fence(line: &str) -> Option<(char, usize)> {
    let body = line.trim_start_matches(' ');
    if line.len() - body.len() > 3 {
        return None;
    }
    let c = body.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = body.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// Whether a line opens an HTML comment block (CommonMark's HTML block of the second kind: at most three spaces, then
/// `<!--`). The block runs to the first line, this one included, that holds `-->`; nothing in it is a heading or a
/// fence (D-1748).
fn comment_opens(line: &str) -> bool {
    let body = line.trim_start_matches(' ');
    line.len() - body.len() <= 3 && body.starts_with("<!--")
}

/// An ATX heading (at most three spaces, one to six `#`, then a space, a tab or the line's end): its level and text,
/// with a closing run of `#` removed.
fn heading(line: &str) -> Option<(usize, String)> {
    let body = line.trim_start_matches(' ');
    if line.len() - body.len() > 3 {
        return None;
    }
    let level = body.chars().take_while(|c| *c == '#').count();
    let rest = &body[level..];
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }
    let text = rest.trim_matches(|c| c == ' ' || c == '\t');
    let open = text.trim_end_matches('#');
    let text = if open.is_empty() {
        ""
    } else if open.ends_with(' ') || open.ends_with('\t') {
        open.trim_end_matches(|c| c == ' ' || c == '\t')
    } else {
        text
    };
    Some((level, text.to_string()))
}

/// The items of one Markdown text, in order (X-1208; tests/cases/trace/spec_items.json).
pub fn spec_items(text: &str) -> Vec<Item> {
    let lines = text_lines(text);
    let mut heads: Vec<(usize, usize, String)> = Vec::new();
    let mut open: Option<(char, usize)> = None;
    let mut comment = false;
    for (i, line) in lines.iter().enumerate() {
        if comment {
            comment = !line.contains("-->");
            continue;
        }
        if let Some((c, n)) = open {
            let body = line.trim_start_matches(' ');
            let run = body.chars().take_while(|x| *x == c).count();
            if line.len() - body.len() <= 3 && run >= n && body.chars().skip(run).all(|x| x == ' ' || x == '\t') {
                open = None;
            }
            continue;
        }
        if let Some(f) = fence(line) {
            open = Some(f);
            continue;
        }
        if comment_opens(line) {
            comment = !line.contains("-->");
            continue;
        }
        if let Some((level, text)) = heading(line) {
            heads.push((i + 1, level, text));
        }
    }
    let mut out = Vec::new();
    for (k, (line, level, text)) in heads.iter().enumerate() {
        let mut words = text.splitn(2, [' ', '\t']);
        let first = words.next().unwrap_or("");
        if !is_id(first) {
            continue;
        }
        let next = heads[k + 1..].iter().find(|(_, l, _)| l <= level).map_or(lines.len() + 1, |(l, _, _)| *l);
        let mut end = next - 1;
        while end > *line && lines[end - 1].trim_matches(|c| c == ' ' || c == '\t').is_empty() {
            end -= 1;
        }
        let title = words.next().unwrap_or("").trim_matches(|c| c == ' ' || c == '\t').to_string();
        out.push(Item { id: first.to_string(), title, level: *level, line: *line, end_line: end });
    }
    out
}

/// One link line: `implements` or `verifies`, its column, and every word after it with its column (X-1208).
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub verb: &'static str,
    pub column: usize,
    pub words: Vec<(String, usize)>,
}

/// The link a raw source line holds, or None (tests/cases/trace/links.json). Columns count Unicode scalars from 1.
pub fn link_of(line: &str) -> Option<Link> {
    let chars: Vec<char> = line.chars().collect();
    let space = |c: char| c == ' ' || c == '\t';
    let mut i = chars.iter().take_while(|c| space(**c)).count();
    if chars.get(i) != Some(&'/') || chars.get(i + 1) != Some(&'/') {
        return None;
    }
    i += 2;
    while chars.get(i).is_some_and(|c| space(*c)) {
        i += 1;
    }
    let start = i;
    while chars.get(i).is_some_and(|c| !space(*c)) {
        i += 1;
    }
    let verb: String = chars[start..i].iter().collect();
    let verb = match verb.as_str() {
        "implements" => "implements",
        "verifies" => "verifies",
        _ => return None,
    };
    if !chars.get(i).is_some_and(|c| space(*c)) {
        return None;
    }
    let mut words = Vec::new();
    while i < chars.len() {
        if space(chars[i]) || chars[i] == ',' {
            i += 1;
            continue;
        }
        let at = i;
        while i < chars.len() && !space(chars[i]) && chars[i] != ',' {
            i += 1;
        }
        words.push((chars[at..i].iter().collect::<String>(), at + 1));
    }
    let first = words.first()?;
    if !(first.0.starts_with(|c: char| c.is_ascii_uppercase()) && first.0.contains('-')) {
        return None;
    }
    Some(Link { verb, column: start + 1, words })
}

/// The first line of the aspects written above a method's head on `head_line` (`aspectUse NL` before a class member,
/// each `@name` with its arguments, which may run over lines), or `head_line` when it has none: a documentation run
/// sits directly above a declaration or its aspects (X-1208; D-1752). Read from the module's tokens, so a comment
/// is never taken for an aspect.
fn aspects_start(toks: &[fortis_syntax::lexer::Token], head_line: usize) -> usize {
    use fortis_syntax::lexer::Kind;
    let significant = |t: &fortis_syntax::lexer::Token| !matches!(t.kind, Kind::Newline | Kind::Nl | Kind::Eof);
    let Some(mut at) = toks.iter().position(|t| t.line == head_line && significant(t)) else { return head_line };
    let mut start = head_line;
    loop {
        let Some(mut k) = toks[..at].iter().rposition(|t| significant(t)) else { break };
        // an aspect's arguments: back over the balanced parentheses to the aspect's name
        if toks[k].text == ")" {
            let mut depth = 0usize;
            loop {
                match toks[k].text.as_str() {
                    ")" => depth += 1,
                    "(" => depth -= 1,
                    _ => {}
                }
                if depth == 0 || k == 0 {
                    break;
                }
                k -= 1;
            }
            if depth != 0 || k == 0 {
                break;
            }
            k -= 1;
        }
        if k == 0 || toks[k].kind != Kind::Lower || toks[k - 1].text != "@" {
            break;
        }
        at = k - 1;
        start = toks[at].line;
    }
    start
}

/// Every link line of a module's text that is a comment (no token of the module covers it; a line of a string is
/// not one), with its line, in line order.
fn stray_links(toks: &[fortis_syntax::lexer::Token], lines: &[&str]) -> Vec<(usize, Link)> {
    use fortis_syntax::lexer::Kind;
    let mut code: BTreeSet<usize> = BTreeSet::new();
    for t in toks.iter().filter(|t| !matches!(t.kind, Kind::Newline | Kind::Nl | Kind::Eof)) {
        code.extend(t.line..=t.line + t.text.matches('\n').count());
    }
    lines.iter().enumerate().filter(|(i, _)| !code.contains(&(i + 1))).filter_map(|(i, l)| link_of(l).map(|k| (i + 1, k))).collect()
}

/// Whether a raw source line is a comment line of a documentation run.
fn comment_line(line: &str) -> bool {
    line.trim_start_matches([' ', '\t']).starts_with("//")
}

/// A path written lexically, as Python's `os.path.normpath` writes it.
pub fn normal(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            _ => parts.push(p),
        }
    }
    let joined = parts.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

/// A package-relative path as the user's directory argument shows it.
fn shown(prefix: &str, rel: &str) -> String {
    if prefix.is_empty() { normal(rel) } else { normal(&format!("{prefix}/{rel}")) }
}

/// A declaration as tracing reads it: a top-level declaration or a method, with its documentation run's links.
#[derive(Clone, Debug)]
pub struct Decl {
    pub module: String,
    pub file: String,
    pub kind: String,
    pub name: String,
    pub qualified: String,
    pub line: usize,
    pub column: usize,
    /// the first line of its documentation run, or its own first line
    pub doc_start: usize,
    pub end_line: usize,
    pub exported: bool,
    /// the qualified name of the declaration it is a member of
    pub owner: Option<String>,
    pub head: String,
    /// each link with its source line
    pub links: Vec<(usize, Link)>,
}

impl Decl {
    pub fn is_test(&self) -> bool {
        self.kind == "test" || self.kind == "property"
    }
    fn names(&self, verb: &str, id: &str) -> bool {
        self.links.iter().any(|(_, l)| l.verb == verb && l.words.iter().any(|(w, _)| w == id))
    }
    fn implements_any(&self) -> bool {
        self.links.iter().any(|(_, l)| l.verb == "implements")
    }
}

/// One spec file: its package-relative path, its path as shown, its items and its lines.
#[derive(Clone, Debug)]
pub struct Spec {
    pub rel: String,
    pub file: String,
    pub items: Vec<Item>,
    pub lines: Vec<String>,
}

/// A package read for tracing: its features, specs, declarations and the package-wide error records.
pub struct Traced {
    pub prefix: String,
    pub manifest: String,
    pub settings: TraceSettings,
    pub specs: Vec<Spec>,
    pub decls: Vec<Decl>,
    /// the modules the syntax judgement refuses, as shown, and the records it refuses them with, as `fortis check`
    /// gives them (X-1297; D-2025)
    pub unparsed: Vec<String>,
    pub refused: Vec<Record>,
    /// E-TRC-001 and E-TRC-004, for the whole package
    pub errors: Vec<Record>,
    /// every module's file, as shown
    pub files: Vec<String>,
    modules: Vec<String>,
    items: BTreeMap<String, (usize, usize)>,
}

fn record(code: &str, message: String, file: &str, line: usize, column: usize, item: &str, subject: &str, features: Vec<String>) -> Record {
    let mut r = Record::new(code, message, RULE, file, line, column, Json::obj([("item", Json::str(item)), ("subject", Json::str(subject)), ("features", Json::strs(features))]));
    if code == "E-TRC-002" || code == "E-TRC-003" {
        r.severity = "warning";
    }
    r
}

/// The lines of `specs:` and of each feature in the manifest's text, read as the manifest reader reads its sections:
/// (the `specs` key's line, each feature's line and column).
fn positions(text: &str) -> (usize, BTreeMap<String, (usize, usize)>) {
    let (mut specs, mut features) = (1, BTreeMap::new());
    let (mut seen_specs, mut current): (bool, Option<String>) = (false, None);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        if line.starts_with("  ") && current.is_some() {
            if current.as_deref() == Some("features") {
                let key = line.trim().split_once(':').map_or(line.trim(), |(k, _)| k).trim().to_string();
                let column = line.chars().count() - line.trim_start().chars().count() + 1;
                features.entry(key).or_insert((i + 1, column));
            }
            continue;
        }
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let key = key.trim();
        if key == "specs" && !seen_specs {
            (specs, seen_specs) = (i + 1, true);
        }
        current = value.trim().is_empty().then(|| key.to_string());
    }
    (specs, features)
}

/// The `.md` files below a package directory, package-relative, not following directory links.
fn markdown_below(root: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let link = entry.file_type().is_ok_and(|t| t.is_symlink());
        if path.is_dir() {
            if !link {
                markdown_below(root, &path, out);
            }
        } else if path.is_file() && entry.file_name().to_string_lossy().ends_with(".md") {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.push(fortis_diag::paths::joined(rel));
        }
    }
}

impl Traced {
    /// Read the package at `dir` (as the user wrote it, with `/` on every host: D-2204). A manifest or package the
    /// loader refuses gives its record.
    pub fn load(dir: &str) -> Result<Traced, Record> {
        let prefix = fortis_diag::paths::shown(dir);
        let root = Path::new(if dir.is_empty() { "." } else { dir });
        let manifest_path = root.join("project.yaml");
        let manifest = shown(&prefix, "project.yaml");
        let refused = |e: fortis_names::project::ManifestError| fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&manifest_path));
        let package = with_test_modules(true, || Package::load(root)).map_err(refused)?;
        let settings = trace_settings(&read_manifest(&manifest_path).map_err(refused)?).expect("a manifest the loader read has a valid tracing shape");
        let (specs_line, feature_at) = positions(&std::fs::read_to_string(&manifest_path).unwrap_or_default());
        let modules: Vec<String> = package.modules.keys().cloned().collect();
        let mut t = Traced { prefix, manifest, settings, specs: vec![], decls: vec![], unparsed: vec![], refused: vec![], errors: vec![], files: vec![], modules, items: BTreeMap::new() };
        // the spec files: every Markdown file below the `specs:` directories, and each feature's spec
        let mut files: BTreeSet<String> = BTreeSet::new();
        for d in t.settings.specs.clone() {
            let path = root.join(normal(&d));
            if path.is_dir() {
                let mut found = Vec::new();
                markdown_below(root, &path, &mut found);
                files.extend(found);
            } else {
                let m = format!("`specs` names `{d}`, which is not a directory of the package");
                t.errors.push(record("E-TRC-004", m, &t.manifest, specs_line, 1, "", &d, vec![]));
            }
        }
        for f in t.settings.features.clone() {
            let rel = normal(&f.spec);
            if root.join(&rel).is_file() {
                files.insert(rel);
            } else {
                let (line, column) = feature_at.get(&f.name).copied().unwrap_or((1, 1));
                let m = format!("feature `{}`: its spec `{}` does not exist", f.name, f.spec);
                t.errors.push(record("E-TRC-004", m, &t.manifest, line, column, "", &f.spec, vec![f.name.clone()]));
            }
            for p in &f.modules {
                if !t.modules.iter().any(|m| m == p || m.starts_with(&format!("{p}."))) {
                    let (line, column) = feature_at.get(&f.name).copied().unwrap_or((1, 1));
                    let m = format!("feature `{}`: module prefix `{p}` matches no module of the package", f.name);
                    t.errors.push(record("E-TRC-004", m, &t.manifest, line, column, "", p, vec![f.name.clone()]));
                }
            }
        }
        for rel in files {
            let file = shown(&t.prefix, &rel);
            let features = t.spec_features(&rel);
            let Ok(text) = std::fs::read_to_string(root.join(&rel)) else {
                t.errors.push(record("E-TRC-004", format!("spec `{rel}` cannot be read as UTF-8 text"), &file, 1, 1, "", &file, features));
                continue;
            };
            let items = spec_items(&text);
            for (k, item) in items.iter().enumerate() {
                if let Some((s, i)) = t.items.get(&item.id) {
                    // the first item with the ID: in an earlier spec file, or earlier in this one
                    let (at, line) = match t.specs.get(*s) {
                        Some(first) => (first.file.as_str(), first.items[*i].line),
                        None => (file.as_str(), items[*i].line),
                    };
                    let m = format!("item {} is also at {at}:{line}", item.id);
                    t.errors.push(record("E-TRC-004", m, &file, item.line, 1, &item.id, &file, features.clone()));
                } else {
                    t.items.insert(item.id.clone(), (t.specs.len(), k));
                }
            }
            t.specs.push(Spec { rel, file, items, lines: text_lines(&text) });
        }
        // the declarations of every module, tests included, with their links
        for (path, module) in &package.modules {
            let rel = module.file.strip_prefix(root).unwrap_or(&module.file);
            let rel = fortis_diag::paths::joined(rel);
            let file = shown(&t.prefix, &rel);
            t.files.push(file.clone());
            let text = std::fs::read_to_string(&module.file).ok();
            // a module is read as `check` reads it (fortis-syntax's `judge_module`; X-1226, X-1297): one the judgement
            // refuses is not traced, and the trace fails with the judgement's records, as `fortis check` does (D-2025)
            let parsed = text.as_deref().and_then(|s| {
                let o = fortis_syntax::check::judge_module(&file, s);
                if !o.ok {
                    t.refused.extend(o.records);
                    return None;
                }
                o.parsed
            });
            let (Some(text), Some(parsed)) = (text, parsed) else {
                t.unparsed.push(file);
                continue;
            };
            let toks = fortis_syntax::lexer::lex(&text).unwrap_or_default();
            let source = fortis_view::Source { parsed, shift: 0 };
            let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
            // every declaration and member: methods, and fields and constants (X-1209 counts members; D-1926)
            let mut declared: Vec<fortis_view::Decl> = fortis_view::declarations(&text, &source).into_iter().filter(|d| d.member_of.is_none() || d.kind == "method").collect();
            declared.extend(fortis_view::data_members(&text, &source));
            declared.sort_by_key(|d| (d.line, d.col));
            // the lines of every documentation run, whose links are read
            let mut documented: BTreeSet<usize> = BTreeSet::new();
            for d in declared {
                // a member's aspects are not in its view span: its run starts above them (D-1752)
                let mut doc_start = if d.member_of.is_some() { aspects_start(&toks, d.start_line) } else { d.start_line };
                while doc_start > 1 && lines.get(doc_start - 2).is_some_and(|l| comment_line(l)) {
                    doc_start -= 1;
                }
                documented.extend(doc_start..d.start_line);
                let links = (doc_start..d.start_line).filter_map(|l| link_of(lines[l - 1]).map(|k| (l, k))).collect();
                let owner = d.member_of.as_ref().map(|o| format!("{path}.{o}"));
                let qualified = match &owner {
                    Some(o) => format!("{o}.{}", d.name),
                    None => format!("{path}.{}", d.name),
                };
                t.decls.push(Decl { module: path.clone(), file: file.clone(), kind: d.kind, name: d.name, qualified, line: d.line, column: d.col, doc_start, end_line: d.end_line, exported: d.exported, owner, head: d.head, links });
            }
            // a link line no documentation run holds (above an enum's variant, in an error's body, in a function's
            // body, or apart from every declaration) links nothing: it is reported, never dropped (X-1294; D-1952)
            for (line, link) in stray_links(&toks, &lines) {
                if documented.contains(&line) {
                    continue;
                }
                let words: Vec<&str> = link.words.iter().map(|(w, _)| w.as_str()).collect();
                let m = format!("`{}` line documents no declaration: a link sits in the comment lines directly above a declaration, a method, a field or a constant", link.verb);
                t.errors.push(record("E-TRC-004", m, &file, line, link.column, &words.join(", "), "", t.covering(path)));
            }
        }
        // every link resolves, and sits on the right kind of declaration
        let mut found = Vec::new();
        for d in &t.decls {
            let features = t.covering(&d.module);
            for (line, link) in &d.links {
                let words: Vec<&str> = link.words.iter().map(|(w, _)| w.as_str()).collect();
                if link.verb == "verifies" && !d.is_test() {
                    let m = format!("`verifies` on {} {}, which is not a test", d.kind, d.qualified);
                    found.push(record("E-TRC-004", m, &d.file, *line, link.column, &words.join(", "), &d.qualified, features.clone()));
                }
                if link.verb == "implements" && d.is_test() {
                    let m = format!("`implements` on test {}: a test verifies items and implements none", d.name);
                    found.push(record("E-TRC-004", m, &d.file, *line, link.column, &words.join(", "), &d.qualified, features.clone()));
                }
                for (word, column) in &link.words {
                    let m = if !is_id(word) {
                        format!("`{} {word}`: `{word}` is not an item ID", link.verb)
                    } else if !t.items.contains_key(word) {
                        format!("`{} {word}`: no spec of the package has an item {word}", link.verb)
                    } else {
                        continue;
                    };
                    found.push(record("E-TRC-001", m, &d.file, *line, *column, word, &d.qualified, features.clone()));
                }
            }
        }
        t.errors.extend(found);
        Ok(t)
    }

    /// The features whose modules include `module`, in manifest order.
    pub fn covering(&self, module: &str) -> Vec<String> {
        self.settings.features.iter().filter(|f| f.modules.iter().any(|p| module == p || module.starts_with(&format!("{p}.")))).map(|f| f.name.clone()).collect()
    }

    /// The features whose spec is the package-relative file `rel`.
    fn spec_features(&self, rel: &str) -> Vec<String> {
        self.settings.features.iter().filter(|f| normal(&f.spec) == rel).map(|f| f.name.clone()).collect()
    }

    /// The feature names `fortis trace` was given that the manifest lacks.
    pub fn unknown<'a>(&self, names: &'a [String]) -> Vec<&'a String> {
        names.iter().filter(|n| !self.settings.features.iter().any(|f| &f.name == *n)).collect()
    }

    fn implementers(&self, id: &str, head: bool) -> Vec<Json> {
        self.decls.iter().filter(|d| !d.is_test() && d.names("implements", id)).map(|d| {
            let mut row = vec![("declaration", Json::str(&d.qualified)), ("file", Json::str(&d.file)), ("line", Json::Int(d.line as i64)), ("column", Json::Int(d.column as i64))];
            if head {
                row.push(("head", Json::str(&d.head)));
            }
            Json::obj(row)
        }).collect()
    }

    fn verifiers(&self, id: &str) -> Vec<Json> {
        self.decls.iter().filter(|d| d.is_test() && d.names("verifies", id)).map(|d| {
            Json::obj([("test", Json::str(&d.name)), ("module", Json::str(&d.module)), ("file", Json::str(&d.file)), ("line", Json::Int(d.line as i64)), ("column", Json::Int(d.column as i64))])
        }).collect()
    }

    /// `fortis trace [FEATURE...]`: one `trace-feature` row per traced feature (all when `selected` is empty, in
    /// manifest order) followed by a `trace-item` row per item of its spec, and every record: the package's errors
    /// and the traced features' warnings, in (file, line, column, code) order.
    pub fn trace(&self, selected: &[String]) -> (Vec<Json>, Vec<Record>) {
        let mut rows = Vec::new();
        let mut records = self.errors.clone();
        let (mut listed_items, mut listed_decls) = (BTreeSet::new(), BTreeSet::new());
        for f in self.settings.features.iter().filter(|f| selected.is_empty() || selected.contains(&f.name)) {
            let rel = normal(&f.spec);
            rows.push(Json::obj([("kind", Json::str("trace-feature")), ("feature", Json::str(&f.name)), ("spec", Json::str(shown(&self.prefix, &rel))), ("modules", Json::strs(f.modules.clone()))]));
            if let Some(spec) = self.specs.iter().find(|s| s.rel == rel) {
                for item in &spec.items {
                    let implemented = self.implementers(&item.id, false);
                    if implemented.is_empty() && listed_items.insert((spec.rel.clone(), item.id.clone(), item.line)) {
                        let m = format!("item {} has no `implements` line naming it", item.id);
                        records.push(record("E-TRC-002", m, &spec.file, item.line, 1, &item.id, &spec.file, self.spec_features(&spec.rel)));
                    }
                    rows.push(Json::obj([
                        ("kind", Json::str("trace-item")), ("feature", Json::str(&f.name)), ("id", Json::str(&item.id)), ("title", Json::str(&item.title)),
                        ("file", Json::str(&spec.file)), ("line", Json::Int(item.line as i64)),
                        ("implemented_by", Json::Arr(implemented)), ("verified_by", Json::Arr(self.verifiers(&item.id))),
                    ]));
                }
            }
            for (k, d) in self.decls.iter().enumerate() {
                let covered = f.modules.iter().any(|p| d.module == *p || d.module.starts_with(&format!("{p}.")));
                if d.owner.is_some() || d.is_test() || !d.exported || !covered || !listed_decls.insert(k) {
                    continue;
                }
                let explained = d.implements_any() || self.decls.iter().any(|m| m.owner.as_deref() == Some(d.qualified.as_str()) && m.implements_any());
                if !explained {
                    let m = format!("exported {} {} has no `implements` line", d.kind, d.qualified);
                    records.push(record("E-TRC-003", m, &d.file, d.line, d.column, "", &d.qualified, self.covering(&d.module)));
                }
            }
        }
        records.sort_by(|a, b| (&a.file, a.line, a.column, &a.code, &a.message).cmp(&(&b.file, b.line, b.column, &b.code, &b.message)));
        (rows, records)
    }

    /// `fortis view --spec ID`: the item, its text, the features whose spec holds it, its code and its tests.
    pub fn spec_view(&self, id: &str) -> Option<Json> {
        let (s, i) = self.items.get(id)?;
        let spec = &self.specs[*s];
        let item = &spec.items[*i];
        let text = spec.lines[item.line - 1..item.end_line].join("\n");
        Some(Json::obj([
            ("kind", Json::str("spec-item")), ("id", Json::str(&item.id)), ("title", Json::str(&item.title)), ("file", Json::str(&spec.file)),
            ("line", Json::Int(item.line as i64)), ("end_line", Json::Int(item.end_line as i64)), ("features", Json::strs(self.spec_features(&spec.rel))),
            ("text", Json::str(text)), ("implemented_by", Json::Arr(self.implementers(id, true))), ("verified_by", Json::Arr(self.verifiers(id))),
        ]))
    }

    /// Whether `file` (as shown, normalised) is one of the package's modules.
    pub fn has_module_file(&self, file: &str) -> bool {
        self.files.iter().any(|f| f == file)
    }

    /// `fortis view --why FILE:LINE`: the innermost declaration whose documentation run or body holds the line, its
    /// features and its links (a member with none of its own shows its owner's, `through` it).
    pub fn why(&self, file: &str, line: usize) -> Option<Json> {
        let d = self.decls.iter().filter(|d| d.file == file && d.doc_start <= line && line <= d.end_line).max_by(|a, b| (a.doc_start, std::cmp::Reverse(a.end_line)).cmp(&(b.doc_start, std::cmp::Reverse(b.end_line))))?;
        let (source, through) = match self.decls.iter().find(|o| d.links.is_empty() && d.owner.as_deref() == Some(o.qualified.as_str())) {
            Some(owner) => (owner, Json::str(&owner.qualified)),
            None => (d, Json::Null),
        };
        let mut links = Vec::new();
        for (_, link) in &source.links {
            for (word, _) in &link.words {
                let item = self.items.get(word).map(|(s, i)| (&self.specs[*s], &self.specs[*s].items[*i]));
                links.push(Json::obj([
                    ("verb", Json::str(link.verb)), ("id", Json::str(word)),
                    ("title", item.map_or(Json::Null, |(_, it)| Json::str(&it.title))), ("file", item.map_or(Json::Null, |(s, _)| Json::str(&s.file))),
                    ("line", item.map_or(Json::Null, |(_, it)| Json::Int(it.line as i64))), ("through", through.clone()),
                ]));
            }
        }
        let features = self.covering(&d.module).into_iter().map(|n| {
            let spec = self.settings.features.iter().find(|f| f.name == n).map(|f: &Feature| shown(&self.prefix, &normal(&f.spec))).unwrap_or_default();
            Json::obj([("feature", Json::str(n)), ("spec", Json::str(spec))])
        }).collect();
        Some(Json::obj([
            ("kind", Json::str("why")), ("declaration", Json::str(&d.qualified)), ("declaration_kind", Json::str(&d.kind)), ("file", Json::str(&d.file)),
            ("line", Json::Int(d.line as i64)), ("column", Json::Int(d.column as i64)), ("head", Json::str(&d.head)), ("features", Json::Arr(features)), ("links", Json::Arr(links)),
        ]))
    }
}

fn s(j: &Json, k: &str) -> String {
    match j.get(k) {
        Some(Json::Str(x)) => x.clone(),
        Some(Json::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn arr<'a>(j: &'a Json, k: &str) -> &'a [Json] {
    j.get(k).and_then(Json::as_arr).map_or(&[], |v| v.as_slice())
}

fn tests_phrase(n: usize) -> String {
    match n {
        0 => "not verified".into(),
        1 => "verified by 1 test".into(),
        n => format!("verified by {n} tests"),
    }
}

/// The text form of `trace`: each feature's table, then the records.
pub fn render_trace(manifest: &str, rows: &[Json], records: &[Record]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut k = 0;
    while k < rows.len() {
        let f = &rows[k];
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(format!("{}  ({})", s(f, "feature"), s(f, "spec")));
        let mut items = Vec::new();
        k += 1;
        while k < rows.len() && s(&rows[k], "kind") == "trace-item" {
            items.push(&rows[k]);
            k += 1;
        }
        let cells: Vec<(String, String, String, String)> = items.iter().map(|i| {
            let names: Vec<String> = arr(i, "implemented_by").iter().map(|d| s(d, "declaration")).collect();
            let implemented = if names.is_empty() { "not implemented".to_string() } else { format!("implemented by {}", names.join(", ")) };
            (s(i, "id"), s(i, "title"), implemented, tests_phrase(arr(i, "verified_by").len()))
        }).collect();
        let width = |f: fn(&(String, String, String, String)) -> &String| cells.iter().map(|c| f(c).chars().count()).max().unwrap_or(0);
        let (w0, w1, w2) = (width(|c| &c.0), width(|c| &c.1), width(|c| &c.2));
        for (id, title, implemented, verified) in &cells {
            out.push(format!("  {id:<w0$}  {title:<w1$}  {implemented:<w2$}  {verified}").trim_end().to_string());
        }
    }
    if rows.is_empty() {
        out.push(format!("no features in {manifest}"));
    }
    if !records.is_empty() {
        out.push(String::new());
        out.extend(records.iter().map(Record::render_text));
    }
    out.join("\n")
}

/// The text form of `view --spec`.
pub fn render_spec(view: &Json) -> String {
    let mut out = vec![format!("{}:{}: {} {}", s(view, "file"), s(view, "line"), s(view, "id"), s(view, "title")).trim_end().to_string()];
    let features: Vec<String> = arr(view, "features").iter().filter_map(|f| f.as_str().map(str::to_string)).collect();
    out.push(if features.is_empty() { "  no feature".into() } else { format!("  feature {}", features.join(", ")) });
    out.push(String::new());
    out.extend(s(view, "text").split('\n').map(str::to_string));
    out.push(String::new());
    let implemented = arr(view, "implemented_by");
    if implemented.is_empty() {
        out.push("not implemented".into());
    } else {
        out.push("implemented by".into());
        out.extend(implemented.iter().map(|d| format!("  {}:{}:{}: {}  {}", s(d, "file"), s(d, "line"), s(d, "column"), s(d, "declaration"), s(d, "head"))));
    }
    let verified = arr(view, "verified_by");
    if verified.is_empty() {
        out.push("not verified".into());
    } else {
        out.push("verified by".into());
        out.extend(verified.iter().map(|t| format!("  {}:{}:{}: test {}  (in {})", s(t, "file"), s(t, "line"), s(t, "column"), s(t, "test"), s(t, "module"))));
    }
    out.join("\n")
}

/// The text form of `view --why`.
pub fn render_why(view: &Json) -> String {
    let mut out = vec![format!("{}:{}:{}: {} {}  {}", s(view, "file"), s(view, "line"), s(view, "column"), s(view, "declaration_kind"), s(view, "declaration"), s(view, "head"))];
    let features = arr(view, "features");
    if features.is_empty() {
        out.push("  no feature".into());
    }
    out.extend(features.iter().map(|f| format!("  feature {}  ({})", s(f, "feature"), s(f, "spec"))));
    let links = arr(view, "links");
    if links.is_empty() {
        out.push("  no spec item".into());
    }
    for l in links {
        let through = match l.get("through") {
            Some(Json::Str(o)) => format!("; through {o}"),
            _ => String::new(),
        };
        let named = format!("{} {} {}", s(l, "verb"), s(l, "id"), s(l, "title"));
        out.push(match l.get("file") {
            Some(Json::Str(file)) => format!("  {}  ({file}:{}{through})", named.trim_end(), s(l, "line")),
            _ => format!("  {} {}  (no such item{through})", s(l, "verb"), s(l, "id")),
        });
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_diag::Json;

    fn spec_case(input: &Json, expect: &Json) {
        let items = spec_items(input.get("markdown").unwrap().as_str().unwrap());
        let got = Json::Arr(items.iter().map(|i| Json::obj([
            ("id", Json::str(&i.id)), ("title", Json::str(&i.title)), ("level", Json::Int(i.level as i64)),
            ("line", Json::Int(i.line as i64)), ("end_line", Json::Int(i.end_line as i64)),
        ])).collect());
        assert_eq!(&got, expect.get("items").unwrap());
    }

    fn id_case(input: &Json, expect: &Json) {
        assert_eq!(Json::Bool(is_id(input.get("word").unwrap().as_str().unwrap())), *expect.get("id").unwrap());
    }

    fn link_case(input: &Json, expect: &Json) {
        let got = link_of(input.get("line").unwrap().as_str().unwrap()).map_or(Json::Null, |l| Json::obj([
            ("verb", Json::str(l.verb)), ("column", Json::Int(l.column as i64)),
            ("words", Json::Arr(l.words.iter().map(|(w, c)| Json::obj([("word", Json::str(w)), ("column", Json::Int(*c as i64))])).collect())),
        ]));
        assert_eq!(&got, expect.get("link").unwrap());
    }

    /// D-1752: a method's aspects, with arguments over several lines, start its documentation run; a comment or a
    /// call before the head is no aspect.
    #[test]
    fn aspects_start_above_a_methods_head() {
        let src = "class Box {\n  // implements A-1\n  @mark\n  @named(\"x\",\n    2)\n  // between\n  export func n(self) Int => 1\n\n  func m(self) Int => f(1)\n  func k(self) Int => 2\n}\n";
        let toks = fortis_syntax::lexer::lex(src).unwrap();
        assert_eq!(aspects_start(&toks, 7), 3);
        assert_eq!(aspects_start(&toks, 10), 10);
        assert_eq!(aspects_start(&toks, 9), 9);
        assert_eq!(aspects_start(&toks, 99), 99);
    }

    mod spec_items_table {
        fortis_testkit::case_tests!("trace/spec_items.json", super::spec_case;
            items_run_to_the_next_heading_of_their_level, a_higher_heading_ends_an_item, nested_items, first_word_must_be_an_id,
            headings_in_fences_are_text, unclosed_fence_runs_to_the_end, heading_forms, trailing_blank_lines_are_not_the_item,
            crlf_lines, no_items, headings_in_html_comments_are_text, html_comments_on_one_line_and_indented,
            an_unclosed_html_comment_runs_to_the_end
        );
    }

    mod ids_table {
        fortis_testkit::case_tests!("trace/ids.json", super::id_case;
            two_parts, three_parts, digits_after_first, one_part, lower_case, digit_first, empty_part, trailing_hyphen,
            underscore, trailing_dot, empty, non_ascii
        );
    }

    mod links_table {
        fortis_testkit::case_tests!("trace/links.json", super::link_case;
            implements_two, verifies_indented, commas_without_spaces, every_word_is_a_target, malformed_first_id_is_still_a_link,
            non_ascii_column, prose_is_not_a_link, interface_name_is_not_a_link, verb_alone, verb_must_be_a_word, verb_must_lead,
            verb_is_lower_case, three_slashes, not_a_comment, code_then_comment, tab_separated
        );
    }

    #[test]
    fn paths_are_written_lexically() {
        for (path, want) in [("./src/a.ft", "src/a.ft"), ("a//b/./c", "a/b/c"), ("a/../b", "b"), ("../a", "../a"), ("", "."), (".", "."), ("/x/../y", "/y"), ("conformance/trace/x/", "conformance/trace/x")] {
            assert_eq!(normal(path), want, "{path}");
        }
        assert_eq!(shown(".", "src/a.ft"), "src/a.ft");
        assert_eq!(shown("pkg/", "src/a.ft"), "pkg/src/a.ft");
    }

    /// D-1952 (X-1294): the link lines of a module's comments, and only of its comments: a line of a raw string that
    /// reads as a link is text, not a link.
    #[test]
    fn stray_links_are_comment_lines_only() {
        let src = "enum Shape {\n  // implements A-1\n  Round\n}\nconst note = \"\"\"\n// implements A-2\n\"\"\"\n// verifies A-3\n\nfunc f() {\n  // implements A-4, A-5\n  return\n}\n";
        let toks = fortis_syntax::lexer::lex(src).unwrap();
        let lines: Vec<&str> = src.split('\n').collect();
        let got: Vec<(usize, &str, usize)> = stray_links(&toks, &lines).iter().map(|(l, k)| (*l, k.verb, k.words.len())).collect();
        assert_eq!(got, vec![(2, "implements", 1), (8, "verifies", 1), (11, "implements", 2)]);
    }

    #[test]
    fn manifest_positions_follow_the_reader() {
        let (specs, features) = positions("name: shop\n# c\nspecs: [specs]\nfeatures:\n  checkout: { spec: a.md, modules: [a] }\n\n   returns: {}\nentry: main\n  late: x\n");
        assert_eq!(specs, 3);
        assert_eq!(features.get("checkout"), Some(&(5, 3)));
        assert_eq!(features.get("returns"), Some(&(7, 4)));
        assert_eq!(features.get("late"), None);
    }
}
