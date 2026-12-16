//! Find and replace over a `Buffer`.
//!
//! Patterns are literal or regex, optionally case-insensitive and whole-word.
//! Matches are searched line by line, like an editor's find box; a pattern
//! that mentions a line break (`\n`, `\r`) is searched across the whole text.

use crate::buffer::Buffer;
use crate::edit::Edit;
use regex::{Regex, RegexBuilder};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// A compiled search pattern.
#[derive(Clone, Debug)]
pub struct Matcher {
    re: Regex,
    literal: bool,
    multiline: bool,
}

impl Matcher {
    /// `Err` carries the regex error text for display in the find box.
    pub fn new(query: &str, opts: FindOptions) -> Result<Matcher, String> {
        if query.is_empty() {
            return Err("empty".into());
        }
        let mut pat = if opts.regex { query.to_string() } else { regex::escape(query) };
        if opts.whole_word {
            pat = format!(r"\b(?:{pat})\b");
        }
        let multiline = opts.regex && (query.contains("\\n") || query.contains("\\r") || query.contains("(?s")) || (!opts.regex && query.contains(['\n', '\r']));
        let re = RegexBuilder::new(&pat)
            .case_insensitive(!opts.case_sensitive)
            .multi_line(true)
            .size_limit(1 << 22)
            .build()
            .map_err(|e| {
                let msg = e.to_string();
                msg.lines().last().unwrap_or("invalid pattern").trim().to_string()
            })?;
        Ok(Matcher { re, literal: !opts.regex, multiline })
    }

    /// Visit matches in `range` (char offsets) in order. Return `false` from
    /// `f` to stop. Empty matches are skipped.
    fn visit(&self, buf: &Buffer, range: Range<usize>, mut f: impl FnMut(Range<usize>, &regex::Captures<'_>, &str) -> bool) {
        if self.multiline {
            let text = buf.slice_to_string(range.clone());
            let mut chars = CharCounter::new(&text);
            for caps in self.re.captures_iter(&text) {
                let m = caps.get(0).unwrap();
                if m.is_empty() {
                    continue;
                }
                let (s, e) = (chars.chars_at(m.start()), chars.chars_at(m.end()));
                if !f(range.start + s..range.start + e, &caps, &text) {
                    return;
                }
            }
            return;
        }
        let first = buf.offset_to_position(range.start).line;
        let last = buf.offset_to_position(range.end).line;
        for line in first..=last {
            let (ls, le) = (buf.line_start(line), buf.line_end(line));
            let (from, to) = (ls.max(range.start), le.min(range.end));
            if from > to {
                continue;
            }
            let text = buf.slice_to_string(from..to);
            let mut chars = CharCounter::new(&text);
            for caps in self.re.captures_iter(&text) {
                let m = caps.get(0).unwrap();
                if m.is_empty() {
                    continue;
                }
                let (s, e) = (chars.chars_at(m.start()), chars.chars_at(m.end()));
                if !f(from + s..from + e, &caps, &text) {
                    return;
                }
            }
        }
    }

    /// Up to `limit` matches in the whole buffer.
    pub fn find_all(&self, buf: &Buffer, limit: usize) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        self.visit(buf, 0..buf.len_chars(), |r, _, _| {
            out.push(r);
            out.len() < limit
        });
        out
    }

    /// First match starting at or after `from`; wraps around when `wrap`.
    pub fn find_next(&self, buf: &Buffer, from: usize, wrap: bool) -> Option<Range<usize>> {
        let mut hit = None;
        self.visit(buf, from.min(buf.len_chars())..buf.len_chars(), |r, _, _| {
            hit = Some(r);
            false
        });
        if hit.is_none() && wrap {
            self.visit(buf, 0..from.min(buf.len_chars()), |r, _, _| {
                hit = Some(r);
                false
            });
        }
        hit
    }

    /// Last match ending at or before `from`; wraps around when `wrap`.
    pub fn find_prev(&self, buf: &Buffer, from: usize, wrap: bool) -> Option<Range<usize>> {
        let mut hit = None;
        self.visit(buf, 0..from.min(buf.len_chars()), |r, _, _| {
            hit = Some(r);
            true
        });
        if hit.is_none() && wrap {
            self.visit(buf, from.min(buf.len_chars())..buf.len_chars(), |r, _, _| {
                hit = Some(r);
                true
            });
        }
        hit
    }

    /// Edits replacing every match in `range` (all of the buffer if `None`)
    /// with `template`. In regex mode `$1`/`${name}` expand to capture groups;
    /// otherwise the template is literal.
    pub fn replace_edits(&self, buf: &Buffer, template: &str, range: Option<Range<usize>>) -> Vec<Edit> {
        let mut edits = Vec::new();
        let range = range.unwrap_or(0..buf.len_chars());
        self.visit(buf, range, |r, caps, _| {
            let mut out = String::new();
            if self.literal {
                out.push_str(template);
            } else {
                caps.expand(template, &mut out);
            }
            edits.push(Edit::replace(r.start, r.end, out));
            true
        });
        edits
    }
}

