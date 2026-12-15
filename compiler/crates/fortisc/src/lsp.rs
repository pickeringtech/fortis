//! `fortisc lsp` (v0.9 R9; Platform 11.4): the language server over standard input and output (fortis-lsp). The
//! server asks this command's own batch paths for the two answers the workspace has no call for: `fortisc check
//! FILE` for a module outside any package, and `fortisc fmt FILE`, each on the editor's text.

use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;

use fortis_diag::paths::shown;
use fortis_diag::Record;
use fortis_query_db::workspace::{Formatting, Workspace};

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
/// `ws` is the workspace of the file's package when the caller has one (the language server's): what formatting reads
/// of the package's check, which modules only need laying out (fortis-fmt's `Settled`), is then read from it with no
/// check of the package, where it can answer (`held_settled`; D-2422).
pub(crate) fn format_text_in(ws: Option<&Workspace>, p: &Path, src: &str) -> Result<String, String> {
    let file = shown(&p);
    let package = crate::enclosing_package(p);
    let entry = crate::migratable_path(p);
    let refused = |e: fortis_fmt::FormatError| format!("{}: {e}", shown(&p));
    if let Some((dir, _)) = &package {
        let settled = match ws.and_then(|ws| held_settled(ws, dir, p, src)) {
            Some(settled) => settled,
            None => fortis_fmt::Settled::of(dir, Some((p, src)), true),
        };
        if settled.only_laid_out(p, src, entry) {
            return fortis_fmt::format_file(src, fortis_fmt::Unit::Package { dir, file: p }).map_err(refused);
        }
    }
    let migrated = match &package {
        None => fortis_fmt::migrate::migrate(src, entry, &fortis_fmt::migrate::facts_alone(&file)),
        Some((dir, _)) => fortis_fmt::migrate::migrate(src, entry, &fortis_fmt::migrate::facts_in_package(dir, p)),
    };
    let unit = match &package {
        None => fortis_fmt::Unit::Alone(&file),
        Some((dir, _)) => fortis_fmt::Unit::Package { dir, file: p },
    };
    fortis_fmt::format_migrating_options_in(&migrated, unit, true).map(|(t, _, _)| t).map_err(refused)
}

/// `Settled::of(dir, Some((p, src)), true)`'s judgement of the module at `p`, from the workspace of its package `dir`
/// (`Workspace::formatting`): every stage leaves a module of a package whose check has a record as it is, after its
/// `Void` results and modifiers (`plain`); in a package whose check has none, a module is settled when it is plain and
/// no stage would rewrite it (`typed`); and in a package that does not resolve, none is. None when the workspace cannot
/// answer for the package as `fmt` reads it.
fn held_settled(ws: &Workspace, dir: &Path, p: &Path, src: &str) -> Option<fortis_fmt::Settled> {
    if fortis_diag::paths::canonical(ws.dir()).ok()? != fortis_diag::paths::canonical(dir).ok()? {
        return None;
    }
    let judged = ws.formatting(p, src, |ty, own| fortis_fmt::typed(own, src, ty, true))?;
    let plain = || fortis_syntax::parse_module(src).is_ok_and(|own| fortis_fmt::plain(&own, src));
    let settled = match judged {
        Formatting::Unresolved => false,
        Formatting::Records => plain(),
        Formatting::Accepted(typed) => !typed && plain(),
    };
    Some(fortis_fmt::Settled::judged(p, src, settled, true))
}

struct Batch;

impl fortis_lsp::Host for Batch {
    fn check_file(&mut self, path: &Path, text: &str) -> Vec<Record> {
        file_records(path, Some(text))
    }

    fn format(&mut self, path: &Path, text: &str, ws: Option<&Workspace>) -> Result<String, String> {
        format_text_in(ws, path, text)
    }

    fn coercion_at(&mut self, path: &Path, text: &str, line: usize, column: usize) -> Option<fortis_lsp::CoercionAt> {
        let parsed = fortis_syntax::parse_module(text).ok()?;
        let file = shown(path);
        // the package of the nearest directory above the module that holds a `project.yaml` (LR 4.2), else the module alone
        let package = path.ancestors().skip(1).find(|d| d.join("project.yaml").is_file()).map(Path::to_path_buf);
        let view = match &package {
            Some(dir) => fortis_types::coercion_view::at(&parsed, text, fortis_types::check::Unit::Package { dir, file: path }, line, column),
            None => fortis_types::coercion_view::at(&parsed, text, fortis_types::check::Unit::Alone(&file), line, column),
        }?;
        Some(fortis_lsp::CoercionAt { hover: view.hover, span: view.span, definition: view.definition })
    }

