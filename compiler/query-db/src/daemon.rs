//! The daemon's protocol (SP-12's design, section 2): one JSON request per line on standard input, one reply
//! line per request on standard output.
//!
//! | request | reply |
//! |---|---|
//! | `{"op":"open"}` | the package checked from scratch |
//! | `{"op":"edit","file":F,"text":T}` | the package checked after module `F` (relative to the package, `../dep/src/m.ft` for a dependency's module) has text `T` |
//! | `{"op":"verify"}` | the deep comparison with a fresh database (design 9) |
//! | `{"op":"stats"}` | live memos by kind, the resident set and the heap in use |
//! | `{"op":"exit"}` | none |
//!
//! A check's reply carries `records` (each record's line exactly as `fortisc check DIR --format json` prints it, for
//! the package with the texts the daemon holds; v0.9 R1), `digest` (the SHA-256 of those lines joined by newlines),
//! `mode` (`incremental` or `batch`, crate::db), `ran` (queries by kind, every pass that ran, the checker contexts
//! built; empty for a batch check), `memos` and `us` (the daemon's own time for the request, in microseconds).
//!
//! `open`'s reply also lists `modules`, every module file of the database an edit can name. `open` refuses only a
//! package that uses the Dependency injection kit; a manifest that does not load is answered
//! with its record, as `fortisc check DIR` gives it. `verify` compares the incremental database's memos with a fresh
//! database's, the records with the batch check's over the same texts, and the records with the batch check's of a
//! scratch copy of the package with the held texts saved there (X-1293).
//!
//! A line that is not a request (not JSON, not UTF-8, or longer than `MAX_LINE`) is answered with an error, and the
//! daemon reads on (D-1744).
//!
//! The daemon holds the package as a workspace holds it (`crate::workspace`; D-1922): an edit's text is held, as an
//! editor's buffer is, until the client gives another for that file, and nothing read from disk drops it. Every
//! request first reads the package's inputs again (`Workspace::sync`, D-1749): when the set of modules, a manifest,
//! the lockfile or another package's module changed on disk, the database is opened again and every held text is
//! given again; a module whose text changed on disk under no edit is given its new text. So each reply is the batch
//! check of the package as it is on disk with the held texts saved over it: an edit's text for a file that is no
//! module on disk (its file removed, or a new `.ft` file under `src/` or `tests/`) is an added module (D-1743); while
//! the manifest does not load, an edit is held and answered with the manifest's record; `verify` compares the
//! database with the batch check of a saved copy: the package set copied with the held texts written over their files,
//! checked from disk with nothing held (X-1293). `mode` is `batch` whenever the
//! batch check answers, over the database's parses or, while an added module is held or the manifest does not load,
//! over the files.

use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::time::Instant;

use fortis_diag::Json;
use fortis_names::sha256::sha256;

use crate::package::{heap, rss, Ran};
use crate::workspace::Workspace;

fn check_reply(ws: &Workspace, recs: &[fortis_diag::Record], ran: &Ran, us: u128) -> Json {
    let mut lines: Vec<String> = recs.iter().map(|r| r.to_json_line()).collect();
    let digest = sha256(lines.join("\n").as_bytes());
    // fault `wire-corrupt`: the reply loses its last record but keeps the digest of them all
    if crate::package::fault("wire-corrupt") {
        lines.pop();
    }
    let db = ws.database();
    let passes = Json::Arr(ran.passes.iter().map(|(f, u, p)| Json::Arr(vec![Json::str(db.map(|d| d.module_file(*f)).unwrap_or_default()), Json::str(u), Json::Int(*p as i64)])).collect());
    Json::obj([
        ("ok", Json::Bool(true)),
        ("records", Json::strs(lines)),
        ("digest", Json::str(&digest)),
        ("mode", Json::str(db.map_or("batch", |d| d.mode()))),
        (
            "ran",
            Json::obj([
                ("by_kind", Json::Obj(ran.by_kind.iter().map(|(k, v)| (k.clone(), Json::Int(*v as i64))).collect())),
                ("passes", passes),
                ("prepared", Json::Int(ran.prepared as i64)),
            ]),
        ),
        ("memos", Json::Int(db.map_or(0, |d| d.memo_count()) as i64)),
        ("us", Json::Int(us as i64)),
    ])
}

