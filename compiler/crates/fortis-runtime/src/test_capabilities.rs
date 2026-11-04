//! Test resources and file-system confinement shared by the VM and native runtime (X-817, D-856).
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Negative durations do not move time backwards; overflow remains a defect at the adapter boundary.
pub fn advance_clock(now: i64, duration: i64) -> Option<i64> { now.checked_add(duration.max(0)) }

pub struct Folder(PathBuf);
impl Folder {
    pub fn new() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let path = std::env::temp_dir().join(format!("fortis-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)] {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "test folder allocation exhausted"))
    }
    pub fn path(&self) -> &Path { &self.0 }
}
impl Drop for Folder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// Resolve existing ancestors before opening or creating a path. A symlink must stay in the root.
pub fn confined(root: &Path, path: &str) -> Option<PathBuf> {
    if Path::new(path).is_absolute() { return None; }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {},
            ".." => { parts.pop()?; },
            _ => parts.push(part),
        }
    }
    let root = root.canonicalize().ok()?;
    let mut candidate = root.clone();
    for part in parts { candidate.push(part); }
    let mut tail = Vec::new();
    while std::fs::symlink_metadata(&candidate).is_err() {
        tail.push(candidate.file_name()?.to_owned());
        if !candidate.pop() { return None; }
    }
    let mut resolved = candidate.canonicalize().ok()?;
    if !resolved.starts_with(&root) { return None; }
    for part in tail.into_iter().rev() { resolved.push(part); }
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_testkit::Json;
    fn check(input: &Json, expect: &Json) {
        let root = Folder::new().unwrap();
        let outside = Folder::new().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::symlink;
            symlink(outside.path(), root.path().join("outside")).unwrap();
            symlink(root.path().join("sub"), root.path().join("inside")).unwrap();
            symlink(outside.path().join("missing"), root.path().join("dangling")).unwrap();
        }
        let actual = confined(root.path(), input.get("path").unwrap().as_str().unwrap()).is_some();
        assert_eq!(actual, expect.get("allowed").unwrap().as_bool().unwrap());
    }
    fortis_testkit::case_tests!("testing/confinement.json", check;
        plain, nested, parent, absolute, normalised, escape_link, escape_new, inside_link, dangling
    );
    #[test]
    fn advances_compose() {
        fortis_testkit::forall(|rng| (0..20).map(|_| rng.between(-1000, 1000)).collect::<Vec<_>>(), 200, Some(0), |ns| {
            let end = ns.iter().fold(0, |now, d| advance_clock(now, *d).unwrap());
            assert_eq!(end, ns.iter().map(|d| (*d).max(0)).sum());
        });
        assert_eq!(advance_clock(i64::MAX, 1), None);
        assert_eq!(advance_clock(i64::MIN, -1), Some(i64::MIN));
    }
    #[test]
    fn resolved_paths_are_confined_and_idempotent() {
        let folder = Folder::new().unwrap();
        fortis_testkit::forall(|rng| (0..rng.between(1, 20)).map(|_| ["child", "leaf", "..", "."][rng.between(0, 3) as usize]).collect::<Vec<_>>().join("/"), 200, Some(0), |path| {
            if let Some(resolved) = confined(folder.path(), path) {
                let root = folder.path().canonicalize().unwrap();
                let relative = resolved.strip_prefix(root).unwrap().to_str().unwrap();
                assert_eq!(confined(folder.path(), relative), Some(resolved.clone()));
            }
        });
    }
    #[test]
    fn fresh_and_removed_on_unwind() {
        let path = { let f = Folder::new().unwrap(); assert_eq!(std::fs::read_dir(f.path()).unwrap().count(), 0); f.path().to_owned() };
        assert!(!path.exists());
        let mut path = PathBuf::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let f = Folder::new().unwrap(); path = f.path().to_owned(); panic!("case failed"); }));
        assert!(!path.exists());
    }
}
