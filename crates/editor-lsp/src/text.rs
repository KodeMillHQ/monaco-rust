//! Text helpers: UTF-16 <-> char column conversion, a line-indexed document
//! copy, and `file://` URI <-> path conversion.

use std::path::{Path, PathBuf};

/// Converts a column counted in Unicode scalar values (chars) into a column
/// counted in UTF-16 code units, for the given line of text.
///
/// Characters outside the Basic Multilingual Plane (emoji etc.) count as two
/// units. A `char_col` past the end of the line is clamped to the line's
/// UTF-16 length.
pub fn char_col_to_utf16(line_text: &str, char_col: usize) -> usize {
    line_text
        .chars()
        .take(char_col)
        .map(char::len_utf16)
        .sum()
}

/// Converts a column counted in UTF-16 code units into a column counted in
/// Unicode scalar values (chars), for the given line of text.
///
/// A column that points into the middle of a surrogate pair is rounded down
/// to the character containing it. A column past the end of the line is
/// clamped to the number of chars in the line.
pub fn utf16_to_char_col(line_text: &str, utf16_col: usize) -> usize {
    let mut units = 0usize;
    let mut count = 0usize;
    for c in line_text.chars() {
        if units + c.len_utf16() > utf16_col {
            return count;
        }
        units += c.len_utf16();
        count += 1;
    }
    count
}

/// A copy of a document's text with a line index, used to convert columns.
///
/// Lines are split the way the LSP specification defines them: `\n`, `\r\n`
/// and a lone `\r` each end a line, so a trailing newline yields a final empty
/// line.
#[derive(Debug, Clone)]
pub struct DocText {
    text: String,
    line_starts: Vec<usize>,
}