fn error(msg: &str) -> Json {
    Json::obj([("ok", Json::Bool(false)), ("error", Json::str(msg))])
}

/// The longest line read: the JSON quota every input parser has (PROG-SEC-01).
pub const MAX_LINE: usize = fortis_diag::MAX_BYTES;

/// The next line of a newline-delimited protocol (`fortisd`, `fortis mcp`), without its line end: None at the input's
/// end. A line that is not UTF-8, or is longer than `max` bytes (read to its end and dropped), is `Some(Err(why))`, so
/// that the server answers it and reads on (D-1744). Err only when the input cannot be read.
pub fn next_line(input: &mut impl BufRead, max: usize) -> std::io::Result<Option<Result<String, String>>> {
    let mut buf = Vec::new();
    let n = input.by_ref().take(max as u64 + 1).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') && buf.len() > max {
        // the rest of the line is read and dropped
        loop {
            let (done, used) = {
                let rest = input.fill_buf()?;
                match rest.iter().position(|b| *b == b'\n') {
                    Some(i) => (true, i + 1),
                    None => (rest.is_empty(), rest.len()),
                }
            };
            input.consume(used);
            if done {
                break;
            }
        }
        return Ok(Some(Err(format!("E-LIM-005: a line longer than {max} bytes exceeds the budget"))));
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
    }
    Ok(Some(String::from_utf8(buf).map_err(|e| format!("the line is not UTF-8 (its byte {} is not)", e.utf8_error().valid_up_to() + 1))))
}

/// An open package: the workspace that holds it, with the texts the edits gave as its buffers.
struct Open {
    ws: Workspace,
}

impl Open {
    /// Read the inputs again and bring the database to them, with the held texts over them (D-1749, D-1922). Err
    /// when the package as it is on disk is refused (it then has to be opened again).
    fn sync(&mut self) -> Result<(), String> {
        self.ws.sync();
        match self.ws.refusal() {
            Some(e) => Err(e.to_string()),
            None => Ok(()),
        }
    }
}

