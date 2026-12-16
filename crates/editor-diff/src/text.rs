//! Line splitting and per-line comparison keys.

/// Splits `text` into lines.
///
/// * Lines are separated by `\n`; a single `\r` directly before the `\n` is
///   stripped, so CRLF and LF texts split identically. A lone `\r` is not a
///   line break.
/// * A trailing line terminator does not start a new (empty) line, so `"a\n"`
///   and `"a"` both have one line and `""` has none. Consequently a missing
///   final newline is *not* reported as a difference (see the crate docs).
/// * `"\n"` is one empty line.
pub fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Number of lines [`split_lines`] would produce for `text`.
///
/// Use this to obtain the `*_line_count` arguments of the row builders.
pub fn line_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let newlines = text.bytes().filter(|&b| b == b'\n').count();
    if text.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    }
}

/// The string two lines are compared by.
pub(crate) fn line_key(line: &str, ignore_trim_whitespace: bool) -> &str {
    if ignore_trim_whitespace {
        line.trim()
    } else {
        line
    }
}
