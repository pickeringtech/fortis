//! Snapshot assertions on the VM (LR 14, X-859 to X-861): the same records and files as the interpreter.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
use std::path::Path;

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(root, &path, out);
        } else if path.file_name().unwrap() != "unit.ft" {
            out.push((path.strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&path).unwrap()));
        }
    }
}

fn check(input: &Json, expected: &Json) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!("fortis-snapshots-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    if let Some(Json::Obj(files)) = input.get("files") {
        for (path, text) in files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text.as_str().unwrap()).unwrap();
        }
    }
    let p = fixture::build(input.get("source").unwrap().as_str().unwrap());
    assert_eq!(fortis_mir::json::de_program(&fortis_mir::json::program(&p)).unwrap(), p);
    // a List[String] snapshot joins its lines with the core library's `String.join`, so the core is linked in
    static CORE: std::sync::OnceLock<fortis_mir::Program> = std::sync::OnceLock::new();
    let core = CORE.get_or_init(|| {
        let root = fortis_names::library::repo_root();
        fortis_mir::library_program(&root, &fortis_mir::build::LibIndex::load(&root))
    });
    let p = fortis_mir::link(p, core);
    let opts = fortis_vm::testing::Options {
        seed: Some(42),
        snapshots: Some(fortis_runtime::snapshot::Store::for_file(&root.join("unit.ft"), false)),
        update_snapshots: input.get("update").and_then(Json::as_bool).unwrap_or(false),
        ..Default::default()
    };
    let out = fortis_vm::testing::run(&p, "unit.ft", &opts);
    let records: Vec<String> = out.records.iter().filter(|r| r.get("kind").and_then(|j| j.as_str()) == Some("test-result")).map(Json::to_line).collect();
    let wanted: Vec<String> = expected.get("records").unwrap().as_arr().unwrap().iter().map(Json::to_line).collect();
    assert_eq!(records, wanted);
    let mut found = Vec::new();
    walk(&root, &root, &mut found);
    found.sort();
    let mut files: Vec<(String, String)> = match expected.get("files") {
        Some(Json::Obj(m)) => m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect(),
        _ => vec![],
    };
    files.sort();
    assert_eq!(found, files);
    let _ = std::fs::remove_dir_all(&root);
}
fortis_testkit::case_tests!("testing/snapshot_files.json", check;
    missing, matching, no_final_newline, lines_mismatch, lines_match, update_writes_missing, update_rewrites,
    display_class, display_list, empty_lines, trailing_newline_text, first_failure_stops, in_lambda
);
