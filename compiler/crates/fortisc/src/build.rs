//! `fortisc build` (DEL-43): a checked program to a native executable, offline, with a build manifest.
//!
//! - **Feature sets first** (PROG-ARC-03, PLAT-01-03): the check runs with the target's feature set, so a module
//!   the target lacks fails before any native step.
//! - **No build scripts, prebuilt runtime** (PROG-CMP-06): a package that ships one is refused. The runtime crates
//!   (`fortis-native`, `fortis-runtime`) are vendored path crates of the toolchain, built once into
//!   `build/native-runtime` (offline; their graph must hold no build script and nothing from a registry), and the
//!   generated program is compiled by rustc directly against that prebuilt rlib. A program that imports
//!   `fortis.http` links the runtime built with the `http` feature in `build/native-runtime-http` instead: its graph
//!   adds the reviewed crates of compiler/vendor (Tokio, hyper and rustls on ring), and only their four
//!   HTTP_BUILD_SCRIPTS run (PROG-CMP-06 as X-930 reads it).
//! - **Compile and link timed apart** (PROG-NFR-07): rustc links through this executable acting as the linker
//!   (`FORTIS_LINK_TIMES`), which runs `cc` and records how long it took. Generated files that did not change are
//!   not rewritten, so an unchanged program builds with nothing to compile or link.
//! - **Reproducible** (PROG-NFR-22): paths are remapped (`--remap-path-prefix`), the crate has one codegen unit, and
//!   the manifest lists its own nondeterministic fields; two clean clones give identical executables.
//! - **Exposed changes** (PROG-NFR-15): the manifest records code size (by ELF section) and allocation (per
//!   function: whether it allocates, its clones and reference counts), and the deltas from the previous build.
//! - **Trust** (PROG-ARC-05): for every function of the program, the trusted operations it reaches transitively:
//!   runtime intrinsics and the program's own foreign `trusted` functions.
//! - **Three notions apart** (PROG-ARC-06): the manifest names the target's feature set, each function's effects
//!   and each function's required authorities in separate fields.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};
use fortis_mir::model::{Callee, ExprKind, Program};

pub const SCHEMA: &str = "fortis.build/v1";

/// The fields of the manifest that differ between identical builds (disclosed, PROG-NFR-22).
pub const NONDETERMINISTIC: &[&str] = &["timings", "rewritten", "changes"];

/// Act as the linker when rustc invokes this executable with `FORTIS_LINK_TIMES` set: run the host linker with the same
/// arguments and append the milliseconds it took to that file.
pub fn link_shim() -> Option<i32> {
    let times = std::env::var_os("FORTIS_LINK_TIMES")?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let t0 = Instant::now();
    let linker = std::env::var_os("FORTIS_LINKER").unwrap_or_else(|| default_linker(cfg!(windows), cfg!(target_env = "msvc")).into());
    let status = std::process::Command::new(&linker).args(&args).status();
    if let Err(e) = &status { eprintln!("cannot run linker {}: {e}", shown(Path::new(&linker))); }
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&times) {
        let _ = writeln!(f, "{ms:.3}");
    }
    Some(status.map(|s| s.code().unwrap_or(1)).unwrap_or(1))
}

fn default_linker(windows: bool, msvc: bool) -> &'static str {
    if windows { if msvc { "link.exe" } else { "gcc" } } else { "cc" }
}

pub fn executable_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Section name -> size in bytes, for an ELF64 little-endian executable (empty for anything else).
pub fn elf_sections(bytes: &[u8]) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" || bytes[4] != 2 || bytes[5] != 1 {
        return out;
    }
    let u16_ = |o: usize| bytes.get(o..o + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_ = |o: usize| bytes.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let u64_ = |o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let (shoff, shentsize, shnum, shstrndx) = (u64_(0x28) as usize, u16_(0x3A), u16_(0x3C), u16_(0x3E));
    if shoff == 0 || shentsize < 64 || shstrndx >= shnum {
        return out;
    }
    let strtab = u64_(shoff + shstrndx * shentsize + 0x18) as usize;
    for i in 0..shnum {
        let h = shoff + i * shentsize;
        let name_off = strtab + u32_(h);
        let name: String = bytes.get(name_off..).map(|b| b.iter().take_while(|c| **c != 0).map(|c| *c as char).collect()).unwrap_or_default();
        if !name.is_empty() {
            out.insert(name, u64_(h + 0x20));
        }
    }
    out
}

/// Section name -> SHA-256 of its bytes (what two builds compare, section by section).
pub fn elf_section_digests(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" {
        return out;
    }
    let u16_ = |o: usize| bytes.get(o..o + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_ = |o: usize| bytes.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let u64_ = |o: usize| bytes.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let (shoff, shentsize, shnum, shstrndx) = (u64_(0x28) as usize, u16_(0x3A), u16_(0x3C), u16_(0x3E));
    if shoff == 0 || shentsize < 64 || shstrndx >= shnum {
        return out;
    }
    let strtab = u64_(shoff + shstrndx * shentsize + 0x18) as usize;
    for i in 0..shnum {
        let h = shoff + i * shentsize;
        let name: String = bytes.get(strtab + u32_(h)..).map(|b| b.iter().take_while(|c| **c != 0).map(|c| *c as char).collect()).unwrap_or_default();
        let (off, size, kind) = (u64_(h + 0x18) as usize, u64_(h + 0x20) as usize, u32_(h + 4));
        // SHT_NOBITS (.bss) has no bytes in the file
        let data = if kind == 8 { &[][..] } else { bytes.get(off..off + size).unwrap_or(&[]) };
        if !name.is_empty() {
            out.insert(name, fortis_names::sha256::sha256(data));
        }
    }
    out
}

/// Every function's direct callees: functions by name, and intrinsics (`intrinsic:` prefixed).
fn call_graph(prog: &Program) -> BTreeMap<String, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    for f in &prog.functions {
        let mut callees = BTreeSet::new();
        if let Some(b) = &f.body {
            fortis_validate::validate::walk_block(b, &mut |n| {
                if let fortis_validate::validate::Node::Expr(e) = n {
                    match &e.kind {
                        ExprKind::Call { callee: Callee::Func(name), .. } => {
                            callees.insert(name.clone());
                        }
                        ExprKind::Call { callee: Callee::Intrinsic(name), .. } => {
                            callees.insert(format!("intrinsic:{name}"));
                        }
                        ExprKind::FuncRef(name) => {
                            callees.insert(name.clone());
                        }
                        _ => {}
                    }
                }
            });
        }
        out.insert(f.name.clone(), callees);
    }
    out
}

