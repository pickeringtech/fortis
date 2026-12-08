//! D-1871 (LR 15; X-1274): past the reporter's 1,000-record bound every backend dropped `main`'s defect record, and
//! the report of a failure escaping `main`, so the run exited 3 (or 1) with only the overflow record. Neither is ever
//! dropped: each is written when it happens and is not counted, and the overflow record follows when the run ends.
//! Native code and the VM's program mode (`fortis run --vm`) are held to the interpreter's lines here
//! (tests/python/runtime_edges/test_observation_bound.py holds the interpreter).
use std::path::Path;
use std::process::Command;

const RECORDS: &str = "import fortis.host { Console }\n\nerror Late {\n  code: \"late\"\n}\n\nobservation Sample {\n  value: Int                         required: all\n}\n\n";

fn program(ending: &str, head: &str) -> String {
    format!("{RECORDS}{head} main(console: Console) {{\n  for i in 1..1200 {{\n    record Sample(value: i)\n  }}\n  console.print(\"done\")\n  {ending}\n}}\n")
}

/// The exit status and the last two lines of standard error.
fn last_two(out: std::process::Output) -> (Option<i32>, Vec<String>) {
    let err = String::from_utf8_lossy(&out.stderr).lines().map(str::to_string).collect::<Vec<_>>();
    (out.status.code(), err[err.len().saturating_sub(2)..].to_vec())
}

#[test]
fn a_record_that_ends_the_run_is_never_dropped_past_the_bound() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = std::env::temp_dir().join(format!("fortisc-observation-bound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let overflow = "{\"bound\": 1000, \"dropped\": 201, \"kind\": \"buffer-overflow\", \"rule\": \"PROG-NFR-13\"}";
    for (name, source, status, kept) in [
        ("defect", program("injectDefect(\"contract_violation\")", "func"), 3, "{\"class\": \"contract_violation\", \"kind\": \"defect\", \"rule\": \"LANG-10-06\", \"task\": \"main\"}"),
        ("failure", program("fail Late()", "try func"), 1, "\"reported_by\": \"main\""),
    ] {
        let file = dir.join(format!("{name}.ft"));
        std::fs::write(&file, source).unwrap();
        let vm = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(&root).args(["vm", "--program"]).arg(&file).output().unwrap();
        let binary = dir.join(name);
        let build = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(&root).args(["build", "--out"]).arg(&binary).arg(&file).output().unwrap();
        assert!(build.status.success(), "{name}: {}", String::from_utf8_lossy(&build.stdout));
        let native = Command::new(&binary).env("FORTIS_TELEMETRY", "permit-all").output().unwrap();
        for (backend, out) in [("vm", vm), ("native", native)] {
            let (code, lines) = last_two(out);
            assert_eq!(code, Some(status), "{name} on {backend}: {lines:?}");
            assert!(lines[0].contains(kept), "{name} on {backend}: {lines:?}");
            assert_eq!(lines[1], overflow, "{name} on {backend}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
