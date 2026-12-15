//! `fortisc mcp [DIR]` (v0.9 R10; Platform 11.4; X-347): the read-only MCP subset over standard input and output
//! (fortis-mcp). The server asks this command's own batch paths for what the workspace has no call for: `fortisc
//! check FILE` for a file that is no module of the package, `fortisc view --json`, and `fortisc effects`.

use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};

/// How long one `view` may take before it is stopped.
const VIEW_DEADLINE: Duration = Duration::from_secs(120);

struct Batch;

impl fortis_mcp::Host for Batch {
    fn check_file(&mut self, path: &Path) -> Vec<Record> {
        crate::lsp::file_records(path, None)
    }

    /// `view` is this executable's own `view` command, run as a child, so its records are the command's, byte for
    /// byte; it is stopped at its deadline.
    fn view(&mut self, args: &[String]) -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| format!("cannot find fortisc: {e}"))?;
        let mut child = Command::new(exe).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("cannot run fortisc view: {e}"))?;
        let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut out, &mut s);
            s
        });
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut err, &mut s);
            s
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < VIEW_DEADLINE => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("fortis view did not finish within {} seconds", VIEW_DEADLINE.as_secs()));
                }
            }
        };
        let (stdout, stderr) = (reader.join().unwrap_or_default(), errors.join().unwrap_or_default());
        if status.success() {
            Ok(stdout)
        } else if !stderr.trim().is_empty() {
            Err(stderr)
        } else {
            Err(format!("fortis view exited with {status}: {stdout}"))
        }
    }

    fn effects(&mut self, path: &Path) -> (Vec<Json>, Vec<Record>) {
        // the file as it is now, never a text read for an earlier answer (a package's modules are read by its set)
        // the effect rows read text, as `fortisc effects` does: a lockfile's pins don't stop them (X-1297; D-1980)
        let (rows, records) = fortis_names::lock::reading_text(|| crate::lsp::with_source(path, None, || crate::effect_rows(path)));
        (rows.iter().map(|r| r.json()).collect(), records)
    }

    /// The facts `fortis agents` writes its part from, in this process (X-1416): the package is checked first.
    fn agents(&mut self, dir: &Path, application: Option<&str>) -> Result<fortis_agents::Facts, fortis_agents::gather::NotGathered> {
        crate::agents_cmd::facts(dir, application)
    }
}

/// `fortisc mcp [DIR]`; `args` are the arguments after the command's name. DIR is the package directory served
/// (default: the working directory). Exit status 0 when the client closes the session, 2 for an invalid invocation.
pub fn main(args: &[String]) -> ExitCode {
    if args.len() > 1 || args.iter().any(|a| a.starts_with("--")) {
        eprintln!("usage: fortisc mcp [DIR]");
        return ExitCode::from(2);
    }
    let dir = Path::new(args.first().map(String::as_str).unwrap_or("."));
    // the server serves one directory, a package's or one of programs; a file is no argument of it, whether in a
    // package or not (X-1308; D-2026)
    if !dir.is_dir() {
        eprintln!("fortisc mcp: {} is not a directory; give a package directory, or a directory of programs", shown(&dir));
        eprintln!("usage: fortisc mcp [DIR]");
        return ExitCode::from(2);
    }
    match fortis_mcp::serve(std::io::stdin().lock(), std::io::stdout(), dir, &mut Batch) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fortisc mcp: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_mcp::Host;

    #[test]
    fn refuses_more_than_one_directory_or_a_flag() {
        assert_eq!(main(&["a".to_string(), "b".to_string()]), ExitCode::from(2));
        assert_eq!(main(&["--stdio".to_string()]), ExitCode::from(2));
    }

    /// D-2026: a file, in a package or alone, and a path that does not exist, are no directory to serve.
    #[test]
    fn refuses_a_file_or_a_missing_path() {
        let root = fortis_names::library::repo_root();
        for path in ["examples/01_hello.ft", "examples/showcase/v0.9.0-checkout/checkout/src/main.ft", "no/such/dir"] {
            assert_eq!(main(&[root.join(path).display().to_string()]), ExitCode::from(2), "{path}");
        }
    }

    /// X-1416: the host's facts are the command's: the part the server renders is `fortisc agents`'s.
    #[test]
    fn agents_are_the_commands_facts() {
        let root = fortis_names::library::repo_root();
        let web = root.join("reference/templates/web");
        let facts = Batch.agents(&web, None).unwrap_or_else(|r| panic!("{r:?}"));
        assert_eq!(fortis_agents::part(&facts), crate::agents_cmd::generate(&web, None).unwrap());
        assert!(Batch.agents(&root.join("conformance/doc/drift"), None).is_ok());
    }

    #[test]
    fn effects_are_the_report_rows() {
        let root = fortis_names::library::repo_root();
        let (rows, records) = Batch.effects(&root.join("examples/01_hello.ft"));
        assert!(records.is_empty(), "{records:?}");
        assert!(rows.iter().any(|r| r.get("name").and_then(Json::as_str) == Some("main")), "{rows:?}");
    }
}
