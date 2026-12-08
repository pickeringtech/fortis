//! D-2240: the core library's typed IR kept between runs (fortis_mir::cache). What a run reads back is what a fresh
//! build gives, over the whole library; an entry is read only under its own key, which covers every library file
//! and the toolchain; a broken entry is built again; `verify` finds an entry that differs.
use std::path::{Path, PathBuf};

use fortis_mir::build::LibIndex;
use fortis_mir::cache::{self, Mode};

fn root() -> PathBuf {
    fortis_names::library::repo_root()
}

/// A fresh, empty directory of this test's own.
fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fortis-library-cache-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fresh() -> fortis_mir::Program {
    let root = root();
    fortis_mir::library_program(&root, &LibIndex::load(&root))
}

/// The library's typed IR read back from the cache equals a fresh build of it, field for field, and its JSON form
/// reads back to the same program.
#[test]
fn the_library_read_back_equals_a_fresh_build() {
    let Some(key) = cache::key(&root()) else { return };
    let dir = scratch("equal");
    let want = fresh();
    assert!(!want.functions.is_empty() && !want.types.is_empty());
    let (_, first) = cache::library_in(&root(), &dir, Mode::Use);
    assert!(first == want, "the build that writes the entry");
    let entry = dir.join(format!("{key}.json"));
    let text = std::fs::read_to_string(&entry).expect("the entry is written");
    assert!(text.starts_with(&format!("{} {key}\n", cache::FORMAT)));
    let read = cache::read_entry(&entry, &key).expect("the entry reads back");
    assert!(read == want, "the entry read back");
    let (_, second) = cache::library_in(&root(), &dir, Mode::Use);
    assert!(second == want, "the run that reads the entry");
    let (_, verified) = cache::library_in(&root(), &dir, Mode::Verify);
    assert!(verified == want);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An entry is trusted under its key: `verify` builds afresh and fails when the entry differs, and `off` neither reads
/// nor writes one.
#[test]
fn verify_finds_an_entry_that_differs_and_off_reads_none() {
    let Some(key) = cache::key(&root()) else { return };
    let dir = scratch("verify");
    let entry = dir.join(format!("{key}.json"));
    let wrong = fortis_mir::Program::default();
    cache::write_entry(&entry, &key, &wrong);
    assert!(cache::read_entry(&entry, &key) == Some(wrong.clone()));
    let (_, used) = cache::library_in(&root(), &dir, Mode::Use);
    assert!(used == wrong, "a run reads the entry its key names");
    let (_, off) = cache::library_in(&root(), &dir, Mode::Off);
    assert!(off == fresh(), "off builds afresh");
    let verified = std::panic::catch_unwind(|| cache::library_in(&root(), &dir, Mode::Verify));
    assert!(verified.is_err(), "verify fails on an entry that differs from a fresh build");
    let empty = scratch("off");
    let _ = cache::library_in(&root(), &empty, Mode::Off);
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0, "off writes nothing");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&empty);
}

