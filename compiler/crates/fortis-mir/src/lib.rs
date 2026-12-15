//! The typed IR of the Fortis compiler (Programme 5.2; PROG-ARC-01): the single program form that the validator
//! (DEL-45) checks and that the VM (DEL-35) and the native lowering (DEL-36) consume.

pub mod build;
pub mod cache;
pub mod config;
pub mod depth;
pub mod metrics;
pub mod json;
pub mod model;
pub mod names;
pub mod print;

pub use model::*;

use fortis_diag::Record;

/// Check one module and build its typed IR. The checker's records come first: a module with findings is not built.
/// A package directory (project.yaml and src/): every module checked and built into one program whose entry is the
/// entry module's `main` and whose tests are every module's. Dependencies other than `fortis` are built too.
pub fn build_package(dir: &std::path::Path, search: &std::path::Path, lib: &build::LibIndex) -> Result<Program, (Vec<Record>, Vec<build::BuildError>)> {
    build_package_with(dir, search, lib, None)
}

/// The package's program holding only the tests of one module of the root package: `fortis test FILE.ft` on a
/// module of a package (D-54) builds the whole package, so the module's imports resolve exactly as checking the
/// package resolves them, and runs that module's tests and no other module's.
pub fn build_package_module(dir: &std::path::Path, search: &std::path::Path, lib: &build::LibIndex, module: &str) -> Result<Program, (Vec<Record>, Vec<build::BuildError>)> {
    build_package_with(dir, search, lib, Some(module))
}