/// Serve requests for the package at `dir` until `exit` or the end of the input.
pub fn serve(dir: &Path, mut input: impl BufRead, mut out: impl Write) -> std::io::Result<()> {
    // fault `free-leak`: the allocator stops reusing some returned blocks (a fault build only)
    if crate::package::fault("free-leak") {
        crate::alloc::leak_frees();
    }
    // fault `system-mix`: the allocator charges some requests by the system allocator's history (a fault build only)
    if crate::package::fault("system-mix") {
        crate::alloc::mix_system();
    }
    let mut db: Option<Open> = None;
    while let Some(line) = next_line(&mut input, MAX_LINE)? {
        let line = match line {
            Ok(line) => line,
            Err(why) => {
                writeln!(out, "{}", error(&format!("unreadable request: {why}")).to_record_line())?;
                out.flush()?;
                continue;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let req = match Json::parse(&line) {
            Ok(j) => j,
            Err(e) => {
                writeln!(out, "{}", error(&format!("unreadable request: {e}")).to_record_line())?;
                out.flush()?;
                continue;
            }
        };
        let op = match req.get("op") {
            Some(Json::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let t = Instant::now();
        let mut closed = false;
        let changed = |e: String| format!("the package changed on disk and cannot be opened again ({e}); open it again");
        let reply = match (op.as_str(), db.as_mut()) {
            ("open", _) => match Workspace::package(dir) {
                Ok(ws) => match ws.refusal() {
                    Some(e) => error(e),
                    None => {
                        let (recs, ran) = ws.check();
                        let mut r = check_reply(&ws, &recs, &ran, t.elapsed().as_micros());
                        // the modules an edit can name, as it names them
                        if let Json::Obj(fields) = &mut r {
                            fields.insert("modules".into(), Json::strs(ws.module_files()));
                        }
                        db = Some(Open { ws });
                        r
                    }
                },
                Err(e) => error(&e),
            },
            // an edit names its file and its whole new text; a malformed one changes nothing (SP-12 closing review 3)
            ("edit", Some(o)) => match (req.get("file"), req.get("text")) {
                (Some(Json::Str(file)), Some(Json::Str(text))) => match o.sync() {
                    Err(e) => {
                        closed = true;
                        error(&changed(e))
                    }
                    // a text that uses the Dependency injection kit is refused and held by nothing
                    Ok(()) if fortis_di::scan::uses_di(text) => error(crate::db::DI_REFUSAL),
                    Ok(()) => match o.ws.set_text(&dir.join(file), text) {
                        Err(e) => error(&e),
                        Ok(()) => {
                            let (recs, ran) = o.ws.check();
                            check_reply(&o.ws, &recs, &ran, t.elapsed().as_micros())
                        }
                    },
                },
                _ => error("an edit needs `file` and `text`, both strings"),
            },
            // fault `verify-broken`: the deep comparison answers with an error
            ("verify", Some(_)) if crate::package::fault("verify-broken") => error("the deep comparison is unavailable"),
            ("verify", Some(o)) => match o.sync() {
                Err(e) => {
                    closed = true;
                    error(&changed(e))
                }
                Ok(()) => {
                    let diffs = o.ws.verify();
                    Json::obj([("ok", Json::Bool(true)), ("differences", Json::strs(diffs)), ("us", Json::Int(t.elapsed().as_micros() as i64))])
                }
            },
            ("stats", Some(o)) => {
                let (rss_kib, hwm_kib) = rss();
                let a = crate::alloc::stats();
                let p = o.ws.database();
                Json::obj([
                    ("ok", Json::Bool(true)),
                    ("memos", Json::Int(p.map_or(0, |p| p.memo_count()) as i64)),
                    ("by_kind", Json::Obj(p.map(|p| p.memo_counts()).unwrap_or_default().into_iter().map(|(k, v)| (k.to_string(), Json::Int(v as i64))).collect())),
                    ("rss_kib", Json::Int(rss_kib as i64)),
                    ("hwm_kib", Json::Int(hwm_kib as i64)),
                    ("heap_bytes", Json::Int(heap() as i64)),
                    ("rss_available", Json::Bool(rss_kib > 0)),
                    ("heap_available", Json::Bool(cfg!(all(target_os = "linux", target_env = "gnu")))),
                    ("allocator_available", Json::Bool(cfg!(target_os = "linux"))),
                    // the daemon's allocator (X-141): live bytes requested, live allocations, the bytes their blocks
                    // take, its footprint (each class's peak) and what it mapped; zero under another allocator
                    ("live_bytes", Json::Int(a.live_bytes)),
                    ("live_allocs", Json::Int(a.live_allocs)),
                    ("in_use_bytes", Json::Int(a.in_use)),
                    ("footprint_bytes", Json::Int(a.footprint)),
                    ("mapped_bytes", Json::Int(a.mapped)),
                ])
            }
            ("exit", _) => break,
            (_, None) => error("open the package first"),
            (other, _) => error(&format!("unknown request {other}")),
        };
        if closed {
            db = None;
        }
        writeln!(out, "{}", reply.to_record_line())?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn next_line_reads_lines_and_answers_what_is_not_one() {
        let mut input = Cursor::new(b"one\r\n\xff\xfetwo\nthree\nfour-is-long\nfive".to_vec());
        assert_eq!(next_line(&mut input, 8).unwrap(), Some(Ok("one".to_string())));
        assert!(matches!(next_line(&mut input, 8).unwrap(), Some(Err(why)) if why.contains("not UTF-8")));
        assert_eq!(next_line(&mut input, 8).unwrap(), Some(Ok("three".to_string())));
        // a line longer than the budget is read to its end and dropped; the next is read whole
        assert!(matches!(next_line(&mut input, 8).unwrap(), Some(Err(why)) if why.starts_with("E-LIM-005")));
        assert_eq!(next_line(&mut input, 8).unwrap(), Some(Ok("five".to_string())));
        assert_eq!(next_line(&mut input, 8).unwrap(), None);
        // a line just at the budget is a line
        assert_eq!(next_line(&mut Cursor::new(b"12345678\n".to_vec()), 8).unwrap(), Some(Ok("12345678".to_string())));
        assert!(matches!(next_line(&mut Cursor::new(b"123456789".to_vec()), 8).unwrap(), Some(Err(_))));
    }

    /// D-1744: a request line that is not UTF-8 is answered with an error, and the daemon answers the requests after it.
    #[test]
    fn a_line_that_is_not_utf8_is_answered_and_the_daemon_reads_on() {
        let dir = std::env::temp_dir().join(format!("fortis-daemon-utf8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\n").unwrap();
        std::fs::write(dir.join("src/main.ft"), "func main() {}\n").unwrap();
        let mut input = b"{\"op\":\"open\"}\n".to_vec();
        input.extend(b"{\"op\":\"edit\",\"file\":\"src/main.ft\",\"text\":\"\xff\xfe\"}\n");
        input.extend(b"{\"op\":\"edit\",\"file\":\"src/main.ft\",\"text\":\"func main() {\\n  let x = missing\\n}\\n\"}\n");
        input.extend(b"{\"op\":\"verify\"}\n{\"op\":\"exit\"}\n");
        let mut out = Vec::new();
        serve(&dir, Cursor::new(input), &mut out).unwrap();
        let replies: Vec<Json> = String::from_utf8(out).unwrap().lines().map(|l| Json::parse(l).unwrap()).collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0].get("ok"), Some(&Json::Bool(true)));
        assert_eq!(replies[1].get("ok"), Some(&Json::Bool(false)));
        assert!(replies[1].get("error").and_then(Json::as_str).unwrap().contains("not UTF-8"));
        let records = replies[2].get("records").and_then(Json::as_arr).unwrap();
        assert!(records.iter().any(|r| r.as_str().unwrap().contains("E-NAM-001")), "{}", replies[2].to_line());
        assert_eq!(replies[3].get("differences"), Some(&Json::Arr(vec![])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-1749: an edit after a module was added on disk, and after the manifest changed, is answered from the package
    /// as it is on disk with the edited texts, as the batch check of those texts saved answers.
    #[test]
    fn an_edit_reads_the_package_again_when_it_changed_on_disk() {
        let dir = std::env::temp_dir().join(format!("fortis-daemon-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let manifest = "name: shop\nversion: 1.0.0\nentry: main\n";
        let layered = format!("{manifest}architecture:\n  style: hexagonal\n  domain: [shop.domain]\n  application: [shop.main]\n  adapters: [shop.extra]\n");
        std::fs::write(dir.join("project.yaml"), manifest).unwrap();
        std::fs::write(dir.join("src/main.ft"), "func main() {}\n").unwrap();
        std::fs::write(dir.join("src/domain.ft"), "export func two() Int => 2\n").unwrap();
        let main = "import shop.extra as e\n\nfunc main() {\n  let n = e.one()\n  discard n\n}\n";
        let edit = |file: &str, text: &str| format!("{}\n", Json::obj([("op", Json::str("edit")), ("file", Json::str(file)), ("text", Json::str(text))]).to_line()).into_bytes();
        let records = |reply: &Json| -> Vec<String> { reply.get("records").and_then(Json::as_arr).unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect() };
        let batch = || -> Vec<String> { crate::workspace::Workspace::open(&dir).unwrap().records().iter().map(fortis_diag::Record::to_json_line).collect() };
        // one session whose requests are sent one at a time, each after the reply to the one before, so that files
        // change on disk between them
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (replies_tx, replies) = std::sync::mpsc::channel::<Vec<u8>>();
        let dir2 = dir.clone();
        let worker = std::thread::spawn(move || serve(&dir2, std::io::BufReader::new(ChannelReader { rx, buf: Vec::new(), pos: 0 }), ChannelWriter(replies_tx, Vec::new())));
        let ask = |line: Vec<u8>| -> Json {
            tx.send(line).unwrap();
            Json::parse(String::from_utf8(replies.recv_timeout(std::time::Duration::from_secs(120)).unwrap()).unwrap().trim()).unwrap()
        };
        assert_eq!(ask(b"{\"op\":\"open\"}\n".to_vec()).get("ok"), Some(&Json::Bool(true)));
        // a module added on disk, then an edit that imports it: no phantom E-NAM-001
        std::fs::write(dir.join("src/extra.ft"), "export func one() Int => 1\n").unwrap();
        let imported = ask(edit("src/main.ft", main));
        // the manifest gains an architecture, then an edit of another module: its records
        std::fs::write(dir.join("project.yaml"), &layered).unwrap();
        let layers = ask(edit("src/domain.ft", "export func two() Int => 2\n\n"));
        let verified = ask(b"{\"op\":\"verify\"}\n".to_vec());
        // the input's end ends the session
        drop(tx);
        worker.join().unwrap().unwrap();
        std::fs::write(dir.join("project.yaml"), manifest).unwrap();
        std::fs::write(dir.join("src/main.ft"), main).unwrap();
        assert!(!records(&imported).iter().any(|r| r.contains("has no module")), "{:?}", records(&imported));
        assert_eq!(records(&imported), batch());
        std::fs::write(dir.join("project.yaml"), &layered).unwrap();
        std::fs::write(dir.join("src/domain.ft"), "export func two() Int => 2\n\n").unwrap();
        assert_eq!(records(&layers), batch());
        assert!(!records(&layers).is_empty());
        assert_eq!(verified.get("differences"), Some(&Json::Arr(vec![])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-1922: an edit's text is held across a manifest that stops loading and loads again, and across its file
    /// removed and restored on disk; while the manifest does not load, an edit is answered with its record. Each reply
    /// is the batch check of the files on disk with the held texts saved over them, and `verify` finds nothing.
    #[test]
    fn held_texts_outlive_a_reopen() {
        let dir = std::env::temp_dir().join(format!("fortis-daemon-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let manifest = "name: shop\nversion: 1.0.0\nentry: main\n";
        let main = "import shop.lib { double }\n\nfunc main() {\n  let total = double(200)\n  discard total\n}\n";
        let (narrow, widened) = ("export func double(x: Int<0..100>) Int => x * 2\n", "export func double(x: Int<0..1000>) Int => x * 2\n");
        std::fs::write(dir.join("project.yaml"), manifest).unwrap();
        std::fs::write(dir.join("src/main.ft"), main).unwrap();
        std::fs::write(dir.join("src/lib.ft"), narrow).unwrap();
        let edit = |file: &str, text: &str| format!("{}\n", Json::obj([("op", Json::str("edit")), ("file", Json::str(file)), ("text", Json::str(text))]).to_line()).into_bytes();
        let records = |reply: &Json| -> Vec<String> { reply.get("records").and_then(Json::as_arr).unwrap_or_else(|| panic!("{}", reply.to_line())).iter().map(|r| r.as_str().unwrap().to_string()).collect() };
        // the batch check with `lib.ft` saved as the client holds it, the disk restored after
        let saved = |lib_now: Option<&str>| -> Vec<String> {
            std::fs::write(dir.join("src/lib.ft"), widened).unwrap();
            let out = crate::workspace::Workspace::open(&dir).unwrap().records().iter().map(fortis_diag::Record::to_json_line).collect();
            match lib_now {
                Some(t) => std::fs::write(dir.join("src/lib.ft"), t).unwrap(),
                None => std::fs::remove_file(dir.join("src/lib.ft")).unwrap(),
            }
            out
        };
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (replies_tx, replies) = std::sync::mpsc::channel::<Vec<u8>>();
        let dir2 = dir.clone();
        let worker = std::thread::spawn(move || serve(&dir2, std::io::BufReader::new(ChannelReader { rx, buf: Vec::new(), pos: 0 }), ChannelWriter(replies_tx, Vec::new())));
        let ask = |line: Vec<u8>| -> Json {
            tx.send(line).unwrap();
            Json::parse(String::from_utf8(replies.recv_timeout(std::time::Duration::from_secs(120)).unwrap()).unwrap().trim()).unwrap()
        };
        let opened = ask(b"{\"op\":\"open\"}\n".to_vec());
        assert!(records(&opened).iter().any(|r| r.contains("E-REF-001")), "{}", opened.to_line());
        assert!(records(&ask(edit("src/lib.ft", widened))).is_empty());
        // A: the manifest stops loading; an edit is held and answered with the manifest's record
        std::fs::write(dir.join("project.yaml"), format!("{manifest}not_a_key: 1\n")).unwrap();
        let refused = ask(edit("src/main.ft", main));
        assert_eq!(records(&refused).len(), 1, "{}", refused.to_line());
        assert!(records(&refused)[0].contains("project.yaml"));
        assert_eq!(records(&refused), saved(Some(narrow)));
        std::fs::write(dir.join("project.yaml"), manifest).unwrap();
        let repaired = ask(edit("src/main.ft", main));
        assert_eq!(records(&repaired), saved(Some(narrow)));
        assert!(records(&repaired).is_empty(), "the held lib.ft is checked again: {}", repaired.to_line());
        assert_eq!(ask(b"{\"op\":\"verify\"}\n".to_vec()).get("differences"), Some(&Json::Arr(vec![])));
        // B: the held module's file removed, then restored with its old text
        std::fs::remove_file(dir.join("src/lib.ft")).unwrap();
        let removed = ask(edit("src/main.ft", main));
        assert_eq!(records(&removed), saved(None));
        std::fs::write(dir.join("src/lib.ft"), narrow).unwrap();
        let restored = ask(edit("src/main.ft", main));
        assert_eq!(records(&restored), saved(Some(narrow)));
        assert_eq!(restored.get("mode").and_then(Json::as_str), Some("incremental"));
        assert_eq!(ask(b"{\"op\":\"verify\"}\n".to_vec()).get("differences"), Some(&Json::Arr(vec![])));
        // a text that uses the Dependency injection kit, and a file that cannot be a module, are refused
        assert_eq!(ask(edit("src/main.ft", "export class Clock {\n  inject now: Int\n}\n")).get("ok"), Some(&Json::Bool(false)));
        assert_eq!(ask(edit("notes.ft", "func f() {}\n")).get("ok"), Some(&Json::Bool(false)));
        assert_eq!(records(&ask(edit("src/main.ft", main))), saved(Some(narrow)));
        drop(tx);
        worker.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Standard input fed by a test, one request at a time.
    struct ChannelReader {
        rx: std::sync::mpsc::Receiver<Vec<u8>>,
        buf: Vec<u8>,
        pos: usize,
    }

    impl std::io::Read for ChannelReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.pos == self.buf.len() {
                match self.rx.recv() {
                    Ok(b) => {
                        self.buf = b;
                        self.pos = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let n = out.len().min(self.buf.len() - self.pos);
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    /// Standard output read by a test, one reply line at a time.
    struct ChannelWriter(std::sync::mpsc::Sender<Vec<u8>>, Vec<u8>);

    impl Write for ChannelWriter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(b);
            while let Some(i) = self.1.iter().position(|c| *c == b'\n') {
                let line: Vec<u8> = self.1.drain(..=i).collect();
                let _ = self.0.send(line);
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
}
