//! The checker's entry points (checker/check.py): a module, or every module of a package set.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fortis_diag::paths::{canonical, shown};
use fortis_diag::Record;
use fortis_names::project::Package;
use fortis_names::resolve::{rel, PackageSet};
use fortis_names::{Libraries, Library, LibraryModule, Resolver};
use fortis_syntax::view::N;
use fortis_syntax::Parsed;

use crate::decls::{DeclChecker, Session};
use crate::typer::Typer;

/// Names, declarations and visibility, then the typed walk of every body.
pub fn check_tree<'a>(sess: &'a Session<'a>, lib: usize, mtree: N<'a>, file: &str, module: &str, package: &str, entry: Option<&str>) -> Vec<Record> {
    check_tree_ir(sess, lib, mtree, file, module, package, entry).0
}

/// One module of a package set, with the function IR of its final pass.
pub fn check_tree_ir<'a>(sess: &'a Session<'a>, lib: usize, mtree: N<'a>, file: &str, module: &str, package: &str, entry: Option<&str>) -> (Vec<Record>, Vec<crate::journal::FnIr>) {
    check_tree_with(sess, lib, mtree, file, module, package, entry, |ty| std::mem::take(&mut ty.ir_out))
}

/// The bare names the resolver deferred to the typer (D-905) take the place in the resolver's records that they
/// would have had undeferred, so a module's records keep source order, as the query database reports them.
fn in_source_order(records: &mut Vec<Record>, deferred: Vec<Record>) {
    for r in deferred {
        let at = records.iter().rposition(|x| (x.line, x.column) <= (r.line, r.column)).map_or(0, |i| i + 1);
        records.insert(at, r);
    }
}

/// One module of a package set, with the typer of its final pass handed to `f`.
#[allow(clippy::too_many_arguments)]
fn check_tree_with<'a, R>(sess: &'a Session<'a>, lib: usize, mtree: N<'a>, file: &str, module: &str, package: &str, entry: Option<&str>, f: impl FnOnce(&mut Typer<'a>) -> R) -> (Vec<Record>, R) {
    // a module of a package: the manifest's `entry` judges its `main` (resolve.rs `check_entry`), not this check
    let mut names = Resolver::new(&sess.libs.libs[lib], file, false);
    names.defer_import_lints = true;
    let mut records = names.resolve_module(mtree);
    let mut dc = DeclChecker::new(sess, lib, file, module, package);
    dc.entry_module = entry.map(|e| e.to_string());
    dc.load(mtree, false);
    dc.check();
    dc.validate_heads(mtree); // the `application` head's entries (Platform 2.3; v0.3 R2)
    let mut ty = Typer::new(dc);
    ty.run(mtree);
    crate::heads::route_conflicts(&mut ty, mtree); // the routes the `application` head lists (Platform 4.1; X-901)
    names.use_extensions(&ty.used_extensions); // a call resolved to an imported extension uses its import (9.9)
    in_source_order(&mut records, names.finish_bare_variants(&ty.bare_variant_uses, &ty.compared_variants));
    records.extend(names.finish_class_patterns(&ty.class_pattern_uses));
    let r = f(&mut ty);
    records.extend(ty.dc.records);
    if !package.is_empty() {
        // a record names its file with `/` on every host (Record::new), the caller in its own spelling
        for record in &mut records { if record.file == shown(file) { record.file = rel(Path::new(file)); } }
    }
    (records, r)
}

/// Where a module is checked: on its own (its file name), or as the module at `file` of the package whose
/// directory is `dir` (the formatter's typed rewrites, X-345).
#[derive(Clone, Copy, Debug)]
pub enum Unit<'a> {
    Alone(&'a str),
    Package { dir: &'a Path, file: &'a Path },
}

/// The module whose text is `src` (parsed as `parsed`) checked as `unit` says, with the typer of its final pass
/// handed to `f`. Alone, the records are the module's own. In a package, the package set is loaded from disk with
/// this module's file replaced by `src` in memory (nothing is written), and the records are every record of the
/// set: the resolver's, else every module's; `f` runs only when the set resolves and the module is found.
pub fn check_unit_with<R, F: for<'b> FnOnce(&Typer<'b>) -> R>(parsed: &Parsed, src: &str, unit: Unit, f: F) -> (Vec<Record>, Option<R>) {
    match unit {
        Unit::Alone(file) => {
            let (records, r) = check_parsed_with(parsed, file, f);
            (records, Some(r))
        }
        Unit::Package { dir, file } => {
            let shown = rel(file);
            let refused = |why: &str| vec![Record::new("E-NAM-001", why.to_string(), "LANG-04-02", &shown, 1, 1, fortis_diag::Json::Null)];
            let search = &fortis_names::project::search_dir(&dir);
            let mut ps = match PackageSet::load(dir, search) {
                Ok(ps) => ps,
                Err(e) => return (vec![fortis_names::resolve::manifest_record(&e, &rel(&dir.join("project.yaml")))], None),
            };
            let Ok(again) = fortis_syntax::parse_module(src) else { return (refused("the module does not parse"), None) };
            let again = Arc::new(again);
            let target = canonical(file).ok();
            let mut found = false;
            for (_, pkg) in ps.packages.iter_mut() {
                for m in pkg.modules.values_mut() {
                    if target.is_some() && canonical(&m.file).ok() == target {
                        m.parsed = Some(again.clone());
                        m.error = None;
                        found = true;
                    }
                }
            }
            if !found {
                return (refused("the file is not a module of its package"), None);
            }
            let r = ps.run();
            if r.iter().any(|r| r.severity == "error") {
                return (r, None);
            }
            let (mut f, mut value) = (Some(f), None);
            let typed = check_package_set_each(&ps, |ty, file| {
                if target.is_some() && canonical(file).ok() == target {
                    if let Some(f) = f.take() {
                        value = Some(f(ty));
                    }
                }
            });
            let mut records = r;
            records.extend(typed);
            (records, value)
        }
    }
}