fn build_package_with(dir: &std::path::Path, search: &std::path::Path, lib: &build::LibIndex, tests_of: Option<&str>) -> Result<Program, (Vec<Record>, Vec<build::BuildError>)> {
    let mut ps = match fortis_names::resolve::PackageSet::load(dir, search) {
        Ok(ps) => ps,
        Err(e) => return Err((vec![fortis_names::resolve::manifest_record(&e, &fortis_diag::paths::shown(dir.join("project.yaml")))], vec![])),
    };
    let resolved = ps.run();
    if resolved.iter().any(|r| r.severity == "error") {
        return Err((resolved, vec![]));
    }
    // two versions of one package, or one type name declared by two modules: the checker keeps them apart by type
    // identity (LANG-04-04), and the typed IR names them apart (X-136)
    let mut lib = lib.clone();
    let declared: Vec<(String, std::collections::BTreeSet<String>)> =
        ps.packages.iter().flat_map(|(_, q)| q.modules.iter().map(move |(mpath, m)| (format!("{}/{}.{}", q.identity(), q.name, mpath), declared_types(m)))).collect();
    lib.qualify = names::Qualify::of(declared.iter().map(|(i, t)| (i.as_str(), t.clone())));
    // the runtimes know a kit's types by their own names, so a module's type of one of those names is named apart (D-2345);
    // an observation's name is its schema's and its metric's too, and no kit's type is one
    let own = || ps.packages.iter().filter(|(_, q)| q.name != "fortis").flat_map(|(_, q)| q.modules.values());
    let kits = imported_kit_types(own());
    lib.qualify.types.extend(own().filter_map(|m| m.parsed.as_ref()).flat_map(|p| types_of(p, false)).filter(|t| kits.contains(t)));
    // the same for the core library's type names, in every module of the package and not only the one that declares
    // the type: a module that reaches a package's own `Money` through another module's field names it apart too (D-3233)
    lib.qualify.types.extend(own().filter_map(|m| m.parsed.as_ref()).flat_map(|p| types_of(p, true)).filter(|t| lib.core_types.contains(t)));
    let lib = &lib;
    let root_key = ps.root_key.clone();
    let root_identity = ps.root().identity();
    let (records, built) = fortis_types::check::check_package_set_typed(&ps, |ty, root, key, pkg| {
        if pkg.name == "fortis" {
            return None;
        }
        // where the module's package is, and the module's file, for its head's `files:` (X-1366)
        let module = pkg.modules.iter().find(|(path, _)| key == format!("{}.{path}", pkg.name)).map_or_else(|| pkg.dir.join("project.yaml"), |(_, m)| m.file.clone());
        let module = fortis_names::resolve::rel(&module);
        Some((build::build_member_module(ty, root, key, lib), pkg.name.clone(), pkg.entry.clone(), pkg.identity() == root_identity, (pkg.dir.clone(), module)))
    });
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    if !errors.is_empty() {
        return Err((errors, vec![]));
    }
    let mut out = Program::default();
    let mut build_errors = Vec::new();
    let mut entry = None;
    // a kit type a module materialises for its own use (`Page`, `LocalPath`) is linked once (D-1263)
    let mut kit_types: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut impls: Vec<ImplDef> = Vec::new();
    let mut endpoints: Vec<HttpRoute> = Vec::new();
    let mut jobs: Vec<HttpJob> = Vec::new();
    for (key, r) in built {
        let (p, pkg, pkg_entry, is_root, place) = match r {
            Some(x) => x,
            None => continue,
        };
        match p {
            Ok(p) => {
                // the root package's entry module supplies `main`
                let is_entry_module = pkg_entry.as_deref().map_or(false, |e| key == format!("{pkg}.{e}")) && (ps.root_key == pkg || root_key.starts_with(&format!("{pkg}@")));
                if is_entry_module {
                    entry = p.entry.clone();
                }
                out.functions.extend(p.functions);
                out.origins.extend(p.origins);
                out.types.extend(p.types.into_iter().filter(|t| is_user_module(&t.module) || kit_types.insert((t.name.clone(), t.module.clone()))));
                out.consts.extend(p.consts);
                out.metrics.extend(p.metrics); // every module's `application` head (X-930)
                // the route table of the module that declares the head (X-923), with the place of its `files:`; each
                // application has its own, which only it serves (D-2401)
                if let Some(mut app) = p.http {
                    if let Some(files) = app.files.as_mut() {
                        (files.local.base, files.local.module) = place;
                    }
                    match out.http {
                        None => out.http = Some(app),
                        Some(_) => out.http_others.push(app),
                    }
                }
                endpoints.extend(p.http_endpoints); // other modules' endpoints, which it may route to (D-1056)
                jobs.extend(p.http_jobs); // and their jobs, which it may list (X-1410)
                // The runner selects the root package, never its dependencies (D-854). With `tests_of`, only
                // that root module keeps its tests, including when another version shares its name.
                if is_root && tests_of.map_or(true, |m| key == format!("{pkg}.{m}")) {
                    out.tests.extend(p.tests);
                    out.unbuilt_tests.extend(p.unbuilt_tests);
                }
                impls.extend(p.impls);
            }
            Err(es) => build_errors.extend(es),
        }
    }
    // a route to another module's endpoint takes the route that module built, where its aspects, `failures:` errors
    // and `auth:` rule are declared (D-1056)
    for app in out.applications_mut() {
        for r in app.routes.iter_mut().filter(|r| r.kind == "elsewhere") {
            match endpoints.iter().find(|e| e.function == r.function) {
                Some(e) => *r = HttpRoute { on_state: r.on_state, ..e.clone() },
                None => build_errors.push(build::BuildError { line: 0, message: format!("`{}` carries no aspect of the HTTP kit", r.function) }),
            }
        }
        for j in app.jobs.iter_mut().filter(|j| j.kind == "elsewhere") {
            match jobs.iter().find(|x| x.function == j.function) {
                Some(x) => *j = HttpJob { on_state: j.on_state, ..x.clone() },
                None => build_errors.push(build::BuildError { line: 0, message: format!("`{}` carries no aspect of the job kit", j.function) }),
            }
        }
    }
    if !build_errors.is_empty() {
        return Err((vec![], build_errors));
    }
    out.entry = entry;
    // a module's `implement` block for a class another module declares joins that class now (X-180)
    for p in std::mem::take(&mut impls) {
        out.impls.push(p);
    }
    model::fold_impls(&mut out);
    if !lib.qualify.is_empty() {
        names::map_types(&mut out, &mut |t| lib.qualify.apply(t));
    }
    // each queue's job, once every route and job is in place and its types are qualified alike (X-1410)
    for app in out.applications_mut() {
        model::assign_queues(app);
    }
    Ok(out)
}

