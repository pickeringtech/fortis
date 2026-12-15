//! Opt-in hexagonal architecture (LR 4.7), checked on the resolved package graph and typed bodies.
use crate::decls::DeclChecker;
use crate::typer::Typer;
use crate::types::Type;
use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};
use fortis_names::project::MValue;
use fortis_names::resolve::PackageSet;
use fortis_syntax::view::N;
use std::collections::{BTreeMap, BTreeSet};

pub const LAYERS: [&str; 3] = ["domain", "application", "adapters"];
const CORE: [&str; 10] = [
    "collections",
    "config",
    "host",
    "money",
    "numeric",
    "prelude",
    "regex",
    "security",
    "text",
    "time",
];
pub type Policy = BTreeMap<String, String>;

pub fn matches(prefix: &str, module: &str) -> bool {
    module == prefix
        || module
            .strip_prefix(prefix)
            .is_some_and(|s| s.starts_with('.'))
}
fn unquote(s: &str) -> String {
    s.trim().trim_matches(['\'', '"']).to_string()
}

pub fn block(raw: &MValue) -> Result<BTreeMap<String, Vec<String>>, String> {
    let pairs = match raw {
        MValue::Map(pairs) => pairs.clone(),
        MValue::Str(s) if s.starts_with('{') => fortis_names::project::architecture_pairs(s)?,
        _ => return Err("unknown architecture key or malformed block".into()),
    };
    if pairs
        .iter()
        .any(|(k, _)| k != "style" && !LAYERS.contains(&k.as_str()))
    {
        return Err("unknown architecture key or malformed block".into());
    }
    if pairs
        .iter()
        .find(|(k, _)| k == "style")
        .map(|(_, v)| unquote(v))
        .as_deref()
        != Some("hexagonal")
    {
        return Err("unknown architecture style; expected hexagonal".into());
    }
    let mut out = BTreeMap::new();
    for layer in LAYERS {
        let value = pairs
            .iter()
            .find(|(k, _)| k == layer)
            .map(|(_, v)| v.trim())
            .unwrap_or("[]");
        out.insert(
            layer.to_string(),
            fortis_names::project::architecture_parts(value, '[')?
                .into_iter()
                .map(unquote)
                .collect(),
        );
    }
    Ok(out)
}

pub fn import_code(layer: &str, target: &str) -> &'static str {
    if layer != "domain" && layer != "application" {
        return "";
    }
    if target == "adapters" || target == "root" || (layer == "domain" && target == "application") {
        return "E-ARC-001";
    }
    if target.starts_with("fortis.")
        && !CORE.iter().any(|c| matches(&format!("fortis.{c}"), target))
    {
        return "E-ARC-002";
    }
    ""
}
fn record(
    code: &str,
    module: &str,
    layer: &str,
    subject: &str,
    file: &str,
    line: usize,
    col: usize,
) -> Record {
    let correction = match code {
        "E-ARC-001" => "Dependencies point inward: move this dependency into an adapter, and depend on a port the domain declares.",
        "E-ARC-002" => "Reach the database through a port, such as an interface the domain declares, and implement it in an adapter.",
        "E-ARC-003" => "Move this access into an adapter that implements a port.",
        _ => "Use the hexagonal style and assign each source module to exactly one layer, leaving the entry as the root and tests outside the layers.",
    };
    Record::new(
        code,
        format!("{module} ({layer}): {subject}. {correction}"),
        "LANG-04-07",
        &fortis_names::resolve::rel(std::path::Path::new(file)),
        line,
        col,
        Json::obj(vec![
            ("module", Json::str(module)),
            ("layer", Json::str(layer)),
            ("subject", Json::str(subject)),
            ("rule", Json::str(code)),
        ]),
    )
}

