//! The published diagnostic schema is the validation source for both toolchains (X-810).
use crate::{Class, Json};
use std::sync::OnceLock;

fn schema() -> &'static Json {
    static SCHEMA: OnceLock<Json> = OnceLock::new();
    SCHEMA.get_or_init(|| Json::parse(include_str!("../../../../reference/schemas/diagnostic.schema.json")).expect("published diagnostic schema"))
}

fn at<'a>(mut value: &'a Json, keys: &[&str]) -> Option<&'a Json> {
    for key in keys { value = value.get(key)?; }
    Some(value)
}

pub(crate) fn classes() -> Vec<Class> {
    let Json::Obj(metadata) = schema().get("x-fortis-classes").unwrap() else { panic!("class metadata") };
    let branches = schema().get("allOf").unwrap().as_arr().unwrap();
    // The schema and these fixed-size index slices live for the process, preserving Class's static API.
    let strings = |value: &'static Json| -> &'static [&'static str] {
        Box::leak(value.as_arr().unwrap().iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>().into_boxed_slice())
    };
    metadata.iter().map(|(name, row)| {
        let fields = branches.iter().find_map(|branch| {
            (at(branch, &["if", "properties", "class", "const"]).and_then(Json::as_str) == Some(name.as_str()))
                .then(|| at(branch, &["then", "properties", "fields", "required"])) .flatten()
        }).expect("class fields");
        Class { name, prefixes: strings(row.get("prefixes").unwrap()), fields: strings(fields), correction: row.get("correction") != Some(&Json::Null) }
    }).collect()
}

/// The two patterns used by the schema. Unknown patterns fail loudly, never silently accept data.
fn matches_pattern(pattern: &str, text: &str) -> bool {
    let parts: Vec<_> = text.split('-').collect();
    let upper = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_uppercase());
    let digits = |s: &str, n| s.len() == n && s.bytes().all(|c| c.is_ascii_digit());
    match pattern {
        "^[EW]-[A-Z]{2,4}-[0-9]{3}$" => parts.len() == 3 && matches!(parts[0], "E" | "W") && (2..=4).contains(&parts[1].len()) && upper(parts[1]) && digits(parts[2], 3),
        "^(LANG|PLAT|PROG)-[A-Z0-9]+-[0-9]{2}$|^-$" => text == "-" || (parts.len() == 3 && matches!(parts[0], "LANG" | "PLAT" | "PROG") && !parts[1].is_empty() && parts[1].bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) && digits(parts[2], 2)),
        _ => panic!("unsupported diagnostic schema pattern: {pattern}"),
    }
}

