//! `Content-Length` framing for the LSP base protocol.
//!
//! [`FrameReader`] is a pure, incremental decoder: feed it whatever bytes a
//! `read()` returned (split anywhere, or several messages at once) and pull
//! complete message bodies out.

use std::fmt;

/// Longest header block accepted before giving up.
const MAX_HEADER: usize = 64 * 1024;
/// Largest message body accepted.
pub const MAX_BODY: usize = 256 * 1024 * 1024;

/// A framing problem. After an error the reader has already discarded the
/// offending bytes and can be used to continue decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The header block had no usable `Content-Length`, or was malformed.
    BadHeader(String),
    /// The header block exceeded the size limit without terminating.
    HeaderTooLong,
    /// `Content-Length` exceeded [`MAX_BODY`].
    BodyTooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::BadHeader(m) => write!(f, "bad LSP header: {m}"),
            FrameError::HeaderTooLong => write!(f, "LSP header too long"),
            FrameError::BodyTooLarge(n) => write!(f, "LSP body too large ({n} bytes)"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Incremental `Content-Length` frame decoder.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
    /// Parsed header of the frame being waited for: (header_len, body_len).
    current: Option<(usize, usize)>,
}

impl FrameReader {
    /// An empty reader.
    pub fn new() -> FrameReader {
        FrameReader::default()
    }

    /// Appends bytes read from the server.
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Number of buffered, not yet consumed bytes.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// Returns the next complete message body, `Ok(None)` if more bytes are
    /// needed, or an error (after discarding the bad header).
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.current.is_none() {
            let Some(pos) = find(&self.buf, b"\r\n\r\n") else {
                if self.buf.len() > MAX_HEADER {
                    self.buf.clear();
                    return Err(FrameError::HeaderTooLong);
                }
                return Ok(None);
            };
            let header_len = pos + 4;
            let parsed = parse_header(&self.buf[..pos]);
            match parsed {
                Err(e) => {
                    self.buf.drain(..header_len);
                    return Err(e);
                }
                Ok(len) if len > MAX_BODY => {
                    self.buf.drain(..header_len);
                    return Err(FrameError::BodyTooLarge(len));
                }
                Ok(len) => self.current = Some((header_len, len)),
            }
        }
        let (header_len, body_len) = self.current.expect("set above");
        if self.buf.len() < header_len + body_len {
            return Ok(None);
        }
        let body = self.buf[header_len..header_len + body_len].to_vec();
        self.buf.drain(..header_len + body_len);
        self.current = None;
        Ok(Some(body))
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn parse_header(block: &[u8]) -> Result<usize, FrameError> {
    let text = std::str::from_utf8(block)
        .map_err(|_| FrameError::BadHeader("header is not valid UTF-8".into()))?;
    let mut content_length = None;
    for line in text.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(FrameError::BadHeader(format!("malformed header line {line:?}")));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let n = value
                .trim()
                .parse::<usize>()
                .map_err(|_| FrameError::BadHeader(format!("invalid Content-Length {value:?}")))?;
            content_length = Some(n);
        }
    }
    content_length.ok_or_else(|| FrameError::BadHeader("missing Content-Length".into()))
}

/// Wraps a message body in a `Content-Length` header.
pub fn encode_frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_frame() {
        let mut r = FrameReader::new();
        r.push(&encode_frame(b"{\"a\":1}"));
        assert_eq!(r.next_frame().unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(r.next_frame().unwrap(), None);
        assert_eq!(r.buffered(), 0);
    }

    #[test]
    fn split_at_every_byte() {
        let bytes = encode_frame("{\"m\":\"héllo 😀\"}".as_bytes());
        let mut r = FrameReader::new();
        let mut got = Vec::new();
        for b in &bytes {
            r.push(std::slice::from_ref(b));
            while let Some(f) = r.next_frame().unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], "{\"m\":\"héllo 😀\"}".as_bytes());
    }

    #[test]
    fn multiple_messages_in_one_read() {
        let mut data = encode_frame(b"one");
        data.extend(encode_frame(b"two"));
        data.extend(encode_frame(b""));
        data.extend(encode_frame(b"three"));
        let mut r = FrameReader::new();
        r.push(&data);
        let mut got = Vec::new();
        while let Some(f) = r.next_frame().unwrap() {
            got.push(f);
        }
        assert_eq!(got, vec![b"one".to_vec(), b"two".to_vec(), b"".to_vec(), b"three".to_vec()]);
    }

    #[test]
    fn trailing_partial_frame_waits() {
        let mut data = encode_frame(b"done");
        let second = encode_frame(b"partial-body");
        data.extend_from_slice(&second[..second.len() - 4]);
        let mut r = FrameReader::new();
        r.push(&data);
        assert_eq!(r.next_frame().unwrap().unwrap(), b"done");
        assert_eq!(r.next_frame().unwrap(), None);
        r.push(&second[second.len() - 4..]);
        assert_eq!(r.next_frame().unwrap().unwrap(), b"partial-body");
    }

    #[test]
    fn extra_headers_and_case_insensitive_name() {
        let mut r = FrameReader::new();
        r.push(b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\nhi");
        assert_eq!(r.next_frame().unwrap().unwrap(), b"hi");
    }

    #[test]
    fn missing_content_length_is_error_and_recovers() {
        let mut r = FrameReader::new();
        r.push(b"Content-Type: x\r\n\r\n");
        r.push(&encode_frame(b"ok"));
        assert!(matches!(r.next_frame(), Err(FrameError::BadHeader(_))));
        assert_eq!(r.next_frame().unwrap().unwrap(), b"ok");
    }

    #[test]
    fn non_numeric_content_length_is_error() {
        let mut r = FrameReader::new();
        r.push(b"Content-Length: abc\r\n\r\n");
        assert!(matches!(r.next_frame(), Err(FrameError::BadHeader(_))));
    }

    #[test]
    fn malformed_header_line_is_error() {
        let mut r = FrameReader::new();
        r.push(b"this is not a header\r\n\r\n");
        assert!(matches!(r.next_frame(), Err(FrameError::BadHeader(_))));
    }

    #[test]
    fn oversized_body_is_rejected_without_buffering_it() {
        let mut r = FrameReader::new();
        r.push(format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1).as_bytes());
        assert_eq!(r.next_frame(), Err(FrameError::BodyTooLarge(MAX_BODY + 1)));
    }

    #[test]
    fn unterminated_giant_header_is_rejected() {
        let mut r = FrameReader::new();
        r.push(&vec![b'x'; MAX_HEADER + 10]);
        assert_eq!(r.next_frame(), Err(FrameError::HeaderTooLong));
        assert_eq!(r.buffered(), 0);
    }

    #[test]
    fn encode_uses_byte_length() {
        let f = encode_frame("é".as_bytes());
        assert!(f.starts_with(b"Content-Length: 2\r\n\r\n"));
    }
}
