//! JSON-RPC 2.0 messages with LSP's base protocol framing: a `Content-Length` header, a blank line, then that many
//! bytes of UTF-8 JSON. Hand-written over `fortis_diag::Json`, with no vendored protocol crate (the v0.9 plan, 1.5).

use std::io::{BufRead, Read, Write};

use fortis_diag::Json;

/// The largest message read: the JSON quota every compiler input parser has (PROG-SEC-01).
pub const MAX_MESSAGE: usize = fortis_diag::MAX_BYTES;

/// JSON-RPC's and LSP's error codes.
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const SERVER_NOT_INITIALIZED: i64 = -32002;
pub const REQUEST_FAILED: i64 = -32803;

/// The longest header line read.
pub const MAX_HEADER: usize = 8 << 10;

/// Why a message could not be read.
#[derive(Debug, PartialEq)]
pub enum ReadError {
    /// the framing is broken (a header that is not one, not UTF-8 or too long; no length, or one over the budget; an
    /// input that ends inside a message): the message is answered with a parse error, and the reader has skipped to
    /// the next `Content-Length` header, or to the input's end (D-1744)
    Framing(String),
    /// the frame was whole but its body is not JSON: the message is answered with a parse error and reading goes on
    Json(String),
}

/// A reader of framed messages, which finds its way back to the next message after a broken one.
pub struct Reader<R: BufRead> {
    r: R,
    /// the start of a header line found while skipping a broken message (`Content-Length:`)
    pending: Option<String>,
}

impl<R: BufRead> Reader<R> {
    pub fn new(r: R) -> Reader<R> {
        Reader { r, pending: None }
    }

    /// The next message, or None at the end of the input between messages. After Err(Framing) the reader stands at
    /// the next `Content-Length` header (or the end), so the next call reads the message after the broken one.
    pub fn read(&mut self) -> Result<Option<Json>, ReadError> {
        let got = self.frame();
        if matches!(got, Err(ReadError::Framing(_))) {
            self.skip_to_header();
        }
        got
    }

    /// One header line without its line end; None at the input's end.
    fn header_line(&mut self) -> Result<Option<String>, ReadError> {
        let mut buf = Vec::new();
        let n = (&mut self.r).take(MAX_HEADER as u64 + 1).read_until(b'\n', &mut buf).map_err(|e| ReadError::Framing(format!("cannot read a header: {e}")))?;
        if n == 0 {
            return Ok(None);
        }
        if buf.last() != Some(&b'\n') && buf.len() > MAX_HEADER {
            return Err(ReadError::Framing(format!("a header line longer than {MAX_HEADER} bytes")));
        }
        let text = String::from_utf8(buf).map_err(|_| ReadError::Framing("a header that is not UTF-8".into()))?;
        Ok(Some(text.trim_end_matches(['\r', '\n']).to_string()))
    }

    fn frame(&mut self) -> Result<Option<Json>, ReadError> {
        let mut length: Option<usize> = None;
        let mut started = false;
        loop {
            let line = match self.pending.take() {
                Some(start) => format!("{start}{}", self.header_line()?.unwrap_or_default()),
                None => match self.header_line()? {
                    Some(line) => line,
                    None if started => return Err(ReadError::Framing("the input ended inside a message's header".into())),
                    None => return Ok(None),
                },
            };
            started = true;
            if line.is_empty() {
                break;
            }
            let Some((name, value)) = line.split_once(':') else {
                return Err(ReadError::Framing(format!("not a header: {line:?}")));
            };
            // `Content-Type` and any other header are read and ignored (the body is UTF-8 JSON-RPC)
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse().map_err(|_| ReadError::Framing(format!("not a length: {line:?}")))?);
            }
        }
        let n = length.ok_or_else(|| ReadError::Framing("a message without a Content-Length header".into()))?;
        if n > MAX_MESSAGE {
            return Err(ReadError::Framing(format!("E-LIM-005: a message of {n} bytes exceeds the budget of {MAX_MESSAGE} bytes")));
        }
        let mut body = vec![0; n];
        self.r.read_exact(&mut body).map_err(|e| ReadError::Framing(format!("the input ended inside a message's body: {e}")))?;
        let text = String::from_utf8(body).map_err(|_| ReadError::Json("the message is not UTF-8".into()))?;
        Json::parse(&text).map(Some).map_err(ReadError::Json)
    }

    /// Read on, without keeping what is read, to just after the next `Content-Length:` (in any case, anywhere: a body
    /// has no line end of its own, so the next header follows it directly), which the next message's reading starts
    /// with; or to the input's end.
    fn skip_to_header(&mut self) {
        const HEADER: &[u8] = b"content-length:";
        let mut matched = 0;
        loop {
            let (used, found) = match self.r.fill_buf() {
                Ok(rest) if !rest.is_empty() => {
                    let mut used = 0;
                    let mut found = false;
                    for b in rest {
                        used += 1;
                        let b = b.to_ascii_lowercase();
                        matched = if b == HEADER[matched] { matched + 1 } else if b == HEADER[0] { 1 } else { 0 };
                        if matched == HEADER.len() {
                            found = true;
                            break;
                        }
                    }
                    (used, found)
                }
                _ => return,
            };
            self.r.consume(used);
            if found {
                self.pending = Some("Content-Length:".into());
                return;
            }
        }
    }
}

