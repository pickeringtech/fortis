//! R1-R3: shared lock cases and package identity regression fixtures.
use fortis_diag::Json;
use fortis_names::lock::{Lock, Pins, load_records};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn check(input: &Json, expect: &Json) {
    let base = std::env::temp_dir().join(format!("fortis-pins-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let app = base.join("app");
    let dep = base.join("dep");
    for (p, manifest) in [(&app, "name: app\nversion: 1\ndependencies:\n  dep: \"1\"\n"), (&dep, "name: dep\nversion: 1\n")] {
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("project.yaml"), manifest).unwrap();
    }
    let (mut lock, records) = Lock::compute(&app, &base).unwrap();
    assert!(records.is_empty());
    assert_eq!(lock.packages.get("dep@1"), Some(&fortis_names::lock::dir_digest(&dep).unwrap()));
    let kind = input.get("mutation").unwrap().as_str().unwrap();
    match kind {
        "missing_pin" => lock.packages.clear(),
        "unused_pin" => { lock.packages.insert("unused@1".into(), "00".into()); },
        "root_identity" => lock.root = "other@1".into(),
        "package_digest" => { lock.packages.insert("dep@1".into(), "00".into()); },
        "compiler_digest" => lock.compiler = "stale".into(),
        "stdlib_digest" => lock.stdlib = "stale".into(),
        "rust_digest" => lock.rust = "stale".into(),
        _ => {},
    }
    let path = app.join("fortis.lock");
    match kind {
        "unreadable" => std::fs::create_dir(&path).unwrap(),
        "invalid_utf8" => std::fs::write(&path, [255]).unwrap(),
        "malformed" => std::fs::write(&path, "schema: wrong\n").unwrap(),
        "absent" => {},
        _ => std::fs::write(&path, lock.render()).unwrap(),
    }
    let records = load_records(&app, &base, Pins::All, false);
    assert_eq!(Json::strs(records.iter().map(|r| r.code.clone())), expect.get("codes").unwrap().clone());
    if kind == "rust_digest" || kind == "fresh" || kind == "absent" {
        assert!(load_records(&app, &base, Pins::InProcess, false).is_empty());
    }
    std::fs::remove_dir_all(&base).unwrap();
}
fortis_testkit::case_tests!("names/package_pins.json", check;
    fresh, missing_pin, unused_pin, root_identity, package_digest, compiler_digest, stdlib_digest,
    rust_digest, malformed, unreadable, invalid_utf8, absent
);

#[test]
fn package_dependency_fixtures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let search = root.join("conformance/packages");
    for entry in std::fs::read_dir(&search).unwrap() {
        let p = entry.unwrap().path();
        if !p.file_name().unwrap().to_string_lossy().starts_with("v06.") { continue; }
        let expect = Json::parse(&std::fs::read_to_string(p.join("expect.json")).unwrap()).unwrap();
        if expect.get("code").and_then(Json::as_str).is_some_and(|c| c.starts_with("E-TYP")) { continue; }
        let ps = fortis_names::resolve::PackageSet::load(&p, &search).unwrap();
        let codes: Vec<_> = ps.records.iter().map(|r| r.code.as_str()).collect();
        assert_eq!(codes, expect.get("code").and_then(Json::as_str).into_iter().collect::<Vec<_>>(), "{}", p.display());
    }
}

