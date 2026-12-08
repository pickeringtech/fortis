//! D-1169/D-1219: checking, VM and native refusals use the same authored lines.
use fortis_testkit::process::output_within;
use fortis_testkit::Json;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn check(input: &Json, expected: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("fortis-model-positions-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let package = dir.join("package");
    std::fs::create_dir_all(package.join("src")).unwrap();
    let file = dir.join("standalone.ft");
    std::fs::write(&file, source).unwrap();
    std::fs::write(package.join("project.yaml"), "name: positions\nversion: 1.0.0\nroot: main\n").unwrap();
    let module = package.join("src/main.ft");
    std::fs::write(&module, source).unwrap();
    let mut wanted = expected.get("records").unwrap().as_arr().unwrap().iter().map(|row| {
        let cells = row.as_arr().unwrap();
        (cells[0].as_str().unwrap().to_string(), cells[1].as_i64().unwrap())
    }).collect::<Vec<_>>();
    wanted.sort();
    for target in [&file, &package, &module] {
        for command in ["check", "vm", "native", "build"] {
            let mut process = Command::new(env!("CARGO_BIN_EXE_fortisc"));
            process.args([command, "--format", "json"]);
            if target == &module && matches!(command, "vm" | "native") { process.arg("--tests"); }
            let result = output_within(process.arg(target).current_dir(&root), Duration::from_secs(60));
            let output = format!("{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert_eq!(result.status.code(), Some(1), "{command}: {output}");
            let mut actual = output.lines().filter_map(|line| Json::parse(line).ok()).filter_map(|record| {
                Some((record.get("code")?.as_str()?.to_string(), record.get("line")?.as_i64()?))
            }).collect::<Vec<_>>();
            actual.sort();
            assert_eq!(actual, wanted, "{command} {}: {output}", target.display());
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fortis_testkit::case_tests!("data/positions.json", check;
    method_statements,
    multiple_models,
    outside_method
);