/// The next message of a well-framed input (a client reading a server's answers), or None at its end.
pub fn read_message(r: &mut impl BufRead) -> Result<Option<Json>, ReadError> {
    Reader::new(r).read()
}

/// Write one message with its header, and flush it.
pub fn write_message(w: &mut impl Write, message: &Json) -> std::io::Result<()> {
    let body = message.to_line();
    write!(w, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    w.flush()
}

/// A response carrying `result`.
pub fn response(id: Json, result: Json) -> Json {
    Json::obj([("jsonrpc", Json::str("2.0")), ("id", id), ("result", result)])
}

/// A response carrying an error.
pub fn error_response(id: Json, code: i64, message: &str) -> Json {
    Json::obj([("jsonrpc", Json::str("2.0")), ("id", id), ("error", Json::obj([("code", Json::Int(code)), ("message", Json::str(message))]))])
}

/// A notification from the server.
pub fn notification(method: &str, params: Json) -> Json {
    Json::obj([("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn framed(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn reads_messages_in_order_then_the_end() {
        let input = format!("{}{}", framed("{\"id\": 1}"), framed("{\"id\": \"two\"}"));
        let mut r = Cursor::new(input.into_bytes());
        assert_eq!(read_message(&mut r).unwrap().unwrap().get("id"), Some(&Json::Int(1)));
        assert_eq!(read_message(&mut r).unwrap().unwrap().get("id"), Some(&Json::str("two")));
        assert_eq!(read_message(&mut r), Ok(None));
    }

    #[test]
    fn the_length_counts_bytes_and_other_headers_are_ignored() {
        let body = "{\"text\": \"caf\u{e9} \u{1F600}\"}";
        let input = format!("Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}", body.len());
        let m = read_message(&mut Cursor::new(input.into_bytes())).unwrap().unwrap();
        assert_eq!(m.get("text").and_then(Json::as_str), Some("caf\u{e9} \u{1F600}"));
    }

    #[test]
    fn a_body_that_is_not_json_is_a_parse_error_and_reading_goes_on() {
        let input = format!("{}{}", framed("{oops"), framed("{}"));
        let mut r = Cursor::new(input.into_bytes());
        assert!(matches!(read_message(&mut r), Err(ReadError::Json(_))));
        assert_eq!(read_message(&mut r), Ok(Some(Json::obj(Vec::<(String, Json)>::new()))));
    }

    #[test]
    fn broken_framing_is_reported_and_reading_goes_on_at_the_next_header() {
        // each broken frame, then a whole message: the error, then the message (D-1744)
        let next = framed("{\"id\": 9}");
        let huge = format!("Content-Length: {}\r\n\r\n{{}}", MAX_MESSAGE + 1);
        let long = format!("X-Long: {}\r\n\r\n{{}}", "a".repeat(MAX_HEADER + 10));
        for bad in ["Content-Length: x\r\n\r\n{}", "\r\n{}", "nonsense\r\n\r\n{\"id\": 1}", "Content-Type: x\r\n\r\n{}", huge.as_str(), long.as_str()] {
            let mut r = Reader::new(Cursor::new(format!("{bad}{next}").into_bytes()));
            assert!(matches!(r.read(), Err(ReadError::Framing(_))), "{:?}", &bad[..bad.len().min(40)]);
            assert_eq!(r.read().unwrap().and_then(|m| m.get("id").cloned()), Some(Json::Int(9)), "{:?}", &bad[..bad.len().min(40)]);
            assert_eq!(r.read(), Ok(None));
        }
        // a header that is not UTF-8, and a header named in another case
        let mut input = b"Content-Length: 2\xff\r\n\r\n{}".to_vec();
        input.extend(b"CONTENT-LENGTH: 9\r\n\r\n{\"id\": 9}");
        let mut r = Reader::new(Cursor::new(input));
        assert!(matches!(r.read(), Err(ReadError::Framing(m)) if m.contains("UTF-8")));
        assert_eq!(r.read().unwrap().and_then(|m| m.get("id").cloned()), Some(Json::Int(9)));
        // an input that ends inside a message: the error, then the end
        for bad in ["Content-Length: 10\r\n\r\n{}", "Content-Length: 2\r\n", "Content-Length: 2"] {
            let mut r = Reader::new(Cursor::new(bad.as_bytes().to_vec()));
            assert!(matches!(r.read(), Err(ReadError::Framing(_))), "{bad:?}");
            assert_eq!(r.read(), Ok(None), "{bad:?}");
        }
        let mut r = Reader::new(Cursor::new(format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE + 1).into_bytes()));
        assert!(matches!(r.read(), Err(ReadError::Framing(m)) if m.starts_with("E-LIM-005")));
    }

    #[test]
    fn writes_what_it_reads() {
        let m = response(Json::Int(7), Json::obj([("a", Json::strs(["\u{e9}"]))]));
        let mut out = Vec::new();
        write_message(&mut out, &m).unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(text.starts_with(&format!("Content-Length: {}\r\n\r\n", m.to_line().len())));
        assert_eq!(read_message(&mut Cursor::new(out)).unwrap(), Some(m));
        let e = error_response(Json::Null, METHOD_NOT_FOUND, "no");
        assert_eq!(e.get("error").and_then(|e| e.get("code")), Some(&Json::Int(-32601)));
        assert_eq!(notification("x", Json::Null).get("id"), None);
    }
}
