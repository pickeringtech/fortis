//! The real cooperative scheduler continues while its output sink is held.
use fortis_runtime::output::{Output, Stream};
use fortis_native::task::{block_on, Scope};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

#[test]
fn second_task_completes_with_held_output() {
    let (entered, entering) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let seen = bytes.clone();
    let mut first = true;
    let output = Arc::new(Output::new(move |_, data| {
        if first {
            first = false;
            entered.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(10)).expect("release sink");
        }
        seen.lock().unwrap().extend_from_slice(data);
    }));
    output.write(Stream::Stdout, b"held\n".to_vec(), false);
    entering.recv_timeout(Duration::from_secs(10)).unwrap();
    let executor_output = output.clone();
    let (done, completed) = mpsc::channel();
    let executor = std::thread::spawn(move || block_on(async {
        let scope = Scope::new();
        let print = scope.launch("print", async {
            executor_output.write(Stream::Stdout, b"print\n".to_vec(), false);
            Ok(())
        });
        let mark = scope.launch("mark", async { done.send(()).unwrap(); Ok(()) });
        mark.join().await.unwrap();
        print.join().await.unwrap();
    }));
    let progressed = completed.recv_timeout(Duration::from_secs(10));
    release.send(()).unwrap();
    executor.join().unwrap();
    output.flush();
    progressed.expect("second task ran while sink was held");
    assert_eq!(*bytes.lock().unwrap(), b"held\nprint\n");
}

#[test]
fn exit_paths_drain_both_streams() {
    use std::{fs, process::{Command, Stdio}, time::Instant};
    for (mode, code) in [("normal", 0), ("failure", 1), ("report", 0), ("dynamic", 2), ("defect", 101), ("panic", 101)] {
        let path = std::env::temp_dir().join(format!("fortis-output-{}-{mode}", std::process::id()));
        let file = fs::File::create(&path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "output_exit_child", "--nocapture"])
            .env("FORTIS_OUTPUT_EXIT", mode).stdout(Stdio::from(file.try_clone().unwrap()))
            .stderr(Stdio::from(file)).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() { break status; }
            if Instant::now() >= deadline {
                child.kill().unwrap(); child.wait().unwrap();
                panic!("output exit {mode} timed out; bytes={}", fs::metadata(&path).unwrap().len());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(status.code(), Some(code), "{mode}: {text}");
        let before = text.find("before\n").unwrap();
        let record = text.find("\"message\": \"middle\"").unwrap();
        let after = text.find("after\n").unwrap();
        assert!(before < record && record < after, "{mode}: {text}");
        if mode == "report" || mode == "failure" { assert!(text[after..].contains("runtime-failure"), "{text}"); }
        if mode == "defect" { assert!(text[after..].contains("\"class\": \"test\""), "{text}"); }
        if mode == "dynamic" { assert!(text[after..].contains("dynamic:test"), "{text}"); }
        if mode == "panic" { assert!(text[after..].contains("panic-output-test"), "{text}"); }
    }
}

#[test]
fn output_exit_child() {
    let Ok(mode) = std::env::var("FORTIS_OUTPUT_EXIT") else { return };
    let code = fortis_native::run_main("output.ft", || block_on(async {
        fortis_native::host::Console::default().print("before");
        fortis_native::records::log("info", "middle", "main");
        fortis_native::host::Console::default().print("after");
        match mode.as_str() {
            "failure" => Err(fortis_native::Failure::new("output.failed", "")),
            "report" => { fortis_native::records::report(&fortis_native::Failure::new("output.failed", ""), "main"); Ok(()) }
            "dynamic" => fortis_native::dynamic("test"),
            "defect" => fortis_native::defect("test"),
            "panic" => panic!("panic-output-test"),
            _ => Ok(()),
        }
    }));
    std::process::exit(code);
}