/// The package at `dir` checked once as `check_unit_with` checks each module of it, with the typer of every module of
/// the set handed to `f` beside its file and its tree; `text`, when given, is the text of one of its files in place of
/// the file's own. The records are every record of the set; `f` runs only when the set resolves.
pub fn check_units_with<F: for<'b> FnMut(&Typer<'b>, &Path, &Parsed)>(dir: &Path, text: Option<(&Path, &str)>, mut f: F) -> Option<Vec<Record>> {
    let mut ps = PackageSet::load(dir, &fortis_names::project::search_dir(&dir)).ok()?;
    if let Some((file, src)) = text {
        let (parsed, target) = (Arc::new(fortis_syntax::parse_module(src).ok()?), canonical(file).ok()?);
        for m in ps.packages.iter_mut().flat_map(|(_, p)| p.modules.values_mut()).filter(|m| canonical(&m.file).ok().as_ref() == Some(&target)) {
            m.parsed = Some(parsed.clone());
            m.error = None;
        }
    }
    let mut records = ps.run();
    if records.iter().any(|r| r.severity == "error") {
        return Some(records);
    }
    let trees: HashMap<String, Arc<Parsed>> = ps.packages.iter().flat_map(|(_, p)| p.modules.values()).filter_map(|m| Some((shown(&m.file), m.parsed.clone()?))).collect();
    records.extend(check_package_set_each(&ps, |ty, file| {
        if let Some(parsed) = trees.get(&shown(file)) {
            f(ty, file, parsed);
        }
    }));
    Some(records)
}

/// Every module of every package in the set, as `check_package_set`, with the typer of each module handed to `f` after
/// its final pass, beside the module's file.
fn check_package_set_each<F: for<'b> FnMut(&Typer<'b>, &Path)>(ps: &PackageSet, mut f: F) -> Vec<Record> {
    if ps.packages.iter().any(|(_, p)| p.architecture.is_some()) {
        return check_package_set_typed(ps, |ty, _, _, _| {
            let file = PathBuf::from(&ty.dc.file);
            f(ty, &file)
        }).0;
    }
    let (ids, libs) = set_libraries(ps);
    let lib_of = |p: &Package| ids.iter().position(|i| *i == p.identity()).unwrap();
    let sess = Session::new(&libs);
    let entry = ps.entry_key();
    seed_inferred_consts(&sess, ps, &ids, entry.as_deref());
    let mut out = ps.namespace_records();
    for (_, p) in &ps.packages {
        for (mpath, m) in &p.modules {
            let parsed = match &m.parsed {
                Some(p) => p,
                None => continue,
            };
            let key = format!("{}.{}", p.name, mpath);
            let mtree = N::new(&parsed.root, &parsed.toks);
            out.extend(check_tree_with(&sess, lib_of(p), mtree, &shown(&m.file), &key, &p.identity(), entry.as_deref(), |ty| f(ty, &m.file)).0);
        }
    }
    out
}

/// Each package's identity, and its library: every module of the packages visible to it.
fn set_libraries(ps: &PackageSet) -> (Vec<String>, Libraries) {
    let ids: Vec<String> = ps.packages.iter().map(|(_, p)| p.identity()).collect();
    let lib_of = |p: &Package| ids.iter().position(|i| *i == p.identity()).unwrap();
    let mut libs: Vec<Library> = ids.iter().map(|_| Library::new()).collect();
    for (pi, (_, p)) in ps.packages.iter().enumerate() {
        let li = lib_of(p);
        libs[li].note_test_modules(p);
        let mut visible: Vec<usize> = ps.visible_packages(pi).into_iter().map(|(_, i)| i).collect();
        if !visible.contains(&pi) {
            visible.push(pi);
        }
        for qi in visible {
            let q = &ps.packages[qi].1;
            for (mpath, m) in &q.modules {
                let parsed: Arc<Parsed> = match &m.parsed {
                    Some(p) => p.clone(),
                    None => continue,
                };
                let lm = Arc::new(LibraryModule::new(&shown(&m.file), &q.identity(), parsed, Some(lib_of(q))));
                libs[li].modules.insert(format!("{}.{}", q.name, mpath), lm.clone());
                if q.root.as_deref() == Some(mpath.as_str()) {
                    libs[li].modules.insert(q.name.clone(), lm);
                }
            }
        }
    }
    (ids, Libraries { libs })
}

/// One module checked against the reference library.
pub fn check_parsed(parsed: &Parsed, file: &str) -> Vec<Record> {
    check_parsed_with(parsed, file, |_| ()).0
}

/// One module checked against the reference library, with access to the typer after its final pass.
pub fn check_parsed_with<R, F: for<'b> FnOnce(&Typer<'b>) -> R>(parsed: &Parsed, file: &str, f: F) -> (Vec<Record>, R) {
    let libs = Libraries { libs: vec![Library::new()] };
    let sess = Session::new(&libs);
    let mtree = N::new(&parsed.root, &parsed.toks);
    // a module checked on its own is its package's entry module (LR 4.6, D-51.2)
    let mut names = Resolver::new(&sess.libs.libs[0], file, true);
    names.defer_import_lints = true;
    let mut records = names.resolve_module(mtree);
    let mut dc = DeclChecker::new(&sess, 0, file, "main", "");
    dc.load(mtree, false);
    dc.check();
    dc.validate_heads(mtree); // the `application` head's entries (Platform 2.3; v0.3 R2)
    let mut ty = Typer::new(dc);
    ty.run(mtree);
    crate::heads::route_conflicts(&mut ty, mtree); // the routes the `application` head lists (Platform 4.1; X-901)
    names.use_extensions(&ty.used_extensions); // a call resolved to an imported extension uses its import (9.9)
    in_source_order(&mut records, names.finish_bare_variants(&ty.bare_variant_uses, &ty.compared_variants));
    records.extend(names.finish_class_patterns(&ty.class_pattern_uses));
    let r = f(&ty);
    records.extend(ty.dc.records);
    (records, r)
}

