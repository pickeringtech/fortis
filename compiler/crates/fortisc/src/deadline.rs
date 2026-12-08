//! A deadline for each program `fortisc native` runs (D-1832).
//!
//! The harnesses run a batch of corpus programs with one `fortisc native FILES...`, so without a deadline of its own
//! one program that never ends holds the whole batch, and the record names no program. `FORTIS_NATIVE_DEADLINE`
//! (seconds) bounds each program's run: a program that runs past it is stopped, through the handle of the child this
//! command started, and reported by name. Without the variable a run has no deadline, as before.
//!
//! How a program's end reads is the same on every host: a child's status passed on as this command's (`exit_byte`),
//! and a recursion the platform's guard page stopped (`stack_overflow`), which POSIX reports as a signal and Windows
//! as a 32-bit status (D-2223).

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The environment variable that gives each program's run its deadline, in whole seconds.
pub const VARIABLE: &str = "FORTIS_NATIVE_DEADLINE";

/// The deadline `FORTIS_NATIVE_DEADLINE` gives, if it names a positive number of seconds.
pub fn from_env() -> Option<Duration> {
    parse(std::env::var(VARIABLE).ok().as_deref())
}

fn parse(value: Option<&str>) -> Option<Duration> {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|&s| s > 0).map(Duration::from_secs)
}

/// How long the output of a program stopped at its deadline is still read: a process it started may hold its pipes.
const AFTER_STOP: Duration = Duration::from_secs(5);

/// Windows's status for a thread that overran its stack's guard page (`STATUS_STACK_OVERFLOW`).
const STATUS_STACK_OVERFLOW: u32 = 0xC000_00FD;

/// A child's exit status, passed on as this process's: its code when it is a byte (0 to 255), else 1. A POSIX code is
/// always a byte, and a child a signal ended has none; a Windows code has 32 bits (a crash is 0xC0000005 and the like,
/// link.exe's is its error's number), which a cast or a clamp to a byte could make 0, a success (D-2223).
pub fn exit_byte(code: Option<i32>) -> u8 {
    code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1)
}

/// Whether a program ended because a recursion ran out of stack and the platform's guard page stopped it (LR 10.8's
/// native abort): Rust's handler says so on standard error, and the process then ends by a signal on POSIX (no code)
/// or with `STATUS_STACK_OVERFLOW` on Windows (D-2223).
pub fn stack_overflow(code: Option<i32>, stderr: &str) -> bool {
    stderr.contains("has overflowed its stack") && (code.is_none() || code == Some(STATUS_STACK_OVERFLOW as i32))
}

