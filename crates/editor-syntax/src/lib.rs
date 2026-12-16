//! Incremental tree-sitter syntax highlighting for the editor.
//!
//! The crate is renderer-agnostic: it reads text from an
//! [`editor_core::Buffer`] through the parser's chunked read callback (the text
//! is never copied into one big `String`), keeps one syntax tree per
//! [`Highlighter`] and answers per-line colour queries as [`Span`]s counted in
//! *char* columns.
//!
//! Typical use:
//!
//! 1. `Highlighter::new(Lang::from_path(path).unwrap_or(Lang::Rust))`, or
//!    [`Highlighter::plain`] for unknown files.
//! 2. After every change to the document, feed the `byte_edits` of the
//!    [`editor_core::ChangeRecord`]s (in order) to [`Highlighter::reparse`].
//!    If the edits are not known, call [`Highlighter::reparse_full`].
//! 3. When painting, ask [`Highlighter::spans_for_lines`] for the visible
//!    window only; the query runs over that byte range alone.
//!
//! Besides colours it offers [`Highlighter::bracket_match`], which uses the
//! syntax tree so brackets in strings and comments are ignored, and per-language
//! editing hints on [`Lang`] (comment tokens, bracket and auto-close pairs,
//! indent triggers).

mod highlighter;
mod lang;
mod queries;
mod token;

pub use highlighter::Highlighter;
pub use lang::{CommentTokens, Lang};
pub use token::{Span, TokenKind};