/// One module checked with the type of every expression recorded, then handed to `f` mutably (the typed IR
/// builder runs there).
pub fn check_parsed_typed<R, F: for<'b> FnOnce(&mut Typer<'b>, N<'b>) -> R>(parsed: &Parsed, file: &str, f: F) -> (Vec<Record>, R) {
    check_module_typed(parsed, file, "main", f)
}

/// As `check_parsed_typed`, for a module with the given module key (a library module: `fortis.prelude`).
pub fn check_module_typed<R, F: for<'b> FnOnce(&mut Typer<'b>, N<'b>) -> R>(parsed: &Parsed, file: &str, module: &str, f: F) -> (Vec<Record>, R) {
    let libs = Libraries { libs: vec![Library::new()] };
    let sess = Session::new(&libs);
    let mtree = N::new(&parsed.root, &parsed.toks);
    // the module key "main" is a module checked on its own; a library or package module is not an entry (D-51.2)
    let mut names = Resolver::new(&sess.libs.libs[0], file, module == "main");
    names.defer_import_lints = true;
    let mut records = names.resolve_module(mtree);
    let mut dc = DeclChecker::new(&sess, 0, file, module, "");
    dc.load(mtree, false);
    dc.check();
    dc.validate_heads(mtree); // the `application` head's entries (Platform 2.3; v0.3 R2)
    let mut ty = Typer::new(dc);
    ty.record_types = true;
    ty.run(mtree);
    crate::heads::route_conflicts(&mut ty, mtree); // the routes the `application` head lists (Platform 4.1; X-901)
    names.use_extensions(&ty.used_extensions); // a call resolved to an imported extension uses its import (9.9)
    in_source_order(&mut records, names.finish_bare_variants(&ty.bare_variant_uses, &ty.compared_variants));
    records.extend(names.finish_class_patterns(&ty.class_pattern_uses));
    let r = f(&mut ty, mtree);
    records.extend(ty.dc.records);
    (records, r)
}

#[cfg(test)]
mod closure_tests {
    use super::*;

    fn records(src: &str) -> Vec<Record> {
        let parsed = fortis_syntax::parse_module(src).expect("parse");
        check_parsed(&parsed, "t.ft")
    }

    fn typed(src: &str) -> Vec<(String, usize, String)> {
        records(src).into_iter().filter(|r| r.code.starts_with("E-")).map(|r| (r.code, r.line, r.rule)).collect()
    }