/// Run `cmd` as `Command::output` does (standard input closed, the two output streams captured), stopping it when it
/// runs past `deadline`. The flag is true when it was stopped; its output is then what it wrote before.
pub fn output(cmd: &mut Command, deadline: Option<Duration>) -> std::io::Result<(Output, bool)> {
    let Some(deadline) = deadline else {
        return cmd.output().map(|o| (o, false));
    };
    let end = Instant::now() + deadline;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (tx, rx) = mpsc::channel::<(usize, Vec<u8>)>();
    let streams: [Box<dyn Read + Send>; 2] = [Box::new(child.stdout.take().expect("piped")), Box::new(child.stderr.take().expect("piped"))];
    for (i, mut stream) in streams.into_iter().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stream.read_to_end(&mut bytes);
            let _ = tx.send((i, bytes));
        });
    }
    drop(tx);
    let mut read: [Option<Vec<u8>>; 2] = [None, None];
    let mut late = false;
    // both streams end when the program does, unless it closed them early or left a process holding them
    while read.iter().any(Option::is_none) {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok((i, bytes)) => read[i] = Some(bytes),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                late = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if late || Instant::now() >= end {
            late = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    if late {
        let stop = Instant::now() + AFTER_STOP;
        while read.iter().any(Option::is_none) {
            match rx.recv_timeout(stop.saturating_duration_since(Instant::now())) {
                Ok((i, bytes)) => read[i] = Some(bytes),
                Err(_) => break,
            }
        }
    }
    let [stdout, stderr] = read.map(Option::unwrap_or_default);
    Ok((Output { status, stdout, stderr }, late))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_names_a_positive_number_of_seconds() {
        assert_eq!(parse(Some("300")), Some(Duration::from_secs(300)));
        assert_eq!(parse(Some(" 7 ")), Some(Duration::from_secs(7)));
        assert_eq!(parse(Some("0")), None);
        assert_eq!(parse(Some("soon")), None);
        assert_eq!(parse(Some("-3")), None);
        assert_eq!(parse(None), None);
    }

    /// The programs the tests below run, on every host (D-2223; they once ran `sh`, which Windows lacks): this test
    /// binary again, running only this test, which does what FORTIS_DEADLINE_PROBE names. Run without it, it does
    /// nothing. libtest writes its own lines on standard output before the probe's.
    #[test]
    fn probe() {
        let Some(what) = std::env::var_os("FORTIS_DEADLINE_PROBE") else { return };
        match what.to_str().unwrap() {
            "exit" => {
                println!("out");
                eprintln!("err");
                std::process::exit(3);
            }
            "sleep" => {
                println!("begun");
                std::thread::sleep(Duration::from_secs(60));
            }
            "plain" => {
                println!("plain");
                std::process::exit(0);
            }
            other => panic!("no probe {other}"),
        }
    }

    fn probe_command(what: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "deadline::tests::probe", "--nocapture", "--test-threads=1"]).env("FORTIS_DEADLINE_PROBE", what);
        c
    }

    #[test]
    fn a_program_within_its_deadline_gives_its_output_and_status() {
        let (o, late) = output(&mut probe_command("exit"), Some(Duration::from_secs(60))).unwrap();
        assert!(!late);
        assert!(o.stdout.ends_with(b"out\n") && o.stderr.ends_with(b"err\n"), "{o:?}");
        assert_eq!(o.status.code(), Some(3));
    }

    #[test]
    fn a_program_past_its_deadline_is_stopped_with_what_it_wrote() {
        let started = Instant::now();
        let (o, late) = output(&mut probe_command("sleep"), Some(Duration::from_secs(3))).unwrap();
        assert!(late);
        assert!(started.elapsed() < Duration::from_secs(30), "the run was not stopped at its deadline");
        assert!(o.stdout.ends_with(b"begun\n"), "{o:?}");
        // stopped through its handle: by SIGKILL on POSIX, by TerminateProcess (whose code std gives as 1) on Windows
        assert_eq!(o.status.code(), if cfg!(windows) { Some(1) } else { None }, "{o:?}");
    }

    #[test]
    fn without_a_deadline_the_run_is_command_output() {
        let (o, late) = output(&mut probe_command("plain"), None).unwrap();
        assert!(!late);
        assert!(o.stdout.ends_with(b"plain\n"), "{o:?}");
        assert!(o.status.success());
    }

    /// D-2223: a child's code passes on whole when it is a byte, and as 1 when it is not, so a Windows crash's status
    /// (0xC0000005, 0xC0000100) or a linker's error number (LNK1280) never reads as a success.
    #[test]
    fn a_status_passes_on_as_a_byte_and_never_as_a_success_it_was_not() {
        for (code, byte) in [(Some(0), 0), (Some(1), 1), (Some(3), 3), (Some(255), 255), (None, 1), (Some(256), 1), (Some(1280), 1), (Some(-1), 1)] {
            assert_eq!(exit_byte(code), byte, "{code:?}");
        }
        for status in [0xC000_0005u32, 0xC000_0100, 0xC000_00FD] {
            assert_eq!(exit_byte(Some(status as i32)), 1, "{status:#x}");
        }
    }

    /// D-2223: the guard page's abort reads the same on every host: a signal on POSIX, STATUS_STACK_OVERFLOW on
    /// Windows, each with Rust's line on standard error; nothing else is one.
    #[test]
    fn a_stack_overflow_reads_the_same_on_every_host() {
        let said = "\nthread 'main' has overflowed its stack\nfatal runtime error: stack overflow\n";
        assert!(stack_overflow(None, said));
        assert!(stack_overflow(Some(0xC000_00FDu32 as i32), said));
        assert!(!stack_overflow(Some(0xC000_0005u32 as i32), said));
        assert!(!stack_overflow(Some(3), said));
        assert!(!stack_overflow(None, "fatal runtime error: something else\n"));
        assert!(!stack_overflow(Some(0xC000_00FDu32 as i32), ""));
    }
}
