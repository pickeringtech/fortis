//! Types as JSON Schema (Platform 4.4, 4.5; X-1409): the schema of a type describes the JSON wire text the codec
//! writes and reads (conformance/codec/FORMAT.md, "JSON wire text"), and is never narrower than the decoder: a value it
//! admits that the decoder refuses is the operation's 422. A class, an enum and a newtype are components, named by the
//! type's own name (an instance of a generic class joins its arguments' names with `_`), module-qualified where two
//! types would share a name; the built-in types whose schema needs more than one line are components `fortis.Int` and
//! so on. A `lenient` parameter's schema is a copy, `Name-lenient`, with every `additionalProperties: false` removed.
//!
//! While the document is built a component is keyed by its identity, the type's module-qualified name with its
//! arguments; `finish` gives each its name and rewrites the references.

use std::collections::{BTreeMap, HashMap};

use fortis_mir::model::{Program, TypeDef, TypeKind};
use fortis_types::types::{int_types, Type};

use crate::docs::Docs;
use crate::write::J;

/// The largest integer every JSON reader holds exactly (Platform 4.5): beyond it the wire writes a string.
pub const SAFE: i128 = (1i128 << 53) - 1;

pub const REF: &str = "#/components/schemas/";

/// The kit types the document describes itself.
const PROBLEM_TYPES: [&str; 1] = ["PublicProblem"];

fn reference(key: &str) -> J {
    J::obj().with("$ref", J::str(format!("{REF}{key}")))
}

/// The pattern of the digit string an integer beyond the safe range takes; looser than the decoder, which also
/// refuses a safe value written as a string.
const DIGITS: &str = "^-?[0-9]{16,}$";

/// An integer from `lo` to `hi` as the wire writes it: a number within the safe range, else a number or a digit
/// string, the exact bounds in `x-fortis-integer`.
pub fn integer(lo: i128, hi: i128) -> J {
    if lo >= -SAFE && hi <= SAFE {
        return J::obj().with("type", J::str("integer")).with("minimum", J::Int(lo)).with("maximum", J::Int(hi));
    }
    let number = J::obj().with("type", J::str("integer")).with("minimum", J::Int(lo.max(-SAFE))).with("maximum", J::Int(hi.min(SAFE)));
    let text = J::obj().with("type", J::str("string")).with("pattern", J::str(DIGITS));
    J::obj()
        .with("oneOf", J::Arr(vec![number, text]))
        .with("x-fortis-integer", J::obj().with("minimum", J::str(lo.to_string())).with("maximum", J::str(hi.to_string())))
}

/// An integer as text in a path or a query string, which keeps its exact bounds.
pub fn integer_text(lo: i128, hi: i128) -> J {
    J::obj().with("type", J::str("integer")).with("minimum", J::Int(lo)).with("maximum", J::Int(hi))
}

fn string(lo: Option<i128>, hi: Option<i128>) -> J {
    let mut s = J::obj().with("type", J::str("string"));
    if let Some(lo) = lo.filter(|l| *l > 0) {
        s.set("minLength", J::Int(lo));
    }
    if let Some(hi) = hi {
        s.set("maxLength", J::Int(hi));
    }
    s
}

/// The length of `n` bytes in base64url without padding.
fn base64_length(n: i128) -> i128 {
    n / 3 * 4 + [0, 2, 3][(n % 3) as usize]
}

fn bytes(lo: Option<i128>, hi: Option<i128>) -> J {
    let mut s = J::obj().with("type", J::str("string")).with("contentEncoding", J::str("base64url")).with("pattern", J::str("^[A-Za-z0-9_-]*$"));
    if lo.is_some() || hi.is_some() {
        if let Some(lo) = lo.filter(|l| *l > 0) {
            s.set("minLength", J::Int(base64_length(lo)));
        }
        if let Some(hi) = hi {
            s.set("maxLength", J::Int(base64_length(hi)));
        }
        let mut length = J::obj();
        if let Some(lo) = lo {
            length.set("minimum", J::Int(lo));
        }
        if let Some(hi) = hi {
            length.set("maximum", J::Int(hi));
        }
        s.set("x-fortis-length", length);
    }
    s
}

