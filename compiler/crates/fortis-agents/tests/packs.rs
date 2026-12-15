//! The goldens of `fortis agents` (X-1416; the design's 3.8): each package of tests/cases/agents/packs.json gives,
//! twice, the same bytes, and they are its golden, `tests/cases/agents/NAME.md`; a starter is assembled from its
//! template folders as `fortis new` writes it. The part of a starter named N is the part of `starter` with every
//! `starter` replaced by N (3.5), for three names. After a deliberate change, `FORTIS_AGENTS_GOLDENS=write cargo test
//! -p fortis-agents --test packs` writes the goldens again.

use std::path::{Path, PathBuf};

use fortis_diag::Json;

fn root() -> PathBuf {
    fortis_names::library::repo_root()
}

/// The part of the package at `dir` (of its head `application`, when it names one), generated on a thread of the
/// checker's stack with the test modules in, as fortisc runs `agents`.
fn generate(dir: &Path, application: Option<&str>) -> String {
    let dir = dir.to_path_buf();
    let application = application.map(str::to_string);
    std::thread::Builder::new()
        .stack_size(fortis_types::CHECK_STACK)
        .spawn(move || fortis_names::project::with_test_modules(true, || fortis_agents::gather(&dir, application.as_deref()).map(|f| fortis_agents::part(&f))))
        .expect("start the checker's thread")
        .join()
        .expect("the checker's thread")
        .unwrap_or_else(|not| panic!("no part: {not:?}"))
}

/// A folder of the system's temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The starter `layers` make (the base's template, then each layer's written over it), named `name`, as `fortis new`
/// writes it: a copy of every file with `starter` replaced by the name.
fn starter(layers: &[&str], name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("fortis-agents-{}-{}-{name}", std::process::id(), layers.join("-")));
    let _ = std::fs::remove_dir_all(&dir);
    for layer in layers {
        let template = root().join("reference/templates").join(layer);
        let mut stack = vec![PathBuf::new()];
        while let Some(rel) = stack.pop() {
            for entry in std::fs::read_dir(template.join(&rel)).unwrap() {
                let entry = entry.unwrap();
                let path = rel.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    stack.push(path);
                } else {
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    let to = dir.join(&path);
                    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                    std::fs::write(to, text.replace("starter", name)).unwrap();
                }
            }
        }
    }
    Scratch(dir)
}

fn layers(input: &Json) -> Option<Vec<String>> {
    input.get("starter").and_then(Json::as_arr).map(|a| a.iter().filter_map(Json::as_str).map(str::to_string).collect())
}

fn golden(expect: &Json) -> (PathBuf, String) {
    let path = root().join("tests/cases/agents").join(expect.get("golden").and_then(Json::as_str).expect("a golden"));
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    (path, text)
}

fn pack_case(input: &Json, expect: &Json) {
    let (_scratch, dir) = match layers(input) {
        Some(l) => {
            let s = starter(&l.iter().map(String::as_str).collect::<Vec<_>>(), "starter");
            let d = s.0.clone();
            (Some(s), d)
        }
        None => (None, root().join(input.get("package").and_then(Json::as_str).expect("a package"))),
    };
    let application = input.get("application").and_then(Json::as_str);
    let first = generate(&dir, application);
    assert_eq!(first, generate(&dir, application), "a second run gives other bytes");
    assert!(first.len() <= fortis_agents::caps::CEILING, "{} bytes", first.len());
    let (path, want) = golden(expect);
    if std::env::var("FORTIS_AGENTS_GOLDENS").as_deref() == Ok("write") {
        std::fs::write(&path, &first).unwrap();
        return;
    }
    assert!(
        first == want,
        "{} is not the part generated now; after a deliberate change, run FORTIS_AGENTS_GOLDENS=write cargo test -p fortis-agents --test packs\n{}",
        fortis_diag::paths::shown(&path),
        fortis_agents::markers::diff(&want, &first, 1).1
    );
}

fortis_testkit::case_tests!("agents/packs.json", pack_case;
    starter_program, starter_cli, starter_web, starter_data, starter_app, ledger, orders, showcase_v031, showcase_v050,
    showcase_v060, showcase_v070, library, elsewhere, wide, coerced, jobs, jobs_modules, jobs_service, two_heads, state_shadow, free_job, auth_rules, scopes, extend_blocks, pipe_code,
    library_head, job_coerced, form_coerced, dep_app, dep_architecture);

/// The substitution rule (3.5): no order or width depends on the package's name.
#[test]
fn a_starters_part_is_the_starters_with_its_name() {
    for row in fortis_testkit::read_cases("agents/packs.json") {
        let Some(l) = layers(&row.input) else { continue };
        let (_, want) = golden(&row.expect);
        for name in ["a", "notes", "a_much_longer_package_name"] {
            let s = starter(&l.iter().map(String::as_str).collect::<Vec<_>>(), name);
            assert_eq!(generate(&s.0, None), want.replace("starter", name), "{} named {name}", row.name);
        }
    }
}

/// Every section of a golden package prints whole, and a section it has nothing for says why.
#[test]
fn a_section_prints_whole_past_its_cap() {
    let wide = root().join("tests/cases/agents/packages/wide");
    let facts = std::thread::Builder::new()
        .stack_size(fortis_types::CHECK_STACK)
        .spawn(move || fortis_agents::gather(&wide, None).unwrap_or_else(|r| panic!("{r:?}")))
        .unwrap()
        .join()
        .unwrap();
    let routes = fortis_agents::section(&facts, "routes").unwrap();
    assert_eq!(routes.lines().filter(|l| l.starts_with("| `")).count(), 45);
    assert!(!routes.contains("more: `fortis agents --section"));
    assert_eq!(fortis_agents::section(&facts, "errors").unwrap().lines().filter(|l| l.starts_with("| `wide.")).count(), 35);
    assert_eq!(fortis_agents::section(&facts, "modules").unwrap().lines().filter(|l| l.starts_with("| `fixture.wide.")).count(), 33);
    assert_eq!(fortis_agents::section(&facts, "jobs"), Err(("no jobs: the head lists no `jobs:`".to_string(), false)));
    assert_eq!(fortis_agents::section(&facts, "rules"), Err(("no business rules: `project.yaml` sets no `rules:`".to_string(), false)));
    assert!(fortis_agents::section(&facts, "everything").unwrap_err().1);
    let part = fortis_agents::part(&facts);
    for name in ["routes", "errors", "modules"] {
        assert!(part.contains(&format!("more: `fortis agents --section {name}`")), "{name}");
    }
}
