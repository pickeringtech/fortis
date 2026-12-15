//! The `regex` binding (LR 16.2; X-145, X-1405), the Python checker's checker/regex_binding.py: a block's pattern
//! checked with its module by the engine the VM and native code run (fortis-runtime's regex.rs), its named groups
//! given as the fields of `C`, and its elaboration into ordinary core code that calls `Regex`'s private
//! `fortisRegexBlock`, which only the binding's generated code may call (its provenance mark, 3.8).
//!
//! Both checkers take the same steps in the same order and stop a block at its first record: the holes, each typed
//! alone (E-EMB-004 for a fallible, suspending or not Displayable value); the pattern (E-EMB-002 and E-EMB-003 at the
//! character); then `C`, from the expected type or the groups (E-EMB-004). This checker then types the elaboration.
use crate::typer::{ftok, Env, Typer};
use crate::types::*;
use fortis_diag::Json;
use fortis_runtime::regex::{self as engine, Item};
use fortis_syntax::view::N;
use fortis_syntax::Token;

const RULE: &str = "LANG-16-02";

/// What `C` is: `Void`, an anonymous record (its fields as written), or a class of this module.
enum Target<'a> {
    Void,
    Record(Vec<(String, Type)>),
    Class(crate::decls::DeclRef<'a>),
}

fn optional_field(t: &Type) -> bool {
    matches!(strip(t), Type::Optional(_))
}

/// A field's type without its optional layer.
fn field_inner(t: &Type) -> Type {
    match strip(t) {
        Type::Optional(inner) => strip(inner).clone(),
        t => t.clone(),
    }
}

fn integer_field(t: &Type) -> bool {
    int_bounds(&field_inner(t)).is_some()
}

/// Why a field cannot hold its group (checker/regex_binding.py's `field_problem`).
enum Problem {
    /// E-EMB-004, with the reason
    Embedding(String),
    /// E-REF-001: the integer type does not admit every number up to this one
    Range(Int),
}

impl<'a> Typer<'a> {
    fn regex_finding(&mut self, code: &str, message: String, tk: &Token, line: usize, col: usize, extra: Vec<(&str, Json)>) {
        let mut at = tk.clone();
        at.line = line;
        at.col = col;
        let mut fields = vec![("binding", Json::str("regex")), ("context", Json::str("regex block"))];
        fields.extend(extra);
        self.rec(code, message, RULE, &at, Json::obj(fields));
    }

    fn is_core(&self, t: &Type, name: &str) -> bool {
        let t = strip(t);
        let Type::Named(n) = &t else { return false };
        if n.name != name || !n.args.is_empty() {
            return false;
        }
        match self.decl_of(&t) {
            Some(d) => d.module == "fortis.prelude",
            None => n.package.is_empty(),
        }
    }

    /// Why a field cannot hold its group, or None. A field is a `String` or, for a group of one to 18 ASCII digits, an
    /// integer type that admits every number they spell; optional (`T?`) when the group can be left out of a match.
    fn regex_field_problem(&self, field: &Type, optional: bool, digits: Option<u64>) -> Option<Problem> {
        let t = strip(field);
        let inner = field_inner(t);
        let plain = !matches!(t, Type::Optional(_));
        if self.is_core(&inner, "String") {
            return (optional && plain).then(|| Problem::Embedding("is a `String`, but the group can be left out of a match: make it `String?`".into()));
        }
        let Some((lo, hi)) = int_bounds(&inner) else {
            return Some(Problem::Embedding(format!("has type {}: a group's field is a `String`, or an integer type for a group of digits", t.show())));
        };
        if optional && plain {
            return Some(Problem::Embedding(format!("is {}, but the group can be left out of a match: make it `{}?`", inner.show(), inner.show())));
        }
        let Some(digits) = digits else {
            return Some(Problem::Embedding(format!("has type {}, but the group can match text other than one to 18 ASCII digits: make it a `String`", inner.show())));
        };
        let most: Int = (0..digits).fold(1, |n, _| n * 10) - 1;
        (lo > 0 || hi < most).then_some(Problem::Range(most))
    }