    #[test]
    fn dynamic_fn_accepts_distinct_lambdas() {
        let src = r#"
func applyAll(steps: List[dynamic fn(Int) Int], start: Int) Int {
    let mut value = start
    for step in steps {
        value = step(value)
    }
    return value
}

class Step {
    export run: dynamic fn(Int) Int
}

func run(b: Bool) Int {
    let mut f: dynamic fn(Int) Int = fn(x: Int) Int => x
    f = fn(x: Int) Int => Int.saturatingAdd(x, 1)
    let double: dynamic fn(Int) Int = fn(n: Int) Int => Int.saturatingMul(n, 2)
    let add: dynamic fn(Int) Int = fn(n: Int) Int => Int.saturatingAdd(n, 1)
    let steps = List.of(move double, move add)
    let listed: List[dynamic fn(Int) Int] = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    let chosen: dynamic fn(Int) Int = if b { give fn(x: Int) Int => x } else { give fn(x: Int) Int => Int.saturatingMul(x, 2) }
    let a = Step(run: fn(x: Int) Int => x)
    let c = Step(run: fn(x: Int) Int => Int.saturatingMul(x, 2))
    discard f
    discard chosen
    discard a
    discard c
    return applyAll(steps, applyAll(listed, 1))
}
"#;
        let got: Vec<_> = typed(src).into_iter().filter(|r| r.0 == "E-TYP-040").collect();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn second_lambda_is_rejected() {
        let src = r#"
func run() Int {
    let mut bump = fn(x: Int) Int => x
    bump = fn(x: Int) Int => Int.saturatingAdd(x, 1)
    let xs = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    let first = Step(run: fn(x: Int) Int => x)
    let second = Step(run: fn(x: Int) Int => Int.saturatingAdd(x, 1))
    discard xs
    discard first
    discard second
    return 0
}

class Step {
    export run: fn(Int) Int
}
"#;
        let got = typed(src);
        let mut hits: Vec<_> = got.iter().map(|(c, line, rule)| (c.clone(), *line, rule.clone())).collect();
        hits.sort();
        assert_eq!(
            hits,
            vec![
                ("E-TYP-040".to_string(), 4, "LANG-08-04".to_string()),
                ("E-TYP-040".to_string(), 5, "LANG-08-04".to_string()),
                ("E-TYP-040".to_string(), 7, "LANG-08-04".to_string()),
            ],
            "{got:?}"
        );
    }

    #[test]
    fn optional_dynamic_and_literal_positions_accept_two_lambdas() {
        let src = r#"
func pick(b: Bool) Int {
    let f: (dynamic fn(Int) Int)? = if b { give fn(x: Int) Int => x } else { give fn(x: Int) Int => Int.saturatingAdd(x, 1) }
    let xs: List[dynamic fn(Int) Int]? = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    let r: {fs: List[dynamic fn(Int) Int]} = { fs: List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1)) }
    let pair: (List[dynamic fn(Int) Int], Int) = (List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingMul(x, 2)), 1)
    discard f
    discard xs
    discard r
    discard pair
    return 0
}
"#;
        let got: Vec<_> = typed(src).into_iter().filter(|r| r.0 == "E-TYP-040").collect();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn null_binding_second_lambda_is_lang_08_04() {
        let src = r#"
func run() Int {
    let mut f: (fn(Int) Int)? = null
    f = fn(x: Int) Int => x
    f = fn(x: Int) Int => Int.saturatingAdd(x, 1)
    let mut g: (fn(Int) Int)? = fn(x: Int) Int => x
    g = fn(x: Int) Int => Int.saturatingAdd(x, 1)
    discard f
    discard g
    return 0
}
"#;
        let got = typed(src);
        let mut hits: Vec<_> = got.iter().map(|(c, line, rule)| (c.clone(), *line, rule.clone())).collect();
        hits.sort();
        assert_eq!(
            hits,
            vec![
                ("E-TYP-040".to_string(), 5, "LANG-08-04".to_string()),
                ("E-TYP-040".to_string(), 7, "LANG-08-04".to_string()),
            ],
            "{got:?}"
        );
    }

    fn typed_in_package(src: &str, package: &str) -> Vec<(String, usize, String)> {
        let parsed = fortis_syntax::parse_module(src).expect("parse");
        let libs = Libraries { libs: vec![Library::new()] };
        let sess = Session::new(&libs);
        let mtree = N::new(&parsed.root, &parsed.toks);
        check_tree(&sess, 0, mtree, "app.ft", "app", package, Some("app"))
            .into_iter()
            .filter(|r| r.code.starts_with("E-"))
            .map(|r| (r.code, r.line, r.rule))
            .collect()
    }

    #[test]
    fn two_classes_in_one_module_keep_distinct_pins() {
        let src = r#"
export class A {
    export run: fn(Int) Int
}
export class B {
    export run: fn(Int) Int
}
export func main(args: List[String]) Void {
    discard args
    let a = A(run: fn(x: Int) Int => x)
    let b = B(run: fn(x: Int) Int => Int.saturatingAdd(x, 1))
    discard a
    discard b
}
"#;
        let got = typed_in_package(src, "fun.closure.classes@0.1.0");
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn spread_of_a_different_class_is_a_second_lambda() {
        let src = r#"
class A {
    export run: fn(Int) Int
}
class B {
    export run: fn(Int) Int
}
func run() Int {
    let a = A(run: fn(x: Int) Int => x)
    let b = B(run: fn(x: Int) Int => Int.saturatingAdd(x, 1))
    let c = B(...move a)
    discard b
    discard c
    return 0
}
"#;
        let got = typed(src);
        let mut hits: Vec<_> = got.iter().map(|(c, line, rule)| (c.clone(), *line, rule.clone())).collect();
        hits.sort();
        assert_eq!(hits, vec![("E-TYP-040".to_string(), 11, "LANG-08-04".to_string())], "{got:?}");
    }

    #[test]
    fn spread_back_into_the_same_class_and_into_a_fresh_class_accept() {
        let same = r#"
class A {
    export run: fn(Int) Int
}
func same() Int {
    let a = A(run: fn(x: Int) Int => x)
    let again = A(...move a)
    discard again
    return 0
}
"#;
        let fresh = r#"
class A {
    export run: fn(Int) Int
}
class B {
    export run: fn(Int) Int
}
func into_fresh() Int {
    let a = A(run: fn(x: Int) Int => x)
    let into = B(...move a)
    discard into
    return 0
}
"#;
        // one check each: a second construction of A in the same check is a second lambda
        for src in [same, fresh] {
            let got: Vec<_> = typed(src).into_iter().filter(|r| r.0 == "E-TYP-040").collect();
            assert!(got.is_empty(), "{got:?}");
        }
    }

    #[test]
    fn nested_optional_dynamic_fn_accepts_two_lambdas() {
        let src = r#"
func optionalElements() List[(dynamic fn(Int) Int)?] {
    let xs: List[(dynamic fn(Int) Int)?] = List.of(null, fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    return move xs
}
func nestedList() (List[dynamic fn(Int) Int]?)? {
    let xs: (List[dynamic fn(Int) Int]?)? = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    return move xs
}
func nestedRecord() ({fs: List[dynamic fn(Int) Int]}?)? {
    let r: ({fs: List[dynamic fn(Int) Int]}?)? = {fs: List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))}
    return move r
}
"#;
        let got: Vec<_> = typed(src).into_iter().filter(|r| r.0 == "E-TYP-040").collect();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn expected_result_does_not_bind_a_closure_type() {
        // P6 fills a generic associated call's type parameters from the expected result before the
        // arguments (D-253). A function type is left unbound (8.4): the first lambda pins it, and
        // `dynamic fn` is seeded afterwards. An enum element still binds, so `List.of(Red)` sees `Light`.
        // With no expected element type, a second, different lambda conflicts with the first.
        let rejected = r#"
func run() Int {
    let ys = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    discard ys
    return 0
}
"#;
        let got = typed(rejected);
        let hits: Vec<_> = got.iter().map(|(c, line, rule)| (c.clone(), *line, rule.clone())).collect();
        assert_eq!(hits, vec![("E-TYP-040".to_string(), 3, "LANG-08-04".to_string())], "{got:?}");

        // A declared `fn` element type holds different lambdas (the owner's decision of 9 December 2026; D-2572).
        let declared = r#"
func run() Int {
    let ys: List[fn(Int) Int] = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    discard ys
    return 0
}
"#;
        let got = typed(declared);
        assert!(got.iter().all(|(c, _, _)| c != "E-TYP-040"), "{got:?}");

        let dynamic = r#"
func run() Int {
    let ys: List[dynamic fn(Int) Int] = List.of(fn(x: Int) Int => x, fn(x: Int) Int => Int.saturatingAdd(x, 1))
    discard ys
    return 0
}
"#;
        assert!(typed(dynamic).is_empty(), "{:?}", typed(dynamic));

        let picked = r#"
enum Light {
    Red
    Green
}
enum Paint {
    Red
    Blue
}
func lights() Int {
    let xs: List[Light] = List.of(Red)
    discard xs
    return 1
}
"#;
        assert!(typed(picked).is_empty(), "{:?}", typed(picked));

        let ambiguous = r#"
enum Light {
    Red
    Green
}
enum Paint {
    Red
    Blue
}
func loose() Int {
    let xs = List.of(Red)
    return 1
}
"#;
        let names: Vec<_> = typed(ambiguous).into_iter().filter(|r| r.0 == "E-NAM-001").map(|r| (r.0, r.2)).collect();
        assert_eq!(names, vec![("E-NAM-001".to_string(), "LANG-04-08".to_string())], "{:?}", typed(ambiguous));
    }
}