fn array(items: J, lo: Option<i128>, hi: Option<i128>) -> J {
    let mut s = J::obj().with("type", J::str("array")).with("items", items);
    if let Some(lo) = lo.filter(|l| *l > 0) {
        s.set("minItems", J::Int(lo));
    }
    if let Some(hi) = hi {
        s.set("maxItems", J::Int(hi));
    }
    s
}

fn tuple(items: Vec<J>) -> J {
    let n = items.len() as i128;
    J::obj().with("type", J::str("array")).with("prefixItems", J::Arr(items)).with("items", J::Bool(false)).with("minItems", J::Int(n))
}

pub fn optional(inner: J) -> J {
    J::obj().with("oneOf", J::Arr(vec![inner, J::obj().with("type", J::str("null"))]))
}

/// An object of the given members, each required unless named in `optional`, and no other member.
pub fn object(members: Vec<(String, J)>, required: Vec<String>) -> J {
    let mut s = J::obj().with("type", J::str("object")).with("properties", J::Obj(members));
    if !required.is_empty() {
        s.set("required", J::Arr(required.into_iter().map(J::Str).collect()));
    }
    s.with("additionalProperties", J::Bool(false))
}

/// The built-in components: each its schema, by the component's name.
fn builtin_component(name: &str) -> Option<J> {
    let ty = |s: J, n: &str| s.with("x-fortis-type", J::str(n));
    match name {
        "fortis.Int" | "fortis.Int64" | "fortis.UInt" | "fortis.UInt64" => {
            let n = &name["fortis.".len()..];
            let (lo, hi) = int_types(n)?;
            Some(ty(integer(lo, hi), n))
        }
        "fortis.Duration" => {
            let (lo, hi) = int_types("Int64")?;
            Some(ty(integer(lo, hi), "Duration"))
        }
        "fortis.Float" | "fortis.Float32" => {
            let format = if name == "fortis.Float" { "double" } else { "float" };
            let number = J::obj().with("type", J::str("number")).with("format", J::str(format));
            let special = J::obj().with("enum", J::Arr(vec![J::str("NaN"), J::str("Infinity"), J::str("-Infinity")]));
            Some(ty(J::obj().with("oneOf", J::Arr(vec![number, special])), &name["fortis.".len()..]))
        }
        _ => None,
    }
}

/// The problem body (RFC 9457) every refusal and undeclared failure carries (Platform 4.1, 6.6).
pub fn problem_component() -> J {
    let members = vec![
        ("type".to_string(), J::obj().with("const", J::str("about:blank"))),
        ("title".to_string(), J::obj().with("type", J::str("string"))),
        // the answer's status: a refusal's is 400 to 599, a `fallback:` variant's its variant's
        ("status".to_string(), J::obj().with("type", J::str("integer")).with("minimum", J::Int(100)).with("maximum", J::Int(599))),
        ("code".to_string(), J::obj().with("type", J::str("string"))),
        ("requestId".to_string(), J::obj().with("type", J::str("string"))),
        ("parameter".to_string(), J::obj().with("type", J::str("string"))),
    ];
    let required = ["type", "title", "status", "code", "requestId"].iter().map(|s| s.to_string()).collect();
    object(members, required).with("x-fortis-type", J::str("fortis.http.server.PublicProblem"))
}

/// A component while the document is built: its short name (the type's own, generic arguments joined by `_`), its
/// module-qualified name, and its schema once made.
struct Component {
    short: String,
    qualified: String,
    schema: Option<J>,
}

/// The schemas of the types the document reaches.
pub struct Schemas<'p> {
    prog: &'p Program,
    /// a module of the typed IR as the document names it (`showcase.persistent.main`; one file's by its name)
    modules: &'p HashMap<String, String>,
    docs: &'p HashMap<String, Docs>,
    components: BTreeMap<String, Component>,
}

impl<'p> Schemas<'p> {
    pub fn new(prog: &'p Program, modules: &'p HashMap<String, String>, docs: &'p HashMap<String, Docs>) -> Self {
        Schemas { prog, modules, docs, components: BTreeMap::new() }
    }

    /// A module as the document names it.
    pub fn module(&self, m: &str) -> String {
        self.modules.get(m).cloned().unwrap_or_else(|| m.to_string())
    }