/// Converts byte offsets in `text` (ascending) to char offsets cheaply.
struct CharCounter<'a> {
    text: &'a str,
    byte: usize,
    chars: usize,
}

impl<'a> CharCounter<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, byte: 0, chars: 0 }
    }

    fn chars_at(&mut self, byte: usize) -> usize {
        if byte < self.byte {
            self.byte = 0;
            self.chars = 0;
        }
        self.chars += self.text[self.byte..byte].chars().count();
        self.byte = byte;
        self.chars
    }
}

/// Parse a "go to line" entry: `12`, `12:5`, `:5` (column on the current line
/// is not handled here), and `-1` is not supported. Lines and columns are
/// 1-based as typed; the result is a char offset, clamped into the text.
pub fn parse_goto(buf: &Buffer, input: &str) -> Option<usize> {
    let input = input.trim();
    let (l, c) = match input.split_once(':') {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (input, None),
    };
    let line: usize = l.parse().ok()?;
    let col: usize = match c {
        Some(c) if !c.is_empty() => c.parse().ok()?,
        _ => 1,
    };
    let line = line.max(1).min(buf.len_lines()) - 1;
    Some(buf.line_start(line) + (col.max(1) - 1).min(buf.line_len(line)))
}

/// The state of an open find widget.
#[derive(Clone, Debug, Default)]
pub struct FindSession {
    pub query: String,
    pub replacement: String,
    pub options: FindOptions,
    matcher: Option<Matcher>,
    error: Option<String>,
    matches: Vec<Range<usize>>,
    /// Only matches inside this range count ("find in selection").
    pub scope: Option<Range<usize>>,
    /// Buffer version the matches were computed for.
    version: Option<u64>,
}

/// Highlight no more than this many matches.
pub const MAX_MATCHES: usize = 20_000;