#[test]
fn nested_and_hidden_files_change_digest() {
    let p = std::env::temp_dir().join(format!("fortis-nested-digest-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    for name in ["src/build/value.ft", "src/target/value.ft", "src/.hidden.ft", "tests/.hidden/value.ft", ".settings"] {
        let f = p.join(name);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let before = fortis_names::lock::dir_digest(&p).unwrap();
        std::fs::write(&f, "one").unwrap();
        assert_ne!(before, fortis_names::lock::dir_digest(&p).unwrap(), "{name}");
        let before = fortis_names::lock::dir_digest(&p).unwrap();
        std::fs::write(&f, "two").unwrap();
        assert_ne!(before, fortis_names::lock::dir_digest(&p).unwrap(), "{name}");
    }
    std::fs::remove_dir_all(p).unwrap();
}

#[test]
fn conflicting_root_identity_is_refused_by_resolver_and_locks() {
    let base = std::env::temp_dir().join(format!("fortis-self-dependency-{}", std::process::id()));
    for (name, deps) in [("work", "dependencies:\n  app: \"1\"\n"), ("app@1", "")] {
        let p = base.join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("project.yaml"), format!("name: app\nversion: 1\n{deps}")).unwrap();
    }
    let root = base.join("work");
    let (lock, records) = Lock::compute(&root, &base).unwrap();
    assert_eq!(records.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), ["E-NAM-001"]);
    let ps = fortis_names::resolve::PackageSet::load(&root, &base).unwrap();
    assert_eq!(ps.records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>(), records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>());
    assert_eq!(lock.verify(&root, &base, Pins::Packages).len(), 1);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn diagnostic_paths_normalise_dot_components() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    assert_eq!(fortis_names::resolve::rel(&root.join("conformance/packages/../packages/bad.export")), "conformance/packages/bad.export");
    assert_eq!(fortis_names::resolve::rel(std::path::Path::new("/tmp/a/../b")), "/tmp/b");
}