/// The types of every kit (reference/library/kits) that one of the modules imports, whole or by member, or that such a kit
/// imports itself.
fn imported_kit_types<'m>(modules: impl Iterator<Item = &'m fortis_names::project::Module>) -> std::collections::BTreeSet<String> {
    let imports = |p: &fortis_syntax::Parsed| -> Vec<String> {
        fortis_syntax::view::imports(fortis_syntax::view::N::new(&p.root, &p.toks)).iter().map(|i| i.path.join(".")).filter(|p| p.starts_with("fortis.")).collect()
    };
    let kits = fortis_names::library::repo_root().join("reference").join("library").join("kits");
    let mut todo: Vec<String> = modules.filter_map(|m| m.parsed.as_ref()).flat_map(|p| imports(p)).collect();
    let (mut seen, mut out) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    while let Some(path) = todo.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Some(kit) = std::fs::read_to_string(kits.join(format!("{path}.ft"))).ok().and_then(|text| fortis_syntax::parse_module(&text).ok()) else { continue };
        todo.extend(imports(&kit));
        out.extend(types_of(&kit, true));
    }
    out
}

/// The names of the types a module declares.
fn declared_types(m: &fortis_names::project::Module) -> std::collections::BTreeSet<String> {
    m.parsed.as_ref().map(|p| types_of(p, true)).unwrap_or_default()
}

fn types_of(parsed: &fortis_syntax::Parsed, observations: bool) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for d in fortis_syntax::view::declarations(fortis_syntax::view::N::new(&parsed.root, &parsed.toks)) {
        if matches!(d.kind, "class" | "enum" | "error" | "interface" | "mixin" | "type") || observations && d.kind == "observation" {
            if let Some(n) = d.name {
                out.insert(n);
            }
        }
    }
    out
}

pub fn build_source(src: &str, file: &str, lib: &build::LibIndex) -> Result<Program, (Vec<Record>, Vec<build::BuildError>)> {
    let syntax = fortis_syntax::check::try_parse(file, src, "module", 0);
    if !syntax.ok {
        return Err((syntax.records, vec![]));
    }
    let mut parsed = syntax.parsed.expect("successful module syntax has a tree");
    if !fortis_names::project::test_modules_enabled() { fortis_names::project::program_tree(&mut parsed.root); }
    let (records, built) = fortis_types::check::check_parsed_typed(&parsed, file, |ty, root| build::build_module(ty, root, "main", lib));
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    if !errors.is_empty() {
        return Err((errors, vec![]));
    }
    let mut program = built.map_err(|e| (vec![], e))?;
    if let Some(files) = program.http.as_mut().and_then(|h| h.files.as_mut()) {
        files.local.base = std::path::Path::new(file).parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        files.local.module = file.to_string();
    }
    Ok(program)
}

/// The kits whose declared errors the library links (`library_program`), so a route's `failures:`, `is` and a
/// construction find them: the data kit's, the mail kit's (Platform 4.7; X-1419), and the sign-in kit's
/// `SignInCancelled` and `SignInFailed` (X-1418).
pub const KIT_ERROR_MODULES: &[&str] = &["data", "mail", "security.openid"];