/// Every module of every package in the set, each seeing exactly the packages visible to it.
pub fn check_package_set(ps: &PackageSet) -> Vec<Record> {
    if ps.packages.iter().any(|(_, p)| p.lint.configured) {
        return check_package_set_linted(ps, &crate::api::run_options());
    }
    if let Some(records) = in_parallel_records(ps, None) {
        return records;
    }
    check_package_set_ir(ps).0
}

thread_local! {
    /// The threads this thread's package checks use (`with_check_threads`); None for the host's (`check_threads`).
    static THREADS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The most threads one package's modules are checked on: the eight on which `fortisc check` judges a batch of files
/// (D-2245).
const MAX_CHECK_THREADS: usize = 8;

/// The setting that shares the cores among the toolchain's work (conformance/tools/parallel.py; the gate gives each
/// step its share in it): a package's modules are checked on at most this many threads.
const JOBS_ENV: &str = "FORTIS_JOBS";

/// The threads a package's modules are checked on: the number `with_check_threads` gives this thread, else the cores
/// this process may use, at most MAX_CHECK_THREADS and at most FORTIS_JOBS when it is a number. One thread is the
/// serial check.
pub fn check_threads() -> usize {
    THREADS.with(|t| t.get()).unwrap_or_else(|| host_threads(std::env::var(JOBS_ENV).ok().as_deref())).max(1)
}

/// `check_threads` for a process whose FORTIS_JOBS is `jobs`.
fn host_threads(jobs: Option<&str>) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_CHECK_THREADS);
    match jobs.map(str::trim).filter(|j| !j.is_empty() && j.bytes().all(|b| b.is_ascii_digit())).and_then(|j| j.parse::<usize>().ok()) {
        Some(jobs) => cores.min(jobs.max(1)),
        None => cores,
    }
}

/// `f` with this thread's package checks on `threads` threads (one: the serial check).
pub fn with_check_threads<T>(threads: usize, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) { THREADS.with(|t| t.set(self.0)); }
    }
    let _restore = Restore(THREADS.with(|t| t.replace(Some(threads))));
    f()
}

/// The records of `check_package_set` (options None) or `check_package_set_linted` (Some), with the package's modules
/// checked on several threads (`check_threads`); None when one thread checks them, as the serial loop does. Each
/// module's records are kept in the set's order, as the serial loop gives them.
fn in_parallel_records(ps: &PackageSet, options: Option<&crate::api::WarningOptions>) -> Option<Vec<Record>> {
    // each module that parsed, by its package's place in the set and its path, in the serial loop's order
    let units: Vec<(usize, &str)> = ps.packages.iter().enumerate().flat_map(|(pi, (_, p))| p.modules.iter().filter(|(_, m)| m.parsed.is_some()).map(move |(mpath, _)| (pi, mpath.as_str()))).collect();
    let threads = check_threads().min(units.len());
    if threads < 2 || mixin_applied_elsewhere(ps) {
        return None;
    }
    // the linted check and a package with an architecture type every expression (check_package_typed_options)
    let typed = options.is_some() || ps.packages.iter().any(|(_, p)| p.architecture.is_some());
    let (ids, libs) = set_libraries(ps);
    let entry = ps.entry_key();
    let (policies, mut out) = if typed { crate::architecture::policies(ps) } else { (Vec::new(), Vec::new()) };
    out.splice(0..0, ps.namespace_records());
    // the largest modules start first, so that no thread is left with a large one at the end; each module's records
    // depend on nothing a thread checked before it, and keep their place in the set's order
    let size = |&(pi, mpath): &(usize, &str)| ps.packages[pi].1.modules[mpath].parsed.as_ref().map_or(0, |p| p.toks.len());
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(size(&units[i])), i));
    let checked = each_module(ps, &ids, &libs, entry.as_deref(), &order, threads, |sess, ps, i| {
        let (pi, mpath) = units[i];
        let (pkey, p) = &ps.packages[pi];
        let m = &p.modules[mpath];
        let parsed = m.parsed.as_ref().expect("a module that parsed");
        let lib = ids.iter().position(|id| *id == p.identity()).unwrap();
        let key = format!("{}.{}", p.name, mpath);
        if typed {
            let (records, calls, ()) = typed_module(sess, ps, pkey, p, lib, &key, m, parsed, entry.as_deref(), &policies, options, |_, _| ());
            (records, calls)
        } else {
            (check_tree(sess, lib, N::new(&parsed.root, &parsed.toks), &shown(&m.file), &key, &p.identity(), entry.as_deref()), Vec::new())
        }
    })?;
    let mut calls = Vec::new();
    for (records, c) in checked {
        out.extend(records);
        calls.extend(c);
    }
    if typed {
        out.extend(crate::architecture::check_calls(&calls, &policies));
    }
    Some(out)
}

/// An exported mixin that a module other than its own may apply (any upper-case token of its name there): its body is
/// then checked in the applying class's context, which publishes that module's table to the session for the modules
/// checked after it (DeclChecker::module_context), so the serial check alone judges the set. The query database falls
/// back to the batch check on the same test (fortis_query_db::package, `mixin_applied_elsewhere`).
fn mixin_applied_elsewhere(ps: &PackageSet) -> bool {
    let modules: Vec<&Parsed> = ps.packages.iter().flat_map(|(_, p)| p.modules.values()).filter_map(|m| m.parsed.as_deref()).collect();
    let mixins: Vec<(usize, String)> = modules
        .iter()
        .enumerate()
        .flat_map(|(i, parsed)| fortis_syntax::view::declarations(N::new(&parsed.root, &parsed.toks)).into_iter().filter(|d| d.kind == "mixin" && d.exported).filter_map(move |d| Some((i, d.name?))))
        .collect();
    !mixins.is_empty() && modules.iter().enumerate().any(|(i, parsed)| parsed.toks.iter().any(|t| t.kind == fortis_syntax::lexer::Kind::Upper && mixins.iter().any(|(j, name)| *j != i && *name == t.text)))
}

