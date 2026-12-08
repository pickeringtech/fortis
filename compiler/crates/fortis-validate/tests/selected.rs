//! D-2262: `validate_selected` gives the violations `validate` gives for the functions and types it selects, and the
//! library's and the program's selections merged give `validate`'s whole report: over the corpus and the validator's
//! fixtures linked with the core library, the fixtures' corruptions applied, which put violations in the reports.
use fortis_validate::{merged, validate, validate_selected};

fn user(name: &str) -> bool {
    let f = name.strip_prefix("type ").unwrap_or(name);
    fortis_mir::model::is_user_module(f.split("::").next().unwrap_or(""))
}

#[test]
fn selected_reports_are_the_whole_reports_parts() {
    std::thread::Builder::new()
        .stack_size(fortis_mir::LIBRARY_STACK)
        .spawn(|| {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap();
            let lib = fortis_mir::build::LibIndex::load(&root);
            let core = fortis_mir::library_program(&root, &lib);
            let mut files: Vec<std::path::PathBuf> = Vec::new();
            for dir in ["conformance/corpus", "compiler/crates/fortis-validate/fixtures"] {
                for e in std::fs::read_dir(root.join(dir)).unwrap().flatten() {
                    if e.path().extension().is_some_and(|x| x == "ft") {
                        files.push(e.path());
                    }
                }
            }
            files.sort();
            let (mut programs, mut with_violations) = (0, 0);
            for path in &files {
                let src = std::fs::read_to_string(path).unwrap();
                let Ok(p) = fortis_mir::build_source(&src, &path.display().to_string(), &lib) else { continue };
                let p = fortis_mir::link(p, &core);
                let mut variants = vec![p.clone()];
                let id = path.file_stem().unwrap().to_string_lossy().into_owned();
                let mut corrupted = p.clone();
                if fortis_validate::corrupt::corrupt(&id, &mut corrupted) {
                    variants.push(corrupted);
                }
                for p in &variants {
                    let whole = validate(p);
                    let mine = validate_selected(p, &user);
                    let library = validate_selected(p, &|n| !user(n));
                    assert_eq!(mine, whole.iter().filter(|v| user(&v.function)).cloned().collect::<Vec<_>>(), "{}", path.display());
                    assert_eq!(library, whole.iter().filter(|v| !user(&v.function)).cloned().collect::<Vec<_>>(), "{}", path.display());
                    assert_eq!(merged(library, mine), whole, "{}", path.display());
                    with_violations += !whole.is_empty() as usize;
                    programs += 1;
                }
            }
            assert!(programs > 50 && with_violations > 10, "{programs} programs, {with_violations} with violations");
        })
        .unwrap()
        .join()
        .unwrap();
}
