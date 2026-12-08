//! v0.9 round 3 (X-1293; D-1950): the one mapping from a package's files to its modules and refusals, `Layout`, which
//! the package walk, the workspace's held files, the daemon and the servers share (tests/cases/names/module_map.json,
//! shared with the reference's tests/python/name_rules/test_module_map.py). Each case is loaded with every file on
//! disk, and again with its files held (`Package::load_with`, as the workspace gives an unsaved module): the two agree.
use fortis_diag::Json;
use fortis_names::project::{below_directory_link, module_key, module_of_file, outside_import, outside_package, with_test_modules, Layout, Package};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-module-map-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn strings(v: Option<&Json>) -> Vec<String> {
    v.and_then(Json::as_arr).map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

/// The modules of the package at `dir` as [path, file relative to `dir`, test-only], or the refusal's message.
fn load(dir: &Path, held: &[PathBuf]) -> Result<Json, String> {
    let p = with_test_modules(true, || Package::load_with(dir, held)).map_err(|e| e.0)?;
    Ok(Json::Arr(p.modules.iter().map(|(key, m)| {
        let rel = m.file.strip_prefix(dir).unwrap().components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
        Json::Arr(vec![Json::str(key), Json::str(rel), Json::Bool(p.test_paths.contains(key))])
    }).collect()))
}

fn check(input: &Json, expect: &Json) {
    let files = strings(input.get("files"));
    for (held_mode, tag) in [(false, "disk"), (true, "held")] {
        let dir = scratch(tag);
        write(&dir.join("project.yaml"), "name: shop\nversion: 1.0.0\n");
        for d in strings(input.get("dirs")) {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for n in strings(input.get("nested")) {
            write(&dir.join(n).join("project.yaml"), "name: inner\nversion: 1.0.0\n");
        }
        let mut held = Vec::new();
        for f in &files {
            // held: a source file of the package is not written, only held; anything else is on disk
            if held_mode && module_key(f).is_some() && module_of_file(&dir.join(f)).is_some() {
                held.push(dir.join(f));
            } else {
                write(&dir.join(f), "func f() {}\n");
            }
        }
        let got = load(&dir, &held);
        std::fs::remove_dir_all(&dir).unwrap();
        match expect.get("error").unwrap() {
            Json::Str(wanted) => {
                let error = got.err().unwrap_or_default();
                assert!(error.starts_with("E-NAM-011: ") && error.contains(wanted.as_str()), "{tag}: {error:?} lacks {wanted:?}");
            }
            _ => assert_eq!(&got.unwrap_or_else(|e| panic!("{tag}: {e}")), expect.get("modules").unwrap(), "{tag}"),
        }
    }
}

fortis_testkit::case_tests!("names/module_map.json", check;
    roots_and_directories, dotted_name_and_directory, dotted_name_and_directory_in_tests, three_files_one_path,
    first_module_path_reported, test_path_from_a_dotted_source_name, src_tests_beside_tests, empty_src_tests_beside_tests,
    src_tests_alone, source_module_named_tests, nested_package_not_walked, only_named_source_files,
    dot_names_keep_their_dots, files_outside_the_roots
);

#[test]
fn module_key_maps_the_two_roots_only() {
    assert_eq!(module_key("src/a/b.ft").as_deref(), Some("a.b"));
    assert_eq!(module_key("tests/a/b.ft").as_deref(), Some("tests.a.b"));
    assert_eq!(module_key("src/tests/a.ft").as_deref(), Some("tests.a"));
    for none in ["scripts/a.ft", "src", "src/", "src/.ft", "src/a.txt", "src//a.ft", "src/../a.ft", "a.ft", "src/a/./b.ft"] {
        assert_eq!(module_key(none), None, "{none}");
    }
}

/// D-1954: a file beside a package, outside its `src/` and `tests/`, is no module of it; the package and its
/// dependencies other than the standard ones are what it cannot import.
#[test]
fn a_file_outside_the_roots_names_its_package() {
    let dir = scratch("outside");
    write(&dir.join("shop/project.yaml"), "name: shop.app\nversion: 1.0.0\ndependencies:\n  fortis: \"1.0\"\n  prices: 1.0.0\n");
    write(&dir.join("shop/src/main.ft"), "func main() {}\n");
    write(&dir.join("shop/scripts/tool.ft"), "func main() {}\n");
    write(&dir.join("shop/src/inner/project.yaml"), "name: inner\nversion: 1.0.0\n");
    write(&dir.join("broken/project.yaml"), "name: broken\n");
    write(&dir.join("broken/scripts/x.ft"), "func main() {}\n");
    let shop = Some(("shop.app".to_string(), vec!["prices".to_string()]));
    assert_eq!(outside_package(&dir.join("shop/scripts/tool.ft")), shop);
    assert_eq!(outside_package(&dir.join("shop/scripts/../scripts/tool.ft")), shop);
    assert_eq!(outside_package(&dir.join("shop/src/main.ft")), None);
    assert_eq!(outside_package(&dir.join("shop/tests/t.ft")), None);
    // a nested package's file outside its own roots belongs to the nested package
    assert_eq!(outside_package(&dir.join("shop/src/inner/x.ft")), Some(("inner".to_string(), vec![])));
    assert_eq!(outside_package(&dir.join("broken/scripts/x.ft")), None);
    assert_eq!(outside_package(&dir.join("elsewhere.ft")), None);
    let path = |p: &str| p.split('.').map(str::to_string).collect::<Vec<_>>();
    let shop = shop.unwrap();
    assert_eq!(outside_import(&path("shop.app.orders"), &shop).as_deref(), Some("shop.app"));
    assert_eq!(outside_import(&path("shop.app"), &shop).as_deref(), Some("shop.app"));
    assert_eq!(outside_import(&path("prices.lines"), &shop).as_deref(), Some("prices"));
    assert_eq!(outside_import(&path("shop.other"), &shop), None);
    assert_eq!(outside_import(&path("fortis.host"), &shop), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D-2022: the walk follows no directory link below `src/` and `tests/`, so a file under one is no module to the one
/// mapping either: `module_of_file` and `Layout::add` refuse it, and it is outside its package (an import of the
/// package from it is refused). A link at a root, and a file link, are followed by both.
#[cfg(unix)]
#[test]
fn a_file_below_a_directory_link_is_no_module() {
    let dir = scratch("link");
    write(&dir.join("shop/project.yaml"), "name: shop\nversion: 1.0.0\n");
    write(&dir.join("shop/src/main.ft"), "func main() {}\n");
    write(&dir.join("extra/z.ft"), "func z() {}\n");
    write(&dir.join("roots/t.ft"), "func t() {}\n");
    std::os::unix::fs::symlink("../../extra", dir.join("shop/src/link")).unwrap();
    std::os::unix::fs::symlink(dir.join("extra/z.ft"), dir.join("shop/src/file.ft")).unwrap();
    std::os::unix::fs::symlink(dir.join("roots"), dir.join("shop/tests")).unwrap();
    let shop = dir.join("shop");
    assert_eq!(module_of_file(&shop.join("src/link/z.ft")), None);
    assert_eq!(module_of_file(&shop.join("src/link/deeper/y.ft")), None, "an unsaved file below the link too");
    assert!(below_directory_link(&shop, "src/link/z.ft"));
    assert!(!below_directory_link(&shop, "src/file.ft"));
    assert_eq!(module_of_file(&shop.join("src/file.ft")), Some((shop.clone(), "file".to_string())));
    assert_eq!(module_of_file(&shop.join("tests/t.ft")), Some((shop.clone(), "tests.t".to_string())));
    assert_eq!(outside_package(&shop.join("src/link/z.ft")), Some(("shop".to_string(), vec![])));
    // the walk and the held files agree
    let mut layout = Layout::read(&shop);
    assert!(!layout.files.contains_key("src/link/z.ft"));
    assert!(layout.files.contains_key("src/file.ft") && layout.files.contains_key("tests/t.ft"));
    assert!(!layout.add(&shop, &shop.join("src/link/z.ft")));
    assert!(layout.add(&shop, &shop.join("src/fresh.ft")));
    std::fs::remove_dir_all(&dir).unwrap();
}
