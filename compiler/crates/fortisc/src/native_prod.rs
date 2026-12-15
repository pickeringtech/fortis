//! Native builds that run at once (D-2265).
//!
//! `fortisc native` and `fortisc build` write a program's crate to a directory named after its file
//! (build/native-prod/fx_STEM, build/native-build/fb_STEM), and `fortisc native` compiles it with cargo in the target
//! directory every program shares (build/native-prod/target). Two builds at once could write one crate directory
//! together, and cargo's lock on the target directory made every `fortisc native` build wait for the one before it
//! while rustc compiled that program (the gate ran the native steps one at a time in a lane of their own).
//!
//! - **One build of a crate at a time.** A build holds a lock on its crate directory (`lock_crate`) from writing the
//!   crate until it is done with the executable (for `fortisc native`, until the program has run), so builds of
//!   programs with the same name take turns and builds of different programs never meet. The lock, the plan and the
//!   output are kept beside the crate (`.locks`, `.out`), which holds only what the lowering wrote.
//! - **Cargo plans, rustc compiles outside cargo's lock.** `fortisc native` runs cargo as before, with this
//!   executable as its rustc wrapper (`rustc_shim`): the runtime crates go to rustc unchanged, and the program's own
//!   compilation is written down (`Plan`: rustc, its arguments, directory and environment) instead of run, so cargo
//!   holds its lock only while it checks (or builds) the runtime. The program is then compiled by that exact command,
//!   its output directory the crate's own (`out_dir`, beside the crate), and the executable is put where cargo puts it
//!   (target/release/fx_STEM). The arguments are cargo's, so the executable is the one cargo would have built.
//! - **Compiled once for its inputs.** The output directory's `stamp` holds the digest of the command, the crate's source and every
//!   library cargo reported for the build (path, length, modification time); a build whose digest is the stamp's
//!   reuses the executable, as cargo's fingerprint did.
//! - A rustc failure is reported by the same cargo command as before (`legacy`), so its text is cargo's; so is a
//!   failure before the program's compilation. With `RUSTC_WRAPPER` or `RUSTC_WORKSPACE_WRAPPER` already set, cargo
//!   builds the program itself, as before.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use fortis_diag::paths::shown;
use fortis_diag::Json;

/// The file the rustc wrapper writes the program's compilation to, and the crate it is for.
pub const PLAN_ENV: &str = "FORTIS_RUSTC_PLAN";
pub const PLAN_CRATE_ENV: &str = "FORTIS_RUSTC_PLAN_CRATE";
/// How long a build waits for another build of the same crate.
const LOCK_WAIT: Duration = Duration::from_secs(3 * 3600);
/// The variables that name cargo's jobserver, which does not outlive cargo, and this module's own.
const UNREPLAYED: &[&str] = &["CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS", "RUSTC_WRAPPER", PLAN_ENV, PLAN_CRATE_ENV];

/// An exclusive lock on a crate directory, held until it is dropped (`lock_crate`).
pub struct CrateLock(#[allow(dead_code)] Option<std::fs::File>);

/// Lock the crate directory `dir` against other builds of the same crate, waiting up to LOCK_WAIT; the lock is a file
/// beside the crate (`.locks/NAME.lock`), so that the crate holds only what the lowering wrote. A file system without
/// locks gives no lock, as before.
pub fn lock_crate(dir: &Path) -> Result<CrateLock, String> {
    let locks = beside(dir, ".locks");
    let _ = std::fs::create_dir_all(&locks);
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(f) = std::fs::File::options().create(true).truncate(false).write(true).open(locks.join(format!("{name}.lock"))) else { return Ok(CrateLock(None)) };
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(CrateLock(Some(f))),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(std::fs::TryLockError::WouldBlock) => return Err(format!("another build of {} held it for {} s", shown(dir), LOCK_WAIT.as_secs())),
            Err(std::fs::TryLockError::Error(_)) => return Ok(CrateLock(None)),
        }
    }
}