/// For each function of the user's program, the trusted operations it reaches transitively (PROG-ARC-05).
pub fn trust(prog: &Program) -> Json {
    let graph = call_graph(prog);
    let foreign: BTreeSet<&str> = prog.functions.iter().filter(|f| f.body.is_none() && fortis_mir::model::is_user_module(&f.module)).map(|f| f.name.as_str()).collect();
    let mut rows = Vec::new();
    for f in prog.functions.iter().filter(|f| fortis_mir::model::is_user_module(&f.module) && f.body.is_some()) {
        let mut seen = BTreeSet::new();
        let mut todo = vec![f.name.clone()];
        let mut assumptions: BTreeMap<String, &str> = BTreeMap::new();
        while let Some(n) = todo.pop() {
            if !seen.insert(n.clone()) {
                continue;
            }
            for c in graph.get(&n).into_iter().flatten() {
                if let Some(i) = c.strip_prefix("intrinsic:") {
                    let kind = if i.starts_with("kit:") { "kit adapter" } else { "runtime intrinsic (fortis-native)" };
                    assumptions.insert(i.to_string(), kind);
                } else if foreign.contains(c.as_str()) {
                    assumptions.insert(c.clone(), "foreign trusted function");
                } else {
                    todo.push(c.clone());
                }
            }
        }
        let trusted_effects: Vec<String> = f.effects.effects.iter().filter(|(_, l)| l == "trusted").map(|(e, _)| e.clone()).collect();
        rows.push(Json::obj([
            ("operation", Json::str(&f.name)),
            ("line", Json::Int(f.line as i64)),
            ("trusted_effects", Json::strs(trusted_effects)),
            ("assumptions", Json::Arr(assumptions.into_iter().map(|(op, kind)| Json::obj([("operation", Json::str(&op)), ("kind", Json::str(kind))])).collect())),
        ]));
    }
    Json::Arr(rows)
}

/// Per-function allocation facts (PROG-NFR-15): whether it allocates, and its clones and reference counts.
pub fn allocation(prog: &Program, audit: &fortis_lower::Audit) -> BTreeMap<String, (bool, usize, usize)> {
    let mut out = BTreeMap::new();
    for f in prog.functions.iter().filter(|f| fortis_mir::model::is_user_module(&f.module) && f.body.is_some()) {
        let short = f.name.clone();
        let clones = audit.clones.iter().filter(|c| c.0 == short || short.ends_with(&format!("::{}", c.0)) || c.0.ends_with(&f.label)).count();
        let rcs = audit.refcounts.iter().filter(|c| c.0 == short || short.ends_with(&format!("::{}", c.0)) || c.0.ends_with(&f.label)).count();
        out.insert(f.name.clone(), (f.effects.has("alloc"), clones, rcs));
    }
    out
}

/// A package (or one of its dependencies) that ships a Cargo build script, which native builds refuse (PROG-CMP-06).
pub fn build_scripts(package_dirs: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    for d in package_dirs {
        let mut stack = vec![d.clone()];
        while let Some(p) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let path = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if !name.starts_with('.') && name != "target" && name != "build" {
                        stack.push(path);
                    }
                } else if name == "build.rs" {
                    out.push((d.clone(), path));
                } else if name == "Cargo.toml" && std::fs::read_to_string(&path).map_or(false, |t| t.lines().any(|l| l.trim_start().starts_with("build ") || l.trim_start().starts_with("build="))) {
                    out.push((d.clone(), path));
                }
            }
        }
    }
    out.sort();
    out
}

/// The record refusing a build script.
pub fn build_script_record(package: &Path, script: &Path) -> Record {
    Record::new(
        "E-NAM-032",
        format!("package {} ships a build script ({}): native builds execute no package build scripts; vendor a prebuilt crate instead", shown(&package), shown(&script)),
        "PROG-CMP-06",
        &fortis_names::resolve::rel(&package.join("project.yaml")),
        1,
        1,
        Json::obj([("name", Json::str(&shown(&script))), ("candidates", Json::Arr(vec![]))]),
    )
}

/// The record for a tool the native build needs that is missing or failed (`E-INT-003`, PROG-CMP-05): an
/// environment problem, reported before any generated code is compiled, never a crash and never a source error.
pub fn toolchain_record(file: &str, what: &str) -> Record {
    Record::new(
        "E-INT-003",
        format!("the native toolchain could not run ({what}): `fortisc build` needs cargo and rustc of the supported Rust release, and the C linker driver, on PATH"),
        "PROG-CMP-05",
        file,
        1,
        1,
        Json::obj([("reproduction", Json::str(what))]),
    )
}

/// A program that calls `fortis.security`'s token checks without importing `fortis.http` (v0.3 R19, X-926): their
/// signatures are ring's, which X-930 links only into a program that imports `fortis.http`, so the build stops here
/// with a record that says so, rather than with rustc's.
pub fn tokens_without_http_record(file: &str) -> Record {
    Record::new(
        "E-INT-003",
        "the token verifiers of fortis.security link with the HTTP runtime (X-926, X-930): a native program that calls them imports fortis.http, as every service does for its routes".to_string(),
        "PROG-CMP-05",
        file,
        1,
        1,
        Json::obj([("reproduction", Json::str("import fortis.http.server beside fortis.security"))]),
    )
}

/// The path flags every native compilation gets: the toolchain root and Cargo's home remapped (PROG-NFR-22).
pub fn remap_flags(root: &Path) -> Vec<String> {
    let home = std::env::var("CARGO_HOME").unwrap_or_else(|_| format!("{}/.cargo", std::env::var("HOME").unwrap_or_default()));
    vec![format!("--remap-path-prefix={}=/fortis", root.display()), format!("--remap-path-prefix={home}=/cargo")]
}

/// Why the runtime crates are not available: their graph breaks PROG-CMP-06, or a tool the build needs (cargo,
/// rustc, the linker) is missing or failed before any generated code was compiled.
#[derive(Debug)]
pub enum RuntimeError {
    Graph(String),
    Tool(String),
}

/// The crates.io crates whose build scripts a native build may run, and only for a program that imports
/// `fortis.http` (PROG-CMP-06 as X-930 reads it): ring compiles its C and assembly with `cc`; libc, httparse and
/// rustls probe the compiler's configuration. conformance/tools/vendor_tree.py holds the same list and checks it
/// against the vendored tree.
pub const HTTP_BUILD_SCRIPTS: &[&str] = &["httparse", "libc", "ring", "rustls"];
pub const DATA_BUILD_SCRIPTS: &[&str] = &["libsqlite3-sys"];