    fn def(&self, name: &str) -> Option<&'p TypeDef> {
        let prog: &'p Program = self.prog;
        prog.type_def(name)
    }

    /// The schema of a value of type `t` in a JSON body. `lenient`: every object admits members it does not declare.
    pub fn schema(&mut self, t: &Type, lenient: bool) -> J {
        match t {
            Type::Loan { inner, .. } => self.schema(inner, lenient),
            Type::Optional(inner) => {
                let s = self.schema(inner, lenient);
                optional(s)
            }
            Type::Tuple(items) => {
                let items = items.iter().map(|i| self.schema(i, lenient)).collect();
                tuple(items)
            }
            Type::Record(fields) => {
                let members: Vec<(String, J)> = fields.iter().map(|(n, f)| (n.clone(), self.schema(f, lenient))).collect();
                let required = fields.iter().map(|(n, _)| n.clone()).collect();
                let s = object(members, required);
                if lenient { open(s) } else { s }
            }
            Type::Refined { base, lo, hi, kind } => {
                let name = base.name.as_str();
                if base.package.is_empty() {
                    if let Some((l, h)) = int_types(name).filter(|_| kind == "range" || kind == "exact") {
                        return integer(lo.unwrap_or(l), hi.unwrap_or(h));
                    }
                    match (name, kind.as_str()) {
                        ("String", "scalars") => return string(*lo, *hi),
                        ("Bytes", "length") => return bytes(*lo, *hi),
                        ("List" | "Set" | "FixedList", "length") => {
                            let mut s = self.schema(&Type::Named(base.clone()), lenient);
                            if let Some(lo) = lo.filter(|l| *l > 0) {
                                s.set("minItems", J::Int(lo));
                            }
                            if let Some(hi) = hi {
                                s.set("maxItems", J::Int(*hi));
                            }
                            return s;
                        }
                        _ => {}
                    }
                }
                // a refinement the mapping does not narrow: the base type's schema, which is never narrower
                self.schema(&Type::Named(base.clone()), lenient)
            }
            Type::Named(n) if n.package.is_empty() && builtin(&n.name) && self.def(&n.name).is_none_or(|d| !fortis_mir::model::is_user_module(&d.module)) => {
                self.builtin(&n.name, &n.args, lenient)
            }
            Type::Named(n) => self.nominal(&n.name, &n.args, lenient),
            // a type no route can carry (E-HTTP-002 refuses it): any value
            _ => J::obj(),
        }
    }

    fn builtin(&mut self, name: &str, args: &[Type], lenient: bool) -> J {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Type::Unknown(String::new()));
        match name {
            "Bool" => J::obj().with("type", J::str("boolean")),
            "Int" | "Int64" | "UInt" | "UInt64" => self.component_builtin(&format!("fortis.{name}")),
            "Duration" => self.component_builtin("fortis.Duration"),
            "Float" | "Float32" => self.component_builtin(&format!("fortis.{name}")),
            n if int_types(n).is_some() => {
                let (lo, hi) = int_types(n).unwrap_or((0, 0));
                integer(lo, hi)
            }
            "Decimal" => J::obj().with("type", J::str("string")).with("pattern", J::str("^-?(0|[1-9][0-9]*)(\\.[0-9]+)?$")).with("x-fortis-type", J::str("Decimal")),
            "String" | "StringView" => J::obj().with("type", J::str("string")),
            "Scalar" => string(Some(1), Some(1)),
            "Bytes" | "BytesView" => bytes(None, None),
            "Timestamp" => J::obj().with("type", J::str("string")).with("format", J::str("date-time")),
            "List" | "ListView" => {
                let items = self.schema(&arg(0), lenient);
                array(items, None, None)
            }
            "Set" => {
                let items = self.schema(&arg(0), lenient);
                array(items, None, None).with("uniqueItems", J::Bool(true))
            }
            "Array" | "FixedList" => {
                let items = self.schema(&arg(0), lenient);
                let n = fortis_types::literals::capacity_value(&arg(1));
                array(items, if name == "Array" { n } else { None }, n)
            }
            "Map" | "OrderedMap" | "FixedMap" => {
                let pair = tuple(vec![self.schema(&arg(0), lenient), self.schema(&arg(1), lenient)]);
                let n = if name == "FixedMap" { fortis_types::literals::capacity_value(&arg(2)) } else { None };
                array(pair, None, n)
            }
            // a form's secret field (Platform 4.1): its text, never shown again
            "Secret" => self.schema(&arg(0), lenient).with("format", J::str("password")),
            _ => J::obj(),
        }
    }

    /// The problem body's component (`Problem`), and a reference to it.
    pub fn problem(&mut self) -> J {
        self.components.entry("Problem".into()).or_insert_with(|| Component { short: "Problem".into(), qualified: "Problem".into(), schema: Some(problem_component()) });
        reference("Problem")
    }

    fn component_builtin(&mut self, name: &str) -> J {
        self.components.entry(name.to_string()).or_insert_with(|| Component { short: name.to_string(), qualified: name.to_string(), schema: builtin_component(name) });
        reference(name)
    }

    /// The identity of a type: its module-qualified name with its arguments.
    fn identity(&self, t: &Type) -> String {
        match t {
            Type::Loan { inner, .. } => self.identity(inner),
            Type::Optional(i) => format!("{}?", self.identity(i)),
            Type::Named(n) => {
                let base = match self.def(&n.name) {
                    Some(d) if fortis_mir::model::is_user_module(&d.module) || !n.package.is_empty() => format!("{}.{}", self.module(&d.module), own_name(&d.name)),
                    _ => n.name.clone(),
                };
                if n.args.is_empty() { base } else { format!("{base}[{}]", n.args.iter().map(|a| self.identity(a)).collect::<Vec<_>>().join(",")) }
            }
            Type::Refined { base, .. } => self.identity(&Type::Named(base.clone())),
            Type::Tuple(items) => format!("({})", items.iter().map(|a| self.identity(a)).collect::<Vec<_>>().join(",")),
            other => format!("{other:?}"),
        }
    }

    /// A type's short name: its own name, its arguments' joined by `_`.
    fn short(&self, t: &Type) -> String {
        match t {
            Type::Loan { inner, .. } => self.short(inner),
            Type::Optional(i) => format!("{}Optional", self.short(i)),
            Type::Named(n) => {
                let own = own_name(&n.name).trim_start_matches('#').to_string();
                std::iter::once(own).chain(n.args.iter().map(|a| self.short(a))).collect::<Vec<_>>().join("_")
            }
            Type::Refined { base, .. } => self.short(&Type::Named(base.clone())),
            Type::Tuple(items) => items.iter().map(|a| self.short(a)).collect::<Vec<_>>().join("_"),
            _ => "Value".into(),
        }
    }

    /// A class, an enum or a newtype the program or the library declares: a reference to its component.
    fn nominal(&mut self, name: &str, args: &[Type], lenient: bool) -> J {
        let Some(def) = self.def(name) else { return J::obj() };
        if PROBLEM_TYPES.contains(&own_name(&def.name)) && !fortis_mir::model::is_user_module(&def.module) {
            return self.problem();
        }
        let t = fortis_types::types::named_args(name, args.to_vec());
        let mut key = self.identity(&t);
        let mut short = self.short(&t);
        let mut qualified = format!("{}.{}", self.module(&def.module), short);
        if lenient {
            key.push_str("-lenient");
            short.push_str("-lenient");
            qualified.push_str("-lenient");
        }
        if !self.components.contains_key(&key) {
            self.components.insert(key.clone(), Component { short, qualified, schema: None });
            let schema = self.component(def, args, lenient);
            if let Some(c) = self.components.get_mut(&key) {
                c.schema = Some(schema);
            }
        }
        reference(&key)
    }

    fn doc(&self, def: &TypeDef, member: Option<&str>) -> Option<String> {
        let docs = self.docs.get(&def.module)?;
        let own = own_name(&def.name);
        match member {
            None => docs.doc("", own),
            Some(m) => docs.doc(own, m),
        }
        .map(str::to_string)
    }

    fn component(&mut self, def: &'p TypeDef, args: &[Type], lenient: bool) -> J {
        let subst: Vec<(String, Type)> = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
        let bind = |t: &Type| substitute(t, &subst);
        let mut s = match &def.kind {
            TypeKind::Class { fields } => {
                let mut members = Vec::new();
                let mut required = Vec::new();
                for f in fields {
                    let ty = bind(&f.ty);
                    let mut fs = self.schema(&ty, lenient);
                    if let Some(d) = self.doc(def, Some(&f.name)) {
                        fs = describe(fs, &d);
                    }
                    members.push((f.name.clone(), fs));
                    if f.default.is_none() && !matches!(fortis_types::types::strip(&ty), Type::Optional(_)) {
                        required.push(f.name.clone());
                    }
                }
                object(members, required)
            }
            TypeKind::Enum { variants } => {
                if variants.iter().all(|v| v.fields.is_empty()) {
                    J::obj().with("type", J::str("string")).with("enum", J::Arr(variants.iter().map(|v| J::str(&v.name)).collect()))
                } else {
                    let mut branches = Vec::new();
                    for v in variants {
                        let mut b = if v.fields.is_empty() {
                            J::obj().with("const", J::str(&v.name))
                        } else {
                            let mut members = vec![("kind".to_string(), J::obj().with("const", J::str(&v.name)))];
                            let mut required = vec!["kind".to_string()];
                            for (n, t) in &v.fields {
                                let ty = bind(t);
                                members.push((n.clone(), self.schema(&ty, lenient)));
                                if !matches!(fortis_types::types::strip(&ty), Type::Optional(_)) {
                                    required.push(n.clone());
                                }
                            }
                            object(members, required)
                        };
                        if let Some(d) = self.doc(def, Some(&v.name)) {
                            b = describe(b, &d);
                        }
                        branches.push(b);
                    }
                    let mut s = J::obj().with("oneOf", J::Arr(branches));
                    if variants.iter().all(|v| !v.fields.is_empty()) {
                        s.set("discriminator", J::obj().with("propertyName", J::str("kind")));
                    }
                    s
                }
            }
            TypeKind::Newtype { repr } => self.schema(&bind(repr), lenient),
            _ => J::obj(),
        };
        if lenient {
            s = open(s);
        }
        if let Some(d) = self.doc(def, None) {
            s = describe(s, &d);
        }
        let shown = format!("{}.{}", self.module(&def.module), own_name(&def.name));
        let shown = if args.is_empty() { shown } else { format!("{shown}[{}]", args.iter().map(|a| self.shown(a)).collect::<Vec<_>>().join(", ")) };
        s.with("x-fortis-type", J::str(shown))
    }

    /// A type as Fortis writes it, nominal types with their modules.
    fn shown(&self, t: &Type) -> String {
        match t {
            Type::Named(n) => {
                let base = match self.def(&n.name) {
                    Some(d) if fortis_mir::model::is_user_module(&d.module) => format!("{}.{}", self.module(&d.module), own_name(&d.name)),
                    _ => own_name(&n.name).to_string(),
                };
                if n.args.is_empty() { base } else { format!("{base}[{}]", n.args.iter().map(|a| self.shown(a)).collect::<Vec<_>>().join(", ")) }
            }
            Type::Optional(i) => format!("{}?", self.shown(i)),
            Type::Loan { inner, .. } => self.shown(inner),
            other => other.to_string(),
        }
    }

    /// The components, each named, and every reference in `doc` and in them rewritten to its name.
    pub fn finish(self, doc: &mut J) -> Vec<(String, J)> {
        // a short name two components share is qualified by each one's module
        let mut count: HashMap<&str, usize> = HashMap::new();
        for c in self.components.values() {
            *count.entry(c.short.as_str()).or_default() += 1;
        }
        let names: HashMap<String, String> = self
            .components
            .iter()
            .map(|(k, c)| (k.clone(), if count.get(c.short.as_str()).copied().unwrap_or(0) > 1 { c.qualified.clone() } else { c.short.clone() }))
            .collect();
        let rename = |j: &mut J| rewrite(j, &names);
        rename(doc);
        let mut out: Vec<(String, J)> = self
            .components
            .into_iter()
            .map(|(k, c)| {
                let mut s = c.schema.unwrap_or_else(J::obj);
                rewrite(&mut s, &names);
                (names.get(&k).cloned().unwrap_or(k), s)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// Whether a prelude name is one of the built-in types the mapping knows.
fn builtin(name: &str) -> bool {
    int_types(name).is_some()
        || matches!(
            name,
            "Bool" | "Duration" | "Float" | "Float32" | "Decimal" | "String" | "StringView" | "Scalar" | "Bytes" | "BytesView" | "Timestamp" | "List" | "ListView" | "Set" | "Array" | "FixedList" | "Map" | "OrderedMap" | "FixedMap" | "Secret"
        )
}

/// A declaration's own name: the link step names a library type the program also declares `Name@module`.
pub fn own_name(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

fn substitute(t: &Type, subst: &[(String, Type)]) -> Type {
    if subst.is_empty() {
        return t.clone();
    }
    match t {
        Type::TypeParam(p) => subst.iter().find(|(n, _)| n == p).map_or_else(|| t.clone(), |(_, a)| a.clone()),
        Type::Named(n) if n.args.is_empty() && n.package.is_empty() && subst.iter().any(|(p, _)| *p == n.name) => subst.iter().find(|(p, _)| *p == n.name).map(|(_, a)| a.clone()).unwrap_or_else(|| t.clone()),
        Type::Named(n) => {
            let mut n = n.clone();
            n.args = n.args.iter().map(|a| substitute(a, subst)).collect();
            Type::Named(n)
        }
        Type::Optional(i) => Type::Optional(Box::new(substitute(i, subst))),
        Type::Tuple(items) => Type::Tuple(items.iter().map(|i| substitute(i, subst)).collect()),
        Type::Record(fields) => Type::Record(fields.iter().map(|(n, f)| (n.clone(), substitute(f, subst))).collect()),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(substitute(inner, subst)), mode: mode.clone(), origin: origin.clone() },
        other => other.clone(),
    }
}

/// A schema with a description, placed first after the reference or type it describes.
pub fn describe(s: J, text: &str) -> J {
    match s {
        J::Obj(mut members) => {
            members.retain(|(k, _)| k != "description");
            let at = members.iter().position(|(k, _)| !matches!(k.as_str(), "$ref" | "type")).unwrap_or(members.len());
            members.insert(at, ("description".to_string(), J::str(text)));
            J::Obj(members)
        }
        other => other,
    }
}

/// The schema with every `additionalProperties: false` removed, at any depth of its own text.
fn open(mut s: J) -> J {
    fn walk(j: &mut J) {
        match j {
            J::Obj(members) => {
                members.retain(|(k, v)| !(k == "additionalProperties" && *v == J::Bool(false)));
                for (_, v) in members.iter_mut() {
                    walk(v);
                }
            }
            J::Arr(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut s);
    s
}

fn rewrite(j: &mut J, names: &HashMap<String, String>) {
    match j {
        J::Obj(members) => {
            for (k, v) in members.iter_mut() {
                if k == "$ref" {
                    if let J::Str(r) = v {
                        if let Some(key) = r.strip_prefix(REF) {
                            if let Some(n) = names.get(key) {
                                *r = format!("{REF}{n}");
                            }
                        }
                    }
                } else {
                    rewrite(v, names);
                }
            }
        }
        J::Arr(items) => items.iter_mut().for_each(|i| rewrite(i, names)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_beyond_the_safe_range_is_a_number_or_a_digit_string() {
        assert_eq!(integer(1, 1000).line(), "{\"type\": \"integer\", \"minimum\": 1, \"maximum\": 1000}");
        let wide = integer(1, (1i128 << 63) - 1);
        assert_eq!(wide.get("x-fortis-integer").unwrap().line(), "{\"minimum\": \"1\", \"maximum\": \"9223372036854775807\"}");
        let J::Arr(branches) = wide.get("oneOf").unwrap() else { panic!() };
        assert_eq!(branches[0].get("maximum"), Some(&J::Int(SAFE)));
        assert_eq!(branches[1].get("pattern"), Some(&J::str(DIGITS)));
    }

    #[test]
    fn a_bytes_length_bounds_its_base64url_text() {
        assert_eq!((0..7).map(base64_length).collect::<Vec<_>>(), vec![0, 2, 3, 4, 6, 7, 8]);
        let b = bytes(Some(1), Some(3));
        assert_eq!(b.get("minLength"), Some(&J::Int(2)));
        assert_eq!(b.get("maxLength"), Some(&J::Int(4)));
    }

    #[test]
    fn a_lenient_copy_admits_unknown_members_at_any_depth() {
        let inner = object(vec![("a".into(), J::obj())], vec!["a".into()]);
        let outer = object(vec![("b".into(), inner)], vec![]);
        assert!(!open(outer).line().contains("additionalProperties"));
    }
}