fn errors(value: &Json, rule: &Json, path: &str) -> Vec<String> {
    let mut out = vec![];
    if let Some(kind) = rule.get("type").and_then(Json::as_str) {
        let valid = match kind {
            "object" => matches!(value, Json::Obj(_)),
            "array" => matches!(value, Json::Arr(_)),
            "string" => matches!(value, Json::Str(_)),
            "integer" => matches!(value, Json::Int(_)),
            "boolean" => matches!(value, Json::Bool(_)),
            _ => panic!("unsupported diagnostic schema type: {kind}"),
        };
        if !valid { return vec![format!("{path}: expected {kind}")]; }
    }
    if rule.get("const").is_some_and(|constant| constant != value) { out.push(format!("{path}: wrong constant")); }
    if rule.get("enum").and_then(Json::as_arr).is_some_and(|values| !values.contains(value)) { out.push(format!("{path}: value outside enum")); }
    if let (Some(value), Some(minimum)) = (value.as_i64(), rule.get("minimum").and_then(Json::as_i64)) {
        if value < minimum { out.push(format!("{path}: below minimum")); }
    }
    if let (Some(text), Some(pattern)) = (value.as_str(), rule.get("pattern").and_then(Json::as_str)) {
        if !matches_pattern(pattern, text) { out.push(format!("{path}: pattern mismatch")); }
    }
    if let Json::Obj(object) = value {
        if let Some(required) = rule.get("required").and_then(Json::as_arr) {
            for key in required {
                let key = key.as_str().unwrap();
                if !object.contains_key(key) { out.push(format!("{path}: missing {key}")); }
            }
        }
        if let Some(Json::Obj(properties)) = rule.get("properties") {
            for (key, child) in properties {
                if let Some(value) = object.get(key) { out.extend(errors(value, child, &format!("{path}.{key}"))); }
            }
        }
    }
    if let Json::Arr(values) = value {
        if values.len() < rule.get("minItems").and_then(Json::as_i64).unwrap_or(0) as usize { out.push(format!("{path}: too few items")); }
        if let Some(items) = rule.get("items") {
            for (i, value) in values.iter().enumerate() { out.extend(errors(value, items, &format!("{path}[{i}]"))); }
        }
    }
    if let Some(all) = rule.get("allOf").and_then(Json::as_arr) {
        for child in all { out.extend(errors(value, child, path)); }
    }
    if rule.get("if").is_some_and(|condition| errors(value, condition, path).is_empty()) {
        if let Some(then) = rule.get("then") { out.extend(errors(value, then, path)); }
    }
    if rule.get("not").is_some_and(|excluded| errors(value, excluded, path).is_empty()) { out.push(format!("{path}: forbidden field combination")); }
    out
}