/// Where the runtime is prebuilt: one directory for every program, and another for the programs that import
/// `fortis.http`, whose runtime has the `http` feature and the vendored HTTP stack (X-898). Each keeps its own Cargo
/// cache, so building one never rebuilds the other, and a program that imports no `fortis.http` is compiled against
/// a directory that holds none of the vendored crates.
pub fn runtime_dir(root: &Path, http: bool) -> PathBuf {
    runtime_dir_with_data(root, http, false)
}

pub fn runtime_dir_with_data(root: &Path, http: bool, data: bool) -> PathBuf {
    root.join("build").join(match (http, data) {
        (false, false) => "native-runtime", (true, false) => "native-runtime-http",
        (false, true) => "native-runtime-data", (true, true) => "native-runtime-http-data",
    })
}

/// The runtime crates built once (PROG-CMP-06): the rlib of `fortis-native` and the directory of its
/// dependencies, after checking their crate graph: the toolchain's path crates with no build script and, only with
/// `http`, the crates of compiler/vendor, of which only HTTP_BUILD_SCRIPTS have build scripts. Cargo runs from the
/// repository's root, whose .cargo/config.toml replaces crates.io with compiler/vendor.
pub fn prebuilt_runtime(root: &Path, http: bool) -> Result<(PathBuf, PathBuf), RuntimeError> {
    prebuilt_runtime_with_data(root, http, false)
}

pub fn prebuilt_runtime_with_data(root: &Path, http: bool, data: bool) -> Result<(PathBuf, PathBuf), RuntimeError> {
    let manifest = root.join("compiler").join("crates").join("fortis-native").join("Cargo.toml");
    let (problems, graph) = runtime_graph_with_data(root, &manifest, http, data).map_err(|e| RuntimeError::Tool(format!("cargo metadata: {e}")))?;
    if !problems.is_empty() {
        return Err(RuntimeError::Graph(problems.join("; ")));
    }
    let target = runtime_dir_with_data(root, http, data);
    // an isolated root may take the runtime another isolated root built from the same inputs (D-2263)
    let Some(store) = crate::runtime_store::Store::for_build(root, http, data) else {
        return cargo_runtime(root, &manifest, &target, http, data).map(|a| a.paths(&target));
    };
    store.runtime(root, &graph, &target, || cargo_runtime(root, &manifest, &target, http, data)).map(|a| a.paths(&target))
}

/// The runtime as `cargo build` makes it in `target`, installed there for rustc (`install_artifacts`).
fn cargo_runtime(root: &Path, manifest: &Path, target: &Path, http: bool, data: bool) -> Result<Artifacts, RuntimeError> {
    let mut cargo = std::process::Command::new("cargo");
    // the artifact messages say where cargo put each library; its directory layout is not an interface (D-2182)
    cargo.args(["build", "--release", "--offline", "--quiet", "--message-format", "json-render-diagnostics", "-p", "fortis-native", "--manifest-path"]).arg(&manifest);
    if http {
        cargo.args(["--features", "fortis-native/http"]);
    }
    if data {
        // Rust remapping does not reach the C/assembly debug records retained in the http+data archive.
        // cc parses CFLAGS with shell quoting; quote this one argument so a root with spaces stays one flag.
        let flag = format!("-ffile-prefix-map={}=/fortis", root.display()).replace('\\', "\\\\").replace('"', "\\\"");
        if !cfg!(target_env = "msvc") {
            cargo.env("CC_SHELL_ESCAPED_FLAGS", "1");
            cargo.env("CFLAGS", format!("{} \"{}\"", std::env::var("CFLAGS").unwrap_or_default(), flag));
        }
        cargo.args(["--features", "fortis-native/data"]);
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy();
            if name.starts_with("LIBSQLITE3_") || name.starts_with("SQLITE_MAX_") { cargo.env_remove(key); }
        }
    }
    let o = cargo
        .current_dir(root)
        .env("CARGO_TARGET_DIR", target)
        .env("RUSTFLAGS", remap_flags(root).join(" "))
        .output()
        .map_err(|e| RuntimeError::Tool(format!("cargo: {e}")))?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr).lines().find(|l| l.starts_with("error")).unwrap_or("the runtime did not build").to_string();
        return Err(RuntimeError::Tool(format!("cargo build of the runtime: {why}")));
    }
    let artifacts = parse_artifacts(&String::from_utf8_lossy(&o.stdout)).map_err(RuntimeError::Tool)?;
    install_artifacts(target, &artifacts).map_err(RuntimeError::Tool)?;
    Ok(artifacts)
}

/// What a runtime build produced, from cargo's artifact messages: the `fortis_native` rlib, every other library, the
/// crates and the packages whose build scripts ran.
#[derive(Clone, Debug, PartialEq)]
pub struct Artifacts {
    pub rlib: PathBuf,
    pub libraries: Vec<PathBuf>,
    pub crates: BTreeSet<String>,
    pub scripts: BTreeSet<String>,
}

impl Artifacts {
    /// The rlib and the directory of the other libraries in `target`, as rustc takes them (`install_artifacts`).
    pub fn paths(&self, target: &Path) -> (PathBuf, PathBuf) {
        (self.rlib.clone(), target.join("release").join("fortis-deps"))
    }
}

/// `parse_artifacts` and `install_artifacts`: the rlib and the directory of the other libraries.
#[cfg(test)]
pub fn runtime_artifacts(target: &Path, messages: &str) -> Result<(PathBuf, PathBuf), String> {
    let artifacts = parse_artifacts(messages)?;
    Ok((artifacts.rlib.clone(), install_artifacts(target, &artifacts)?))
}

/// The prebuilt runtime as cargo's artifact messages report it, rather than its directory layout, which is not an
/// interface: cargo 1.100 moved the libraries from `release/deps` into a directory per build unit (D-2182). The
/// `fortis_native` rlib, every other library, the runtime's crates and the packages whose build scripts ran.
pub fn parse_artifacts(messages: &str) -> Result<Artifacts, String> {
    let mut rlib = None;
    let mut libraries = Vec::new();
    let mut crates = BTreeSet::new();
    let mut scripts = BTreeSet::new();
    for line in messages.lines() {
        let Ok(m) = Json::parse(line) else { continue };
        let reason = m.get("reason").and_then(Json::as_str).unwrap_or("");
        if reason == "build-script-executed" {
            if let Some(id) = m.get("package_id").and_then(Json::as_str) {
                scripts.insert(package_name(id));
            }
            continue;
        }
        if reason != "compiler-artifact" {
            continue;
        }
        let name = m.get("target").and_then(|t| t.get("name")).and_then(Json::as_str).unwrap_or("").to_string();
        let files = m.get("filenames").and_then(Json::as_arr).cloned().unwrap_or_default();
        for file in files.iter().filter_map(Json::as_str).map(PathBuf::from) {
            let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "rlib" | "rmeta" | "so" | "dylib" | "dll") {
                continue; // a build script's executable, debug information
            }
            if name == "fortis_native" {
                if ext == "rlib" {
                    rlib = Some(file);
                }
            } else {
                crates.insert(name.clone());
                libraries.push(file);
            }
        }
    }
    let rlib = rlib.ok_or("cargo reported no rlib for fortis-native")?;
    crates.insert("fortis_native".to_string());
    Ok(Artifacts { rlib, libraries, crates, scripts })
}

