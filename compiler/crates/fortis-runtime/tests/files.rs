//! Platform 4.2 (v1.1.0; X-1366): what a folder an application serves may hold, and how one that cannot be served is named.
//! tests/python/http_kit/test_files.py runs the same rows against interpreter/files.py.
use fortis_runtime::files::{self, Bounds, Content, File, Found, Table};
use fortis_testkit::{read_cases, Json};
use std::path::{Path, PathBuf};

fn at(base: &Path, path: &str) -> PathBuf {
    path.split('/').fold(base.to_path_buf(), |p, n| p.join(n))
}

fn make(base: &Path, entry: &Json) {
    let e: Vec<&str> = entry.as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    let path = at(base, e[1]);
    std::fs::create_dir_all(if matches!(e[0], "folder" | "raw") { &path } else { path.parent().unwrap() }).unwrap();
    match e[0] {
        "folder" => {}
        "file" => std::fs::write(path, e.get(2).unwrap_or(&"x")).unwrap(),
        "sparse" => std::fs::File::create(path).unwrap().set_len(e[2].parse().unwrap()).unwrap(),
        #[cfg(unix)]
        "raw" => {
            use std::os::unix::ffi::OsStringExt;
            let name = (0..e[2].len()).step_by(2).map(|i| u8::from_str_radix(&e[2][i..i + 2], 16).unwrap()).collect();
            std::fs::write(path.join(std::ffi::OsString::from_vec(name)), "x").unwrap();
        }
        #[cfg(unix)]
        "link" => std::os::unix::fs::symlink(e[2], path).unwrap(),
        #[cfg(unix)]
        "pipe" => assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success()),
        other => panic!("{other}"),
    }
}

#[test]
fn every_row_of_the_table_is_read_or_named() {
    for row in read_cases("http/files_read.json") {
        match row.input.get("only").and_then(Json::as_str) {
            Some("linux") if !cfg!(target_os = "linux") => continue,
            Some("unix") if !cfg!(unix) => continue,
            _ => {}
        }
        let base = std::env::temp_dir().join(format!("fortis-files-read-{}-{}", std::process::id(), row.name));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        for entry in row.input.get("make").unwrap().as_arr().unwrap() {
            make(&base, entry);
        }
        let bound = |k: &str| row.input.get(k).and_then(Json::as_i64);
        let default = Bounds::default();
        let bounds = Bounds { files: bound("files").map_or(default.files, |n| n as usize), bytes: bound("bytes").map_or(default.bytes, |n| n as u64) };
        let strings = |v: Vec<String>| Json::Arr(v.into_iter().map(Json::Str).collect());
        let got = match files::read(&base, row.input.get("folder").unwrap().as_str().unwrap(), bounds) {
            Ok(folder) => ("files", strings(folder.files.into_iter().map(|f| f.path).collect())),
            Err(f) => ("fault", strings(vec![f.path, f.reason])),
        };
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(row.expect.get(got.0), Some(&got.1), "{}", row.name);
    }
}

#[test]
fn the_bounds_are_the_specifications() {
    assert_eq!((files::MAX_FILES, files::MAX_BYTES), (10_000, 256 * 1024 * 1024));
}

#[test]
fn a_piece_is_a_place_in_the_content() {
    let file = |path: &str, start, length| File { path: path.into(), digest: "0".repeat(64), start, length };
    let table = Table::new([file("a.txt", 0, 2), file("b.txt", 2, 3)], Content::Static(b"aabbb")).unwrap();
    assert_eq!(table.find(&[], "GET", "/b.txt"), Some(Found::File("b.txt".into())));
    let reply = table.reply(&Found::File("b.txt".into()), &[], "r");
    assert_eq!((reply.response.status, reply.body.unwrap().bytes()), (200, &b"bbb"[..]));
}

/// The review of X-1366: a table whose content is another build's is refused at the start, so no request can reach past it.
#[test]
fn a_table_that_does_not_fit_its_content_is_refused() {
    for (start, length) in [(0, 6), (5, 1), (6, 0), (usize::MAX, 2)] {
        let file = File { path: "a.txt".into(), digest: "0".repeat(64), start, length };
        let refused = Table::new([file], Content::Static(b"aabbb")).err();
        assert_eq!(refused.as_deref(), Some("the file a.txt is not inside the 5 bytes the program holds"), "{start} {length}");
    }
    let whole = File { path: "a.txt".into(), digest: "0".repeat(64), start: 0, length: 5 };
    assert!(Table::new([whole], Content::Static(b"aabbb")).is_ok());
}

/// The review of X-1366: a file, and a folder, that another process exchanges with a link to a secret while the folder is read:
/// the link is refused, or the entry is seen as missing, and the secret is never read.
#[cfg(unix)]
#[test]
fn a_link_swapped_in_while_the_folder_is_read_is_never_followed() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    for swapped in ["a.txt", "sub"] {
        let base = std::env::temp_dir().join(format!("fortis-files-race-{}-{swapped}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for (path, text) in [("secret.txt", "SECRET"), ("out/a.txt", "SECRET"), ("public/a.txt", "plain"), ("public/sub/a.txt", "plain")] {
            std::fs::create_dir_all(at(&base, path).parent().unwrap()).unwrap();
            std::fs::write(at(&base, path), text).unwrap();
        }
        std::os::unix::fs::symlink(if swapped == "a.txt" { "../secret.txt" } else { "../out" }, base.join("link")).unwrap();
        let stop = AtomicBool::new(false);
        let (mut read, mut refused) = (0, 0);
        std::thread::scope(|s| {
            s.spawn(|| {
                let (entry, link, spare) = (base.join("public").join(swapped), base.join("link"), base.join("spare"));
                while !stop.load(Ordering::Relaxed) {
                    std::fs::rename(&entry, &spare).and_then(|_| std::fs::rename(&link, &entry)).unwrap();
                    std::fs::rename(&entry, &link).and_then(|_| std::fs::rename(&spare, &entry)).unwrap();
                }
            });
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(1) || began.elapsed() < Duration::from_secs(30) && (read == 0 || refused == 0) {
                match files::read(&base, "public", Bounds::default()) {
                    Ok(folder) if folder.content.windows(6).any(|w| w == b"SECRET") => {
                        stop.store(true, Ordering::Relaxed);
                        panic!("{swapped}: the secret was read");
                    }
                    Ok(_) => read += 1,
                    Err(_) => refused += 1,
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
        std::fs::remove_dir_all(&base).unwrap();
        assert!(read > 0 && refused > 0, "{swapped}: {read} read, {refused} refused");
    }
}
