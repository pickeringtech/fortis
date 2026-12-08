//! D-1153 (LR 12.7, Platform 2.3): the program and a started server's handlers take turns, and every turn comes back: a
//! request that times out, a stop during a handler, a handler in its own client request, a handler that stops on a
//! defect, a poisoned mutex. Each row of tests/cases/http/start_turn.json runs in a process under a deadline, since a
//! turn not handed back hangs: on the VM, and natively where `native` says (a handler's defect ends a native process,
//! 10.8). tests/python/http_kit/test_start_turn.py runs the table on the interpreter. D-1152: what a started server's
//! handlers write reaches the VM's output.
use fortis_testkit::{process, Json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// Runs fortisc as long as it works (D-2277): the rows compute for as long as the machine takes, and a turn not handed
/// back leaves the program idle. It may be idle for `deadline`, all the time it once had, so this is never the stricter
/// rule: in a fresh checkout a native row waits for another test's build of the shared runtime. An hour bounds one that
/// computes for ever; where the system does not say whether a program works, `deadline` bounds it in wall time.
fn run(args: &[&std::ffi::OsStr], deadline: Duration, what: &str) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let log = std::env::temp_dir().join(format!("fortis-start-turn-{}-{}.log", std::process::id(), what.replace(['/', ' '], "_")));
    let file = std::fs::File::create(&log).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    command.current_dir(root).args(args).stdout(Stdio::from(file.try_clone().unwrap())).stderr(Stdio::from(file));
    let mut child = process::bounded(&mut command).spawn().unwrap();
    let wall = if cfg!(target_os = "linux") { Duration::from_secs(3600) } else { deadline };
    let Some(status) = process::wait_working(&mut child, deadline, wall) else {
        panic!("{what}: a turn was not handed back, the run stopped working or never ended: {}", std::fs::read_to_string(&log).unwrap_or_default());
    };
    let stdout = std::fs::read(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    Output { status, stdout, stderr: vec![] }
}

fn written(dir: &Path, name: &str, source: &str) -> PathBuf {
    let path = dir.join(format!("{name}.ft"));
    std::fs::write(&path, source).unwrap();
    path
}

#[test]
fn every_row_on_the_vm_and_natively() {
    let dir = std::env::temp_dir().join(format!("fortis-start-turn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("http/start_turn.json") {
        let path = written(&dir, &row.name, row.input.get("source").and_then(Json::as_str).unwrap());
        let vm = run(&["test".as_ref(), path.as_os_str()], Duration::from_secs(180), &format!("vm {}", row.name));
        let text = String::from_utf8_lossy(&vm.stdout).into_owned();
        if !vm.status.success() || !text.contains("\"passed\": 1") || text.contains("panicked") {
            failed.push(format!("{} on the VM: {text}", row.name));
        }
        if row.input.get("native").and_then(Json::as_bool).unwrap_or(false) {
            let native = run(&["native".as_ref(), path.as_os_str(), "--tests".as_ref()], Duration::from_secs(600), &format!("native {}", row.name));
            let text = String::from_utf8_lossy(&native.stdout).into_owned();
            if !native.status.success() || !text.contains("1 passed, 0 failed") {
                failed.push(format!("{} natively: {text}", row.name));
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn a_started_server_s_records_reach_the_program() {
    let dir = std::env::temp_dir().join(format!("fortis-start-records-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rows = fortis_testkit::read_cases("http/start_turn.json");
    let prelude = rows[0].input.get("source").and_then(Json::as_str).unwrap().split("\ntest ").next().unwrap().to_string();
    let source = prelude + "\ntest \"counted\" (network: Network) {\n  let server = App.start(network, state: Service(client: Client.create(network), cell: cells(), port: cells(), n: 5))\n  expect server.client().withTimeout(20s).get(\"/count\").body == \"5\"\n}\n";
    let path = written(&dir, "records", &source);
    let vm = run(&["test".as_ref(), path.as_os_str()], Duration::from_secs(180), "records");
    let text = String::from_utf8_lossy(&vm.stdout).into_owned();
    assert!(vm.status.success() && text.contains("\"message\": \"counted\""), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D-1153: the probe that showed the overlap. A handler writes a shared cell millions of times while the test, its
/// request timed out, locks the same cell: two evaluations at once panicked in the VM's stand-in locks (`already
/// mutably borrowed`) or failed `mutex.deadlock`; with the turn the test waits for the handler and reads what it left.
#[test]
fn the_program_never_overlaps_a_handler_on_the_vm() {
    let dir = std::env::temp_dir().join(format!("fortis-start-overlap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rows = fortis_testkit::read_cases("http/start_turn.json");
    let prelude = rows[0].input.get("source").and_then(Json::as_str).unwrap().split("\ntest ").next().unwrap().to_string();
    let source = prelude + r#"
test "the test locks the cell a timed-out handler was writing" (network: Network) {
  let cell = cells()
  let server = App.start(network, state: Service(client: Client.create(network), cell: cell.retain(), port: cells(), n: 3000000))
  expect server.client().withTimeout(100ms).get("/spin") fails
  let mut i = 0
  while i < 200000 {
    let seen = peek(cell) or fail
    expect seen == 3000000
    i = Int.wrappingAdd(i, 1)
  }
}
"#;
    let path = written(&dir, "overlap", &source);
    let vm = run(&["test".as_ref(), path.as_os_str()], Duration::from_secs(300), "overlap");
    let text = String::from_utf8_lossy(&vm.stdout).into_owned();
    assert!(vm.status.success() && !text.contains("panicked") && text.contains("\"passed\": 1"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}