pub fn validate_json(value: &Json) -> Vec<String> {
    if value.get("kind").and_then(Json::as_str) == Some("coverage") { return validate_coverage(value); }
    if matches!(value.get("kind").and_then(Json::as_str), Some("guarantee" | "diff-summary")) { return validate_review(value); }
    let mut out = errors(value, schema(), "$");
    let class = value.get("code").and_then(Json::as_str).and_then(crate::class_of);
    if class.is_none() || value.get("class").and_then(Json::as_str) != class.map(|c| c.name) {
        out.push("code does not belong to the written class".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schema_uses_the_supported_vocabulary() {
        fn visit(rule: &Json) {
            let Json::Obj(object) = rule else { panic!("schema object") };
            for key in object.keys() {
                assert!(["$schema", "$id", "title", "description", "type", "required", "properties", "enum", "pattern", "minimum", "minItems", "items", "allOf", "if", "then", "not", "const", "default", "x-fortis-classes"].contains(&key.as_str()), "unsupported keyword {key}");
            }
            if let Some(Json::Obj(properties)) = rule.get("properties") { for child in properties.values() { visit(child); } }
            if let Some(children) = rule.get("allOf").and_then(Json::as_arr) { for child in children { visit(child); } }
            for key in ["items", "if", "then", "not"] { if let Some(child) = rule.get(key) { visit(child); } }
        }
        visit(schema());
        let names = at(schema(), &["properties", "class", "enum"]).unwrap().as_arr().unwrap();
        assert_eq!(names.len(), crate::CLASSES.len());
        assert!(crate::CLASSES.iter().all(|c| names.contains(&Json::str(c.name))));
    }
}

pub fn validate_coverage(value: &Json) -> Vec<String> {
    static SCHEMA: OnceLock<Json> = OnceLock::new();
    let schema = SCHEMA.get_or_init(|| Json::parse(include_str!("../../../../reference/schemas/coverage.schema.json")).unwrap());
    let mut out = errors(value, schema, "$");
    for key in ["lines", "branches", "failures"] {
        if let Some(c) = value.get(key) {
            if let (Some(h),Some(t)) = (c.get("hit").and_then(Json::as_i64),c.get("total").and_then(Json::as_i64)) {
                if h>t {out.push(format!("{key}: hits exceed total"));}
            }
        }
    }
    out
}

/// The rule nodes of `rule` that apply to `value`: the rule itself, its `allOf` members, and the `then` of each `if`
/// that `value` meets, at every depth of that nesting.
fn applicable<'a>(value: &Json, rule: &'a Json, out: &mut Vec<&'a Json>) {
    out.push(rule);
    if let Some(all) = rule.get("allOf").and_then(Json::as_arr) {
        for child in all { applicable(value, child, out); }
    }
    if let (Some(condition), Some(then)) = (rule.get("if"), rule.get("then")) {
        if errors(value, condition, "$").is_empty() { applicable(value, then, out); }
    }
}

/// `value` under `rules` with each field at the `default` its rules publish left out (`short`), or with each field
/// they give a default that `value` lacks put back (`!short`), at every depth: conformance/tools/diagnostics.py's
/// `defaults`.
fn defaults(value: &Json, rules: &[&Json], short: bool) -> Json {
    let Json::Obj(object) = value else { return value.clone() };
    let mut nodes = Vec::new();
    for rule in rules { applicable(value, rule, &mut nodes); }
    let children = |key: &str| -> Vec<&Json> { nodes.iter().filter_map(|n| n.get("properties").and_then(|p| p.get(key))).collect() };
    let mut out = std::collections::BTreeMap::new();
    for (key, v) in object {
        let subs = children(key);
        if short && subs.iter().any(|s| s.get("default") == Some(v)) { continue; }
        out.insert(key.clone(), defaults(v, &subs, short));
    }
    if !short {
        for node in &nodes {
            if let Some(Json::Obj(properties)) = node.get("properties") {
                for (key, child) in properties {
                    if let Some(default) = child.get("default") { out.entry(key.clone()).or_insert_with(|| default.clone()); }
                }
            }
        }
    }
    Json::Obj(out)
}

/// A diagnostic record in its short form (`check --format json --short`): each field at the default that
/// reference/schemas/diagnostic.schema.json publishes for it is left out. A record of another kind is unchanged.
pub fn short(value: &Json) -> Json {
    if value.get("kind").is_some() { return value.clone(); }
    defaults(value, &[schema()], true)
}

/// A short diagnostic record made whole again: each field the schema gives a default that the record lacks is put
/// back, so `filled(&short(r)) == r` for every record (`short`).
pub fn filled(value: &Json) -> Json {
    if value.get("kind").is_some() { return value.clone(); }
    defaults(value, &[schema()], false)
}

pub(crate) fn review_schema() -> &'static Json {
    static SCHEMA: OnceLock<Json> = OnceLock::new();
    SCHEMA.get_or_init(|| Json::parse(include_str!("../../../../reference/schemas/review.schema.json")).expect("published review schema"))
}

/// A record of the guarantee diff (`guarantee` or `diff-summary`; v0.9 R3, PROG-PRD-03) against
/// reference/schemas/review.schema.json, the contract conformance/tools/diagnostics.py's `validate_review` reads too.
pub fn validate_review(value: &Json) -> Vec<String> {
    errors(value, review_schema(), "$")
}

#[cfg(test)]
mod review_tests {
    use super::*;

    /// The review schema keeps to the vocabulary both evaluators implement: a keyword outside it would be ignored by
    /// one of them, or make this one panic (`errors`).
    #[test]
    fn review_schema_uses_the_supported_vocabulary() {
        fn visit(rule: &Json) {
            let Json::Obj(object) = rule else { panic!("schema object") };
            for key in object.keys() {
                assert!(["$schema", "$id", "title", "description", "type", "required", "properties", "enum", "minimum", "items", "allOf", "if", "then", "const"].contains(&key.as_str()), "unsupported keyword {key}");
            }
            if let Some(Json::Obj(properties)) = rule.get("properties") { for child in properties.values() { visit(child); } }
            if let Some(children) = rule.get("allOf").and_then(Json::as_arr) { for child in children { visit(child); } }
            for key in ["items", "if", "then"] { if let Some(child) = rule.get(key) { visit(child); } }
        }
        visit(review_schema());
    }
}