    fn doc_model(&mut self, path: &Path, text: &str) -> Option<(fortis_view::model::Model, String)> {
        with_source(path, Some(text), || crate::doc::model_with(path, text))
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

    /// LR 8.5 (X-1413): the hover on a coerced parameter comes from the module's check, with the coercion's place in
    /// its file; elsewhere there is none.
    #[test]
    fn a_coerced_parameter_is_described_by_the_check() {
        use fortis_lsp::Host;
        let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-coerced-{}", std::process::id())));
        std::fs::create_dir_all(&s.0).unwrap();
        let f = s.0.join("alone.ft");
        let text = "import fortis.text { Text }\n\npure func key(name: String coerced by Text.lower) Int => name.scalarCount()\n";
        std::fs::write(&f, text).unwrap();
        let at = Batch.coercion_at(&f, text, 3, 15).expect("the parameter `name`");
        assert!(at.hover.contains("name: String") && at.hover.contains("coerced by Text.lower(text: StringView) String"), "{}", at.hover);
        assert!(at.hover.contains("callers pass `StringView`"), "{}", at.hover);
        let (file, line, _) = at.definition.expect("Text.lower's declaration");
        assert!(file.ends_with("text.ft") && line > 1, "{file}:{line}");
        assert!(Batch.coercion_at(&f, text, 1, 3).is_none());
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

    /// D-2422: the language server's formatting reads what it needs of the package's check from the workspace, which
    /// has checked the package for the editor's texts, and gives `fmt`'s text: for each module of fortis-fmt's settled
    /// package (tests/settled.rs), in a package that checks and in one with a record, as it is on disk and with an unsaved
    /// edit, the workspace's judgement is `Settled::of`'s and the text is the one `fmt` gives with no workspace.
    #[test]
    fn formatting_reads_the_workspace_s_check_and_gives_fmt_s_text() {
        const MODULES: &[(&str, &str)] = &[
            ("rules", "export contract Fast {\n  pure\n}\n"),
            ("plain", "export func  plain( n:Int )Int=>n\n\n\n\nfunc unused( ) { }\n"),
            ("voids", "func nothing() Void {\n}\n"),
            ("marker", "func mark() Int {\n  let mut xs = List.of(1)\n  editable xs.push(2)\n  return xs.count()\n}\n"),
            ("facts", "import settled.pkg.rules { Fast }\n\nFast func double(n: Int) Int => Int.wrappingAdd(n, n)\n"),
            ("arms", "func arm(n: Int) Int => match n {\n  1 => 0\n  2 => 0\n  otherwise => n\n}\n"),
            ("handler", "try func ok() Int => 1\n\ntest \"handled\" {\n  expect (ok() or fail) == 1\n}\n"),
        ];
        for (tag, main) in [("checks", "func main() {\n}\n"), ("error", "func main() {\n  let n: Int = true\n  discard n\n}\n")] {
            let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-settled-{tag}-{}", std::process::id())));
            let dir = s.0.join("settled.pkg");
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(dir.join("project.yaml"), "schema: fortis.project/v1\nname: settled.pkg\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n").unwrap();
            for (name, text) in MODULES.iter().chain([("main", main)].iter()) {
                std::fs::write(dir.join("src").join(format!("{name}.ft")), text).unwrap();
            }
            let mut ws = Workspace::open(&dir).unwrap();
            assert_eq!(ws.mode(), "incremental");
            for (name, text) in MODULES {
                let file = dir.join("src").join(format!("{name}.ft"));
                for held in [text.to_string(), format!("// an unsaved line\n{text}")] {
                    ws.set_text(&file, &held).unwrap();
                    ws.records();
                    let mine = held_settled(&ws, &dir, &file, &held).unwrap_or_else(|| panic!("{tag}: {name}: the workspace answers"));
                    let theirs = fortis_fmt::Settled::of(&dir, Some((&file, &held)), true);
                    assert_eq!(mine.only_laid_out(&file, &held, false), theirs.only_laid_out(&file, &held, false), "{tag}: {name}: {held}");
                    assert_eq!(format_text_in(Some(&ws), &file, &held), format_text_in(None, &file, &held), "{tag}: {name}: {held}");
                }
                ws.clear_text(&file);
            }
            // another module's unsaved text is not what `fmt` reads: the workspace does not answer
            let (plain, voids) = (dir.join("src/plain.ft"), dir.join("src/voids.ft"));
            ws.set_text(&voids, "func nothing() {\n}\n").unwrap();
            ws.set_text(&plain, MODULES[1].1).unwrap();
            ws.records();
            assert!(held_settled(&ws, &dir, &plain, MODULES[1].1).is_none(), "{tag}");
        }
    }

    #[test]
    fn formatting_follows_fmt() {
        let s = Scratch(std::env::temp_dir().join(format!("fortisc-lsp-fmt-{}", std::process::id())));
        std::fs::create_dir_all(&s.0).unwrap();
        let f = s.0.join("alone.ft");
        std::fs::write(&f, "").unwrap();
        assert_eq!(format_text_in(None, &f, "func main() {\n      let x = 1\n}\n").unwrap(), "func main() {\n  let x = 1\n}\n");
        let refused = format_text_in(None, &f, "func (\n").unwrap_err();
        assert!(refused.starts_with(&format!("{}: not formatted:", fortis_diag::paths::shown(&f))), "{refused}");
    }
}