/// The prebuilt runtime as rustc takes it. `release/fortis-deps` gets a hard link to (or an atomic copy of) every
/// library the build produced besides `fortis_native`, so that rustc reads them through one `-L dependency=`; a file
/// there that this build did not produce is removed, since two builds of one crate would be ambiguous. Links are only
/// added and stale ones removed, never the directory, so that native builds running at once over one runtime (the
/// gate's steps) see it whole. `release/fortis-runtime.json` names the runtime's crates, the packages whose build
/// scripts ran (which conformance/tools/build_check.py checks) and the `fortis_native` rlib. Returns the directory.
pub fn install_artifacts(target: &Path, artifacts: &Artifacts) -> Result<PathBuf, String> {
    let Artifacts { rlib, libraries, crates, scripts } = artifacts;
    let dir = target.join("release").join("fortis-deps");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", shown(&dir)))?;
    let mut names = BTreeSet::new();
    for library in libraries {
        let Some(file) = library.file_name() else { continue };
        names.insert(file.to_os_string());
        let to = dir.join(file);
        // cargo names a library by its build unit, not by its content: one it builds again (its sources changed) has
        // the name of the one linked here before, so a link is kept only while it is that library as it is now; else
        // the library is linked (or copied) beside it and renamed over it, so a build reading the directory sees the
        // old library or the new one whole (D-2224)
        if current(library, &to) {
            continue;
        }
        let part = dir.join(format!(".{}.{}", file.to_string_lossy(), std::process::id()));
        let _ = std::fs::remove_file(&part);
        std::fs::hard_link(library, &part)
            .or_else(|_| std::fs::copy(library, &part).and_then(|_| keep_time(library, &part)))
            .and_then(|_| std::fs::rename(&part, &to))
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                format!("{}: {e}", shown(&to))
            })?;
    }
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", shown(&dir)))?.flatten() {
        let file = entry.file_name();
        if !names.contains(&file) && !file.to_string_lossy().starts_with('.') {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let record = Json::obj([("crates", Json::strs(crates.iter().cloned())), ("build_scripts", Json::strs(scripts.iter().cloned())), ("rlib", Json::str(shown(rlib)))]);
    let manifest = target.join("release").join("fortis-runtime.json");
    let part = target.join("release").join(format!(".fortis-runtime.json.{}", std::process::id()));
    std::fs::write(&part, record.to_line() + "\n").and_then(|_| std::fs::rename(&part, &manifest)).map_err(|e| format!("{}: {e}", shown(&manifest)))?;
    Ok(dir)
}

/// Whether `link` is `library` as it is now: the same file (a hard link of it, on a host whose standard library names
/// a file's identity), or a file of its length and modification time (a hard link anywhere, or a copy given its time).
/// A library cargo built again under the same name is a new file with a new time, so the link to the old one is not
/// current (D-2224).
fn current(library: &Path, link: &Path) -> bool {
    let (Ok(now), Ok(linked)) = (std::fs::metadata(library), std::fs::metadata(link)) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (now.dev(), now.ino()) == (linked.dev(), linked.ino()) {
            return true;
        }
    }
    let time = now.modified().ok();
    time.is_some() && now.len() == linked.len() && time == linked.modified().ok()
}

/// Give a copy of a library the library's modification time, by which `current` knows it.
fn keep_time(library: &Path, copy: &Path) -> std::io::Result<()> {
    let time = std::fs::metadata(library)?.modified()?;
    std::fs::File::options().write(true).open(copy)?.set_modified(time)
}

/// A package's name from cargo's package id: `path+file:///…/fortis-native#0.1.0` (the name is the directory's when the
/// fragment holds only a version), `registry+…#ring@0.17.8`, or the older `ring 0.17.8 (registry+…)`.
fn package_name(id: &str) -> String {
    match id.rsplit_once('#') {
        Some((_, fragment)) if fragment.contains('@') => fragment.split('@').next().unwrap_or(fragment).to_string(),
        Some((url, _)) => url.rsplit('/').next().unwrap_or(url).to_string(),
        None => id.split_whitespace().next().unwrap_or(id).to_string(),
    }
}

/// The problems of `fortis-native`'s crate graph on this host (from `cargo metadata --offline`, with the `http`
/// feature when `http`); empty when the graph is clean. `cargo metadata` resolves the whole workspace, so the
/// workspace members' default features are left out (`fortisc`'s default `http`, X-931, would otherwise show the HTTP
/// stack in every program's runtime graph); `cargo build -p fortis-native` never selects them.
pub fn runtime_graph_problems(root: &Path, manifest: &Path, http: bool) -> Result<Vec<String>, String> {
    runtime_graph_with_data(root, manifest, http, false).map(|(problems, _)| problems)
}

/// `runtime_graph_problems` with `data` too, and the graph: the workspace's root and the directory of every package
/// reachable from `fortis-native` (the runtime store's inputs, D-2263).
pub fn runtime_graph_with_data(root: &Path, manifest: &Path, http: bool, data: bool) -> Result<(Vec<String>, Graph), String> {
    let mut cargo = std::process::Command::new("cargo");
    cargo.args(["metadata", "--offline", "--format-version", "1", "--no-default-features", "--filter-platform", fortis_names::features::host_target(), "--manifest-path"]).arg(manifest);
    if http {
        cargo.args(["--features", "fortis-native/http"]);
    }
    if data { cargo.args(["--features", "fortis-native/data"]); }
    let o = cargo.current_dir(root).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).lines().find(|l| l.contains("error")).unwrap_or("cargo metadata failed").to_string());
    }
    let j = Json::parse(&String::from_utf8_lossy(&o.stdout)).map_err(|e| format!("cargo metadata: {e}"))?;
    let crates_dir = manifest.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_default();
    Ok((graph_problems_with_data(&j, &crates_dir, &root.join("compiler").join("vendor"), http, data)?, graph(&j)))
}