/// An entry under another key, a truncated entry and one that is not the IR's JSON are never read: the run builds
/// the IR afresh and writes the entry again.
#[test]
fn a_broken_or_foreign_entry_is_built_again() {
    let Some(key) = cache::key(&root()) else { return };
    let dir = scratch("broken");
    let entry = dir.join(format!("{key}.json"));
    let want = fresh();
    let whole = format!("{} {key}\n{}\n", cache::FORMAT, fortis_mir::json::program(&want).to_line());
    for broken in [
        format!("{} {}\n{}", cache::FORMAT, "0".repeat(64), &whole[whole.find('\n').unwrap() + 1..]),
        whole[..whole.len() / 2].to_string(),
        format!("{} {key}\n{{\"k\": \"program\"}}\n", cache::FORMAT),
        String::new(),
    ] {
        std::fs::write(&entry, &broken).unwrap();
        assert!(cache::read_entry(&entry, &key).is_none());
        let (_, got) = cache::library_in(&root(), &dir, Mode::Use);
        assert!(got == want);
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), whole, "the entry is written again");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// The key covers every file under library/ and reference/library/: a changed byte, a new file and a renamed file
/// each give another key, and a copy of the library elsewhere gives the same one.
#[test]
fn the_key_covers_every_library_file() {
    let Some(base) = cache::key(&root()) else { return };
    let copy = scratch("key");
    for d in ["library", "reference/library"] {
        copy_tree(&root().join(d), &copy.join(d));
    }
    assert_eq!(cache::key(&copy).as_deref(), Some(base.as_str()), "a copy of the same library");
    let effects = copy.join("reference/library/lowering-effects.json");
    let text = std::fs::read(&effects).unwrap();
    let mut changed = text.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    std::fs::write(&effects, &changed).unwrap();
    let one = cache::key(&copy).unwrap();
    assert_ne!(one, base, "a changed byte of a data file");
    std::fs::write(&effects, &text).unwrap();
    assert_eq!(cache::key(&copy).unwrap(), base);
    std::fs::write(copy.join("library/fortis/extra.ft"), "// another module\n").unwrap();
    assert_ne!(cache::key(&copy).unwrap(), base, "a new file");
    std::fs::rename(copy.join("library/fortis/extra.ft"), copy.join("library/fortis/other.ft")).unwrap();
    let renamed = cache::key(&copy).unwrap();
    assert_ne!(renamed, base);
    std::fs::remove_file(copy.join("library/fortis/other.ft")).unwrap();
    let prelude = copy.join("library/fortis/prelude.ft");
    let src = std::fs::read_to_string(&prelude).unwrap();
    std::fs::write(&prelude, src.replacen("\n", "\n\n", 1)).unwrap();
    assert_ne!(cache::key(&copy).unwrap(), base, "a changed module");
    let _ = std::fs::remove_dir_all(&copy);
}

/// The toolchain's identity is the GNU build ID of the running executable, as its `.note.gnu.build-id` section holds
/// it (read here by section, the cache reads it by program header), with the executable's length; none without one.
#[test]
#[cfg(target_os = "linux")]
fn the_toolchain_identity_is_the_build_id() {
    let bytes = std::fs::read("/proc/self/exe").unwrap();
    let u16_ = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]) as usize;
    let u32_ = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()) as usize;
    let u64_ = |o: usize| u64::from_le_bytes(bytes[o..o + 8].try_into().unwrap()) as usize;
    let (shoff, shentsize, shnum, shstrndx) = (u64_(0x28), u16_(0x3A), u16_(0x3C), u16_(0x3E));
    let strtab = u64_(shoff + shstrndx * shentsize + 0x18);
    let mut id = None;
    for i in 0..shnum {
        let h = shoff + i * shentsize;
        let name: Vec<u8> = bytes[strtab + u32_(h)..].iter().take_while(|c| **c != 0).copied().collect();
        if name == b".note.gnu.build-id" {
            let off = u64_(h + 0x18);
            let (namesz, descsz) = (u32_(off), u32_(off + 4));
            let desc = off + 12 + namesz.div_ceil(4) * 4;
            id = Some(bytes[desc..desc + descsz].iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
    }
    let want = id.map(|id| format!("gnu-build-id:{id} bytes:{}", bytes.len()));
    assert_eq!(cache::toolchain_identity(), want);
    assert_eq!(cache::toolchain_identity(), cache::toolchain_identity());
}

/// The directory keeps the newest entries only, the one just written among them.
#[test]
fn the_directory_keeps_the_newest_entries() {
    let dir = scratch("prune");
    for i in 0..cache::KEEP + 4 {
        let old = dir.join(format!("{i:064}.json"));
        std::fs::write(&old, "old").unwrap();
        let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(t).unwrap();
    }
    let key = "f".repeat(64);
    let entry = dir.join(format!("{key}.json"));
    cache::write_entry(&entry, &key, &fortis_mir::Program::default());
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), cache::KEEP, "{names:?}");
    assert!(names.contains(&format!("{key}.json")));
    assert!(!names.contains(&format!("{:064}.json", 0)), "the oldest went first");
    let _ = std::fs::remove_dir_all(&dir);
}