/// `check` of the modules numbered 0..count, taken in `order` (each number once) on `threads` threads, the results in
/// the modules' numbered order. Each thread has a session of its own, seeded as the serial check seeds its one
/// (`seed_inferred_consts`), and checks each of its modules from the state the seeding leaves (`Session::restore`), so
/// no module's records depend on which thread checked it or what that thread checked before. Each thread carries the
/// settings this thread's checks read: test modules, the test edition, text-only reading, and the collector of import
/// lints, whose lints are published here in the modules' order.
///
/// A module's check can leave facts in the session that the serial check hands to every module after it: the lambda a
/// closure field holds for the whole check (8.4) and an unannotated constant's type (D-54.4). Where one does, the
/// modules' records depend on their order, so the result is None and the caller's serial check judges the set; as it
/// is too if a check panics, so that the serial check gives that panic as it always has.
fn each_module<T: Send>(ps: &PackageSet, ids: &[String], libs: &Libraries, entry: Option<&str>, order: &[usize], threads: usize, check: impl for<'s> Fn(&'s Session<'s>, &'s PackageSet, usize) -> T + Sync) -> Option<Vec<T>> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    type Done<T> = Vec<Option<(T, Vec<Record>, Vec<Record>)>>;
    let tests = fortis_names::project::test_modules_enabled();
    let edition = fortis_names::edition::test_edition_enabled();
    let text = fortis_names::lock::text_only();
    let lints = fortis_names::resolver::import_lints_collector();
    let count = order.len();
    let name = std::thread::current().name().map(str::to_string);
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let done: std::sync::Mutex<Done<T>> = std::sync::Mutex::new((0..count).map(|_| None).collect());
    let started = std::thread::scope(|s| {
        let (next, failed, done, check) = (&next, &failed, &done, &check);
        let mut started = 0;
        for _ in 0..threads {
            let mut builder = std::thread::Builder::new().stack_size(crate::CHECK_STACK);
            if let Some(name) = &name {
                builder = builder.name(name.clone());
            }
            let work = move || {
                let sess = Session::new(libs);
                seed_inferred_consts(&sess, ps, ids, entry);
                let seeded = sess.state();
                let mut fresh = true;
                while !failed.load(SeqCst) {
                    let Some(&i) = order.get(next.fetch_add(1, SeqCst)) else { break };
                    if !std::mem::take(&mut fresh) {
                        sess.restore(&seeded);
                    }
                    let checked = fortis_names::resolver::collecting_import_lints(lints, || check(&sess, ps, i));
                    if !sess.keeps_facts_of(&seeded) {
                        failed.store(true, SeqCst);
                        break;
                    }
                    done.lock().unwrap()[i] = Some(checked);
                }
            };
            let settled = move || {
                let run = || with_check_threads(1, || fortis_names::project::with_test_modules(tests, work));
                let run = || if text { fortis_names::lock::reading_text(run) } else { run() };
                let run = || if edition { fortis_names::edition::with_test_edition(run) } else { run() };
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err() {
                    failed.store(true, SeqCst);
                }
            };
            if builder.spawn_scoped(s, settled).is_ok() {
                started += 1;
            }
        }
        started
    });
    if started == 0 || failed.load(SeqCst) {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for slot in done.into_inner().unwrap() {
        let (value, records, codes) = slot.expect("every module is checked");
        fortis_names::resolver::publish_collected_lints(records, codes);
        out.push(value);
    }
    Some(out)
}

/// Note every unannotated module constant before any module is typed, so an importer sees the initialiser's
/// type whichever module is checked first (D-54.4). Each round can see what the previous round noted. The seed's
/// records are discarded; the real pass reports them.
fn seed_inferred_consts<'a>(sess: &'a Session<'a>, ps: &'a PackageSet, ids: &[String], entry: Option<&str>) {
    let mut n = 0usize;
    for (_, p) in &ps.packages {
        n += p.modules.len();
    }
    for _ in 0..n.max(1) {
        let before = sess.inferred_consts.borrow().len();
        for (_, p) in &ps.packages {
            let lib = ids.iter().position(|i| *i == p.identity()).unwrap();
            for (mpath, m) in &p.modules {
                let Some(parsed) = &m.parsed else { continue };
                // the nodes stay in `ps`, which outlives the session that stores the loaded tables
                let mtree = N::new(&parsed.root, &parsed.toks);
                let mut dc = DeclChecker::new(sess, lib, &shown(&m.file), &format!("{}.{}", p.name, mpath), &p.identity());
                dc.entry_module = entry.map(|e| e.to_string());
                dc.load(mtree, false);
                let mut ty = Typer::new(dc);
                ty.seed_consts(mtree);
            }
        }
        if sess.inferred_consts.borrow().len() == before {
            break;
        }
    }
}

/// A module's function IR: its file, its parse and one entry per body typed in the final pass.
pub type ModuleIr = (String, Arc<Parsed>, Vec<crate::journal::FnIr>);

