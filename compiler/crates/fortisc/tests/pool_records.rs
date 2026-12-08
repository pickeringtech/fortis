//! D-2090, D-2091 (PROG-NFR-13; LR 12.5, 15): natively, every record blocking work writes on the pool's threads is
//! counted against the run's one bound, on the scheduler's thread, and only a record's own top-level kind lets it
//! pass the bound. The corpus compares native event counts with the interpreter's (native_check.py); this holds the
//! native binaries to the interpreter's whole record stream for the bound fixtures, the overflow record included.
use std::path::Path;
use std::process::Command;

/// The records a run wrote to standard error, as (kind, the line).
fn records(stderr: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter(|l| l.starts_with('{'))
        .map(|l| {
            let kind = l.split("\"kind\": \"").nth(1).and_then(|k| k.split('"').next()).unwrap_or("").to_string();
            (kind, l.to_string())
        })
        .collect()
}

#[test]
fn pooled_records_meet_the_run_s_one_bound_natively() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = std::env::temp_dir().join(format!("fortisc-pool-records-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let overflow = |dropped: u32| format!("{{\"bound\": 1000, \"dropped\": {dropped}, \"kind\": \"buffer-overflow\", \"rule\": \"PROG-NFR-13\"}}");
    // (fixture, standard output, events written, the last record): the interpreter's, which the corpus pins
    for (name, stdout, events, last) in [
        ("v10np_pool_record_bound", "ok 1\n", 999, overflow(203)),
        ("v10np_pool_record_bound_exact", "ok 7\n", 1000, "{\"fields\": {\"value\": \"999\"}, \"kind\": \"observation-event\", \"rule\": \"LANG-13-01\", \"schema\": \"Sample\"}".to_string()),
        ("v10np_record_nested_kind", "done\n", 999, overflow(202)),
        ("v10np_pool_record_nested_kind", "ok 1\n", 999, overflow(202)),
    ] {
        let source = root.join("conformance/programs").join(format!("{name}.ft"));
        let binary = dir.join(name);
        let build = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(&root).args(["build", "--out"]).arg(&binary).arg(&source).output().unwrap();
        assert!(build.status.success(), "{name}: {}", String::from_utf8_lossy(&build.stdout));
        let run = Command::new(&binary).env("FORTIS_TELEMETRY", "permit-all").output().unwrap();
        assert_eq!(run.status.code(), Some(0), "{name}");
        assert_eq!(String::from_utf8_lossy(&run.stdout), stdout, "{name}");
        let records = records(&run.stderr);
        let written = records.iter().filter(|(kind, _)| kind == "observation-event").count();
        assert_eq!(written, events, "{name}: events written");
        assert!(records.iter().all(|(kind, _)| kind == "observation-event" || kind == "buffer-overflow"), "{name}: {:?}", records.iter().filter(|(k, _)| k != "observation-event").collect::<Vec<_>>());
        assert_eq!(records.last().map(|(_, line)| line.as_str()), Some(last.as_str()), "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
