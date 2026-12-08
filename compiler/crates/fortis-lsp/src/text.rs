//! Positions, ranges and document URIs. A record's position is a 1-based line and a 1-based column counting
//! characters (records.md); an LSP position is a 0-based line and a 0-based offset counted in the units of the
//! position encoding the server and the client agreed (LSP 3.17 `positionEncoding`; UTF-16 unless both name another).

use std::path::{Path, PathBuf};

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};

/// The unit an LSP position's `character` counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf16 => "utf-16",
            Encoding::Utf32 => "utf-32",
        }
    }

    /// The encoding the server takes from the client's offer (`general.positionEncodings`): UTF-32 when offered,
    /// because a record's column counts characters; else UTF-16, which every client supports.
    pub fn choose(offered: &[&str]) -> Encoding {
        if offered.contains(&"utf-32") {
            Encoding::Utf32
        } else {
            Encoding::Utf16
        }
    }

    fn units(self, c: char) -> usize {
        match self {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
            Encoding::Utf32 => 1,
        }
    }
}

/// An LSP position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub character: usize,
}

/// An LSP range; `end` is exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: Pos,
    pub end: Pos,
}

impl Pos {
    pub fn json(self) -> Json {
        Json::obj([("line", Json::Int(self.line as i64)), ("character", Json::Int(self.character as i64))])
    }

    pub fn from_json(j: &Json) -> Option<Pos> {
        let n = |k: &str| j.get(k).and_then(Json::as_i64).filter(|n| *n >= 0).map(|n| n as usize);
        Some(Pos { line: n("line")?, character: n("character")? })
    }
}

impl Range {
    pub fn json(self) -> Json {
        Json::obj([("start", self.start.json()), ("end", self.end.json())])
    }

    pub fn from_json(j: &Json) -> Option<Range> {
        Some(Range { start: Pos::from_json(j.get("start")?)?, end: Pos::from_json(j.get("end")?)? })
    }

    /// Whether the two ranges share a position, a range's ends included (a cursor at either end of a
    /// diagnostic touches it).
    pub fn touches(self, other: Range) -> bool {
        self.start <= other.end && other.start <= self.end
    }
}

/// Line `n` (0-based) of a text, without its `\n`; a line past the end is empty.
fn line(text: &str, n: usize) -> &str {
    text.split('\n').nth(n).unwrap_or("")
}

/// The LSP position of a record's position (1-based line, 1-based column counting characters). A column past its
/// line's end is the line's end; a line past the text's end is the text's end.
pub fn lsp_pos(text: &str, line_1: usize, col_1: usize, enc: Encoding) -> Pos {
    let lines = text.split('\n').count();
    let n = line_1.max(1) - 1;
    if n >= lines {
        return end_of(text, enc);
    }
    let units = line(text, n).chars().take(col_1.max(1) - 1).map(|c| enc.units(c)).sum();
    Pos { line: n, character: units }
}

/// The position just past a text's last character.
pub fn end_of(text: &str, enc: Encoding) -> Pos {
    let n = text.split('\n').count() - 1;
    Pos { line: n, character: line(text, n).chars().map(|c| enc.units(c)).sum() }
}

/// The byte offset in `text` of an LSP position. A position inside a character is that character's start; a
/// character offset past its line's end is the line's end; a line past the end is the text's end.
pub fn offset(text: &str, pos: Pos, enc: Encoding) -> usize {
    let mut start = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i == pos.line {
            let mut units = 0;
            for (b, c) in l.char_indices() {
                if units + enc.units(c) > pos.character {
                    return start + b;
                }
                units += enc.units(c);
            }
            return start + l.len();
        }
        start += l.len() + 1;
    }
    text.len()
}

/// A text with LSP content changes applied in order: a change with a `range` replaces that range, one without
/// replaces the whole text (the server asks for whole texts; LSP lets a client send either).
pub fn apply_changes(text: &str, changes: &[Json], enc: Encoding) -> Option<String> {
    let mut out = text.to_string();
    for c in changes {
        let new = c.get("text").and_then(Json::as_str)?;
        match c.get("range") {
            None | Some(Json::Null) => out = new.to_string(),
            Some(r) => {
                let r = Range::from_json(r)?;
                let (a, b) = (offset(&out, r.start, enc), offset(&out, r.end, enc));
                if a > b {
                    return None;
                }
                out.replace_range(a..b, new);
            }
        }
    }
    Some(out)
}

/// The 1-based line and column just past a token that starts at `line_1`:`col_1` with text `t`.
fn token_end(line_1: usize, col_1: usize, t: &str) -> (usize, usize) {
    match t.rfind('\n') {
        None => (line_1, col_1 + t.chars().count()),
        Some(i) => (line_1 + t.matches('\n').count(), t[i + 1..].chars().count() + 1),
    }
}