    pub fn regex_block(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let tk = ftok(node);
        let block = match fortis_syntax::blocks::scan_block(&tk.text, 0, tk.line, tk.col) {
            Ok(b) => b,
            Err(_) => return unknown("malformed block"),
        };
        let Some(regex_decl) = self.dc.decl_by_module("Regex", "fortis.regex", None) else {
            return unknown("Regex declaration");
        };
        let saved_own = self.own.clone();
        let saved_flight = self.in_flight.clone();
        let saved_handing = self.handing.clone();
        let saved_facts = self.facts.clone();
        let saved_carried = self.carried.clone();
        let saved_drops = self.drops.clone();
        let saved_borrows = self.temporary_borrows.clone();
        let mut refused = false;
        for (i, (source, line, col)) in block.holes.iter().enumerate() {
            let Some(parsed) = crate::typer::expr::hole_tree_at(tk, i, source) else {
                refused = true;
                break;
            };
            // each hole is judged alone; the function's other summary facts are kept (as for html)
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
                let fields = vec![("field", Json::str("")), ("group", Json::str(""))];
                self.regex_finding("E-EMB-004", "a block hole is infallible and non-suspending".into(), tk, *line, *col, fields);
                refused = true;
                break;
            }
            let t = strip(&t);
            if known(&t) && self.bound_holds(&t, &nt("Displayable")) == Some(false) {
                let message = format!("a regex hole is matched as its display text, and {} is not Displayable", t.show());
                let fields = vec![("field", Json::str("")), ("group", Json::str(""))];
                self.regex_finding("E-EMB-004", message, tk, *line, *col, fields);
                refused = true;
                break;
            }
        }
        // The holes' walk establishes their types; the elaboration's walk owns their values and loans.
        self.own = saved_own;
        self.in_flight = saved_flight;
        self.handing = saved_handing;
        self.facts = saved_facts;
        self.carried = saved_carried;
        self.drops = saved_drops;
        self.temporary_borrows = saved_borrows;
        if refused {
            return unknown("block hole");
        }
        // one position per pattern item (a scalar, or a hole at its opener), then one past the text
        let mut positions = vec![];
        let mut items = vec![];
        let mut cursor = 0;
        for (i, seg) in block.segments.iter().enumerate() {
            let len = seg.chars().count();
            positions.extend_from_slice(&block.positions[cursor..cursor + len]);
            items.extend(seg.chars().map(Item::Char));
            cursor += len;
            if let Some((source, line, col)) = block.holes.get(i) {
                positions.push(block.positions[cursor]);
                items.push(Item::Hole(i));
                if let Some(at) = block.positions.iter().position(|p| *p == (*line, *col)) {
                    cursor = at + source.chars().count() + 1;
                }
            }
        }
        positions.push(*block.positions.last().unwrap_or(&(tk.line, tk.col)));
        let analysis = match engine::check(&items, fortis_syntax::lexer::KEYWORD_LIST) {
            Ok(a) => a,
            Err(e) => {
                let (line, col) = e.offset.map_or((tk.line, tk.col), |o| positions[o.min(positions.len() - 1)]);
                self.regex_finding(e.code, e.message, tk, line, col, vec![("construct", Json::str(&e.construct))]);
                return unknown("invalid pattern");
            }
        };
        let groups: Vec<(String, bool)> = analysis.groups.iter().map(|g| (g.name.clone(), g.optional)).collect();
        let digits_of = |name: &str| analysis.groups.iter().find(|g| g.name == name).and_then(|g| g.digits);
        let name_at = |name: &str| analysis.groups.iter().find(|g| g.name == name).map_or(0, |g| g.at);
        let string_t = self.dc.decl_by_module("String", "fortis.prelude", None).map_or_else(string, |d| crate::decls::named_of_decl(&d, vec![]));
        let mut want = expected.map(strip);
        while let Some(Type::Optional(inner)) = want {
            want = Some(strip(&inner));
        }
        let target = match want {
            None | Some(Type::Unknown(_)) | Some(Type::TypeParam(_)) => {
                if groups.is_empty() {
                    Target::Void
                } else {
                    Target::Record(groups.iter().map(|(n, o)| (n.clone(), if *o { optional(string_t.clone()) } else { string_t.clone() })).collect())
                }
            }
            Some(want) => {
                let regex = match &want {
                    Type::Named(n) if n.args.len() == 1 => self.decl_of(&want).filter(|d| d.module == "fortis.regex" && d.name == "Regex").map(|_| n.args[0].clone()),
                    _ => None,
                };
                let Some(k) = regex.map(|k| strip(&k).clone()) else {
                    let fields = vec![("field", Json::str("")), ("group", Json::str(""))];
                    self.regex_finding("E-EMB-004", format!("a regex block is a Regex[C], not {}", want.show()), tk, tk.line, tk.col, fields);
                    return unknown("block expected type");
                };
                let (fields, owner, target): (Vec<(String, Type)>, String, Target) = match &k {
                    Type::Named(n) if n.name == "Void" && n.args.is_empty() && n.package.is_empty() => (vec![], "Void".into(), Target::Void),
                    Type::Record(fields) => (fields.clone(), "the record".into(), Target::Record(fields.clone())),
                    _ => {
                        let class = match &k {
                            Type::Named(n) if n.args.is_empty() => self.decl_of(&k).filter(|d| d.kind == "class" && d.module == self.module && d.type_params.is_empty()),
                            _ => None,
                        };
                        let Some(class) = class else {
                            let message = format!("a regex block's groups are a record, or a class declared in this module; {} is neither", k.show());
                            let fields = vec![("field", Json::str("")), ("group", Json::str(""))];
                            self.regex_finding("E-EMB-004", message, tk, tk.line, tk.col, fields);
                            return unknown("block expected type");
                        };
                        let fields = class.fields.iter().map(|(n, (t, _, _))| (n.clone(), t.clone())).collect();
                        (fields, class.name.clone(), Target::Class(class))
                    }
                };
                for (name, opt) in &groups {
                    let problem = match fields.iter().find(|(n, _)| n == name) {
                        None => format!("{owner} has no field `{name}` for the group `{name}`: add the field `{name}: String{}`", if *opt { "?" } else { "" }),
                        Some((_, t)) => match self.regex_field_problem(t, *opt, digits_of(name)) {
                            None => continue,
                            Some(Problem::Embedding(why)) => format!("the field `{name}` of {owner} {why}"),
                            Some(Problem::Range(most)) => {
                                let shown = field_inner(t).show();
                                let (line, col) = positions[name_at(name).min(positions.len() - 1)];
                                let mut at = tk.clone();
                                at.line = line;
                                at.col = col;
                                let message = format!("the group `{name}` spells a number from 0 to {most}, which {shown} does not admit: widen the field to Int<0..{most}>, or narrow the number after matching");
                                let fields = Json::obj([
                                    ("required_range", Json::str(&shown)),
                                    ("proved_interval", Json::str(format!("[0, {most}]"))),
                                    ("widening_point", Json::str("")),
                                    ("group", Json::str(name)),
                                ]);
                                self.rec("E-REF-001", message, "LANG-06-02", &at, fields);
                                return unknown("block groups");
                            }
                        },
                    };
                    let fields = vec![("field", Json::str(name)), ("group", Json::str(name))];
                    self.regex_finding("E-EMB-004", problem, tk, tk.line, tk.col, fields);
                    return unknown("block groups");
                }
                let mut extra: Vec<&String> = fields.iter().map(|(n, _)| n).filter(|n| !groups.iter().any(|(g, _)| g == *n)).collect();
                extra.sort();
                if let Some(name) = extra.first() {
                    let message = format!("the field `{name}` of {owner} names no group of the pattern");
                    let fields = vec![("field", Json::str(name.as_str())), ("group", Json::str(""))];
                    self.regex_finding("E-EMB-004", message, tk, tk.line, tk.col, fields);
                    return unknown("block groups");
                }
                target
            }
        };
        let c_type = match &target {
            Target::Void => void(),
            Target::Record(fields) => Type::Record(fields.clone()),
            Target::Class(d) => crate::decls::named_of_decl(d, vec![]),
        };
        let result = crate::decls::named_of_decl(&regex_decl, vec![c_type]);
        if node.node.html_expansion.get().is_none() {
            let Some(parsed) = self.regex_core(tk, &block, &groups, &target, regex_decl) else {
                return result;
            };
            let _ = node.node.html_expansion.set(Box::new(parsed));
        }
        let p = node.node.html_expansion.get().unwrap();
        let source_closure = self.summaries.get("closure").cloned();
        self.infer(Some(N::new(&p.root, &p.toks)), env, Some(&result));
        if let Some(summary) = source_closure {
            self.summaries.insert("closure".into(), summary);
        } else {
            self.summaries.remove("closure");
        }
        crate::journal::elaboration(&self.dc.file, tk.line, tk.col, &tk.text, crate::html::core_text(p));
        result
    }

    /// The block's core code, parsed: generated tokens carry the binding's mark and spell every type through an alias
    /// of its declaration, so no name of the module can capture them; each hole's own expression stands at its site.
    fn regex_core(&mut self, tk: &Token, block: &fortis_syntax::blocks::Block, groups: &[(String, bool)], target: &Target<'a>, regex_decl: crate::decls::DeclRef<'a>) -> Option<fortis_syntax::Parsed> {
        let regex = self.html_alias(regex_decl);
        let mut names = vec![];
        for name in ["String", "StringView", "List", "ListView", "Int", "Void"] {
            names.push(match self.dc.decl_by_module(name, "fortis.prelude", None) {
                Some(d) => self.html_alias(d),
                None => name.to_string(),
            });
        }
        let [string, string_view, list, list_view, int, void_name]: [String; 6] = names.try_into().unwrap();
        let mut spelled = std::collections::BTreeMap::new();
        if let Target::Record(fields) = target {
            for (_, t) in fields {
                let inner = field_inner(t);
                if let (Some(_), Type::Named(base) | Type::Refined { base, .. }) = (int_bounds(&inner), &inner) {
                    let alias = match self.dc.decl_by_module(&base.name, "fortis.prelude", None) {
                        Some(d) => self.html_alias(d),
                        None => base.name.clone(),
                    };
                    let text = match &inner {
                        Type::Refined { lo, hi, .. } => format!("{alias}<{}..{}>", lo.map_or(String::new(), |v| v.to_string()), hi.map_or(String::new(), |v| v.to_string())),
                        _ => alias,
                    };
                    spelled.insert(inner.show(), text);
                }
            }
        }
        let field_type = |t: &Type| {
            let inner = field_inner(t);
            let base = spelled.get(&inner.show()).cloned().unwrap_or_else(|| string.clone());
            if optional_field(t) { format!("{base}?") } else { base }
        };
        let c = match target {
            Target::Void => void_name.clone(),
            Target::Record(fields) => format!("{{ {} }}", fields.iter().map(|(n, t)| format!("{n}: {}", field_type(t))).collect::<Vec<_>>().join(", ")),
            Target::Class(d) => self.html_alias(d.clone()),
        };
        let forbidden = block.text.clone();
        let mut serial = 0;
        let vars: Vec<String> = (0..block.holes.len())
            .map(|_| loop {
                let name = format!("regexHoleSite{serial}");
                serial += 1;
                if !forbidden.contains(&name) {
                    break name;
                }
            })
            .collect();
        let texts: Vec<String> = vars.iter().map(|v| format!("{regex}[{void_name}].fortisText(({v}))")).collect();
        let build = match target {
            Target::Void => format!("pure fn(regexText: {string_view}, regexAt: {list_view}[{int}]) {void_name} {{}}"),
            _ => {
                let fields: Vec<(String, Type)> = match target {
                    Target::Record(fields) => fields.clone(),
                    Target::Class(d) => d.fields.iter().map(|(n, (t, _, _))| (n.clone(), t.clone())).collect(),
                    Target::Void => vec![],
                };
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(name, t)| {
                        let k = groups.iter().position(|(g, _)| g == name).unwrap_or(0) + 1;
                        let call = match (integer_field(t), optional_field(t)) {
                            (true, true) => "fortisOptionalDigits",
                            (true, false) => "fortisDigits",
                            (false, true) => "fortisOptionalGroup",
                            (false, false) => "fortisGroup",
                        };
                        format!("{name}: {regex}[{void_name}].{call}(regexText, regexAt, {k})")
                    })
                    .collect();
                let value = match target {
                    Target::Class(_) => format!("{c}({})", parts.join(", ")),
                    _ => format!("{{ {} }}", parts.join(", ")),
                };
                format!("pure fn(regexText: {string_view}, regexAt: {list_view}[{int}]) {c} => {value}")
            }
        };
        let pattern: String = block.segments.join("\\h");
        let template = format!(
            "{regex}[{c}].fortisRegexBlock({}, {list}[{string}].of({}), {build})",
            crate::html::string_literal(&pattern),
            texts.join(", ")
        );
        // each hole's own text at its site; only the rest is generated
        let template_chars: Vec<char> = template.chars().collect();
        let template_tokens = fortis_syntax::lex(&template).expect("generated regex template");
        let mut sites: Vec<(usize, usize, usize)> = template_tokens
            .iter()
            .filter_map(|t| vars.iter().position(|v| v == &t.text).map(|i| (t.col - 1, t.text.chars().count(), i)))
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
                let fields = vec![("field", Json::str("")), ("group", Json::str(""))];
                self.regex_finding("E-EMB-004", format!("regex elaboration could not form core code: {e:?}"), tk, tk.line, tk.col, fields);
                return None;
            }
        };
        for token in &mut parsed.toks {
            let at = token.col - 1;
            let original = ranges.iter().find(|(start, end, _)| *start <= at && at < *end);
            token.generated = if original.is_none() { Some("regex") } else { None };
            let map = |col: usize| match ranges.iter().find(|(start, end, _)| *start <= col - 1 && col - 1 < *end) {
                Some((start, _, index)) => (block.holes[*index].1, block.holes[*index].2 + col - 1 - start),
                None => (tk.line, tk.col),
            };
            for (_, line, col) in &mut token.interps {
                (*line, *col) = map(*col);
            }
            (token.line, token.col) = map(token.col);
        }
        Some(parsed)
    }
}