/// Act as cargo's rustc wrapper when `PLAN_ENV` is set: the compilation of the crate `PLAN_CRATE_ENV` names, as a
/// binary, is written to that file and not run (status 1, so that cargo records nothing for it); every other
/// invocation runs rustc with its arguments.
pub fn rustc_shim() -> Option<i32> {
    let plan = std::env::var_os(PLAN_ENV)?;
    let mut args = std::env::args_os().skip(1);
    let rustc = args.next()?;
    let args: Vec<std::ffi::OsString> = args.collect();
    let wanted = std::env::var(PLAN_CRATE_ENV).unwrap_or_default();
    let named = args.windows(2).any(|w| w[0] == "--crate-name" && w[1] == wanted.as_str());
    let binary = args.windows(2).any(|w| w[0] == "--crate-type" && w[1] == "bin");
    if named && binary {
        let texts: Option<Vec<String>> = args.iter().map(|a| a.to_str().map(String::from)).collect();
        let (Some(rustc_text), Some(texts), Ok(cwd)) = (rustc.to_str(), texts, std::env::current_dir()) else {
            return Some(run_rustc(&rustc, &args));
        };
        let env: Vec<(String, String)> = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
        let record = Plan { rustc: rustc_text.to_string(), args: texts, cwd, env }.to_json();
        let part = PathBuf::from(&plan).with_extension(format!("part{}", std::process::id()));
        return Some(match write_private(&part, (record.to_line() + "\n").as_bytes()).and_then(|_| std::fs::rename(&part, &plan)) {
            Ok(()) => 1,
            Err(_) => run_rustc(&rustc, &args),
        });
    }
    Some(run_rustc(&rustc, &args))
}

/// A new file only its owner can read: the plan holds the caller's environment, which may hold secrets.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

fn run_rustc(rustc: &std::ffi::OsStr, args: &[std::ffi::OsString]) -> i32 {
    match Command::new(rustc).args(args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: could not run {}: {e}", shown(Path::new(rustc)));
            1
        }
    }
}

/// A compilation cargo would have run: rustc, its arguments, its directory and its environment.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub rustc: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Plan {
    fn to_json(&self) -> Json {
        Json::obj([
            ("rustc", Json::str(&self.rustc)),
            ("args", Json::strs(self.args.iter().cloned())),
            ("cwd", Json::str(shown(&self.cwd))),
            ("env", Json::Arr(self.env.iter().map(|(k, v)| Json::strs([k.clone(), v.clone()])).collect())),
        ])
    }

    fn read(path: &Path) -> Option<Plan> {
        let j = Json::parse(std::fs::read_to_string(path).ok()?.trim()).ok()?;
        let strs = |v: &Json| -> Option<Vec<String>> { v.as_arr()?.iter().map(|s| s.as_str().map(String::from)).collect() };
        let env = j.get("env")?.as_arr()?.iter().map(|p| strs(p).filter(|p| p.len() == 2).map(|p| (p[0].clone(), p[1].clone()))).collect::<Option<Vec<_>>>()?;
        Some(Plan { rustc: j.get("rustc")?.as_str()?.to_string(), args: strs(j.get("args")?)?, cwd: PathBuf::from(j.get("cwd")?.as_str()?), env })
    }

    /// The arguments with the output directory `out`.
    fn args_into(&self, out: &Path) -> Vec<String> {
        let mut args = self.args.clone();
        if let Some(i) = args.iter().position(|a| a == "--out-dir") {
            if i + 1 < args.len() {
                args[i + 1] = shown(out);
            }
        }
        args
    }

    /// The file rustc writes: the crate's name and cargo's `extra-filename`, in the output directory.
    fn output(&self, out: &Path, crate_name: &str) -> PathBuf {
        let extra = self.args.windows(2).find_map(|w| (w[0] == "-C").then(|| w[1].strip_prefix("extra-filename=")).flatten()).unwrap_or("");
        out.join(crate::build::executable_name(&format!("{crate_name}{extra}")))
    }

    /// The environment rustc runs in: cargo's, less its jobserver and this module's variables.
    fn replayed_env(&self) -> impl Iterator<Item = &(String, String)> {
        self.env.iter().filter(|(k, _)| !UNREPLAYED.contains(&k.as_str()))
    }
}