/// Check one library module (library/fortis/<m>.ft, or a kit's signatures in reference/library/kits for one of
/// `KIT_ERROR_MODULES`) under its module key and build the typed IR of its bodies (a kit's declared errors alone).
pub fn build_library_module(root: &std::path::Path, m: &str, lib: &build::LibIndex) -> Result<Program, (Vec<Record>, Vec<build::BuildError>)> {
    let kit = KIT_ERROR_MODULES.contains(&m);
    let file = if kit { format!("reference/library/kits/fortis.{m}.ft") } else { format!("library/fortis/{m}.ft") };
    let path = root.join(&file);
    let src = std::fs::read_to_string(&path).unwrap_or_default();
    let parsed = match fortis_syntax::parse_module(&src) {
        Ok(p) => p,
        Err(_) => return Err((vec![], vec![build::BuildError { line: 0, message: format!("{file} does not parse") }])),
    };
    let module = format!("fortis.{m}");
    let (records, built) = fortis_types::check::check_module_typed(&parsed, &file, &module, |ty, root| {
        if kit { build::build_error_module(ty, &module, lib) }
        else { build::build_module(ty, root, &module, lib) }
    });
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error").collect();
    match built {
        Ok(p) => Ok(p),
        Err(e) => Err((errors, e)),
    }
}

/// The core library's typed IR, built once per process.
/// The stack of the thread that builds the library's MIR (64 MiB, as the backend test fixture builds a program).
pub const LIBRARY_STACK: usize = 64 * 1024 * 1024;

/// The standard library's MIR. The builder recurses through each expression, a chain of frames per precedence
/// level, so its depth follows the library's deepest expression; an unoptimised build's frames are large, and a
/// caller's thread (2 MiB for a test thread) overflowed (the rc.3 release gate). The work runs on its own thread
/// with an explicit stack, as the VM's run and the test fixture's build do, whatever thread calls it.
pub fn library_program(root: &std::path::Path, lib: &build::LibIndex) -> Program {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("fortis-mir-library".into())
            .stack_size(LIBRARY_STACK)
            .spawn_scoped(s, || library_program_here(root, lib))
            .expect("spawn the library build thread")
            .join()
            .expect("the library build thread")
    })
}

fn library_program_here(root: &std::path::Path, lib: &build::LibIndex) -> Program {
    let mut out = Program::default();
    for m in build::LIBRARY_MODULES {
        if let Ok(p) = build_library_module(root, m, lib) {
            out.functions.extend(p.functions);
            out.types.extend(p.types);
            out.consts.extend(p.consts);
        }
    }
    // The data kit's and the sign-in kit's declared errors must be linked for typed matching and construction.
    // Their trusted authority types and private intrinsic signatures have no executable bodies here. The values of
    // `sqlite` blocks are classes with Fortis bodies (LR 16.3; X-1406): the data kit's functions link too.
    for m in KIT_ERROR_MODULES {
        if let Ok(p) = build_library_module(root, m, lib) {
            out.types.extend(p.types);
            if *m == "data" {
                out.functions.extend(p.functions);
            }
        }
    }
    out
}

/// A user program linked with the library: the library's functions, types and constants follow the user's, so a
/// lookup by name finds the user's declaration first. A library type whose bare name the user already declared is
/// kept under `Name@module` (`Currency@fortis.money`), the name the builder uses for that standard enum (D-142).
pub fn link(mut user: Program, lib: &Program) -> Program {
    let have: std::collections::HashSet<String> = user.functions.iter().map(|f| f.name.clone()).collect();
    user.functions.extend(lib.functions.iter().filter(|f| !have.contains(&f.name)).cloned());
    let tys: std::collections::HashSet<String> = user.types.iter().map(|t| t.name.clone()).collect();
    let mut extra = Vec::new();
    for t in &lib.types {
        if !tys.contains(&t.name) {
            extra.push(t.clone());
        } else if !is_user_module(&t.module) {
            let mut c = t.clone();
            c.name = format!("{}@{}", t.name, t.module);
            if !tys.contains(&c.name) {
                extra.push(c);
            }
        }
    }
    user.types.extend(extra);
    user.consts.extend(lib.consts.iter().cloned());
    user
}

pub mod web;
