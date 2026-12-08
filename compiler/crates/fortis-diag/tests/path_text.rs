//! Every path the toolchain writes as text is spelt with `/` on every host (X-1347; D-2204), and every canonical path
//! is spelt as one built from the current directory is (no Windows verbatim prefix): this test reads the sources of
//! the workspace's crates and fails on a `.display()`, a `.to_string_lossy()` or a `canonicalize` outside test code
//! that neither goes through `fortis_diag::paths` (`shown`, `joined`, `canonical`) nor is on `ALLOWED` with its
//! reason. A line whose text is one name (a `file_name()`, `file_stem()` or `extension()`, or a component's
//! `as_os_str()`, before the call) holds no separator and needs neither.

use std::path::{Path, PathBuf};

/// (file below compiler/, a fragment of the line, why the path keeps the host's spelling there)
const ALLOWED: &[(&str, &str, &str)] = &[
    // the native build's arguments name paths for rustc, cargo and cc, which compare them with the host's own spelling
    ("crates/fortisc/src/build.rs", "--remap-path-prefix={}=/fortis", "rustc remaps the prefix of the paths it reads, which are the host's"),
    ("crates/fortisc/src/build.rs", "-ffile-prefix-map={}=/fortis", "cc remaps the prefix of the paths it reads, which are the host's"),
    ("crates/fortisc/src/build.rs", "main_rs.display()", "rustc's source argument"),
    ("crates/fortisc/src/build.rs", "format!(\"linker={}\", linker.display())", "rustc's linker argument"),
    ("crates/fortisc/src/build.rs", "format!(\"dependency={}\", deps.display())", "rustc's library search argument"),
    ("crates/fortisc/src/build.rs", "format!(\"fortis_native={}\", rlib.display())", "rustc's --extern argument"),
    ("crates/fortisc/src/build.rs", "out.display().to_string(),", "rustc's output argument"),
    ("crates/fortisc/src/build.rs", "let name = key.to_string_lossy();", "an environment variable's name, not a path"),
    ("crates/fortisc/src/build.rs", "file.to_string_lossy()", "a library's file name"),
    ("crates/fortis-runtime/src/data/migrations.rs", "entry.to_string_lossy()", "a migration's file name"),
    ("crates/fortis-lsp/src/text.rs", "path.to_string_lossy().into_owned().into_bytes()", "a URI's bytes: file_uri writes a Windows path's `\\` as `/` and leaves its verbatim prefix out (D-2220)"),
    // LCOV's SF names the source in the host's spelling, as interpreter/coverage.py writes `Path.resolve()`
    ("crates/fortisc/src/main.rs", "coverage.source_file(", "LCOV's source file, as the interpreter's coverage names it"),
    ("crates/fortis-native/src/host.rs", "to_string_lossy().into_owned()", "a file system capability's root, handed back to the confinement walk"),
    ("crates/fortis-native/src/test_capabilities.rs", "to_string_lossy().into_owned()", "a test's file system root, handed back to the confinement walk"),
    ("crates/fortis-vm/src/intrinsics.rs", "to_string_lossy()", "a file system capability's root, handed back to the confinement walk"),
    ("crates/fortis-vm/src/test_capabilities.rs", "to_string_lossy()", "a test's file system root, handed back to the confinement walk"),
    // the file system capability's roots are canonical in the walk's own (verbatim, on Windows) spelling, which
    // `confined` compares with itself (X-1238; D-2104, D-2105)
    ("crates/fortis-runtime/src/test_capabilities.rs", "canonicalize()", "a confinement root, compared with its own canonical form"),
];