/// The packages a runtime build compiles: the workspace's root, and the directory of every package reachable from
/// `fortis-native` through any dependency, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub workspace: PathBuf,
    pub packages: Vec<PathBuf>,
}

pub fn graph(j: &Json) -> Graph {
    let s = |v: Option<&Json>| match v {
        Some(Json::Str(x)) => x.clone(),
        _ => String::new(),
    };
    let packages: BTreeMap<String, &Json> = match j.get("packages") {
        Some(Json::Arr(ps)) => ps.iter().map(|p| (s(p.get("id")), p)).collect(),
        _ => BTreeMap::new(),
    };
    let deps: BTreeMap<String, Vec<String>> = match j.get("resolve").and_then(|r| r.get("nodes")) {
        Some(Json::Arr(ns)) => ns.iter().map(|n| (s(n.get("id")), match n.get("dependencies") {
            Some(Json::Arr(d)) => d.iter().map(|x| s(Some(x))).collect(),
            _ => vec![],
        })).collect(),
        _ => BTreeMap::new(),
    };
    let mut todo: Vec<String> = packages.iter().filter(|(_, p)| s(p.get("name")) == "fortis-native").map(|(id, _)| id.clone()).collect();
    let mut seen = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(p) = packages.get(&id) {
            if let Some(dir) = PathBuf::from(s(p.get("manifest_path"))).parent() {
                dirs.insert(dir.to_path_buf());
            }
        }
        todo.extend(deps.get(&id).cloned().unwrap_or_default());
    }
    Graph { workspace: PathBuf::from(s(j.get("workspace_root"))), packages: dirs.into_iter().collect() }
}

/// What breaks PROG-CMP-06 in a `cargo metadata` graph walked from `fortis-native`: a crate that is not one of the
/// toolchain's path crates (under `crates_dir`), or a crate with a build script. With `http` (X-930), a crates.io
/// crate vendored under `vendor_dir` is allowed, and so is the build script of one that HTTP_BUILD_SCRIPTS names.
pub fn graph_problems(j: &Json, crates_dir: &Path, vendor_dir: &Path, http: bool) -> Result<Vec<String>, String> {
    graph_problems_with_data(j, crates_dir, vendor_dir, http, false)
}

pub fn graph_problems_with_data(j: &Json, crates_dir: &Path, vendor_dir: &Path, http: bool, data: bool) -> Result<Vec<String>, String> {
    let s = |v: Option<&Json>| match v {
        Some(Json::Str(x)) => x.clone(),
        _ => String::new(),
    };
    let packages: BTreeMap<String, &Json> = match j.get("packages") {
        Some(Json::Arr(ps)) => ps.iter().map(|p| (s(p.get("id")), p)).collect(),
        _ => BTreeMap::new(),
    };
    let deps: BTreeMap<String, Vec<String>> = match j.get("resolve").and_then(|r| r.get("nodes")) {
        Some(Json::Arr(ns)) => ns.iter().map(|n| (s(n.get("id")), match n.get("dependencies") {
            Some(Json::Arr(d)) => d.iter().map(|x| s(Some(x))).collect(),
            _ => vec![],
        })).collect(),
        _ => BTreeMap::new(),
    };
    let start = packages.iter().find(|(_, p)| s(p.get("name")) == "fortis-native").map(|(id, _)| id.clone()).ok_or("fortis-native is not in the workspace")?;
    let (mut seen, mut todo, mut out) = (BTreeSet::new(), vec![start], Vec::new());
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(p) = packages.get(&id) else { continue };
        let name = s(p.get("name"));
        let place = PathBuf::from(s(p.get("manifest_path")));
        let path_crate = matches!(p.get("source"), Some(Json::Null) | None);
        let vendored = (http || data) && !path_crate && s(p.get("source")).starts_with("registry+") && place.starts_with(vendor_dir);
        if !path_crate && !vendored {
            out.push(if http || data {
                format!("{name}: not a vendored crate of compiler/vendor")
            } else {
                format!("{name}: not a vendored path crate (only a program that imports fortis.http links the crates of compiler/vendor)")
            });
        }
        if path_crate && !place.starts_with(crates_dir) {
            out.push(format!("{name}: outside the toolchain's crates"));
        }
        if let Some(Json::Arr(ts)) = p.get("targets") {
            if ts.iter().any(|t| matches!(t.get("kind"), Some(Json::Arr(k)) if k.contains(&Json::str("custom-build")))) && !(vendored && ((http && HTTP_BUILD_SCRIPTS.contains(&name.as_str())) || (data && DATA_BUILD_SCRIPTS.contains(&name.as_str())))) {
                out.push(format!("{name}: has a build script"));
            }
        }
        todo.extend(deps.get(&id).cloned().unwrap_or_default());
    }
    Ok(out)
}

/// Put `bytes` at `out` without truncating a previous executable. An unchanged file is left in place and, on
/// Unix, made runnable if its mode was cleared. A new file is written to a sibling temporary, marked runnable,
/// then renamed over `out`, so a short write or a failed mode change leaves the previous executable (D-55).
pub fn publish_executable(out: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(old) = std::fs::read(out) {
        if old == bytes {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(out).map(|m| m.permissions().mode()).unwrap_or(0);
                if mode & 0o111 != 0o111 {
                    std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("the executable at {} could not be made runnable ({e})", shown(&out)))?;
                }
            }
            return Ok(());
        }
    }
    let name = out.file_name().and_then(|n| n.to_str()).unwrap_or("fortis-out");
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".{name}.tmp"));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("the executable could not be written to {} ({e})", shown(&out)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("the executable at {} could not be made runnable ({e})", shown(&out)));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, out) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("the executable could not be written to {} ({e})", shown(&out)));
    }
    Ok(())
}

/// rustc's arguments for the generated program: the release settings the lowering's Cargo.toml names, against the
/// prebuilt runtime, linked through `linker`.
pub fn rustc_args(root: &Path, crate_name: &str, main_rs: &Path, out: &Path, rlib: &Path, deps: &Path, linker: &Path) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--crate-name".into(),
        crate_name.into(),
        "--edition=2021".into(),
        "--crate-type".into(),
        "bin".into(),
        main_rs.display().to_string(),
        "-C".into(),
        "opt-level=3".into(),
        "-C".into(),
        "codegen-units=1".into(),
        "-C".into(),
        "panic=abort".into(),
        "-C".into(),
        "overflow-checks=on".into(),
        "-C".into(),
        "strip=debuginfo".into(),
        "-C".into(),
        format!("linker={}", linker.display()),
        "-L".into(),
        format!("dependency={}", deps.display()),
        "--extern".into(),
        format!("fortis_native={}", rlib.display()),
        "-o".into(),
        out.display().to_string(),
    ];
    a.extend(remap_flags(root));
    a
}

