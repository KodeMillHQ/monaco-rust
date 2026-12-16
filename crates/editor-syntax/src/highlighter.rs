//! The incremental highlighter: one syntax tree per document.

use crate::lang::Lang;
use crate::queries::{self, LangQuery};
use crate::token::{Span, TokenKind};
use editor_core::{Buffer, ByteEdit};
use std::fmt;
use tree_sitter::{
    InputEdit, Node, Parser, Point as TsPoint, QueryCursor, StreamingIterator, TextProvider, Tree,
};

/// Syntax tree plus highlight query of one document.
///
/// Keep it in sync with the text by calling [`reparse`](Self::reparse) with the
/// byte edits of every change (or [`reparse_full`](Self::reparse_full) when they
/// are not known). Queries ([`spans_for_lines`](Self::spans_for_lines),
/// [`bracket_match`](Self::bracket_match), ...) must be given the same buffer
/// the tree was last parsed from.
pub struct Highlighter {
    lang: Option<Lang>,
    /// Compiled query; `None` for the plain highlighter.
    query: Option<&'static LangQuery>,
    parser: Option<Parser>,
    tree: Option<Tree>,
    /// Byte length of the text `tree` describes, to catch edit lists that do
    /// not match the buffer.
    parsed_len: usize,
}

impl fmt::Debug for Highlighter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Highlighter")
            .field("lang", &self.lang)
            .field("parsed", &self.tree.is_some())
            .finish()
    }
}

fn input_edit(e: &ByteEdit) -> InputEdit {
    let pt = |p: editor_core::Point| TsPoint { row: p.row, column: p.col };
    InputEdit {
        start_byte: e.start_byte,
        old_end_byte: e.old_end_byte,
        new_end_byte: e.new_end_byte,
        start_position: pt(e.start_point),
        old_end_position: pt(e.old_end_point),
        new_end_position: pt(e.new_end_point),
    }
}

/// Per-grammar corrections for what the stock queries capture.
fn refine(lang: Lang, kind: TokenKind, node: Node<'_>) -> Option<TokenKind> {
    match (lang, kind) {
        // Rust captures numeric literals as `@constant.builtin`.
        (_, TokenKind::Constant) => {
            let k = node.kind();
            let numeric = k.contains("integer") || k.contains("float") || k.contains("number");
            Some(if numeric { TokenKind::Number } else { kind })
        }
        // `@type` is only used for keys, and `(pair ...) @property` captures the
        // whole `key = value` pair, which is not worth painting.
        (Lang::Toml, TokenKind::Type) => Some(TokenKind::Property),
        (Lang::Toml, TokenKind::Property) if node.kind() == "pair" => None,
        _ => Some(kind),
    }
}

/// Feeds node text to query predicates (`#eq?`, `#match?`) straight from the
/// buffer's chunks.
struct BufferText<'a>(&'a Buffer);

struct Chunks<'a> {
    buffer: &'a Buffer,
    pos: usize,
    end: usize,
}

impl<'a> Iterator for Chunks<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.pos >= self.end {
            return None;
        }
        let (chunk, start) = self.buffer.chunk_at_byte(self.pos);
        let bytes = chunk.as_bytes().get(self.pos - start..)?;
        let take = bytes.len().min(self.end - self.pos);
        if take == 0 {
            return None;
        }
        self.pos += take;
        Some(&bytes[..take])
    }
}

impl<'a> TextProvider<&'a [u8]> for BufferText<'a> {
    type I = Chunks<'a>;

    fn text(&mut self, node: Node) -> Chunks<'a> {
        Chunks {
            buffer: self.0,
            pos: node.start_byte(),
            end: node.end_byte().min(self.0.len_bytes()),
        }
    }
}

impl Highlighter {
    /// A highlighter for `lang`. No text is parsed until the first
    /// [`reparse`](Self::reparse).
    pub fn new(lang: Lang) -> Highlighter {
        let query = queries::get(lang);
        let parser = query.and_then(|q| {
            let mut p = Parser::new();
            p.set_language(&q.language).ok()?;
            Some(p)
        });
        if parser.is_none() {
            return Highlighter { lang: None, query: None, parser: None, tree: None, parsed_len: 0 };
        }
        Highlighter { lang: Some(lang), query, parser, tree: None, parsed_len: 0 }
    }

    /// Language-agnostic fallback: no tree, no spans, no bracket matching.
    pub fn plain() -> Highlighter {
        Highlighter { lang: None, query: None, parser: None, tree: None, parsed_len: 0 }
    }