/// Every module of every package in the set, with each module's function IR.
pub fn check_package_set_ir(ps: &PackageSet) -> (Vec<Record>, Vec<ModuleIr>) {
    if ps.packages.iter().any(|(_, p)| p.architecture.is_some()) {
        let (records, rows) = check_package_set_typed(ps, |ty, _, key, p| {
            let path = key.strip_prefix(&format!("{}.", p.name)).unwrap();
            let m = &p.modules[path];
            (rel(&m.file), m.parsed.as_ref().unwrap().clone(), std::mem::take(&mut ty.ir_out))
        });
        return (records, rows.into_iter().map(|(_, r)| r).collect());
    }
    let (ids, libs) = set_libraries(ps);
    let lib_of = |p: &Package| ids.iter().position(|i| *i == p.identity()).unwrap();
    let sess = Session::new(&libs);
    let entry = ps.entry_key();
    seed_inferred_consts(&sess, ps, &ids, entry.as_deref());
    let mut out = ps.namespace_records();
    let mut irs = Vec::new();
    for (_, p) in &ps.packages {
        for (mpath, m) in &p.modules {
            let parsed = match &m.parsed {
                Some(p) => p,
                None => continue,
            };
            let key = format!("{}.{}", p.name, mpath);
            let (recs, ir) = check_tree_ir(&sess, lib_of(p), N::new(&parsed.root, &parsed.toks), &shown(&m.file), &key, &p.identity(), entry.as_deref());
            out.extend(recs);
            irs.push((rel(&m.file), parsed.clone(), ir));
        }
    }
    (out, irs)
}

/// Every module of every package in the set with the type of every expression recorded, each handed to `f`
/// with its module key (`acme.stock.ids`): the typed IR builder runs there, module by module.
pub fn check_package_set_typed<R, F: for<'b> FnMut(&mut Typer<'b>, N<'b>, &str, &Package) -> R>(ps: &PackageSet, f: F) -> (Vec<Record>, Vec<(String, R)>) {
    check_package_typed_options(ps, f, None)
}

pub fn check_package_set_linted(ps: &PackageSet, options: &crate::api::WarningOptions) -> Vec<Record> {
    fortis_names::resolver::without_import_lints(|| in_parallel_records(ps, Some(options)).unwrap_or_else(|| check_package_typed_options(ps, |_, _, _, _| (), Some(options)).0))
}

fn check_package_typed_options<R, F: for<'b> FnMut(&mut Typer<'b>, N<'b>, &str, &Package) -> R>(ps: &PackageSet, mut f: F, options: Option<&crate::api::WarningOptions>) -> (Vec<Record>, Vec<(String, R)>) {
    let (ids, libs) = set_libraries(ps);
    let lib_of = |p: &Package| ids.iter().position(|i| *i == p.identity()).unwrap();
    let sess = Session::new(&libs);
    let entry = ps.entry_key();
    seed_inferred_consts(&sess, ps, &ids, entry.as_deref());
    let (policies, mut out) = crate::architecture::policies(ps);
    out.splice(0..0, ps.namespace_records());
    let mut architecture_calls = Vec::new();
    let mut built = Vec::new();
    for (pkey, p) in &ps.packages {
        for (mpath, m) in &p.modules {
            let parsed = match &m.parsed {
                Some(p) => p,
                None => continue,
            };
            let key = format!("{}.{}", p.name, mpath);
            let (records, calls, r) = typed_module(&sess, ps, pkey, p, lib_of(p), &key, m, parsed, entry.as_deref(), &policies, options, |ty, mtree| f(ty, mtree, &key, p));
            out.extend(records);
            architecture_calls.extend(calls);
            built.push((key, r));
        }
    }
    out.extend(crate::architecture::check_calls(&architecture_calls, &policies));
    (out, built)
}

/// One module of a package set typed with the type of every expression recorded (`check_package_typed_options`): its
/// records, the calls the architecture judges across modules, and what `f` makes of its typer.
#[allow(clippy::too_many_arguments)]
fn typed_module<'a, R>(sess: &'a Session<'a>, ps: &PackageSet, pkey: &str, p: &Package, lib: usize, key: &str, m: &fortis_names::project::Module, parsed: &'a Parsed, entry: Option<&str>, policies: &[crate::architecture::Policy], options: Option<&crate::api::WarningOptions>, f: impl FnOnce(&mut Typer<'a>, N<'a>) -> R) -> (Vec<Record>, Vec<crate::architecture::CallFact>, R) {
    let file = shown(&m.file);
    let mtree = N::new(&parsed.root, &parsed.toks);
    let mut names = Resolver::new(&sess.libs.libs[lib], &file, false);
    names.defer_import_lints = true;
    let mut records = names.resolve_module(mtree);
    let mut dc = DeclChecker::new(sess, lib, &file, key, &p.identity());
    dc.entry_module = entry.map(str::to_string);
    dc.load(mtree, false);
    dc.check();
    dc.validate_heads(mtree); // the `application` head's entries (Platform 2.3; v0.3 R2)
    let mut ty = Typer::new(dc);
    ty.record_types = true;
    ty.architecture_enabled = !policies.is_empty();
    ty.run(mtree);
    crate::heads::route_conflicts(&mut ty, mtree); // the routes the `application` head lists (Platform 4.1; X-901)
    names.use_extensions(&ty.used_extensions); // a call resolved to an imported extension uses its import (9.9)
    in_source_order(&mut records, names.finish_bare_variants(&ty.bare_variant_uses, &ty.compared_variants));
    records.extend(names.finish_class_patterns(&ty.class_pattern_uses));
    if let Some(options) = options {
        let options = options.with_project(p.lint);
        if !records.iter().chain(ty.dc.records.iter()).any(|r| r.severity == "error") {
            records.extend(names.unused_imports(options.strict));
            // opt-in lints judge the selected package, never its dependencies
            if pkey == ps.root_key && !records.iter().any(|r| r.severity == "error") {
                records.extend(crate::api::lints(&ty, mtree, options.strict, options.local));
            }
        }
    }
    records.extend(crate::architecture::check_module(&mut ty, key, policies));
    let calls = ty.architecture_calls.clone();
    let r = f(&mut ty, mtree);
    records.extend(ty.dc.records);
    for record in &mut records { if record.file == file { record.file = rel(&m.file); } }
    (records, calls, r)
}

