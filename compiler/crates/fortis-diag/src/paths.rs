//! Paths written as text (X-1347; D-2204). Every path the toolchain writes as text (a record's file, a report, a
//! header, a key or name compared with the reference toolchain's or with a committed file, a digest over file names)
//! is spelt with `/` on every host, as the reference toolchain spells it (conformance/tools/resolve.py's `rel`,
//! diagnostics.py's `make`): the language requires a record's bytes to be the same on every backend and host. On
//! Windows `join`, `components` and `canonicalize` spell a path with `\`, and `canonicalize` adds a verbatim prefix
//! (`\\?\C:\...`) that no other spelling of the path compares equal to; `shown` writes a path as text, and `canonical`
//! resolves one in the spelling a path built from the current directory has. On Linux and macOS `\` is a character a
//! file name may hold, so nothing changes there: each function is the identity on a host whose separator is `/`.
//!
//! The host-dependent rule is the pure `slashed` and `simplified_text`, which the tests feed Windows' spellings on
//! any host. crates/fortis-diag/tests/path_text.rs keeps every other path written as text going through `shown`.

use std::borrow::Cow;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

/// The path as the toolchain writes it as text: `/` between its names on every host, and no verbatim prefix.
pub fn shown(path: impl AsRef<Path>) -> String {
    slashed(&path.as_ref().to_string_lossy(), MAIN_SEPARATOR)
}

/// A path's text, as a host whose separator is `separator` spells it, written with `/`. Only a host whose separator
/// is `\` (Windows) changes it: its verbatim prefix is taken off first (`\\?\C:\x` is `C:/x`, `\\?\UNC\server\share\x`
/// is `//server/share/x`), and then each `\` is `/`. Elsewhere the text is returned as it is.
pub fn slashed(text: &str, separator: char) -> String {
    if separator != '\\' {
        return text.to_string();
    }
    simplified_text(text).replace('\\', "/")
}