/// The digest a compiled program is reused under: the command (rustc, arguments, directory, and the variables cargo
/// and rustc read, with PATH, by which rustc finds the linker), the crate's source, and each library cargo reported
/// (path, length, modification time). None without libraries: the build is then not reused.
pub fn stamp(plan: &Plan, args: &[String], source: &[u8], libraries: &[PathBuf]) -> Option<String> {
    if libraries.is_empty() {
        return None;
    }
    let mut text = vec![format!("rustc {}", plan.rustc), format!("cwd {}", shown(&plan.cwd))];
    text.extend(args.iter().map(|a| format!("arg {a}")));
    let mut vars: Vec<&(String, String)> = plan.replayed_env().filter(|(k, _)| k.starts_with("CARGO") || k.starts_with("RUST") || k == "PATH").collect();
    vars.sort();
    text.extend(vars.iter().map(|(k, v)| format!("env {k}={v}")));
    text.push(format!("source {}", fortis_names::sha256::sha256(source)));
    let mut libraries = libraries.to_vec();
    libraries.sort();
    for l in &libraries {
        let m = std::fs::metadata(l).ok()?;
        let time = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        text.push(format!("library {} {} {}", shown(l), m.len(), time.as_nanos()));
    }
    Some(fortis_names::sha256::sha256(text.join("\n").as_bytes()))
}

/// A directory beside the crate directory `dir`, in its parent: `.locks`, or `.out` (the planned build's own).
fn beside(dir: &Path, name: &str) -> PathBuf {
    dir.parent().unwrap_or(Path::new(".")).join(name)
}

/// Where the planned build of the crate in `dir` keeps its plan, its stamp and its executable: `.out/NAME`, beside the
/// crate rather than in it.
pub fn out_dir(dir: &Path) -> PathBuf {
    beside(dir, ".out").join(dir.file_name().unwrap_or_default())
}

/// The libraries cargo's artifact messages report.
pub fn libraries(messages: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in messages.lines() {
        let Ok(m) = Json::parse(line) else { continue };
        if m.get("reason").and_then(Json::as_str) != Some("compiler-artifact") {
            continue;
        }
        for f in m.get("filenames").and_then(Json::as_arr).into_iter().flatten().filter_map(Json::as_str) {
            if matches!(Path::new(f).extension().and_then(|e| e.to_str()), Some("rlib" | "rmeta" | "so" | "dylib" | "dll")) {
                out.push(PathBuf::from(f));
            }
        }
    }
    out
}

/// The cargo command `fortisc native` ran before D-2265, which builds the program itself.
pub fn legacy(dir: &Path, target: &Path) -> Command {
    let mut c = fortis_names::toolchain::rust_tool("cargo", dir);
    // progress redraws and color (`CARGO_TERM_PROGRESS_WHEN`, `CARGO_TERM_COLOR` in a parent environment) are not part
    // of the diagnostic; an explicit never wins over the parent's config
    c.args(["build", "--color", "never", "--release", "--offline", "--quiet"]).env("CARGO_TARGET_DIR", target).env("CARGO_TERM_PROGRESS_WHEN", "never").env("CARGO_TERM_COLOR", "never");
    c
}