/// A file in `dir` whose name is not UTF-8 (LANG-04-10): `bad` and the byte 0xFF on a POSIX host, `bad` and the
/// unpaired surrogate U+DCFF on Windows, whose names are UTF-16 (as tests/python's D-2203 names it), then `suffix`.
/// None where the file system refuses every such name with EILSEQ, as APFS (macOS) does: no package there can hold
/// one (D-2221).
fn not_utf8_file(dir: &std::path::Path, suffix: &str) -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec([b"bad\xff", suffix.as_bytes()].concat())
    };
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&"bad".encode_utf16().chain([0xDCFF]).chain(suffix.encode_utf16()).collect::<Vec<u16>>())
    };
    let path = dir.join(name);
    // EILSEQ: 92 on macOS, 84 on Linux (where a file system with a UTF-8-only option refuses such a name too)
    let eilseq = if cfg!(any(target_os = "macos", target_os = "ios")) { 92 } else { 84 };
    match std::fs::write(&path, "a") {
        Ok(()) => Some(path),
        Err(e) if cfg!(unix) && e.raw_os_error() == Some(eilseq) => None,
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

const NO_SUCH_NAMES: &str = "this host's file system refuses a name that is not UTF-8 (APFS), so no package holds one";

#[test]
fn non_utf8_names_are_load_refusals() {
    let p = std::env::temp_dir().join(format!("fortis-invalid-name-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    if not_utf8_file(&p, ".txt").is_none() {
        std::fs::remove_dir_all(p).unwrap();
        return eprintln!("{NO_SUCH_NAMES}");
    }
    assert!(matches!(fortis_names::project::Package::load(&p), Err(e) if e.0.contains("package file names must be UTF-8")));
    assert!(Lock::compute(&p, p.parent().unwrap()).is_err());
    assert!(fortis_names::lock::dir_digest(&p).is_err());
    std::fs::remove_dir_all(p).unwrap();
}

#[test]
fn exported_entry_keeps_its_library_role() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let p = fortis_names::project::Package::load(&root.join("conformance/packages/caps.minter")).unwrap();
    assert!(!p.migratable_entry("lib"));
    let mut p = p;
    p.exports.clear();
    assert!(p.migratable_entry("lib"));
    assert!(!p.migratable_entry("other"));
}

#[cfg(unix)]
#[test]
fn source_root_links_are_hashed_but_nested_directory_links_are_not() {
    let base = std::env::temp_dir().join(format!("fortis-source-link-{}", std::process::id()));
    let p = base.join("app");
    let source = base.join("source");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::create_dir_all(&source).unwrap();
    std::os::unix::fs::symlink(&source, p.join("src")).unwrap();
    std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    std::fs::write(source.join("value.ft"), "export pure func value() Int => 1\n").unwrap();
    let before = fortis_names::lock::dir_digest(&p).unwrap();
    std::fs::write(source.join("value.ft"), "export pure func value() Int => 2\n").unwrap();
    assert_ne!(before, fortis_names::lock::dir_digest(&p).unwrap());
    assert!(fortis_names::project::Package::load(&p).unwrap().modules.contains_key("value"));
    let before = fortis_names::lock::dir_digest(&p).unwrap();
    std::os::unix::fs::symlink(&source, source.join("loop")).unwrap();
    assert_eq!(before, fortis_names::lock::dir_digest(&p).unwrap());
    std::fs::create_dir(p.join("build")).unwrap();
    std::fs::write(p.join("build/ignored.ft"), "// ignored\n").unwrap();
    assert_eq!(before, fortis_names::lock::dir_digest(&p).unwrap());
    std::fs::remove_dir_all(base).unwrap();
}

fn identity_case(input: &Json, expect: &Json) {
    let base = std::env::temp_dir().join(format!("fortis-identity-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let manifests = input.get("manifests").unwrap();
    // The JSON object is rendered into the same manifest map on both implementations.
    if let Json::Obj(entries) = manifests {
        for (name, manifest) in entries {
            let p = base.join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("project.yaml"), manifest.as_str().unwrap()).unwrap();
        }
    }
    let root = base.join(input.get("root").unwrap().as_str().unwrap());
    let (graph, records) = fortis_names::resolve::load_graph(&root, &base).unwrap();
    let (lock, locked) = Lock::compute(&root, &base).unwrap();
    assert_eq!(records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>(), locked.iter().map(|r| r.to_json_line()).collect::<Vec<_>>());
    assert_eq!(Json::strs(records.iter().map(|r| r.code.clone())), expect.get("codes").unwrap().clone());
    assert_eq!(lock.verify(&root, &base, Pins::Packages).iter().map(|r| r.to_json_line()).collect::<Vec<_>>(), records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>());
    if records.is_empty() { assert_eq!(lock.packages.len(), graph.len()); }
    else { assert_eq!(load_records(&root, &base, Pins::Packages, true).iter().map(|r| r.to_json_line()).collect::<Vec<_>>(), records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>()); }
    std::fs::remove_dir_all(base).unwrap();
}
mod identity_cases {
use super::*;
fortis_testkit::case_tests!("names/package_identity.json", identity_case;
    direct_conflict, transitive_conflict, same_directory_cycle
);

}


#[cfg(unix)]
#[test]
fn round_two_walk_refuses_root_and_file_loops() {
    use fortis_names::project::{package_files, Package};
    let p = std::env::temp_dir().join(format!("fortis-unreadable-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    for name in ["src", "loop.ft", "missing.ft"] {
        let f = p.join(name);
        std::os::unix::fs::symlink(if name == "missing.ft" { "absent" } else { name }, &f).unwrap();
        assert!(matches!(package_files(&p), Err(e) if e.0.contains("cannot read package entry")), "{name}");
        assert!(matches!(Package::load(&p), Err(e) if e.0.contains("cannot read package entry")), "{name}");
        assert!(fortis_names::lock::dir_digest(&p).is_err());
        std::fs::remove_file(f).unwrap();
    }
    std::fs::remove_dir_all(p).unwrap();
}

#[test]
fn round_two_non_utf8_names_below_exclusions_are_refused() {
    let p = std::env::temp_dir().join(format!("fortis-excluded-name-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    for folder in ["build/nested", "target/nested", ".git/nested", ".hidden/nested"] {
        let d = p.join(folder);
        std::fs::create_dir_all(&d).unwrap();
        let Some(f) = not_utf8_file(&d, ".ft") else {
            std::fs::remove_dir_all(p).unwrap();
            return eprintln!("{NO_SUCH_NAMES}");
        };
        assert!(matches!(fortis_names::project::Package::load(&p), Err(e) if e.0.contains("package file names must be UTF-8")), "{folder}");
        assert!(fortis_names::lock::dir_digest(&p).is_err());
        std::fs::remove_file(f).unwrap();
    }
    std::fs::remove_dir_all(p).unwrap();
}

#[cfg(unix)]
#[test]
fn round_three_walk_rejects_special_files_and_read_failures() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    use fortis_names::project::package_files;
    for dependency in [false, true] {
        // /dev/null gives a finite pre-fix witness before testing /dev/zero and FIFO.
        for kind in ["null", "zero", "fifo", "loop", "file", "directory"] {
            let base = std::env::temp_dir().join(format!("fortis-walk-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let root = base.join("app"); let dep = base.join("dep");
            std::fs::create_dir_all(&root).unwrap(); std::fs::create_dir_all(&dep).unwrap();
            std::fs::write(root.join("project.yaml"), "name: app\nversion: 1\ndependencies:\n  dep: \"1\"\n").unwrap();
            std::fs::write(dep.join("project.yaml"), "name: dep\nversion: 1\n").unwrap();
            let owner = if dependency { &dep } else { &root };
            let entry = owner.join("bad");
            match kind {
                "null" | "zero" => symlink(format!("/dev/{kind}"), &entry).unwrap(),
                "fifo" => assert!(std::process::Command::new("mkfifo").arg(&entry).status().unwrap().success()),
                "loop" => symlink("bad", &entry).unwrap(),
                "file" => { std::fs::write(&entry, "value").unwrap(); std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0)).unwrap(); },
                _ => { std::fs::create_dir(&entry).unwrap(); std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0)).unwrap(); },
            }
            let permission_bypassed = (kind == "file" && std::fs::File::open(&entry).is_ok())
                || (kind == "directory" && std::fs::read_dir(&entry).is_ok());
            if !permission_bypassed {
                let expected = format!("{}/project.yaml: cannot read package entry bad", owner.display());
                assert!(matches!(package_files(owner), Err(e) if e.0 == expected), "{kind}, dependency={dependency}");
                assert!(matches!(fortis_names::resolve::load_graph(&root, &base), Err(e) if e.0 == expected), "{kind}");
                assert!(matches!(Lock::compute(&root, &base), Err(e) if e == expected), "{kind}");
            }
            if kind == "file" || kind == "directory" { std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o700)).unwrap(); }
            std::fs::remove_dir_all(base).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn round_three_manifest_is_regular_before_reading() {
    let base = std::env::temp_dir().join(format!("fortis-manifest-special-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join("project.yaml");
    std::os::unix::fs::symlink("/dev/null", &path).unwrap();
    assert!(matches!(fortis_names::project::read_manifest(&path), Err(e) if e.0.ends_with("cannot read package entry")));
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn round_three_lock_is_regular_before_reading() {
    let base = std::env::temp_dir().join(format!("fortis-lock-special-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    // A finite but invalid device ensures the refusal identifies reading, not parsing.
    std::os::unix::fs::symlink("/dev/null", base.join("fortis.lock")).unwrap();
    let records = load_records(&base, &base, Pins::All, false);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].code, "E-NAM-020");
    assert!(records[0].message.contains("cannot read fortis.lock"));
    std::fs::remove_dir_all(base).unwrap();
}

/// The second review of X-1366: what the walk took for a file may be a pipe by the time it is opened, and an open that waited for
/// the pipe's other end hung `fortisc build`. tests/python/diagnostic_records/test_package_walk.py is the same for Python.
#[cfg(unix)]
#[test]
fn a_pipe_in_a_files_place_is_refused_and_never_waited_for() {
    use fortis_names::project::open_regular;
    use std::io::Read;
    let base = std::env::temp_dir().join(format!("fortis-open-regular-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let (pipe, file, link) = (base.join("pipe"), base.join("file"), base.join("link"));
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    std::fs::write(&file, "text").unwrap();
    std::os::unix::fs::symlink("file", &link).unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    let waiting = pipe.clone();
    std::thread::spawn(move || tell.send(open_regular(&waiting).is_err()));
    assert_eq!(told.recv_timeout(std::time::Duration::from_secs(20)), Ok(true), "the open waited for a writer");
    assert!(open_regular(std::path::Path::new("/dev/null")).is_err() && open_regular(&base).is_err());
    for path in [&file, &link] {
        let mut text = String::new();
        open_regular(path).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "text");
    }
    std::fs::remove_dir_all(base).unwrap();
}
