//! D-2119 (X-1108, X-1275): the directory a package's dependencies are found in, however the package is spelt.
//! `.` and a `..` with no link before it collapse lexically, so the spelling is kept; a `..` after a link resolves as
//! the operating system resolves it, so `alias/link/../app` is the package `real/app` and searches `real`
//! (tests/cases/names/search_dir.json, shared with tests/python/diagnostic_records/test_search_dir.py).
#![cfg(unix)]
use fortis_diag::Json;
use fortis_names::project::{resolve_parents, search_dir};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-search-dir-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// `path` relative to `root`, `.` for the root itself.
fn shown(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or_else(|_| panic!("{} is outside {}", path.display(), root.display()));
    if rel.as_os_str().is_empty() { ".".into() } else { rel.display().to_string() }
}

fn check(input: &Json, expect: &Json) {
    let root = scratch();
    for d in input.get("dirs").and_then(Json::as_arr).unwrap() {
        std::fs::create_dir_all(root.join(d.as_str().unwrap())).unwrap();
    }
    if let Some(Json::Obj(links)) = input.get("links") {
        for (link, target) in links {
            std::os::unix::fs::symlink(root.join(target.as_str().unwrap()), root.join(link)).unwrap();
        }
    }
    let path = root.join(input.get("path").and_then(Json::as_str).unwrap());
    let got = (shown(&resolve_parents(&path), &root), shown(&search_dir(&path), &root));
    std::fs::remove_dir_all(&root).unwrap();
    let wanted = |key: &str| expect.get(key).and_then(Json::as_str).unwrap().to_string();
    assert_eq!(got, (wanted("resolved"), wanted("search")), "{}", path.display());
}

fortis_testkit::case_tests!("names/search_dir.json", check;
    link_then_parent, two_parents_below_a_link, a_link_deeper_in_the_path, parent_of_a_directory_below_a_link,
    a_linked_package_keeps_its_spelling, a_linked_package_below_a_dot, parent_of_a_linked_package,
    parent_with_no_link_stays_lexical, parent_from_a_package_s_src, a_link_beside_its_target_changes_nothing,
    a_dangling_link_collapses_lexically
);