impl DocText {
    /// Indexes `text`.
    pub fn new(text: &str) -> DocText {
        let bytes = text.as_bytes();
        let mut line_starts = vec![0];
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => line_starts.push(i + 1),
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                    line_starts.push(i + 1);
                }
                _ => {}
            }
            i += 1;
        }
        DocText {
            text: text.to_owned(),
            line_starts,
        }
    }

    /// The full text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Number of lines (at least 1).
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Text of line `idx` without its line terminator.
    pub fn line(&self, idx: usize) -> Option<&str> {
        let start = *self.line_starts.get(idx)?;
        let end = self
            .line_starts
            .get(idx + 1)
            .copied()
            .unwrap_or(self.text.len());
        let raw = &self.text[start..end];
        let raw = raw.strip_suffix('\n').unwrap_or(raw);
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        Some(raw)
    }

    /// Editor position `(line, char column)` -> LSP position `(line, utf16 column)`.
    /// A line outside the document is passed through unchanged.
    pub fn char_to_utf16(&self, pos: (usize, usize)) -> (usize, usize) {
        match self.line(pos.0) {
            Some(l) => (pos.0, char_col_to_utf16(l, pos.1)),
            None => pos,
        }
    }

    /// LSP position `(line, utf16 column)` -> editor position `(line, char column)`.
    /// A line outside the document is passed through unchanged.
    pub fn utf16_to_char(&self, pos: (usize, usize)) -> (usize, usize) {
        match self.line(pos.0) {
            Some(l) => (pos.0, utf16_to_char_col(l, pos.1)),
            None => pos,
        }
    }
}

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// Builds a `file://` URI for an absolute path (percent-encoding as needed).
/// A relative path is made absolute against the current directory first.
pub fn path_to_uri(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = abs.to_string_lossy().into_owned();
    if cfg!(windows) {
        s = s.replace('\\', "/");
    }
    let drive = !s.starts_with('/');
    if drive {
        // Windows drive path: file:///C:/...
        s.insert(0, '/');
    }
    let mut out = String::from("file://");
    for (i, &b) in s.as_bytes().iter().enumerate() {
        if is_unreserved(b) || (drive && i == 2 && b == b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Converts a `file://` URI to a path. Returns `None` for other schemes, for
/// a non-local authority, or for malformed percent-encoding.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let scheme_len = "file://".len();
    if uri.len() < scheme_len || !uri[..scheme_len].eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[scheme_len..];
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let path_part = if rest.starts_with('/') {
        rest
    } else {
        let slash = rest.find('/')?;
        if !rest[..slash].eq_ignore_ascii_case("localhost") {
            return None;
        }
        &rest[slash..]
    };
    let decoded = percent_decode(path_part)?;
    let b = decoded.as_bytes();
    // "/C:/dir" -> "C:/dir" (Windows drive paths).
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(PathBuf::from(&decoded[1..]));
    }
    Some(PathBuf::from(decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_ascii_is_identity() {
        assert_eq!(char_col_to_utf16("hello", 3), 3);
        assert_eq!(utf16_to_char_col("hello", 3), 3);
    }

    #[test]
    fn utf16_astral_counts_two() {
        let s = "a😀b";
        assert_eq!(char_col_to_utf16(s, 0), 0);
        assert_eq!(char_col_to_utf16(s, 1), 1);
        assert_eq!(char_col_to_utf16(s, 2), 3);
        assert_eq!(char_col_to_utf16(s, 3), 4);
        assert_eq!(utf16_to_char_col(s, 1), 1);
        assert_eq!(utf16_to_char_col(s, 3), 2);
        assert_eq!(utf16_to_char_col(s, 4), 3);
    }

    #[test]
    fn utf16_bmp_non_ascii_is_one_unit() {
        let s = "é中";
        assert_eq!(char_col_to_utf16(s, 2), 2);
        assert_eq!(utf16_to_char_col(s, 2), 2);
    }

    #[test]
    fn utf16_clamps_past_end() {
        assert_eq!(char_col_to_utf16("a😀", 99), 3);
        assert_eq!(utf16_to_char_col("a😀", 99), 2);
        assert_eq!(char_col_to_utf16("", 5), 0);
        assert_eq!(utf16_to_char_col("", 5), 0);
    }

    #[test]
    fn utf16_mid_surrogate_rounds_down() {
        assert_eq!(utf16_to_char_col("a😀b", 2), 1);
    }

    #[test]
    fn utf16_roundtrip_every_char_boundary() {
        let s = "x😀y𝄞é中z";
        for c in 0..=s.chars().count() {
            assert_eq!(utf16_to_char_col(s, char_col_to_utf16(s, c)), c);
        }
    }

    #[test]
    fn doc_text_lines() {
        let d = DocText::new("a\nb\r\nc\rd\n");
        assert_eq!(d.line_count(), 5);
        assert_eq!(d.line(0), Some("a"));
        assert_eq!(d.line(1), Some("b"));
        assert_eq!(d.line(2), Some("c"));
        assert_eq!(d.line(3), Some("d"));
        assert_eq!(d.line(4), Some(""));
        assert_eq!(d.line(5), None);
        assert_eq!(DocText::new("").line_count(), 1);
    }

    #[test]
    fn doc_text_position_conversion() {
        let d = DocText::new("ok\nlet s = \"😀\"; BAD\n");
        assert_eq!(d.char_to_utf16((1, 13)), (1, 14));
        assert_eq!(d.utf16_to_char((1, 14)), (1, 13));
        // Unknown line: passthrough.
        assert_eq!(d.char_to_utf16((40, 7)), (40, 7));
        assert_eq!(d.utf16_to_char((40, 7)), (40, 7));
    }

    #[test]
    fn uri_roundtrip_with_special_chars() {
        let p = PathBuf::from("/tmp/dir with space/ü/#x?.rs");
        let u = path_to_uri(&p);
        assert!(u.starts_with("file:///tmp/dir%20with%20space/"));
        assert!(!u.contains(' ') && !u.contains('#') && !u.contains('?'));
        assert_eq!(uri_to_path(&u), Some(p));
    }

    #[test]
    fn uri_to_path_variants() {
        assert_eq!(uri_to_path("file:///a/b.rs"), Some(PathBuf::from("/a/b.rs")));
        assert_eq!(
            uri_to_path("file://localhost/a/b.rs"),
            Some(PathBuf::from("/a/b.rs"))
        );
        assert_eq!(uri_to_path("file://otherhost/a"), None);
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
        assert_eq!(uri_to_path("https://x/y"), None);
        assert_eq!(uri_to_path("file:///bad%zz"), None);
        assert_eq!(uri_to_path("file:///C:/dir/f.rs"), Some(PathBuf::from("C:/dir/f.rs")));
    }
}
