//! X-1341 (v1.0 review round 2, codex 7): `fortisc view --decls` names a core module's failures as the standard
//! package names them whatever spelling of the toolchain root it is given. A root named through `..` was compared
//! with the module's canonical path, so the module read as a single program and `Money.add` failed with
//! `CurrencyMismatch@<single>/main`; the stability baseline holds `CurrencyMismatch` (and, since X-1401, `NumericOverflow`).
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn add_failures(fortis_root: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .args(["view", "--decls", "--json", "library/fortis/money.ft"])
        .current_dir(root())
        .env("FORTIS_ROOT", fortis_root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let line = text.lines().find(|l| l.contains("\"name\":\"add\"") && l.contains("\"member_of\":\"Money\"")).expect("Money.add");
    let at = line.find("\"failures\":").unwrap();
    line[at..].split('}').next().unwrap().to_string()
}

#[test]
fn a_core_modules_failures_do_not_depend_on_the_roots_spelling() {
    let canonical = add_failures(&root());
    // its closed set (X-1401): the mismatch and the amount's overflow
    assert!(canonical.contains("[\"CurrencyMismatch\",\"NumericOverflow\"]"), "{canonical}");
    for spelled in [root().join("compiler").join(".."), root().join("library").join("..").join("."), root().join("compiler/crates/..").join("..")] {
        assert_eq!(add_failures(&spelled), canonical, "{}", spelled.display());
    }
}