impl FindSession {
    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.version = None;
    }

    /// Restrict matching to `scope` (or lift the restriction).
    pub fn set_scope(&mut self, scope: Option<Range<usize>>) {
        self.scope = scope;
        self.version = None;
    }

    pub fn set_options(&mut self, o: FindOptions) {
        self.options = o;
        self.version = None;
    }

    /// Recompute matches if the query, options or text changed.
    pub fn refresh(&mut self, buf: &Buffer) {
        if self.version == Some(buf.version()) {
            return;
        }
        self.version = Some(buf.version());
        match Matcher::new(&self.query, self.options) {
            Ok(m) => {
                self.matches = m.find_all(buf, MAX_MATCHES);
                if let Some(s) = &self.scope {
                    self.matches.retain(|r| r.start >= s.start && r.end <= s.end);
                }
                self.matcher = Some(m);
                self.error = None;
            }
            Err(e) => {
                self.matches.clear();
                self.matcher = None;
                self.error = (!self.query.is_empty()).then_some(e);
            }
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    pub fn matcher(&self) -> Option<&Matcher> {
        self.matcher.as_ref()
    }

    /// Index of the match containing or following `offset` (for "3 of 12").
    pub fn index_at(&self, offset: usize) -> Option<usize> {
        self.matches.iter().position(|m| m.end > offset || m.start >= offset).filter(|_| !self.matches.is_empty())
    }

    /// The next match at or after `from`, wrapping.
    pub fn next(&self, from: usize) -> Option<Range<usize>> {
        let i = self.matches.iter().position(|m| m.start >= from).unwrap_or(0);
        self.matches.get(i).cloned()
    }

    /// The previous match ending at or before `from`, wrapping.
    pub fn prev(&self, from: usize) -> Option<Range<usize>> {
        let i = self.matches.iter().rposition(|m| m.end <= from).or(self.matches.len().checked_sub(1))?;
        self.matches.get(i).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(q: &str, o: FindOptions) -> Matcher {
        Matcher::new(q, o).unwrap()
    }

    const CASE: FindOptions = FindOptions { case_sensitive: true, whole_word: false, regex: false };

    #[test]
    fn literal_search_uses_char_offsets() {
        let b = Buffer::new("héllo wörld\nhéllo");
        assert_eq!(m("héllo", CASE).find_all(&b, 10), vec![0..5, 12..17]);
        assert_eq!(m("ö", CASE).find_all(&b, 10), vec![7..8]);
    }

    #[test]
    fn literal_special_chars_are_escaped() {
        let b = Buffer::new("a.b a+b");
        assert_eq!(m(".", CASE).find_all(&b, 10), vec![1..2]);
        assert_eq!(m("a+b", CASE).find_all(&b, 10), vec![4..7]);
    }

    #[test]
    fn case_and_whole_word() {
        let b = Buffer::new("Foo foo foobar");
        assert_eq!(m("foo", FindOptions::default()).find_all(&b, 10).len(), 3);
        assert_eq!(m("foo", CASE).find_all(&b, 10), vec![4..7, 8..11]);
        let ww = FindOptions { whole_word: true, ..FindOptions::default() };
        assert_eq!(m("foo", ww).find_all(&b, 10), vec![0..3, 4..7]);
    }

    #[test]
    fn regex_with_groups_and_anchors() {
        let b = Buffer::new("a1 b22\nc333");
        let re = FindOptions { regex: true, case_sensitive: true, ..Default::default() };
        assert_eq!(m(r"\d+", re).find_all(&b, 10), vec![1..2, 4..6, 8..11]);
        assert_eq!(m(r"^\w", re).find_all(&b, 10), vec![0..1, 7..8]);
        assert_eq!(m(r"\d$", re).find_all(&b, 10), vec![5..6, 10..11]);
    }

    #[test]
    fn invalid_regex_reports_an_error() {
        let re = FindOptions { regex: true, ..Default::default() };
        assert!(Matcher::new("(", re).is_err());
        assert!(Matcher::new("", re).is_err());
    }

    #[test]
    fn multiline_patterns_cross_lines() {
        let b = Buffer::new("a\nb\na\nb");
        assert_eq!(m("a\nb", CASE).find_all(&b, 10), vec![0..3, 4..7]);
        let re = FindOptions { regex: true, case_sensitive: true, ..Default::default() };
        assert_eq!(m(r"a\nb", re).find_all(&b, 10).len(), 2);
    }

    #[test]
    fn empty_matches_are_skipped_and_limit_applies() {
        let b = Buffer::new("aaa");
        let re = FindOptions { regex: true, ..Default::default() };
        assert!(m("x*", re).find_all(&b, 10).is_empty());
        assert_eq!(m("a", CASE).find_all(&b, 2).len(), 2);
    }

    #[test]
    fn next_and_prev_wrap() {
        let b = Buffer::new("x a x a x");
        let mt = m("x", CASE);
        assert_eq!(mt.find_next(&b, 0, true), Some(0..1));
        assert_eq!(mt.find_next(&b, 1, true), Some(4..5));
        assert_eq!(mt.find_next(&b, 9, true), Some(0..1));
        assert_eq!(mt.find_next(&b, 9, false), None);
        assert_eq!(mt.find_prev(&b, 4, true), Some(0..1));
        assert_eq!(mt.find_prev(&b, 0, true), Some(8..9));
        assert_eq!(mt.find_prev(&b, 0, false), None);
    }

    #[test]
    fn replace_literal_and_regex_templates() {
        let b = Buffer::new("a=1 b=22");
        let lit = m("=", CASE);
        let e = lit.replace_edits(&b, "$1", None);
        assert_eq!(e[0].text, "$1");
        let re = FindOptions { regex: true, case_sensitive: true, ..Default::default() };
        let e = m(r"(\w)=(\d+)", re).replace_edits(&b, "$2:$1", None);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0], Edit::replace(0, 3, "1:a"));
        assert_eq!(e[1], Edit::replace(4, 8, "22:b"));
    }

    #[test]
    fn replace_within_a_range() {
        let b = Buffer::new("a a a a");
        let e = m("a", CASE).replace_edits(&b, "b", Some(2..5));
        assert_eq!(e, vec![Edit::replace(2, 3, "b"), Edit::replace(4, 5, "b")]);
    }

    #[test]
    fn goto_parses_line_and_column() {
        let b = Buffer::new("abc\ndefg\nh");
        assert_eq!(parse_goto(&b, "2"), Some(4));
        assert_eq!(parse_goto(&b, "2:3"), Some(6));
        assert_eq!(parse_goto(&b, "2:99"), Some(8));
        assert_eq!(parse_goto(&b, "99"), Some(9));
        assert_eq!(parse_goto(&b, "0"), Some(0));
        assert_eq!(parse_goto(&b, "x"), None);
    }

    #[test]
    fn session_tracks_text_changes() {
        let mut b = Buffer::new("one two one");
        let mut s = FindSession::default();
        s.set_query("one");
        s.refresh(&b);
        assert_eq!(s.matches().len(), 2);
        b.apply(vec![Edit::insert(0, "one ")]).unwrap();
        s.refresh(&b);
        assert_eq!(s.matches().len(), 3);
        assert_eq!(s.next(1), Some(4..7));
        assert_eq!(s.next(100), Some(0..3));
        assert_eq!(s.prev(8), Some(4..7));
        assert_eq!(s.prev(0), Some(12..15));
        s.set_query("(");
        s.set_options(FindOptions { regex: true, ..s.options });
        s.refresh(&b);
        assert!(s.error().is_some());
        assert!(s.matches().is_empty());
    }
}
