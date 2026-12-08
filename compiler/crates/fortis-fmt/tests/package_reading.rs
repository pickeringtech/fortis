//! X-1297: `fortis fmt` reads a module of a package in its package, as `check FILE` does: a sibling the package's
//! reading refuses refuses it too, with the sibling's records; its own misordered modifiers are the one refusal it
//! fixes; a lockfile's pins verify the build, not the text, and never stop a layout.
use fortis_fmt::{format_file, format_migrating_in, FormatError, Unit};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn package(util: &str, lock: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-fmt-a3-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\n").unwrap();
    std::fs::write(dir.join("src/util.ft"), util).unwrap();
    std::fs::write(dir.join("src/main.ft"), MAIN).unwrap();
    if let Some(lock) = lock {
        std::fs::write(dir.join("fortis.lock"), lock).unwrap();
    }
    dir
}

const MAIN: &str = "import shop.util { twice }\n\nfunc main() {\n  discard twice(2)\n}\n";

fn codes(result: Result<String, FormatError>) -> Vec<String> {
    match result {
        Ok(_) => vec![],
        Err(FormatError::Refused(records)) => records.iter().map(|r| format!("{}@{}", r.code, Path::new(&r.file).file_name().unwrap().to_string_lossy())).collect(),
        Err(e) => vec![e.to_string()],
    }
}

#[test]
fn a_refused_sibling_refuses_the_module() {
    let dir = package("export func twice(a: Bool?, n: Int) Int => n\nexport func both(a: Bool?, c: Bool) Bool => a ?? false || c\n", None);
    let main = dir.join("src/main.ft");
    let unit = Unit::Package { dir: &dir, file: &main };
    assert_eq!(codes(format_file(MAIN, unit)), ["E-SYN-004@util.ft"]);
    assert_eq!(codes(format_migrating_in(MAIN, unit).map(|r| r.0)), ["E-SYN-004@util.ft"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn its_own_modifier_order_is_fixed_and_others_are_judged_on_its_new_text() {
    let dir = package("export pure func twice(n: Int) Int => n * 2\n", None);
    let util = dir.join("src/util.ft");
    let unit = Unit::Package { dir: &dir, file: &util };
    // the file on disk is clean; the text being formatted has its modifiers out of order, which `fmt` writes in order
    let (text, _, _) = format_migrating_in("export noalloc pure func twice(n: Int) Int => n * 2\n", unit).unwrap();
    assert!(text.starts_with("export pure noalloc func twice"), "{text}");
    // the layout alone fixes nothing, so it refuses the same text
    assert_eq!(codes(format_file("export noalloc pure func twice(n: Int) Int => n * 2\n", unit)), ["E-SYN-014@util.ft"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_lockfile_pin_does_not_stop_a_layout() {
    let lock = "schema: fortis.lock/v1\nroot: shop@1.0.0\ncompiler: fortisc 0.0.0 sha256:00\nstdlib: fortis 1.0 sha256:00\nrust: none\npackages:\n";
    let dir = package("export pure func twice(n: Int) Int => n * 2\n", Some(lock));
    let main = dir.join("src/main.ft");
    assert_eq!(codes(format_file(MAIN, Unit::Package { dir: &dir, file: &main })), Vec::<String>::new());
    std::fs::remove_dir_all(dir).unwrap();
}