/// The names of a path's components, joined with `/`: a relative path's module or file key, the same on every host
/// (a component never holds a separator).
pub fn joined(path: &Path) -> String {
    path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

/// `std::fs::canonicalize`, in the spelling a path built from the current directory has: on Windows without the
/// verbatim prefix `canonicalize` adds, so that a canonical path compares with, and strips as a prefix of, a path
/// that `current_dir`, `current_exe` or a user's argument spells (`simplified`).
pub fn canonical(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(simplified)
}

/// A path with a Windows verbatim prefix spelt without it, when the ordinary spelling names the same file
/// (`simplified_text`); on a host whose separator is `/` the path itself.
pub fn simplified(path: PathBuf) -> PathBuf {
    if MAIN_SEPARATOR != '\\' {
        return path;
    }
    let ordinary = path.to_str().map(simplified_text).filter(|t| t.len() != path.as_os_str().len()).map(|t| PathBuf::from(t.into_owned()));
    ordinary.unwrap_or(path)
}

/// A Windows path's text without its verbatim prefix, as Windows' own APIs and Python's `os.path.realpath` spell
/// it: `\\?\C:\x` is `C:\x` and `\\?\UNC\server\share\x` is `\\server\share\x`. The text is kept as it is when it
/// has no such prefix, names something else (a volume GUID, a device), or holds a name the ordinary spelling would
/// read differently: a device name (`NUL`, `COM1.txt`), a name ending in `.` or a blank, an empty, `.` or `..`
/// name, or a character Windows' ordinary paths refuse (verbatim paths take each of these literally).
pub fn simplified_text(text: &str) -> Cow<'_, str> {
    let Some(rest) = text.strip_prefix(r"\\?\") else { return Cow::Borrowed(text) };
    // the names below the volume must each mean the same file in the ordinary spelling; a separator at the end is
    // the directory itself
    let ordinary = |names: Option<&str>| names.map_or(true, |n| n.is_empty() || ordinary_names(n.strip_suffix('\\').unwrap_or(n).split('\\')));
    match rest.get(..4) {
        Some(unc) if unc.eq_ignore_ascii_case(r"UNC\") => {
            // \\?\UNC\server\share\names is \\server\share\names
            let mut parts = rest[4..].splitn(3, '\\');
            let (Some(server), Some(share), names) = (parts.next(), parts.next(), parts.next()) else { return Cow::Borrowed(text) };
            if ordinary_names([server, share]) && ordinary(names) { Cow::Owned(format!(r"\\{}", &rest[4..])) } else { Cow::Borrowed(text) }
        }
        _ => {
            // \\?\C:\names is C:\names
            let b = rest.as_bytes();
            let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
            if drive && ordinary(rest.get(3..)) { Cow::Borrowed(rest) } else { Cow::Borrowed(text) }
        }
    }
}

/// Whether each name means the same file in an ordinary Windows path as in a verbatim one.
fn ordinary_names<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    const DEVICES: &[&str] = &["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    names.into_iter().all(|name| {
        let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
        let numbered = stem.chars().count() == 4
            && stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("COM") || s.eq_ignore_ascii_case("LPT"))
            && stem.get(3..).is_some_and(|d| ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&d));
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.ends_with('.')
            && !name.ends_with(' ')
            && !name.chars().any(|c| c < ' ' || "<>:\"/|?*".contains(c))
            && !DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d))
            && !numbered
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows' spellings, fed to the pure functions on any host.
    #[test]
    fn a_windows_path_is_written_with_slashes() {
        for (text, shown) in [
            (r"tests\fixtures\a.ft", "tests/fixtures/a.ft"),
            (r"C:\work\lang\src\a.ft", "C:/work/lang/src/a.ft"),
            (r"tests/fixtures\pkg\src\a.ft", "tests/fixtures/pkg/src/a.ft"),
            (r"\\server\share\x", "//server/share/x"),
            (r"\\?\C:\work\lang", "C:/work/lang"),
            (r"\\?\c:\work\", "c:/work/"),
            (r"\\?\C:\", "C:/"),
            (r"\\?\UNC\server\share\x\y.ft", "//server/share/x/y.ft"),
            (r"\\?\unc\server\share", "//server/share"),
            ("a.ft", "a.ft"),
            ("", ""),
        ] {
            assert_eq!(slashed(text, '\\'), shown, "{text}");
        }
    }

    #[test]
    fn on_a_slash_host_a_backslash_is_a_character_of_a_name() {
        for text in [r"tests\fixtures\a.ft", r"\\?\C:\work", "dir/a\\b.ft", "/srv/x/a.ft"] {
            assert_eq!(slashed(text, '/'), text);
        }
    }

    #[test]
    fn a_verbatim_prefix_is_taken_off_where_the_ordinary_spelling_names_the_same_file() {
        for (text, ordinary) in [
            (r"\\?\C:\work\lang", r"C:\work\lang"),
            (r"\\?\C:\work\lang\", r"C:\work\lang\"),
            (r"\\?\D:\a\fortis\fortis\conformance", r"D:\a\fortis\fortis\conformance"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"\\?\UNC\server\share", r"\\server\share"),
            (r"\\?\UNC\server\share\", r"\\server\share\"),
            (r"\\?\C:\a.b\x.con\nulx\com10\lpt\é", r"C:\a.b\x.con\nulx\com10\lpt\é"),
        ] {
            assert_eq!(simplified_text(text), ordinary, "{text}");
        }
        // kept: no verbatim prefix, another kind of verbatim path, or a name the ordinary spelling reads otherwise
        for text in [
            r"C:\work",
            r"\\server\share\x",
            r"\\.\pipe\x",
            r"\\?\Volume{0b5c}\x",
            r"\\?\GLOBALROOT\Device\x",
            r"\\?\C:",
            r"\\?\C:work",
            r"\\?\UNC\server",
            r"\\?\UNC\\share\x",
            r"\\?\C:\x\NUL",
            r"\\?\C:\x\con.txt",
            r"\\?\C:\x\COM1",
            r"\\?\C:\x\lpt9.log",
            r"\\?\C:\x\COM¹",
            r"\\?\C:\x\name.",
            r"\\?\C:\x\name ",
            r"\\?\C:\x\..\y",
            r"\\?\C:\x\.\y",
            r"\\?\C:\x\\y",
            r"\\?\C:\x\a/b",
            r"\\?\C:\x\a?b",
            r"\\?\C:\x\a:b",
        ] {
            assert_eq!(simplified_text(text), text, "{text}");
        }
    }

    #[test]
    fn a_relative_path_joins_its_names_with_slashes() {
        assert_eq!(joined(Path::new("a/b/c.ft")), "a/b/c.ft");
        assert_eq!(joined(Path::new("a//b/./c.ft")), "a/b/c.ft");
        assert_eq!(joined(Path::new("")), "");
    }

    #[test]
    fn this_host_writes_its_own_paths_with_slashes() {
        let path = Path::new("tests").join("fixtures").join("a.ft");
        assert_eq!(shown(&path), "tests/fixtures/a.ft");
        let here = canonical(Path::new(".")).unwrap();
        assert!(!shown(&here).starts_with("//?/"), "{}", shown(&here));
        assert_eq!(canonical(&here).unwrap(), here);
        assert!(here.is_absolute());
    }
}