/// The range a record shows over: the token that starts at its position, else the token that contains it, else
/// the one character there (none at a line's end). `tokens` are the text's tokens, when it lexes.
pub fn record_range(text: &str, tokens: Option<&[Token]>, line_1: usize, col_1: usize, enc: Encoding) -> Range {
    let at = (line_1, col_1);
    let shown = |t: &&Token| !matches!(t.kind, Kind::Nl | Kind::Newline | Kind::Eof) && !t.text.is_empty();
    let toks = tokens.unwrap_or(&[]);
    let token = toks.iter().filter(shown).find(|t| (t.line, t.col) == at).or_else(|| {
        toks.iter().filter(shown).find(|t| (t.line, t.col) <= at && at < token_end(t.line, t.col, &t.text))
    });
    let (end_line, end_col) = match token {
        Some(t) => token_end(t.line, t.col, &t.text),
        None => (line_1, col_1 + 1),
    };
    let (start_line, start_col) = token.map_or(at, |t| (t.line, t.col));
    Range { start: lsp_pos(text, start_line, start_col, enc), end: lsp_pos(text, end_line, end_col, enc) }
}

/// The path a `file:` URI names (percent-decoded); None for any other URI. On Windows the URI names a drive's file
/// (`file:///C:/a/b.ft`, or `file:///c%3A/a/b.ft` as editors write it) or a share's (`file://server/share/a.ft`), and
/// the path is the host's, with `\` (D-2220).
pub fn path_of_uri(uri: &str) -> Option<PathBuf> {
    file_uri_path(uri, cfg!(windows)).map(path_from_bytes)
}

/// [`path_of_uri`]'s bytes on a POSIX host (`windows` false) or on Windows: there a leading `/C:` is the drive `C:`, a
/// host is a share's server (`\\server`), and every `/` is `\`. A host names nothing on a POSIX host.
fn file_uri_path(uri: &str, windows: bool) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("file://")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = if host == "localhost" { "" } else { host };
    if path.is_empty() || (!host.is_empty() && !windows) {
        return None;
    }
    let path = percent_decoded(path)?;
    if !windows {
        return Some(path);
    }
    let mut out = Vec::with_capacity(path.len() + host.len() + 2);
    match path.as_slice() {
        _ if !host.is_empty() => {
            out.extend_from_slice(b"//");
            out.extend(percent_decoded(host)?);
            out.extend_from_slice(&path);
        }
        [b'/', drive, b':', after @ ..] if drive.is_ascii_alphabetic() && (after.is_empty() || after[0] == b'/') => {
            out.extend_from_slice(&path[1..]);
            if after.is_empty() {
                out.push(b'/');
            }
        }
        _ => out.extend_from_slice(&path),
    }
    Some(out.into_iter().map(|b| if b == b'/' { b'\\' } else { b }).collect())
}