    /// The language this highlighter parses, `None` for a plain one.
    pub fn lang(&self) -> Option<Lang> {
        self.lang
    }

    /// Bring the tree up to date after the text changed by `edits`
    /// (application order, as in `ChangeRecord::byte_edits`; concatenate the
    /// records of several changes oldest first).
    ///
    /// Without an old tree this is a full parse. If the edits do not add up to
    /// the buffer's length (a missed change), the old tree is dropped and the
    /// text is parsed from scratch, so a wrong edit list costs time, not
    /// correctness.
    pub fn reparse(&mut self, buffer: &Buffer, edits: &[ByteEdit]) {
        let Some(parser) = self.parser.as_mut() else { return };
        if let Some(tree) = self.tree.as_mut() {
            let mut len = self.parsed_len as i64;
            for e in edits {
                tree.edit(&input_edit(e));
                len += e.new_end_byte as i64 - e.old_end_byte as i64;
            }
            if len != buffer.len_bytes() as i64 {
                self.tree = None;
            }
        }
        let mut read = |byte: usize, _: TsPoint| -> &[u8] {
            let (chunk, start) = buffer.chunk_at_byte(byte);
            chunk.as_bytes().get(byte.saturating_sub(start)..).unwrap_or(&[])
        };
        self.tree = parser.parse_with_options(&mut read, self.tree.as_ref(), None);
        self.parsed_len = buffer.len_bytes();
    }

    /// Discard the tree and parse the whole buffer again (for changes whose
    /// edits are unknown, or after replacing the text wholesale).
    pub fn reparse_full(&mut self, buffer: &Buffer) {
        self.tree = None;
        self.reparse(buffer, &[]);
    }

    /// Whether the current tree contains syntax errors or missing tokens.
    pub fn has_errors(&self) -> bool {
        self.tree.as_ref().is_some_and(|t| t.root_node().has_error())
    }

    /// Kind of the smallest syntax node at `char_offset` (the char there, or
    /// the end of the text), including anonymous tokens such as `"fn"` or
    /// `"("`. `None` for a plain highlighter or an unparsed one.
    pub fn node_kind_at(&self, buffer: &Buffer, char_offset: usize) -> Option<&str> {
        self.node_at(buffer, char_offset, false).map(|n| n.kind())
    }

    /// Like [`node_kind_at`](Self::node_kind_at) but only named nodes, so
    /// `"string_content"`, `"line_comment"`, `"identifier"`, ...
    pub fn named_node_kind_at(&self, buffer: &Buffer, char_offset: usize) -> Option<&str> {
        self.node_at(buffer, char_offset, true).map(|n| n.kind())
    }