/// Build the crate in `dir` into `target` (the module's comment): the executable is target/release/NAME. The result
/// is the outcome cargo's own build gives: a success, or the failed legacy command's output.
pub fn build(dir: &Path, target: &Path, crate_name: &str) -> std::io::Result<Output> {
    let wrapped = ["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"].iter().any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty()));
    let Some(exe_self) = std::env::current_exe().ok().filter(|_| !wrapped) else { return legacy(dir, target).output() };
    let out = out_dir(dir);
    let _ = std::fs::create_dir_all(&out);
    let plan_file = out.join("plan.json");
    let _ = std::fs::remove_file(&plan_file);
    let planned = legacy(dir, target).arg("--message-format").arg("json").env("RUSTC_WRAPPER", &exe_self).env(PLAN_ENV, &plan_file).env(PLAN_CRATE_ENV, crate_name).output()?;
    let Some(plan) = Plan::read(&plan_file) else {
        // cargo found the program built (its fingerprint), or failed before compiling it: its own outcome
        return if planned.status.success() { Ok(planned) } else { legacy(dir, target).output() };
    };
    let _ = std::fs::remove_file(&plan_file);
    let args = plan.args_into(&out);
    let compiled = plan.output(&out, crate_name);
    let mut source = std::fs::read(dir.join("src").join("main.rs")).unwrap_or_default();
    // the files the program serves are a part of its source (X-1366)
    if let Ok(files) = std::fs::read(dir.join("src").join("files.bin")) {
        source.extend_from_slice(fortis_names::sha256::sha256(&files).as_bytes());
    }
    let want = stamp(&plan, &args, &source, &libraries(&String::from_utf8_lossy(&planned.stdout)));
    let stamp_file = out.join("stamp");
    let kept = want.as_ref().is_some_and(|w| compiled.exists() && std::fs::read_to_string(&stamp_file).is_ok_and(|s| s.trim() == w));
    if !kept {
        let _ = std::fs::remove_file(&stamp_file);
        let _ = std::fs::remove_file(&compiled);
        let ran = fortis_names::toolchain::rust_tool(&plan.rustc, &plan.cwd).args(&args).env_clear().envs(plan.replayed_env().map(|(k, v)| (k, v))).output()?;
        if !ran.status.success() || !compiled.exists() {
            // the diagnostic as cargo gives it
            return legacy(dir, target).output();
        }
        if let Some(w) = &want {
            let _ = write_atomic(&stamp_file, w.as_bytes());
        }
    }
    let published = target.join("release").join(crate::build::executable_name(crate_name));
    publish(&compiled, &published)?;
    Ok(Output { status: std::process::ExitStatus::default(), stdout: Vec::new(), stderr: planned.stderr })
}

fn write_atomic(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = to.with_extension(format!("part{}", std::process::id()));
    std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, to)).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