/// Where test code is: the lines of each `#[cfg(test)]` item (a module or a function, to the line that closes it at its
/// own indentation) and the files a `#[cfg(test)]` module names with `#[path]`.
fn test_lines(lines: &[&str]) -> (Vec<bool>, Vec<String>) {
    let mut test = vec![false; lines.len()];
    let mut files = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        if !line.starts_with("#[cfg(test)]") {
            i += 1;
            continue;
        }
        let indent = lines[i].len() - line.len();
        let mut j = if line.trim_end() == "#[cfg(test)]" { i + 1 } else { i };
        while j < lines.len() && lines[j].trim_start().starts_with("#[") && j != i {
            if let Some(path) = lines[j].trim().strip_prefix("#[path = \"").and_then(|p| p.strip_suffix("\"]")) {
                files.push(path.rsplit('/').next().unwrap_or(path).to_string());
            }
            j += 1;
        }
        let end = if lines.get(j).is_some_and(|l| l.trim_end().ends_with('{')) {
            (j + 1..lines.len()).find(|&k| lines[k].len() == indent + 1 && lines[k].ends_with('}')).unwrap_or(lines.len() - 1)
        } else {
            j.min(lines.len() - 1)
        };
        test[i..=end].iter_mut().for_each(|t| *t = true);
        i = end + 1;
    }
    (test, files)
}

/// Whether the call at `at` writes one name: the text before it names a file name, a stem, an extension or one of a
/// path's components.
fn one_name(line: &str, at: usize) -> bool {
    let before = &line[..at];
    ["file_name()", "file_stem()", "extension()"].iter().any(|name| before.contains(name))
        || (before.contains("components()") && before.trim_end().ends_with("as_os_str()"))
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_path_written_as_text_goes_through_the_helper() {
    let compiler = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(compiler.join("crates")).unwrap().flatten() {
        sources(&entry.path().join("src"), &mut files);
    }
    sources(&compiler.join("query-db/src"), &mut files);
    files.sort();
    assert!(files.len() > 100, "the workspace's sources were not found under {}", compiler.display());
    let mut test_files = Vec::new();
    let mut texts = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        test_files.extend(test_lines(&text.lines().collect::<Vec<_>>()).1);
        let name = file.strip_prefix(&compiler).unwrap().components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        texts.push((name, text));
    }
    let mut used = vec![false; ALLOWED.len()];
    let mut found = Vec::new();
    for (name, text) in &texts {
        if name == "crates/fortis-diag/src/paths.rs" || test_files.iter().any(|t| name.ends_with(&format!("/{t}"))) {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        let (test, _) = test_lines(&lines);
        for (n, line) in lines.iter().enumerate() {
            let code = line.split("//").next().unwrap_or(line);
            if test[n] || code.trim_start().starts_with("//") {
                continue;
            }
            let calls: Vec<usize> = [".display()", ".to_string_lossy()", "canonicalize(", "::canonicalize"]
                .iter()
                .flat_map(|call| code.match_indices(call).map(|(at, _)| at))
                .filter(|&at| !one_name(code, at))
                .collect();
            if calls.is_empty() {
                continue;
            }
            match ALLOWED.iter().position(|(file, fragment, _)| file == name && line.contains(fragment)) {
                Some(i) => used[i] = true,
                None => found.push(format!("{name}:{}: {}", n + 1, line.trim())),
            }
        }
    }
    assert!(
        found.is_empty(),
        "paths written as text without fortis_diag::paths::shown (or canonical without fortis_diag::paths::canonical); \
         spell them with `/`, or allow each with its reason in ALLOWED:\n{}",
        found.join("\n")
    );
    let stale: Vec<_> = ALLOWED.iter().zip(&used).filter(|(_, u)| !**u).map(|((f, l, _), _)| format!("{f}: {l}")).collect();
    assert!(stale.is_empty(), "ALLOWED entries that no line holds any more:\n{}", stale.join("\n"));
}

#[test]
fn test_code_is_found_to_its_closing_line() {
    let lines = [
        "fn a() { x.display(); }",
        "#[cfg(test)]",
        "mod tests {",
        "    fn b() {",
        "    }",
        "}",
        "fn c() {}",
        "    #[cfg(test)]",
        "    #[path = \"units.rs\"]",
        "    mod units;",
        "#[cfg(test)] mod more {",
        "}",
    ];
    let (test, files) = test_lines(&lines);
    assert_eq!(test, [false, true, true, true, true, true, false, true, true, true, true, true]);
    assert_eq!(files, ["units.rs"]);
}
