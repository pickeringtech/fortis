//! `fortisc lsp` (v0.9 R9; Platform 11.4): the language server over standard input and output (fortis-lsp). The
//! server asks this command's own batch paths for the two answers the workspace has no call for: `fortisc check
//! FILE` for a module outside any package, and `fortisc fmt FILE`, each on the editor's text.

use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;

use fortis_diag::paths::shown;
use fortis_diag::Record;

/// Run `f` over one answer's source snapshot of the file `path` (D-714): `text` when given, else the file as `f` reads
/// it now. Only that file's entry in the command's source snapshot (fortisc's `source_inputs`, which `read_source`
/// fills) is set and then dropped, so a server answering many requests never reuses a text read for an earlier
/// answer, and nothing else the process has read is touched.
pub(crate) fn with_source<T>(path: &Path, text: Option<&str>, f: impl FnOnce() -> T) -> T {
    let key = fortis_names::project::absolute_path(path);
    let hold = |t: Option<&str>| {
        let mut sources = crate::source_inputs().lock().unwrap_or_else(|e| e.into_inner());
        match t {
            Some(t) => sources.insert(key.clone(), t.to_string()),
            None => sources.remove(&key),
        };
    };
    hold(text);
    let out = f();
    hold(None);
    out
}

/// `fortisc check FILE`'s records, as its `check` arm gives them (`command_records`, the kit's records, each warning
/// once), with `text`, when given, read in place of the file's.
pub(crate) fn file_records(path: &Path, text: Option<&str>) -> Vec<Record> {
    let mut records = with_source(path, text, || {
        let mut records = crate::command_records(path, &Default::default());
        crate::with_di_records(&mut records, path);
        records
    });
    let mut seen = HashSet::new();
    records.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
    records
}

/// What `fortisc fmt FILE` prints for one file whose text is `src` (its `fmt` arm with no flags): the reading
/// migrations, then the layout with the inferred facts printed back. Err is the line `fmt` writes when it refuses.
pub(crate) fn format_text(p: &Path, src: &str) -> Result<String, String> {
    let file = shown(&p);
    let package = crate::enclosing_package(p);
    let entry = crate::migratable_path(p);
    let migrated = match &package {
        None => fortis_fmt::migrate::migrate(src, entry, &fortis_fmt::migrate::facts_alone(&file)),
        Some((dir, _)) => fortis_fmt::migrate::migrate(src, entry, &fortis_fmt::migrate::facts_in_package(dir, p)),
    };
    let unit = match &package {
        None => fortis_fmt::Unit::Alone(&file),
        Some((dir, _)) => fortis_fmt::Unit::Package { dir, file: p },
    };
    fortis_fmt::format_migrating_options_in(&migrated, unit, true).map(|(t, _, _)| t).map_err(|e| format!("{}: {e}", shown(&p)))
}

struct Batch;

impl fortis_lsp::Host for Batch {
    fn check_file(&mut self, path: &Path, text: &str) -> Vec<Record> {
        file_records(path, Some(text))
    }

    fn format(&mut self, path: &Path, text: &str) -> Result<String, String> {
        format_text(path, text)
    }
}

/// `fortisc lsp [--stdio]`; `args` are the arguments after the command's name. Standard input and output are the
/// transport (`--stdio`, which some editors pass, names it); there are no operands, because the editor names the
/// documents. The exit status is 0 after `shutdown` and `exit`, and 1 otherwise (LSP 3.17).
pub fn main(args: &[String]) -> ExitCode {
    if let Some(a) = args.iter().find(|a| a.as_str() != "--stdio") {
        eprintln!("fortisc lsp: {a}: the server takes no operands; it speaks LSP over standard input and output");
        return ExitCode::from(2);
    }
    let status = fortis_lsp::serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout(), &mut Batch);
    ExitCode::from(status.clamp(0, 255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(records: &[Record]) -> Vec<String> {
        records.iter().map(Record::to_json_line).collect()
    }

    /// A scratch directory under the system's temporary directory, removed when dropped.
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn refuses_an_operand() {
        assert_eq!(main(&["x.ft".to_string()]), ExitCode::from(2));
    }

    #[test]
    fn a_held_text_is_checked_as_the_file_with_that_text_is() {
        let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-held-{}", std::process::id())));
        std::fs::create_dir_all(&s.0).unwrap();
        let f = s.0.join("alone.ft");
        let (clean, broken) = ("func main() {\n  let total = 2\n}\n", "func main() {\n  let total = missing(2)\n}\n");
        std::fs::write(&f, clean).unwrap();
        let held = file_records(&f, Some(broken));
        assert!(held.iter().any(|r| r.code == "E-NAM-001" && r.line == 2), "{:?}", lines(&held));
        // the file on disk is untouched, and nothing held is remembered for the next answer
        assert_eq!(std::fs::read_to_string(&f).unwrap(), clean);
        let disk = file_records(&f, None);
        assert!(!disk.iter().any(|r| r.code == "E-NAM-001"), "{:?}", lines(&disk));
        std::fs::write(&f, broken).unwrap();
        assert_eq!(lines(&file_records(&f, None)), lines(&held));
    }

    #[test]
    fn an_answer_touches_only_its_own_file_in_the_source_snapshot() {
        let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-snapshot-{}", std::process::id())));
        std::fs::create_dir_all(&s.0).unwrap();
        let (f, other) = (s.0.join("alone.ft"), s.0.join("other.ft"));
        std::fs::write(&f, "func main() {}\n").unwrap();
        // another file read earlier in this process (a command's snapshot, or another test's) stays as read
        let other_key = fortis_names::project::absolute_path(&other);
        crate::source_inputs().lock().unwrap().insert(other_key.clone(), "kept".into());
        let seen = with_source(&f, Some("held"), || crate::source_inputs().lock().unwrap().get(&fortis_names::project::absolute_path(&f)).cloned());
        assert_eq!(seen.as_deref(), Some("held"));
        file_records(&f, Some("func main() {}\n"));
        let sources = crate::source_inputs().lock().unwrap();
        assert_eq!(sources.get(&other_key).map(String::as_str), Some("kept"));
        assert!(!sources.contains_key(&fortis_names::project::absolute_path(&f)));
        drop(sources);
        crate::source_inputs().lock().unwrap().remove(&other_key);
    }

    #[test]
    fn formatting_follows_fmt() {
        let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-fmt-{}", std::process::id())));
        std::fs::create_dir_all(&s.0).unwrap();
        let f = s.0.join("alone.ft");
        std::fs::write(&f, "").unwrap();
        assert_eq!(format_text(&f, "func main() {\n      let x = 1\n}\n").unwrap(), "func main() {\n  let x = 1\n}\n");
        let refused = format_text(&f, "func (\n").unwrap_err();
        assert!(refused.starts_with(&format!("{}: not formatted:", fortis_diag::paths::shown(&f))), "{refused}");
    }
}