/// What a build measured and produced, as the manifest's JSON.
pub struct Manifest {
    pub program: String,
    pub target: String,
    pub features: BTreeSet<String>,
    pub inputs: Vec<(String, String)>,
    pub generated: Vec<(String, String)>,
    pub rewritten: Vec<String>,
    pub binary: Option<(String, u64, BTreeMap<String, u64>)>,
    pub allocation: BTreeMap<String, (bool, usize, usize)>,
    pub effects: BTreeMap<String, (Vec<String>, Vec<String>)>,
    pub trust: Json,
    pub timings: Vec<(&'static str, f64)>,
    pub compiler: String,
    pub stdlib: String,
}

impl Manifest {
    pub fn to_json(&self, previous: Option<&Json>) -> Json {
        let strmap = |v: &[(String, String)]| Json::Obj(v.iter().map(|(k, x)| (k.clone(), Json::str(x))).collect());
        let alloc = Json::Obj(
            self.allocation
                .iter()
                .map(|(f, (a, c, r))| (f.clone(), Json::obj([("allocates", Json::Bool(*a)), ("clones", Json::Int(*c as i64)), ("refcounts", Json::Int(*r as i64))])))
                .collect(),
        );
        let functions = Json::Obj(self.effects.iter().map(|(f, (e, a))| (f.clone(), Json::obj([("effects", Json::strs(e.clone())), ("authorities", Json::strs(a.clone()))]))).collect());
        let binary = match &self.binary {
            Some((sha, size, sections)) => Json::obj([
                ("sha256", Json::str(sha)),
                ("bytes", Json::Int(*size as i64)),
                ("sections_status", Json::str(if sections.is_empty() { "unavailable" } else { "available" })),
                ("sections", Json::Obj(sections.iter().filter(|(k, _)| [".text", ".rodata", ".data", ".bss", ".eh_frame"].contains(&k.as_str())).map(|(k, v)| (k.clone(), Json::Int(*v as i64))).collect())),
            ]),
            None => Json::Null,
        };
        let mut m = BTreeMap::new();
        m.insert("schema".to_string(), Json::str(SCHEMA));
        m.insert("program".into(), Json::str(&self.program));
        m.insert("target".into(), Json::obj([("triple", Json::str(&self.target)), ("feature_set", Json::strs(self.features.iter().cloned().collect::<Vec<_>>()))]));
        m.insert("toolchain".into(), Json::obj([("compiler", Json::str(&self.compiler)), ("stdlib", Json::str(&self.stdlib))]));
        m.insert("inputs".into(), strmap(&self.inputs));
        m.insert("generated".into(), strmap(&self.generated));
        m.insert("binary".into(), binary.clone());
        m.insert("allocation".into(), alloc.clone());
        m.insert("functions".into(), functions);
        m.insert("trust".into(), self.trust.clone());
        m.insert("rewritten".into(), Json::strs(self.rewritten.clone()));
        m.insert("timings".into(), Json::Obj(self.timings.iter().map(|(k, v)| (format!("{k}_ms"), Json::str(&format!("{v:.1}")))).collect()));
        m.insert("nondeterministic".into(), Json::strs(NONDETERMINISTIC.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
        if let Some(prev) = previous {
            m.insert("changes".into(), changes(prev, &binary, &alloc));
        }
        Json::Obj(m)
    }
}

/// Code size and allocation deltas from the previous manifest (PROG-NFR-15).
fn changes(prev: &Json, binary: &Json, alloc: &Json) -> Json {
    let int = |j: Option<&Json>| match j {
        Some(Json::Int(i)) => *i,
        _ => 0,
    };
    let mut size = BTreeMap::new();
    size.insert("bytes".to_string(), Json::Int(int(binary.get("bytes")) - int(prev.get("binary").and_then(|b| b.get("bytes")))));
    if let Some(Json::Obj(secs)) = binary.get("sections") {
        for (k, v) in secs {
            let before = int(prev.get("binary").and_then(|b| b.get("sections")).and_then(|s| s.get(k)));
            size.insert(k.clone(), Json::Int(int(Some(v)) - before));
        }
    }
    let (Json::Obj(now), Some(Json::Obj(before))) = (alloc, prev.get("allocation")) else {
        return Json::obj([("code_size", Json::Obj(size)), ("allocation", Json::Arr(vec![]))]);
    };
    let mut alloc_changes = Vec::new();
    for f in now.keys().chain(before.keys()).collect::<BTreeSet<_>>() {
        let (a, b) = (now.get(f), before.get(f));
        if a != b {
            alloc_changes.push(Json::obj([("function", Json::str(f)), ("before", b.cloned().unwrap_or(Json::Null)), ("after", a.cloned().unwrap_or(Json::Null))]));
        }
    }
    Json::obj([("code_size", Json::Obj(size)), ("allocation", Json::Arr(alloc_changes))])
}

/// Compiler diagnostics from a cargo build's stderr, in the order rustc wrote them.
///
/// Cargo redraws its progress with a bare carriage return (`CARGO_TERM_PROGRESS_WHEN`, and the width).
/// `str::lines` does not split on a bare `\r`, so the first error is glued to the progress line and the lines
/// that do start with `error` are a later pair: the same failure then reads as a different diagnostic. Color
/// (`CARGO_TERM_COLOR`) prefixes the line with an ANSI sequence, and a wrapped line can be indented. Splitting
/// on `\r` as well, stripping that decoration, and skipping cargo's own summary (`could not compile`,
/// `aborting due to`) leaves the compiler's lines.
pub fn compiler_error_lines(stderr: &str) -> Vec<String> {
    stderr
        .split(['\n', '\r'])
        .map(|l| strip_ansi(l).trim().to_string())
        .filter(|l| l.starts_with("error") && !l.starts_with("error: could not compile") && !l.starts_with("error: aborting due to"))
        .collect()
}

/// Drop CSI color sequences (`ESC [ … m`). The diagnostic text, including non-ASCII, stays.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn package_names_from_every_id_form() {
        assert_eq!(super::package_name("path+file:///r/compiler/crates/fortis-native#0.1.0"), "fortis-native");
        assert_eq!(super::package_name("path+file:///r/compiler/crates/native#fortis-native@0.1.0"), "fortis-native");
        assert_eq!(super::package_name("registry+https://github.com/rust-lang/crates.io-index#ring@0.17.8"), "ring");
        assert_eq!(super::package_name("ring 0.17.8 (registry+https://github.com/rust-lang/crates.io-index)"), "ring");
    }