pub fn policies(ps: &PackageSet) -> (Vec<Policy>, Vec<Record>) {
    let mut policies = Vec::new();
    let mut records = Vec::new();
    for (pi, (_, owner)) in ps.packages.iter().enumerate() {
        let Some(raw) = &owner.architecture else {
            continue;
        };
        let file = shown(owner.dir.join("project.yaml"));
        let mut bad = |module: &str, layer: &str, subject: &str| {
            records.push(record("E-ARC-004", module, layer, subject, &file, 1, 1))
        };
        let config = match block(raw) {
            Ok(c) => c,
            Err(e) => {
                bad(&owner.name, "architecture", &e);
                continue;
            }
        };
        let mut visible = ps.visible_packages(pi);
        if !visible.iter().any(|(_, i)| *i == pi) {
            visible.push((owner.name.clone(), pi));
        }
        let mut modules = BTreeMap::new();
        for (_, qi) in visible {
            let p = &ps.packages[qi].1;
            for (path, m) in &p.modules {
                if !p.is_test_path(path) {
                    modules.insert(format!("{}.{path}", p.name), (qi, m));
                }
            }
        }
        let root = owner
            .entry
            .as_ref()
            .map(|e| format!("{}.{e}", owner.name))
            .unwrap_or_default();
        let mut assignment = Policy::new();
        for layer in LAYERS {
            for prefix in &config[layer] {
                let found: Vec<_> = modules
                    .keys()
                    .filter(|n| matches(prefix, n))
                    .cloned()
                    .collect();
                if found.is_empty() {
                    bad(prefix, layer, &format!("prefix {prefix} matches no module"));
                }
                for name in found {
                    if name == root {
                        bad(&name, layer, "entry module is inside a layer");
                    }
                    if assignment.get(&name).is_some_and(|l| l != layer) {
                        bad(&name, layer, "module is in two layers");
                    }
                    assignment.insert(name, layer.into());
                }
            }
        }
        for (name, (qi, _)) in &modules {
            if *qi == pi && *name != root && !assignment.contains_key(name) {
                bad(name, "architecture", "source module is in no layer");
            }
        }
        if !root.is_empty() {
            assignment.insert(root, "root".into());
        }
        let mut pending: Vec<_> = assignment.iter().filter_map(|(n, l)| {
            modules.get(n).map(|(qi, m)| (n.clone(), l.clone(), *qi, *m))
        }).collect();
        let mut visited = BTreeSet::new();
        while let Some((name, layer, qi, m)) = pending.pop() {
            if !visited.insert((m.file.clone(), layer.clone())) { continue; }
            for imp in m.imports() {
                let mut target = imp.path.join(".");
                // Resolve each hop from its own package, including transitive dependencies and root imports.
                let imported = ps.visible_packages(qi).into_iter()
                    .filter(|(pname, _)| matches(pname, &target))
                    .max_by_key(|(pname, _)| pname.len())
                    .and_then(|(pname, ti)| {
                        let dep = &ps.packages[ti].1;
                        let path = target.strip_prefix(&format!("{pname}."))
                            .or_else(|| dep.root.as_deref())?;
                        if dep.is_test_path(path) { return None; }
                        dep.modules.get(path).map(|module| (format!("{pname}.{path}"), ti, module))
                    });
                if let Some((resolved, _, _)) = &imported {
                    target = resolved.clone();
                }
                let code = import_code(
                    &layer,
                    assignment
                        .get(&target)
                        .map(String::as_str)
                        .unwrap_or(&target),
                );
                if !code.is_empty() {
                    records.push(record(
                        code,
                        &name,
                        &layer,
                        &format!("import {target}"),
                        &shown(&m.file),
                        imp.token.line,
                        imp.token.col,
                    ));
                } else if (layer == "domain" || layer == "application") && !assignment.contains_key(&target) {
                    if let Some((target, ti, module)) = imported {
                        pending.push((target, layer.clone(), ti, module));
                    }
                }
            }
        }
        policies.push(assignment);
    }
    (policies, records)
}

pub fn authority(dc: &DeclChecker<'_>, t: &Type, bounded: &BTreeSet<String>) -> bool {
    fn walk(
        dc: &DeclChecker<'_>,
        t: &Type,
        bounded: &BTreeSet<String>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        if !seen.insert(format!("{t:?}")) {
            return false;
        }
        match t {
            Type::TypeParam(n) => bounded.contains(n),
            Type::Optional(t) | Type::Loan { inner: t, .. } => walk(dc, t, bounded, seen),
            Type::Refined { base, .. } | Type::Dynamic(base) => {
                walk(dc, &base.as_type(), bounded, seen)
            }
            Type::Tuple(ts) => ts.iter().any(|t| walk(dc, t, bounded, seen)),
            Type::Record(ts) => ts.iter().any(|(_, t)| walk(dc, t, bounded, seen)),
            Type::Fn { params, ret, .. } => params
                .iter()
                .chain(std::iter::once(ret.as_ref()))
                .any(|t| walk(dc, t, bounded, seen)),
            Type::Named(n) => {
                if n.args.iter().any(|t| walk(dc, t, bounded, seen)) {
                    return true;
                }
                let Some(d) = dc.resolve_type(t, None) else {
                    return false;
                };
                if n.interface_key() == "Authority" || dc.implements_core_authority(&d) {
                    return true;
                }
                if !seen.insert(format!("decl:{}:{}", d.module, d.name)) {
                    return false;
                }
                let sub = dc.type_substitution(&d, t);
                let found = d
                    .fields
                    .values()
                    .map(|f| &f.0)
                    .chain(d.variants.values().flat_map(|fs| fs.iter().map(|f| &f.1)))
                    .chain(d.alias.iter())
                    .any(|t| walk(dc, &dc.subst(t, &sub), bounded, seen));
                found
            }
            _ => false,
        }
    }
    walk(dc, t, bounded, &mut BTreeSet::new())
}