/// A package directory: the resolver's records, else every module's.
pub fn check_package_dir(dir: &Path, search: &Path) -> Vec<Record> {
    match PackageSet::load(dir, search) {
        Err(e) => vec![fortis_names::resolve::manifest_record(&e, &rel(&dir.join("project.yaml")))],
        Ok(mut ps) => {
            let r = ps.run();
            if r.iter().any(|r| r.severity == "error") {
                return r;
            }
            let mut records = r;
            records.extend(check_package_set(&ps));
            records
        }
    }
}

/// Command/editor checking with each package's lint settings and explicit flag overrides.
pub fn check_package_dir_linted(dir: &Path, search: &Path, options: &crate::api::WarningOptions) -> Vec<Record> {
    match PackageSet::load(dir, search) {
        Err(e) => vec![fortis_names::resolve::manifest_record(&e, &rel(&dir.join("project.yaml")))],
        Ok(mut ps) => {
            let mut records = ps.run();
            if !records.iter().any(|r| r.severity == "error") { records.extend(check_package_set_linted(&ps, options)); }
            records
        }
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::*;

    fn lines(records: Vec<Record>) -> Vec<String> {
        records.iter().map(|r| r.to_json_line()).collect()
    }

    /// `dir`'s records as `fortisc check DIR` makes them, its unused imports collected, on `threads` threads; and the
    /// linted check's at the strict level.
    fn checked(dir: &Path, threads: usize) -> (Vec<String>, Vec<String>) {
        let search = fortis_names::project::search_dir(&dir);
        let plain = with_check_threads(threads, || fortis_names::resolver::with_import_lints(false, || check_package_dir(dir, &search)));
        let strict = crate::api::WarningOptions { strict: true, ..Default::default() };
        let linted = with_check_threads(threads, || check_package_dir_linted(dir, &search, &strict));
        (lines(plain), lines(linted))
    }

    /// Whether the package at `dir` is checked on several threads: None when its modules' order decides its records.
    fn parallel(dir: &Path) -> bool {
        let mut ps = PackageSet::load(dir, &fortis_names::project::search_dir(&dir)).unwrap();
        assert!(!ps.run().iter().any(|r| r.severity == "error"), "{}", dir.display());
        with_check_threads(4, || in_parallel_records(&ps, None)).is_some()
    }

    #[test]
    fn the_threads_follow_the_cores_and_the_jobs_setting() {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_CHECK_THREADS);
        assert_eq!(host_threads(None), cores);
        for (jobs, want) in [("1", 1), ("0", 1), (" 2 ", cores.min(2)), ("64", cores), ("", cores), ("two", cores), ("-3", cores), ("2.5", cores)] {
            assert_eq!(host_threads(Some(jobs)), want, "FORTIS_JOBS={jobs:?}");
        }
        assert_eq!(with_check_threads(1, check_threads), 1);
        assert_eq!(with_check_threads(3, || with_check_threads(5, check_threads)), 5);
        assert_eq!(with_check_threads(3, || {
            with_check_threads(5, || ());
            check_threads()
        }), 3);
        assert_eq!(with_check_threads(0, check_threads), 1);
    }

    /// The packages whose checks leave the most in a session for later modules: an import cycle entered from either
    /// end, a newtype across a cycle, an architecture, a lint setting, the unused imports of several modules, a closure
    /// field pinned across modules (8.4) and a mixin applied in another module. On two and three threads each gives the
    /// records one thread gives, in the same order.
    #[test]
    fn several_threads_check_a_package_as_one_does() {
        let root = fortis_names::library::repo_root().join("conformance/packages");
        let dirs = ["acme.app", "cycle.order.yz", "cycle.order.zy", "cycle.newtype.pq", "architecture.accepted", "t6.lint.strict", "bad.d923.strict.unusedtestimport", "fun.closure.field", "bad.b5.d271_cross_module_field", "bad.mixin.application", "exec.mixin.lexical"];
        for dir in dirs {
            let one = checked(&root.join(dir), 1);
            for threads in [2, 3] {
                assert_eq!(checked(&root.join(dir), threads), one, "{dir} on {threads} threads");
            }
        }
    }

    /// The order-dependent sets go to the serial check, and only they: a closure field pinned in one module and
    /// constructed in another, and an exported mixin applied in another module.
    #[test]
    fn a_set_whose_order_decides_is_checked_serially() {
        let root = fortis_names::library::repo_root().join("conformance/packages");
        for dir in ["acme.app", "cycle.order.yz", "architecture.accepted", "t6.lint.strict"] {
            assert!(parallel(&root.join(dir)), "{dir} is checked on several threads");
        }
        for dir in ["fun.closure.field", "exec.mixin.lexical"] {
            assert!(!parallel(&root.join(dir)), "{dir} is checked serially");
        }
    }

    /// The unused imports of several modules checked on several threads are published in the modules' order, after
    /// the resolver's, as the serial check publishes them; a package of its own, so the records are many.
    #[test]
    fn unused_imports_keep_the_modules_order() {
        let dir = std::env::temp_dir().join(format!("fortis-parallel-lints-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("project.yaml"), "name: par.lints\nversion: 1.0.0\nentry: main\n").unwrap();
        std::fs::write(dir.join("src/base.ft"), "export pure func one() Int => 1\nexport pure func two() Int => 2\n").unwrap();
        let mut main = String::new();
        for i in 0..6 {
            std::fs::write(dir.join(format!("src/m{i}.ft")), format!("import par.lints.base {{ one, two }}\nexport pure func f{i}() Int => one()\n")).unwrap();
            main.push_str(&format!("import par.lints.m{i} {{ f{i} }}\n"));
        }
        main.push_str("func main() {}\n");
        std::fs::write(dir.join("src/main.ft"), main).unwrap();
        let one = checked(&dir, 1);
        assert_eq!(one.0.iter().filter(|l| l.contains("E-NAM-007")).count(), 12, "{:?}", one.0);
        for threads in [2, 3, 8] {
            assert_eq!(checked(&dir, threads), one, "{threads} threads");
        }
        assert!(parallel(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