    #[test]
    fn the_runtime_comes_from_cargo_messages_whatever_its_layout() {
        // cargo 1.100's layout: a directory per build unit (D-2182)
        let root = std::env::temp_dir().join(format!("fortis-runtime-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let unit = |pkg: &str, file: &str| {
            let dir = root.join("release").join("build").join(pkg).join("0123").join("out");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), file).unwrap();
            dir.join(file).display().to_string().replace('\\', "/")
        };
        let native = unit("fortis-native", "libfortis_native-1.rlib");
        let runtime = unit("fortis-runtime", "libfortis_runtime-2.rlib");
        let meta = unit("fortis-runtime", "libfortis_runtime-2.rmeta");
        let script = unit("ring", "build-script-build");
        let lines = [
            format!(r#"{{"reason":"compiler-artifact","package_id":"path+file:///r/fortis-runtime#0.1.0","target":{{"name":"fortis_runtime","kind":["lib"]}},"filenames":["{runtime}","{meta}"]}}"#),
            format!(r#"{{"reason":"compiler-artifact","package_id":"registry+x#ring@0.17.8","target":{{"name":"build-script-build","kind":["custom-build"]}},"filenames":["{script}"]}}"#),
            r#"{"reason":"build-script-executed","package_id":"registry+x#ring@0.17.8"}"#.to_string(),
            format!(r#"{{"reason":"compiler-artifact","package_id":"path+file:///r/fortis-native#0.1.0","target":{{"name":"fortis_native","kind":["lib"]}},"filenames":["{native}"]}}"#),
            r#"{"reason":"build-finished","success":true}"#.to_string(),
        ];
        let deps = root.join("release").join("fortis-deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join("libfortis_runtime-0.rlib"), "a stale build").unwrap();
        let (rlib, dir) = super::runtime_artifacts(&root, &lines.join("\n")).unwrap();
        assert_eq!((rlib, dir.clone()), (PathBuf::from(&native), deps.clone()));
        let mut held: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        held.sort();
        assert_eq!(held, ["libfortis_runtime-2.rlib", "libfortis_runtime-2.rmeta"]);
        assert_eq!(std::fs::read_to_string(dir.join("libfortis_runtime-2.rlib")).unwrap(), "libfortis_runtime-2.rlib");
        let manifest = std::fs::read_to_string(root.join("release").join("fortis-runtime.json")).unwrap();
        let manifest = Json::parse(manifest.trim()).unwrap();
        assert_eq!(manifest.get("build_scripts"), Some(&Json::strs(["ring"])));
        assert_eq!(manifest.get("crates"), Some(&Json::strs(["fortis_native", "fortis_runtime"])));
        assert_eq!(manifest.get("rlib").and_then(Json::as_str), Some(native.as_str()));
        // the same build again changes nothing, and a build with no fortis_native rlib is refused
        assert!(super::runtime_artifacts(&root, &lines.join("\n")).is_ok());
        assert!(super::runtime_artifacts(&root, &lines[..3].join("\n")).is_err());
        // cargo builds a library again under the same name (its sources changed): the directory gets the new one, and
        // nothing of the swap is left beside it (D-2224)
        std::fs::remove_file(&runtime).unwrap();
        std::fs::write(&runtime, "libfortis_runtime-2.rlib, built again").unwrap();
        assert!(super::runtime_artifacts(&root, &lines.join("\n")).is_ok());
        assert_eq!(std::fs::read_to_string(dir.join("libfortis_runtime-2.rlib")).unwrap(), "libfortis_runtime-2.rlib, built again");
        assert!(super::current(Path::new(&runtime), &dir.join("libfortis_runtime-2.rlib")));
        assert!(!super::current(Path::new(&meta), &dir.join("libfortis_runtime-2.rlib")));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["libfortis_runtime-2.rlib", "libfortis_runtime-2.rmeta"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn this_executable_has_a_text_section() {
        let exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let s = elf_sections(&exe);
        if cfg!(target_os = "linux") {
            assert!(s.get(".text").copied().unwrap_or(0) > 0, "{s:?}");
        } else {
            assert!(s.is_empty(), "non-ELF measurements must stay unavailable: {s:?}");
        }
        assert_eq!(elf_section_digests(&exe).len(), s.len());
    }

    #[test]
    fn host_linker_and_non_elf_measurements() {
        assert_eq!(executable_name("fortisd"), if cfg!(windows) { "fortisd.exe" } else { "fortisd" });
        assert_eq!(default_linker(false, false), "cc");
        assert_eq!(default_linker(true, false), "gcc");
        assert_eq!(default_linker(true, true), "link.exe");
        for bytes in [b"MZ".as_slice(), b"\xcf\xfa\xed\xfe".as_slice(), b""] {
            assert!(elf_sections(bytes).is_empty());
            assert!(elf_section_digests(bytes).is_empty());
        }
    }

    /// A `cargo metadata` graph: fortis-native, then each (name, source, manifest directory, has a build script) as
    /// its dependency, in a chain.
    fn graph(crates: &[(&str, Option<&str>, &str, bool)]) -> Json {
        let mut packages = vec![r#"{"id":"n","name":"fortis-native","source":null,"manifest_path":"/r/compiler/crates/fortis-native/Cargo.toml","targets":[{"kind":["lib"]}]}"#.to_string()];
        let mut nodes = Vec::new();
        let mut prev = "n".to_string();
        for (i, (name, source, dir, build)) in crates.iter().enumerate() {
            let id = format!("p{i}");
            let kinds = if *build { r#"[{"kind":["lib"]},{"kind":["custom-build"]}]"# } else { r#"[{"kind":["lib"]}]"# };
            let source = source.map_or("null".to_string(), |s| format!("{s:?}"));
            packages.push(format!(r#"{{"id":"{id}","name":"{name}","source":{source},"manifest_path":"{dir}/Cargo.toml","targets":{kinds}}}"#));
            nodes.push(format!(r#"{{"id":"{prev}","dependencies":["{id}"]}}"#));
            prev = id;
        }
        Json::parse(&format!(r#"{{"packages":[{}],"resolve":{{"nodes":[{}]}}}}"#, packages.join(","), nodes.join(","))).unwrap()
    }

    fn problems(crates: &[(&str, Option<&str>, &str, bool)], http: bool) -> Vec<String> {
        graph_problems(&graph(crates), Path::new("/r/compiler/crates"), Path::new("/r/compiler/vendor"), http).unwrap()
    }

    const REGISTRY: Option<&str> = Some("registry+https://github.com/rust-lang/crates.io-index");

    #[test]
    fn the_runtime_of_a_program_without_http_holds_only_path_crates_without_build_scripts() {
        assert!(problems(&[("fortis-runtime", None, "/r/compiler/crates/fortis-runtime", false)], false).is_empty());
        // a vendored crate, even one whose build script HTTP allows, is refused when the program does not import fortis.http
        let p = problems(&[("fortis-runtime", None, "/r/compiler/crates/fortis-runtime", false), ("ring", REGISTRY, "/r/compiler/vendor/ring-0.17.14", true)], false);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].starts_with("ring: not a vendored path crate") && p[1] == "ring: has a build script", "{p:?}");
        assert_eq!(problems(&[("fortis-runtime", None, "/r/compiler/crates/fortis-runtime", true)], false), vec!["fortis-runtime: has a build script"]);
        assert_eq!(problems(&[("elsewhere", None, "/r/other/elsewhere", false)], false), vec!["elsewhere: outside the toolchain's crates"]);
    }

    #[test]
    fn data_scripts_are_allowed_only_with_data_and_runtime_caches_are_separate() {
        for name in DATA_BUILD_SCRIPTS {
            let j = graph(&[(*name, REGISTRY, "/r/compiler/vendor/x", true)]);
            for http in [false, true] {
                let check = |data| graph_problems_with_data(&j, Path::new("/r/compiler/crates"), Path::new("/r/compiler/vendor"), http, data).unwrap();
                assert!(check(true).is_empty());
                assert!(!check(false).is_empty());
            }
        }
        let j = graph(&[("ring", REGISTRY, "/r/compiler/vendor/x", true)]);
        assert_eq!(graph_problems_with_data(&j, Path::new("/r/compiler/crates"), Path::new("/r/compiler/vendor"), false, true).unwrap(), vec!["ring: has a build script"]);
        assert_eq!(runtime_dir_with_data(Path::new("/r"), false, true), Path::new("/r/build/native-runtime-data"));
        assert_eq!(runtime_dir_with_data(Path::new("/r"), true, true), Path::new("/r/build/native-runtime-http-data"));
    }

    #[test]
    fn the_http_runtime_adds_the_vendored_crates_and_only_their_four_build_scripts() {
        let mut chain = vec![("fortis-runtime", None, "/r/compiler/crates/fortis-runtime", false), ("tokio", REGISTRY, "/r/compiler/vendor/tokio-1.54.1", false)];
        for name in HTTP_BUILD_SCRIPTS {
            chain.push((*name, REGISTRY, "/r/compiler/vendor/x", true));
        }
        assert!(problems(&chain, true).is_empty(), "{:?}", problems(&chain, true));
        // a fifth build script, a crate from a registry that is not vendored, and a path crate's build script
        assert_eq!(problems(&[("socket2", REGISTRY, "/r/compiler/vendor/socket2-0.6.5", true)], true), vec!["socket2: has a build script"]);
        assert_eq!(problems(&[("tokio", REGISTRY, "/home/someone/.cargo/registry/src/tokio-1.54.1", false)], true), vec!["tokio: not a vendored crate of compiler/vendor"]);
        assert_eq!(problems(&[("ring", Some("git+https://example.org/ring"), "/r/compiler/vendor/ring-0.17.14", true)], true).len(), 2);
        assert_eq!(problems(&[("fortis-runtime", None, "/r/compiler/crates/fortis-runtime", true)], true), vec!["fortis-runtime: has a build script"]);
    }

    #[test]
    fn the_two_runtimes_are_built_apart() {
        assert_eq!(runtime_dir(Path::new("/r"), false), Path::new("/r/build/native-runtime"));
        assert_eq!(runtime_dir(Path::new("/r"), true), Path::new("/r/build/native-runtime-http"));
    }

    #[test]
    fn a_build_script_is_found() {
        let d = std::env::temp_dir().join(format!("fortis-bs-{}", std::process::id()));
        std::fs::create_dir_all(d.join("native")).unwrap();
        std::fs::write(d.join("native").join("build.rs"), "fn main() {}").unwrap();
        assert_eq!(build_scripts(&[d.clone()]).len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cargo_progress_does_not_change_the_compiler_errors() {
        let body = "\
error[E0599]: no method named `area` found for reference `&T` in the current scope
  --> src/main.rs:31:16
   |
error[E0308]: mismatched types
  --> src/main.rs:31:25
error: could not compile `fx_ex11` (bin \"fx_ex11\") due to 2 previous errors
";
        let progress = "\
[                             ] 0/3: fortis-runtime              \r\
[========>                    ] 1/3: fortis-native               \r";
        let compiling_a = "   Compiling fortis-native v0.1.0 (/tmp/one/compiler/crates/fortis-native)\n   Compiling fx v0.1.0 (/tmp/one/build/native-prod/fx)\n";
        let compiling_b = "   Compiling fx v0.1.0 (/home/other/build/native-prod/fx)\n   Compiling fortis-runtime v0.1.0 (/var/tmp/rustc-pid/native)\n";
        let clean = compiler_error_lines(body);
        assert_eq!(compiler_error_lines(&format!("{progress}{body}")), clean);
        assert_eq!(compiler_error_lines(&format!("{compiling_a}{body}")), clean);
        assert_eq!(compiler_error_lines(&format!("{compiling_b}{progress}{body}")), clean);
        // indented, and colored: the same two diagnostics, and cargo's summary is not one of them
        let colored = "\u{1b}[1m\u{1b}[31m  error[E0599]: no method named `area` found for reference `&T` in the current scope\u{1b}[0m\n  error[E0308]: mismatched types\nerror: could not compile `fx_ex11` (bin \"fx_ex11\") due to 2 previous errors\n";
        assert_eq!(compiler_error_lines(colored), clean.iter().take(2).cloned().collect::<Vec<_>>());
        // the two lines a build-error summary keeps are the compiler's first two, not a progress-shifted pair
        assert_eq!(
            clean.iter().take(2).cloned().collect::<Vec<_>>().join(" / "),
            "error[E0599]: no method named `area` found for reference `&T` in the current scope / error[E0308]: mismatched types"
        );
    }

    #[test]
    fn publish_replaces_atomically_and_restores_the_executable_bit() {
        let d = std::env::temp_dir().join(format!("fortis-pub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let out = d.join("prog");
        std::fs::write(&out, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        publish_executable(&out, b"old").unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "unchanged bytes still become runnable: {mode:#o}");
        }
        publish_executable(&out, b"new").unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"new");
        assert!(!d.join(".prog.tmp").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