pub fn check_module(ty: &mut Typer<'_>, module: &str, policies: &[Policy]) -> Vec<Record> {
    let layers: BTreeSet<_> = policies
        .iter()
        .filter_map(|p| p.get(module))
        .filter(|l| *l == "domain" || *l == "application")
        .cloned()
        .collect();
    if policies.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    let mut decls: Vec<_> = ty
        .dc
        .table
        .decls
        .values()
        .filter(|d| d.module == module)
        .cloned()
        .collect();
    for (iface, target, home, node) in ty.dc.table.implement_blocks.clone() {
        if home != module {
            continue;
        }
        let mut d = crate::decls::Decl::new(
            "implement",
            &format!("implement {} for {}", iface.show(), target.show()),
            false,
            module,
            "",
        );
        d.node = Some(node);
        for member in node.child_nodes("implementMember") {
            if let Some(head) = member.find("methodHead") {
                let sig = ty.dc.signature(head, true, member.find("funcBody"));
                d.methods.insert(&sig.name.clone(), sig);
            }
        }
        decls.push(std::rc::Rc::new(d));
    }
    for d in decls {
        let Some(node) = d.node else { continue };
        let mut bounded: BTreeSet<_> = d
            .where_
            .iter()
            .filter(|(_, i)| authority(&ty.dc, &i.as_type(), &BTreeSet::new()))
            .map(|(n, _)| n.clone())
            .collect();
        let mut types: Vec<_> = d
            .fields
            .values()
            .map(|f| f.0.clone())
            .chain(d.constants.values().cloned())
            .chain(d.payload.values().cloned())
            .chain(
                d.variants
                    .values()
                    .flat_map(|fs| fs.iter().map(|f| f.1.clone())),
            )
            .chain(d.alias.iter().cloned())
            .collect();
        // an aspect takes its parameters and what it `needs` (D-1412)
        if let Some(a) = &d.aspect {
            types.extend(a.params.iter().map(|p| p.1.clone()).chain(a.needs.iter().map(|n| n.1.clone())));
            types.extend(a.after.iter().map(|p| p.1.clone()).chain(a.on_failure.iter().map(|p| p.1.clone())));
        }
        for sig in d.sig.iter().chain(d.methods.values()) {
            types.extend(sig.params.iter().map(|p| p.1.clone()));
            types.push(sig.ret.clone());
            bounded.extend(
                sig.where_
                    .iter()
                    .filter(|(_, i)| authority(&ty.dc, &i.as_type(), &BTreeSet::new()))
                    .map(|(n, _)| n.clone()),
            );
        }
        fn walk<'a>(ty: &mut Typer<'a>, node: N<'a>, types: &mut Vec<Type>) {
            if node.name() == "testDecl" {
                return;
            }
            if let Some(t) = ty.node_types.as_ref().and_then(|ts| ts.get(&node.id())) {
                types.push(t.clone());
            }
            for child in node.kids().into_iter().filter_map(|c| c.node()) {
                walk(ty, child, types);
            }
        }
        walk(ty, node, &mut types);
        let mut uses = BTreeSet::new();
        let call_bounded: BTreeSet<_> = d
            .where_
            .iter()
            .chain(d.sig.iter().flat_map(|s| s.where_.iter()))
            .filter(|(_, i)| authority(&ty.dc, &i.as_type(), &BTreeSet::new()))
            .map(|(n, _)| n.clone())
            .collect();
        let caller = (
            module.to_string(),
            if d.kind == "func" {
                format!("function {}", d.name)
            } else {
                format!("type {}", d.name)
            },
        );
        if let Some(tok) = node.tokens().first() {
            for sig in d.methods.values() {
                let method_bounded: BTreeSet<_> = d
                    .where_
                    .iter()
                    .chain(sig.where_.iter())
                    .filter(|(_, i)| authority(&ty.dc, &i.as_type(), &BTreeSet::new()))
                    .map(|(n, _)| n.clone())
                    .collect();
                let mut method_types: Vec<_> = sig
                    .params
                    .iter()
                    .map(|p| p.1.clone())
                    .chain(std::iter::once(sig.ret.clone()))
                    .collect();
                if let Some(body) = sig.body {
                    body_types(ty, body, &mut method_types);
                }
                let caller = (
                    module.to_string(),
                    format!("method {}.{}", d.name, sig.name),
                );
                for t in method_types {
                    inner_type_uses(
                        &ty.dc,
                        &t,
                        policies,
                        &mut BTreeSet::new(),
                        &mut uses,
                        &caller,
                        tok,
                        &mut ty.architecture_calls,
                        &method_bounded,
                    );
                }
            }
            for t in &types {
                inner_type_uses(
                    &ty.dc,
                    t,
                    policies,
                    &mut BTreeSet::new(),
                    &mut uses,
                    &caller,
                    tok,
                    &mut ty.architecture_calls,
                    &call_bounded,
                );
            }
        }
        if let Some(tok) = node.tokens().first() {
            for (target, layer, name) in uses {
                out.push(record(
                    "E-ARC-003",
                    &target,
                    &layer,
                    &format!(
                        "declaration {name} instantiated with authority in {module}.{}",
                        d.name
                    ),
                    &ty.dc.file,
                    tok.line,
                    tok.col,
                ));
            }
        }
        if types.iter().any(|t| authority(&ty.dc, t, &bounded)) {
            if let Some(tok) = node.tokens().first() {
                for layer in &layers {
                    out.push(record(
                        "E-ARC-003",
                        module,
                        layer,
                        &format!("declaration {} contains authority", d.name),
                        &ty.dc.file,
                        tok.line,
                        tok.col,
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dynamic_substitution_preserves_interface_identity() {
        use crate::types::*;
        let parsed = fortis_syntax::parse_module("func main() {}").unwrap();
        crate::check::check_parsed_typed(&parsed, "subst.ft", |ty, _| {
            let mut n = nt("Box");
            n.args = vec![Type::TypeParam("T".into())];
            n.package = "pkg@1".into(); n.origin = "pkg.api".into();
            let input = Type::Dynamic(n.clone());
            n.args = vec![named("Int")];
            assert_eq!(ty.dc.subst(&input, &[("T".into(), named("Int"))].into_iter().collect()), Type::Dynamic(n));
            assert_eq!(ty.dc.subst(&input, &[("Box".into(), named("Int"))].into_iter().collect()), input);
        });
    }

    #[test]
    fn flow_manifest_cases() {
        let rows = Json::parse(include_str!("../../../../tests/cases/architecture/manifest.json")).unwrap();
        let dir = std::env::temp_dir().join(format!("fortis-g2-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.yaml");
        for row in rows.as_arr().unwrap() {
            let raw = row.get("input").unwrap().get("block").unwrap().as_str().unwrap();
            std::fs::write(&path, format!("name: shop\nversion: 1.0.0\narchitecture: {raw}\n")).unwrap();
            let code = match fortis_names::project::read_manifest(&path) {
                Err(_) => "E-NAM-001",
                Ok(m) => match block(&m.iter().find(|(k, _)| k == "architecture").unwrap().1) {
                    Err(_) => "E-ARC-004",
                    Ok(config) => {
                        if let Some(domain) = row.get("expect").unwrap().get("domain") {
                            let want: Vec<_> = domain.as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                            assert_eq!(config["domain"], want, "{row:?}");
                        }
                        ""
                    }
                },
            };
            assert_eq!(code, row.get("expect").unwrap().get("code").unwrap().as_str().unwrap(), "{row:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dynamic_type_positions() {
        let rows = Json::parse(include_str!("../../../../tests/cases/architecture/dynamic.json")).unwrap();
        for row in rows.as_arr().unwrap() {
            let parsed = fortis_syntax::parse_module(row.get("input").unwrap().get("source").unwrap().as_str().unwrap()).unwrap();
            let (records, _) = crate::check::check_parsed_typed(&parsed, "dynamic.ft", |_, _| ());
            let errors: Vec<_> = records.iter().filter(|r| r.severity == "error").collect();
            let code = row.get("expect").unwrap().get("code").unwrap().as_str().unwrap();
            assert!(if code.is_empty() { errors.is_empty() } else { errors.iter().any(|r| r.code == code) }, "{row:?}: {errors:?}");
            assert!(!errors.iter().any(|r| r.code == "E-NAM-001"), "{row:?}: {errors:?}");
        }
    }

    #[test]
    fn tparams_every_type_form() {
        use crate::types::*;
        let t = Type::TypeParam("T".into());
        let mut n = nt("Box"); n.args = vec![t.clone()];
        let forms = vec![t.clone(), Type::Named(n.clone()), Type::Dynamic(n.clone()), optional(t.clone()),
            Type::Loan { inner: Box::new(t.clone()), mode: "alias".into(), origin: "x".into() },
            Type::Refined { base: n, lo: None, hi: None, kind: "range".into() },
            Type::Tuple(vec![t.clone()]), Type::Record(vec![("item".into(), t.clone())]),
            Type::Fn { params: vec![t.clone()], ret: Box::new(t), kind: "fn".into(), modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![], param_modes: vec![], failures: None, deferred: Default::default() }];
        for form in forms { assert_eq!(Typer::tparams_of(&form), ["T".to_string()].into_iter().collect(), "{form:?}"); }
        assert!(Typer::tparams_of(&named("Int")).is_empty());
        assert!(Typer::tparams_of(&unknown("test")).is_empty());
    }

    #[test]
    fn diagnostic_path_is_relative() {
        let path = fortis_names::library::repo_root().join("conformance/packages/architecture.domain-kit/src/domain.ft");
        let r = record("E-ARC-002", "shop.domain", "domain", "import fortis.data", &path.display().to_string(), 3, 8);
        assert_eq!(r.file, "conformance/packages/architecture.domain-kit/src/domain.ft");
    }

    #[test]
    fn lambda_parameter_contexts() {
        let rows = Json::parse(include_str!("../../../../tests/cases/architecture/lambdas.json")).unwrap();
        for row in rows.as_arr().unwrap() {
            let parsed = fortis_syntax::parse_module(row.get("input").unwrap().get("source").unwrap().as_str().unwrap()).unwrap();
            let (records, _) = crate::check::check_parsed_typed(&parsed, "lambda.ft", |_, _| ());
            let errors: Vec<_> = records.iter().filter(|r| r.severity == "error").collect();
            assert_eq!(errors.is_empty(), row.get("expect").unwrap().get("accepted").unwrap().as_bool().unwrap(), "{row:?}: {errors:?}");
            if !errors.is_empty() {
                assert!(errors.iter().any(|r| r.code == "E-TYP-040" && r.fields.get("actual_type").and_then(Json::as_str) == Some("uninferred lambda parameter")), "{errors:?}");
            }
        }
    }

    #[test]
    fn named_authorities_only() {
        let parsed = fortis_syntax::parse_module("import fortis.host { Console }\nclass Holder { export console: Shared[Console] }\nfunc hold(value: Holder?) {}").unwrap();
        let (records, found) = crate::check::check_parsed_typed(&parsed, "holds.ft", |ty, _| {
            let d = ty.dc.table.get("hold").unwrap();
            let mut names = BTreeSet::new();
            authority_names(&ty.dc, &d.sig.as_ref().unwrap().params[0].1, &mut BTreeSet::new(), &mut names);
            names
        });
        assert!(!records.iter().any(|r| r.severity == "error"), "{records:?}");
        assert_eq!(found, ["Console".to_string()].into_iter().collect());
    }

    #[test]
    fn shared_import_rules() {
        let rows = Json::parse(include_str!(
            "../../../../tests/cases/architecture/rules.json"
        ))
        .unwrap();
        for row in rows.as_arr().unwrap() {
            assert_eq!(
                import_code(
                    row.get("input")
                        .unwrap()
                        .get("layer")
                        .unwrap()
                        .as_str()
                        .unwrap(),
                    row.get("input")
                        .unwrap()
                        .get("target")
                        .unwrap()
                        .as_str()
                        .unwrap()
                ),
                row.get("expect")
                    .unwrap()
                    .get("code")
                    .unwrap()
                    .as_str()
                    .unwrap()
            );
        }
    }
    #[test]
    fn shared_authority_cases() {
        let rows = Json::parse(include_str!(
            "../../../../tests/cases/architecture/authority.json"
        ))
        .unwrap();
        for row in rows.as_arr().unwrap() {
            let name = row.get("name").unwrap().as_str().unwrap();
            let parsed = fortis_syntax::parse_module(
                row.get("input")
                    .unwrap()
                    .get("source")
                    .unwrap()
                    .as_str()
                    .unwrap(),
            )
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let (records, found) =
                crate::check::check_parsed_typed(&parsed, "architecture.ft", |ty, _| {
                    check_module(
                        ty,
                        "main",
                        &[[("main".into(), "domain".into())].into_iter().collect()],
                    )
                });
            assert!(
                !records.iter().any(|r| r.severity == "error"),
                "{name}: {records:?}"
            );
            assert_eq!(
                !found.is_empty(),
                row.get("expect")
                    .unwrap()
                    .get("authority")
                    .unwrap()
                    .as_bool()
                    .unwrap(),
                "{name}: {found:?}"
            );
            if let Some(subject) = row
                .get("expect")
                .unwrap()
                .get("subject")
                .and_then(Json::as_str)
            {
                assert!(
                    found
                        .iter()
                        .any(|r| r.message.contains(&format!("declaration {subject} "))),
                    "{name}: {found:?}"
                );
            }
        }
    }
    #[test]
    fn package_policies_and_view() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/packages");
        for path in std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("architecture.")
            })
        {
            let Ok(text) = std::fs::read_to_string(path.join("expect.json")) else {
                continue;
            };
            let ex = Json::parse(&text).unwrap();
            let records = crate::check::check_package_dir(&path, &root);
            let errors: Vec<_> = records.iter().filter(|r| r.severity == "error").collect();
            if ex.get("verdict").unwrap().as_str() == Some("reject") {
                assert!(
                    errors
                        .iter()
                        .any(|r| Some(r.code.as_str()) == ex.get("code").unwrap().as_str()),
                    "{}: {records:?}",
                    path.display()
                );
                assert!(
                    errors.iter().all(|r| r.code.starts_with("E-ARC") || Some(r.code.as_str()) == ex.get("code").unwrap().as_str()),
                    "{}: {records:?}",
                    path.display()
                );
            } else {
                assert!(errors.is_empty(), "{}: {records:?}", path.display());
            }
            if let Ok(expected) = std::fs::read_to_string(path.join("view.txt")) {
                let mut ps = PackageSet::load(&path, &root).unwrap();
                assert_eq!(view(&mut ps).unwrap(), expected, "{}", path.display());
            }
        }
        let mut ps = PackageSet::load(&root.join("architecture.accepted"), &root).unwrap();
        assert_eq!(
            view(&mut ps).unwrap(),
            std::fs::read_to_string(root.join("architecture.accepted/view.txt")).unwrap()
        );
        let mut ps = PackageSet::load(&root.join("architecture.no-block"), &root).unwrap();
        assert!(view(&mut ps).unwrap_err()[0]
            .message
            .contains("no architecture block"));
    }
    #[test]
    fn prefix_boundary() {
        assert!(matches("shop.domain", "shop.domain.orders"));
        assert!(matches("shop.domain", "shop.domain"));
        assert!(!matches("shop.domain", "shop.domainish"));
    }
    #[test]
    fn manifest_forms() {
        let a = block(&MValue::Str(
            "{ style: hexagonal, domain: [shop.domain], application: [], adapters: [] }".into(),
        ))
        .unwrap();
        assert_eq!(a["domain"], vec!["shop.domain"]);
        for raw in [
            "hexagonal",
            "{style: onion}",
            "{style: hexagonal, domain: shop.domain}",
            "{style: hexagonal, extra: []}",
        ] {
            assert!(block(&MValue::Str(raw.into())).is_err());
        }
    }
}

fn body_types(ty: &Typer<'_>, node: N<'_>, out: &mut Vec<Type>) {
    if node.name() == "testDecl" {
        return;
    }
    if let Some(t) = ty.node_types.as_ref().and_then(|ts| ts.get(&node.id())) {
        out.push(t.clone());
    }
    for child in node.kids().into_iter().filter_map(|c| c.node()) {
        body_types(ty, child, out);
    }
}

/// Named authorities reached through a type, without the containers' or loans' display strings.
pub fn authority_names(dc: &DeclChecker<'_>, t: &Type, seen: &mut BTreeSet<String>, out: &mut BTreeSet<String>) {
    let mut found = Vec::new();
    authority_types(dc, t, seen, &mut found);
    out.extend(found.into_iter().map(|n| n.name));
}

/// The authorities `authority_names` reaches through a type, each as its nominal type, so that two authorities of one
/// name in two modules stay two (the guarantee diff, D-1750). Each is given once.
pub fn authority_types(dc: &DeclChecker<'_>, t: &Type, seen: &mut BTreeSet<String>, out: &mut Vec<crate::types::NamedT>) {
    if !seen.insert(format!("{t:?}")) { return; }
    let mut parts = Vec::new();
    match t {
        Type::Named(n) => {
            parts.extend(n.args.iter().cloned());
            if let Some(d) = dc.resolve_type(t, None) {
                if (n.interface_key() == "Authority" || dc.implements_core_authority(&d)) && !out.iter().any(|o| o.interface_key() == n.interface_key()) {
                    out.push(n.clone());
                }
                if seen.insert(format!("decl:{}:{}", d.module, d.name)) {
                    let sub = dc.type_substitution(&d, t);
                    parts.extend(d.fields.values().map(|f| &f.0)
                        .chain(d.variants.values().flat_map(|fs| fs.iter().map(|f| &f.1)))
                        .chain(d.alias.iter()).map(|t| dc.subst(t, &sub)));
                }
            }
        }
        Type::Optional(t) | Type::Loan { inner: t, .. } => parts.push(*t.clone()),
        Type::Refined { base, .. } | Type::Dynamic(base) => parts.push(base.as_type()),
        Type::Tuple(ts) => parts.extend(ts.iter().cloned()),
        Type::Record(ts) => parts.extend(ts.iter().map(|(_, t)| t.clone())),
        Type::Fn { params, ret, .. } => {
            parts.extend(params.iter().cloned());
            parts.push(*ret.clone());
        }
        _ => {}
    }
    for part in parts { authority_types(dc, &part, seen, out); }
}

/// The checked architecture `view` prints, as data (`fortis agents` reads it too; X-1416): each module of a layer
/// with the authority its declarations hold, each port with its adapters, and the root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// the root package's name
    pub package: String,
    /// each layer's modules, in the order of LAYERS and then the mapping's: (layer, qualified module, what it holds)
    pub modules: Vec<(String, String, Vec<String>)>,
    /// each port: (its module, its name, its adapters: each `module.Class` short of the root's name, and what it holds)
    pub ports: Vec<(String, String, Vec<(String, Vec<String>)>)>,
    /// the manifest's `entry:`
    pub root: Option<String>,
}

/// A checked view of declarations, not a guess at runtime bindings in main.
pub fn view(ps: &mut PackageSet) -> Result<String, Vec<Record>> {
    let layout = layout(ps)?;
    let short = |name: &str| name.strip_prefix(&format!("{}.", layout.package)).unwrap_or(name).to_string();
    let held = |names: &[String]| if names.is_empty() { "no authority".to_string() } else { format!("holds {}", names.join(", ")) };
    let mut out = format!("{}  (hexagonal, checked)\n", layout.package);
    for (layer, module, holds) in &layout.modules {
        out.push_str(&format!("  {layer:<12} {:<28} {}\n", short(module), held(holds)));
        for (_, name, adapters) in layout.ports.iter().filter(|(m, _, _)| m == module) {
            let adapters = if adapters.is_empty() {
                "(no adapter)".into()
            } else {
                adapters.iter().map(|(a, h)| format!("{a} ({})", held(h))).collect::<Vec<_>>().join(", ")
            };
            out.push_str(&format!("    port {name} <- {adapters}\n"));
        }
    }
    out.push_str(&format!("  root         {}\n", layout.root.as_deref().unwrap_or("(none)")));
    Ok(out)
}

/// The checked architecture of the package set's root, as data: `view`'s facts.
pub fn layout(ps: &mut PackageSet) -> Result<Layout, Vec<Record>> {
    let Some(_) = ps.root().architecture else {
        return Err(vec![record(
            "E-ARC-004",
            &ps.root().name,
            "architecture",
            "package has no architecture block",
            &shown(ps.root().dir.join("project.yaml")),
            1,
            1,
        )]);
    };
    let mut errors = ps.run();
    if errors.iter().any(|r| r.severity == "error") {
        return Err(errors);
    }
    let (policies, _) = policies(ps);
    let mapping = policies.first().cloned().unwrap_or_default();
    let mut ports = BTreeMap::<String, (String, String)>::new();
    let mut implementations = BTreeMap::<String, BTreeSet<String>>::new();
    let mut authorities = BTreeMap::<String, BTreeSet<String>>::new();
    let short = |name: &str| {
        name.strip_prefix(&format!("{}.", ps.root().name))
            .unwrap_or(name)
            .to_string()
    };
    let (records, _) = crate::check::check_package_set_typed(ps, |ty, _, module, _| {
        let Some(layer) = mapping.get(module) else {
            return;
        };
        for d in ty.dc.table.decls.values().filter(|d| d.module == module) {
            let Type::Named(identity) = crate::decls::named_of_decl(d, vec![]) else {
                continue;
            };
            if d.kind == "interface" && (layer == "domain" || layer == "application") {
                ports.insert(
                    identity.interface_key(),
                    (module.to_string(), d.name.clone()),
                );
            }
            if layer == "adapters" {
                let mut types: Vec<_> = d
                    .fields
                    .values()
                    .map(|f| f.0.clone())
                    .chain(d.alias.iter().cloned())
                    .collect();
                for sig in d.sig.iter().chain(d.methods.values()) {
                    types.extend(sig.params.iter().map(|p| p.1.clone()));
                    types.push(sig.ret.clone());
                }
                if let Some(node) = d.node {
                    body_types(ty, node, &mut types);
                }
                for t in types {
                    let mut names = BTreeSet::new();
                    authority_names(&ty.dc, &t, &mut BTreeSet::new(), &mut names);
                    if !names.is_empty() {
                        authorities
                            .entry(module.to_string())
                            .or_default()
                            .extend(names.iter().cloned());
                        if d.kind == "class" {
                            authorities
                                .entry(format!("{}.{}", short(module), d.name))
                                .or_default()
                                .extend(names);
                        }
                    }
                }
            }
            if layer == "adapters" && d.kind == "class" {
                let qualified = format!("{}.{}", short(module), d.name);
                for iface in &d.implements {
                    implementations
                        .entry(iface.interface_key())
                        .or_default()
                        .insert(qualified.clone());
                }
                for (iface, target, _, _) in &ty.dc.table.implement_blocks {
                    if target.interface_key() == identity.interface_key() {
                        implementations
                            .entry(iface.interface_key())
                            .or_default()
                            .insert(qualified.clone());
                    }
                }
            }
        }
    });
    errors.extend(records);
    if errors.iter().any(|r| r.severity == "error") {
        return Err(errors);
    }
    let held = |key: &str| authorities.get(key).map(|ts| ts.iter().cloned().collect::<Vec<_>>()).unwrap_or_default();
    let mut layout = Layout { package: ps.root().name.clone(), root: ps.root().entry.clone(), ..Default::default() };
    for layer in LAYERS {
        for (module, _) in mapping.iter().filter(|(_, l)| l.as_str() == layer) {
            layout.modules.push((layer.to_string(), module.clone(), held(module)));
            for (identity, (m, name)) in ports.iter().filter(|(_, (m, _))| m == module) {
                let adapters = implementations.get(identity).map(|xs| xs.iter().map(|a| (a.clone(), held(a))).collect()).unwrap_or_default();
                layout.ports.push((m.clone(), name.clone(), adapters));
            }
        }
    }
    Ok(layout)
}

#[derive(Clone, Debug)]
pub struct CallFact {
    pub caller: (String, String),
    pub callee: (String, String),
    pub arguments: BTreeMap<String, (bool, BTreeSet<String>)>,
    pub file: String,
    pub token: fortis_syntax::lexer::Token,
}
fn type_parameters(t: &Type) -> BTreeSet<String> {
    match t {
        Type::TypeParam(n) => [n.clone()].into_iter().collect(),
        Type::Optional(t) | Type::Loan { inner: t, .. } => type_parameters(t),
        Type::Refined { base, .. } | Type::Dynamic(base) => type_parameters(&base.as_type()),
        Type::Named(n) => n.args.iter().flat_map(type_parameters).collect(),
        Type::Tuple(ts) => ts.iter().flat_map(type_parameters).collect(),
        Type::Record(ts) => ts.iter().flat_map(|(_, t)| type_parameters(t)).collect(),
        Type::Fn { params, ret, .. } => params
            .iter()
            .chain(std::iter::once(ret.as_ref()))
            .flat_map(type_parameters)
            .collect(),
        _ => BTreeSet::new(),
    }
}
pub fn call_fact(
    ty: &Typer<'_>,
    d: &crate::decls::Decl<'_>,
    sig: &crate::decls::Sig<'_>,
    mapping: &BTreeMap<String, Type>,
    tok: &fortis_syntax::lexer::Token,
) -> CallFact {
    let bounded: BTreeSet<_> = ty
        .where_in_scope
        .iter()
        .filter(|(_, i)| authority(&ty.dc, &i.as_type(), &BTreeSet::new()))
        .map(|(n, _)| n.clone())
        .collect();
    let label = if d.kind == "func" {
        format!("function {}", sig.name)
    } else {
        format!("method {}.{}", d.name, sig.name)
    };
    CallFact {
        caller: (ty.module.clone(), ty.current_label.clone()),
        callee: (d.module.clone(), label),
        arguments: mapping
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    (authority(&ty.dc, v, &bounded), type_parameters(v)),
                )
            })
            .collect(),
        file: ty.dc.file.clone(),
        token: tok.clone(),
    }
}
/// Authority-free generic requirements propagate through every forwarding call before judging concrete uses.
pub fn check_calls(calls: &[CallFact], policies: &[Policy]) -> Vec<Record> {
    let mut required = BTreeMap::<(String, String), BTreeSet<String>>::new();
    for fact in calls {
        if policies.iter().any(|p| {
            p.get(&fact.callee.0)
                .is_some_and(|l| l == "domain" || l == "application")
        }) {
            required
                .entry(fact.callee.clone())
                .or_default()
                .extend(fact.arguments.keys().cloned());
        }
    }
    loop {
        let mut changed = false;
        for fact in calls {
            for key in required.get(&fact.callee).cloned().unwrap_or_default() {
                if let Some((_, params)) = fact.arguments.get(&key) {
                    let own = required.entry(fact.caller.clone()).or_default();
                    let before = own.len();
                    own.extend(params.iter().cloned());
                    changed |= before != own.len();
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    for fact in calls {
        for key in required.get(&fact.callee).into_iter().flatten() {
            if !fact.arguments.get(key).is_some_and(|(auth, _)| *auth) {
                continue;
            }
            let (module, label) = &fact.callee;
            let layer = policies
                .iter()
                .find_map(|p| p.get(module))
                .map(String::as_str)
                .unwrap_or("dependency");
            let tok = &fact.token;
            if !seen.insert((
                fact.file.clone(),
                tok.line,
                tok.col,
                module.clone(),
                label.clone(),
            )) {
                continue;
            }
            records.push(record(
                "E-ARC-003",
                module,
                layer,
                &format!("declaration {label} instantiated with authority through {key}"),
                &fact.file,
                tok.line,
                tok.col,
            ));
        }
    }
    records
}

fn inner_type_uses(
    dc: &DeclChecker<'_>,
    t: &Type,
    policies: &[Policy],
    seen: &mut BTreeSet<String>,
    out: &mut BTreeSet<(String, String, String)>,
    caller: &(String, String),
    tok: &fortis_syntax::lexer::Token,
    calls: &mut Vec<CallFact>,
    bounded: &BTreeSet<String>,
) {
    if !seen.insert(format!("{t:?}")) {
        return;
    }
    let mut parts = Vec::new();
    match t {
        Type::Named(n) => {
            parts.extend(n.args.iter().cloned());
            if let Some(d) = dc.resolve_type(t, None) {
                if !n.args.is_empty() {
                    calls.push(CallFact {
                        caller: caller.clone(),
                        callee: (d.module.clone(), format!("type {}", d.name)),
                        arguments: d
                            .type_params
                            .iter()
                            .zip(&n.args)
                            .map(|(key, value)| {
                                (
                                    key.clone(),
                                    (authority(dc, value, bounded), type_parameters(value)),
                                )
                            })
                            .collect(),
                        file: dc.file.clone(),
                        token: tok.clone(),
                    });
                }
                for p in policies {
                    if let Some(layer) = p
                        .get(&d.module)
                        .filter(|l| *l == "domain" || *l == "application")
                    {
                        if n.args.iter().any(|a| authority(dc, a, bounded)) {
                            out.insert((d.module.clone(), layer.clone(), d.name.clone()));
                        }
                    }
                }
                if seen.insert(format!("decl:{}:{}", d.module, d.name)) {
                    let sub = dc.type_substitution(&d, t);
                    parts.extend(
                        d.fields
                            .values()
                            .map(|f| &f.0)
                            .chain(d.variants.values().flat_map(|fs| fs.iter().map(|f| &f.1)))
                            .chain(d.alias.iter())
                            .map(|t| dc.subst(t, &sub)),
                    );
                }
            }
        }
        Type::Optional(t) | Type::Loan { inner: t, .. } => parts.push(*t.clone()),
        Type::Refined { base, .. } | Type::Dynamic(base) => parts.push(base.as_type()),
        Type::Tuple(ts) => parts.extend(ts.iter().cloned()),
        Type::Record(ts) => parts.extend(ts.iter().map(|(_, t)| t.clone())),
        Type::Fn { params, ret, .. } => {
            parts.extend(params.iter().cloned());
            parts.push(*ret.clone());
        }
        _ => {}
    }
    for t in parts {
        inner_type_uses(dc, &t, policies, seen, out, caller, tok, calls, bounded);
    }
}