/// A URI's part with its `%XX` escapes decoded, up to its query or fragment; None for a malformed escape.
fn percent_decoded(part: &str) -> Option<Vec<u8>> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else if bytes[i] == b'?' || bytes[i] == b'#' {
            break;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

/// The `file:` URI of an absolute path: every byte but the unreserved characters and `/` percent-encoded. On Windows
/// the path's `\` are `/`, a drive is written as itself (`file:///C:/a/b.ft`, as Python's `Path.as_uri` writes it), a
/// share's server is the URI's host (`file://server/share/a.ft`), and a verbatim prefix (`\\?\`, which `canonicalize`
/// gives) is no part of it (D-2220).
pub fn uri_of_path(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().into_owned().into_bytes();
    file_uri(&bytes, cfg!(windows))
}

/// [`uri_of_path`] for a path's bytes on a POSIX host (`windows` false) or on Windows.
fn file_uri(path: &[u8], windows: bool) -> String {
    let mut out = String::from("file://");
    let mut path = path.to_vec();
    if windows {
        path = path.into_iter().map(|b| if b == b'\\' { b'/' } else { b }).collect();
        if let Some(share) = path.strip_prefix(b"//?/UNC/") {
            path = [b"//", share].concat();
        } else if let Some(local) = path.strip_prefix(b"//?/") {
            path = local.to_vec();
        }
        if let Some(share) = path.strip_prefix(b"//") {
            let end = share.iter().position(|b| *b == b'/').unwrap_or(share.len());
            out.push_str(&percent_encoded(&share[..end]));
            path = share[end..].to_vec();
        } else if let [drive, b':', ..] = path.as_slice() {
            if drive.is_ascii_alphabetic() {
                out.push_str(&format!("/{}:", *drive as char));
                path.drain(..2);
            }
        }
    }
    out.push_str(&percent_encoded(&path));
    out
}

/// Every byte but the unreserved characters and `/` percent-encoded.
fn percent_encoded(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_column_counts_characters_and_lsp_counts_the_encoding() {
        // `é` is one UTF-16 unit and two UTF-8 bytes; the emoji is two UTF-16 units and four bytes
        let text = "let a = \"\u{e9}\u{1F600}\" + b\nnext";
        // column 15 is `+`: 8 characters, the quote, two characters, the quote, a space, then `+` at 15
        assert_eq!(lsp_pos(text, 1, 15, Encoding::Utf32), Pos { line: 0, character: 14 });
        assert_eq!(lsp_pos(text, 1, 15, Encoding::Utf16), Pos { line: 0, character: 15 });
        assert_eq!(lsp_pos(text, 1, 15, Encoding::Utf8), Pos { line: 0, character: 18 });
        assert_eq!(lsp_pos(text, 2, 1, Encoding::Utf16), Pos { line: 1, character: 0 });
        // past a line's end, and past the text's end
        assert_eq!(lsp_pos(text, 2, 40, Encoding::Utf16), Pos { line: 1, character: 4 });
        assert_eq!(lsp_pos(text, 9, 1, Encoding::Utf16), Pos { line: 1, character: 4 });
        assert_eq!(end_of("a\n", Encoding::Utf16), Pos { line: 1, character: 0 });
    }

    #[test]
    fn offset_inverts_lsp_pos() {
        let text = "x \u{1F600} y\n\u{e9}z\n";
        for enc in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for (l, line_text) in text.split('\n').enumerate() {
                for (c, (b, _)) in line_text.char_indices().enumerate() {
                    let p = lsp_pos(text, l + 1, c + 1, enc);
                    let line_start: usize = text.split('\n').take(l).map(|s| s.len() + 1).sum();
                    assert_eq!(offset(text, p, enc), line_start + b, "{enc:?} {l}:{c}");
                }
            }
        }
        // inside a surrogate pair is the character's start; past the end is the end
        assert_eq!(offset(text, Pos { line: 0, character: 3 }, Encoding::Utf16), 2);
        assert_eq!(offset(text, Pos { line: 9, character: 0 }, Encoding::Utf16), text.len());
    }

    #[test]
    fn changes_apply_in_order() {
        let text = "func main() {\n  let x = 1\n}\n";
        let ranged = Json::obj([
            ("range", Range { start: Pos { line: 1, character: 10 }, end: Pos { line: 1, character: 11 } }.json()),
            ("text", Json::str("42")),
        ]);
        assert_eq!(apply_changes(text, &[ranged.clone()], Encoding::Utf16).unwrap(), "func main() {\n  let x = 42\n}\n");
        let whole = Json::obj([("text", Json::str("func main() {}\n"))]);
        assert_eq!(apply_changes(text, &[ranged, whole.clone()], Encoding::Utf16).unwrap(), "func main() {}\n");
        assert_eq!(apply_changes(text, &[Json::obj([("range", Json::Null)])], Encoding::Utf16), None);
    }

    #[test]
    fn a_record_ranges_over_its_token() {
        let text = "func main() {\n  let total = missing(2)\n}\n";
        let toks = fortis_syntax::lexer::lex(text).ok();
        let r = record_range(text, toks.as_deref(), 2, 15, Encoding::Utf16);
        assert_eq!(r, Range { start: Pos { line: 1, character: 14 }, end: Pos { line: 1, character: 21 } });
        // inside a token: the whole token
        assert_eq!(record_range(text, toks.as_deref(), 2, 17, Encoding::Utf16), r);
        // no token there (a line's indentation): one character; at the line's end, none
        assert_eq!(record_range(text, toks.as_deref(), 2, 1, Encoding::Utf16), Range { start: Pos { line: 1, character: 0 }, end: Pos { line: 1, character: 1 } });
        assert_eq!(record_range(text, toks.as_deref(), 3, 2, Encoding::Utf16), Range { start: Pos { line: 2, character: 1 }, end: Pos { line: 2, character: 1 } });
        // a text that does not lex: one character
        assert_eq!(record_range("a\n", None, 1, 1, Encoding::Utf16), Range { start: Pos { line: 0, character: 0 }, end: Pos { line: 0, character: 1 } });
        // a token over two lines ends on its last line
        assert_eq!(token_end(3, 5, "\"\"\"\nab\n  cd\"\"\""), (5, 8));
    }

    #[test]
    fn ranges_touch_at_their_ends() {
        let r = |a: usize, b: usize| Range { start: Pos { line: 0, character: a }, end: Pos { line: 0, character: b } };
        assert!(r(2, 5).touches(r(5, 5)));
        assert!(r(2, 5).touches(r(0, 2)));
        assert!(r(2, 5).touches(r(3, 4)));
        assert!(!r(2, 5).touches(r(6, 9)));
    }

    #[test]
    fn uris_and_paths_round_trip() {
        for p in ["/a/b.ft", "/srv/x y/caf\u{e9}/%.ft", "/a+b/c#d?.ft"] {
            let uri = uri_of_path(Path::new(p));
            assert!(uri.starts_with("file:///"), "{uri}");
            assert!(!uri[7..].contains(' ') && !uri.contains('#') && !uri.contains('?'), "{uri}");
            assert_eq!(path_of_uri(&uri), Some(PathBuf::from(p)));
        }
        assert_eq!(path_of_uri("file://localhost/a/b.ft"), Some(PathBuf::from("/a/b.ft")));
        assert_eq!(path_of_uri("file:///a/b%2Eft"), Some(PathBuf::from("/a/b.ft")));
        assert_eq!(path_of_uri("untitled:Untitled-1"), None);
        assert_eq!(path_of_uri("file:///a/%zz"), None);
        assert_eq!(path_of_uri("file:///a/%4"), None);
    }

    /// D-2220: on Windows a URI names a drive's path or a share's, as Python's `Path.as_uri` (the LSP check's client)
    /// and editors write them, and a canonical path's verbatim prefix is no part of its URI. The POSIX forms are
    /// unchanged, and a URI with a host names nothing there.
    #[test]
    fn windows_uris_name_drives_and_shares() {
        let uri = |p: &str| file_uri(p.as_bytes(), true);
        let path = |u: &str| file_uri_path(u, true).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(uri("C:\\work\\a b\\caf\u{e9}.ft"), "file:///C:/work/a%20b/caf%C3%A9.ft");
        assert_eq!(uri(r"\\?\C:\work\app\src\main.ft"), "file:///C:/work/app/src/main.ft");
        assert_eq!(uri(r"\\server\share\app\main.ft"), "file://server/share/app/main.ft");
        assert_eq!(uri(r"\\?\UNC\server\share\app\main.ft"), "file://server/share/app/main.ft");
        // a record's `/` path joined to a Windows root
        assert_eq!(uri(r"D:\a\repo/conformance/packages/app/src/main.ft"), "file:///D:/a/repo/conformance/packages/app/src/main.ft");
        assert_eq!(path("file:///C:/work/a%20b/caf%C3%A9.ft").as_deref(), Some("C:\\work\\a b\\caf\u{e9}.ft"));
        assert_eq!(path("file:///c%3A/work/x.ft").as_deref(), Some(r"c:\work\x.ft"));
        assert_eq!(path("file://localhost/C:/x.ft").as_deref(), Some(r"C:\x.ft"));
        assert_eq!(path("file:///C:").as_deref(), Some(r"C:\"));
        assert_eq!(path("file://server/share/app/main.ft").as_deref(), Some(r"\\server\share\app\main.ft"));
        assert_eq!(path("file:///a/b.ft").as_deref(), Some(r"\a\b.ft"));
        // a drive keeps its letter's case; a name that only looks like a drive (two letters, no `/` after the `:`) is none
        assert_eq!(uri(r"d:\a\x.ft"), "file:///d:/a/x.ft");
        assert_eq!(path("file:///ab:/x.ft").as_deref(), Some(r"\ab:\x.ft"));
        assert_eq!(path("file:///C:x.ft").as_deref(), Some(r"\C:x.ft"));
        assert_eq!(path("file:///C:/a/%zz"), None);
        assert_eq!(path("untitled:Untitled-1"), None);
        for p in ["C:\\work\\a b\\caf\u{e9}.ft", r"\\server\share\app\main.ft", r"Z:\x#y?.ft"] {
            assert_eq!(path(&uri(p)).as_deref(), Some(p), "{p}");
        }
        // POSIX: as before, and a server's file is none of this host's
        assert_eq!(file_uri(b"/srv/x y/a.ft", false), "file:///srv/x%20y/a.ft");
        assert_eq!(file_uri(br"/srv/a\b.ft", false), "file:///srv/a%5Cb.ft");
        assert_eq!(file_uri_path("file:///C:/x.ft", false), Some(b"/C:/x.ft".to_vec()));
        assert_eq!(file_uri_path("file://server/share/x.ft", false), None);
    }
}