/// `from` at `to`, by a hard link (or a copy keeping its permissions) beside `to` renamed over it, as cargo
/// places a binary it built.
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let part = to.with_extension(format!("fortis{}", std::process::id()));
    let _ = std::fs::remove_file(&part);
    std::fs::hard_link(from, &part).or_else(|_| std::fs::copy(from, &part).map(|_| ()))?;
    std::fs::rename(&part, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fortis-native-prod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_plan_round_trips_and_moves_only_its_output_directory() {
        let d = scratch("plan");
        let plan = Plan {
            rustc: "/usr/bin/rustc".into(),
            args: ["--crate-name", "fx_a", "--crate-type", "bin", "--out-dir", "/t/release/deps", "-C", "extra-filename=-0123", "-L", "dependency=/t/release/deps"].map(String::from).to_vec(),
            cwd: d.clone(),
            env: vec![("CARGO_PKG_NAME".into(), "fx_a".into()), ("CARGO_MAKEFLAGS".into(), "-j --jobserver-fds=3,4".into()), ("PATH".into(), "/usr/bin".into())],
        };
        std::fs::write(d.join("plan.json"), plan.to_json().to_line()).unwrap();
        assert_eq!(Plan::read(&d.join("plan.json")), Some(plan.clone()));
        let args = plan.args_into(Path::new("/c/out"));
        assert_eq!(args[5], "/c/out");
        assert_eq!(args.iter().filter(|a| a.contains("/t/release/deps")).count(), 1, "the library path stays");
        assert_eq!(plan.output(Path::new("/c/out"), "fx_a"), Path::new("/c/out").join(crate::build::executable_name("fx_a-0123")));
        let replayed: Vec<&str> = plan.replayed_env().map(|(k, _)| k.as_str()).collect();
        assert_eq!(replayed, ["CARGO_PKG_NAME", "PATH"], "cargo's jobserver is not replayed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_stamp_follows_the_command_the_source_and_the_libraries() {
        let d = scratch("stamp");
        let lib = d.join("libfortis_native-1.rlib");
        std::fs::write(&lib, "one").unwrap();
        let plan = Plan { rustc: "rustc".into(), args: vec!["--crate-name".into(), "fx_a".into()], cwd: d.clone(), env: vec![("CARGO_MAKEFLAGS".into(), "3,4".into()), ("TMPDIR".into(), "/a".into())] };
        let base = stamp(&plan, &plan.args, b"fn main() {}", &[lib.clone()]).unwrap();
        // a jobserver's descriptors and a variable neither cargo nor rustc reads leave it
        let mut other = plan.clone();
        other.env = vec![("CARGO_MAKEFLAGS".into(), "5,6".into()), ("TMPDIR".into(), "/b".into())];
        assert_eq!(stamp(&other, &other.args, b"fn main() {}", &[lib.clone()]).unwrap(), base);
        // the source, an argument, a variable of cargo's and a library rebuilt each change it
        assert_ne!(stamp(&plan, &plan.args, b"fn main() { }", &[lib.clone()]).unwrap(), base);
        assert_ne!(stamp(&plan, &["--crate-name".into(), "fx_b".into()], b"fn main() {}", &[lib.clone()]).unwrap(), base);
        other.env.push(("RUSTFLAGS".into(), "-Copt-level=1".into()));
        assert_ne!(stamp(&other, &other.args, b"fn main() {}", &[lib.clone()]).unwrap(), base);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&lib, "two").unwrap();
        assert_ne!(stamp(&plan, &plan.args, b"fn main() {}", &[lib.clone()]).unwrap(), base);
        // no library reported: never reused
        assert_eq!(stamp(&plan, &plan.args, b"fn main() {}", &[]), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn only_its_owner_reads_a_plan() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("private");
        let p = d.join("plan.json");
        std::fs::write(&p, "an earlier file, readable by all").unwrap();
        write_private(&p, b"TOKEN=secret").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"TOKEN=secret");
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o077, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cargo_messages_name_the_libraries() {
        let messages = [
            r#"{"reason":"compiler-artifact","target":{"name":"fortis_runtime"},"filenames":["/t/deps/libfortis_runtime-2.rlib","/t/deps/libfortis_runtime-2.rmeta"],"fresh":true}"#,
            r#"{"reason":"compiler-artifact","target":{"name":"build-script-build"},"filenames":["/t/build/ring-1/build-script-build"]}"#,
            r#"{"reason":"build-finished","success":false}"#,
        ];
        assert_eq!(libraries(&messages.join("\n")), [PathBuf::from("/t/deps/libfortis_runtime-2.rlib"), PathBuf::from("/t/deps/libfortis_runtime-2.rmeta")]);
    }

    #[test]
    fn builds_of_one_crate_take_turns() {
        let d = scratch("lock");
        let inside = std::sync::atomic::AtomicU32::new(0);
        let most = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    let _held = lock_crate(&d).unwrap();
                    let now = inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    most.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    inside.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                });
            }
        });
        assert_eq!(most.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn publishing_replaces_the_executable_whole() {
        let d = scratch("publish");
        let (a, b, to) = (d.join("a"), d.join("b"), d.join("release").join("fx"));
        std::fs::write(&a, "first").unwrap();
        std::fs::write(&b, "second").unwrap();
        publish(&a, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"first");
        publish(&b, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"second");
        assert_eq!(std::fs::read(&a).unwrap(), b"first", "the earlier build is untouched");
        assert_eq!(std::fs::read_dir(d.join("release")).unwrap().count(), 1, "nothing left beside it");
        let _ = std::fs::remove_dir_all(&d);
    }
}