    fn node_at(&self, buffer: &Buffer, char_offset: usize, named: bool) -> Option<Node<'_>> {
        let root = self.tree.as_ref()?.root_node();
        let start = buffer.char_to_byte(char_offset);
        let end = (start + 1).min(buffer.len_bytes()).max(start);
        if named {
            root.named_descendant_for_byte_range(start, end)
        } else {
            root.descendant_for_byte_range(start, end)
        }
    }

    /// The bracket pair the bracket char at `char_offset` belongs to, as the
    /// char offsets of the opening and the closing bracket (in that order,
    /// whichever of the two was asked about).
    ///
    /// The syntax tree decides, so a `(` inside a string, comment or char
    /// literal never pairs with anything. `None` when the char at `char_offset`
    /// is not a bracket token of the language, or has no partner (unbalanced).
    /// A caret right after a bracket should ask with `offset - 1`.
    pub fn bracket_match(&self, buffer: &Buffer, char_offset: usize) -> Option<(usize, usize)> {
        let lang = self.lang?;
        let ch = buffer.char_at(char_offset)?;
        let pairs = lang.bracket_pairs();
        let (open_ch, close_ch) = pairs.iter().copied().find(|&(o, c)| o == ch || c == ch)?;
        let (mut ob, mut cb) = ([0u8; 4], [0u8; 4]);
        let (open, close) = (&*open_ch.encode_utf8(&mut ob), &*close_ch.encode_utf8(&mut cb));

        let byte = buffer.char_to_byte(char_offset);
        let tok = self
            .tree
            .as_ref()?
            .root_node()
            .descendant_for_byte_range(byte, byte + ch.len_utf8())?;
        // Must be exactly this bracket as its own token; a bracket inside a
        // string or comment is just text within a bigger node.
        let kind = if ch == open_ch { open } else { close };
        if tok.is_named()
            || tok.is_missing()
            || tok.kind() != kind
            || tok.start_byte() != byte
            || tok.end_byte() != byte + ch.len_utf8()
        {
            return None;
        }

        // Brackets of one pair are siblings: walk the parent's children with a
        // stack to find the partner of `tok`.
        let parent = tok.parent()?;
        let mut cursor = parent.walk();
        let mut stack: Vec<Node<'_>> = Vec::new();
        for child in parent.children(&mut cursor) {
            if child.is_named() || child.is_missing() {
                continue;
            }
            if child.kind() == open {
                stack.push(child);
            } else if child.kind() == close {
                let Some(opener) = stack.pop() else {
                    if child.id() == tok.id() {
                        return None;
                    }
                    continue;
                };
                if opener.id() == tok.id() || child.id() == tok.id() {
                    return Some((
                        buffer.byte_to_char(opener.start_byte()),
                        buffer.byte_to_char(child.start_byte()),
                    ));
                }
            }
        }
        None
    }

    /// Spans for lines `first_line..last_line_exclusive`, one `Vec<Span>` per
    /// line (the range is clamped to the buffer, so the result can be shorter).
    ///
    /// The highlight query runs only over the byte range of those lines, so
    /// the cost follows the window, not the file. Tokens that cross line breaks
    /// are split per line; columns are chars, not bytes.
    ///
    /// Overlaps are resolved like layered paint: an inner (smaller) capture
    /// wins over an outer one, and between captures of the same range the later
    /// pattern in the query wins.
    pub fn spans_for_lines(
        &self,
        buffer: &Buffer,
        first_line: usize,
        last_line_exclusive: usize,
    ) -> Vec<Vec<Span>> {
        let last = last_line_exclusive.min(buffer.len_lines());
        if first_line >= last {
            return Vec::new();
        }
        let mut out = vec![Vec::new(); last - first_line];
        let (Some(tree), Some(lq), Some(lang)) = (self.tree.as_ref(), self.query, self.lang) else {
            return out;
        };

        let win_start = buffer.char_to_byte(buffer.line_start(first_line));
        let win_end = buffer.char_to_byte(buffer.line_end_with_break(last - 1));
        if win_start >= win_end {
            return out;
        }

        // Collect captures of the window: (start, end, kind, pattern index).
        let mut found: Vec<(usize, usize, TokenKind, usize)> = Vec::new();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(win_start..win_end);
        let mut caps = cursor.captures(&lq.query, tree.root_node(), BufferText(buffer));
        while let Some((m, idx)) = caps.next() {
            let cap = m.captures()[*idx];
            let Some(kind) = lq.kinds.get(cap.index as usize).copied().flatten() else { continue };
            let Some(kind) = refine(lang, kind, cap.node) else { continue };
            let s = cap.node.start_byte().max(win_start);
            let e = cap.node.end_byte().min(win_end);
            if s < e {
                found.push((s, e, kind, m.pattern_index));
            }
        }
        // Paint big before small, earlier before later patterns.
        // The Go query lists its generic `(identifier) @variable` last and relies
        // on earlier patterns winning; the others list generic patterns first.
        let later_wins = lang != Lang::Go;
        found.sort_by(|a, b| {
            let by_size = (b.1 - b.0).cmp(&(a.1 - a.0));
            by_size.then(if later_wins { a.3.cmp(&b.3) } else { b.3.cmp(&a.3) })
        });
        let mut paint = vec![TokenKind::Default as u8; win_end - win_start];
        for (s, e, kind, _) in found {
            paint[s - win_start..e - win_start].fill(kind as u8);
        }

        for (i, spans) in out.iter_mut().enumerate() {
            let line = first_line + i;
            let line_byte = buffer.char_to_byte(buffer.line_start(line));
            let text = buffer.line_text(line);
            let mut run: Option<Span> = None;
            let mut col = 0;
            for (b, _) in text.char_indices() {
                let kind = TokenKind::ALL[paint[line_byte + b - win_start] as usize];
                match &mut run {
                    Some(r) if r.kind == kind => r.end_col = col + 1,
                    _ => {
                        spans.extend(run.take());
                        run = (kind != TokenKind::Default).then_some(Span {
                            start_col: col,
                            end_col: col + 1,
                            kind,
                        });
                    }
                }
                col += 1;
            }
            spans.extend(run);
        }
        out
    }
}
