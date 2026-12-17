//! `editor-lsp`: a small, runtime-free language-server client for a native
//! code editor.
//!
//! * No async runtime: std threads plus `std::sync::mpsc`. Results arrive as
//!   [`LspEvent`]s that a UI loop can [`poll`](LspClient::poll) without blocking.
//! * The public API uses plain types with **char** columns (Unicode scalar
//!   values). LSP's UTF-16 columns are converted internally, using the client's
//!   own copy of each open document (full-text sync).
//! * Known limitation: diagnostics for an older document version are converted
//!   against the newest text; compare `version` to discard stale ones.
//! * `lsp-types` is used only to deserialize server payloads and never appears
//!   in the public API.
//!
//! ```no_run
//! use editor_lsp::{LspClient, LspEvent, server_for_language};
//! use std::time::Duration;
//!
//! // servers come from ~/.local/share/kodemill-editor/tools (fixed, never PATH)
//! if let Ok(t) = server_for_language("rust", "/path/to/project".as_ref()) {
//!     let client = LspClient::spawn(t.with_root("/path/to/project".into())).unwrap();
//!     client.did_open("file:///path/to/project/src/main.rs", "rust", "fn main() {}").unwrap();
//!     let id = client.hover("file:///path/to/project/src/main.rs", (0, 3));
//!     while let Some(ev) = client.recv_timeout(Duration::from_secs(10)) {
//!         if let LspEvent::Hover { id: got, text } = ev {
//!             assert_eq!(got, id);
//!             println!("{text:?}");
//!             break;
//!         }
//!     }
//! }
//! ```

mod client;
mod convert;
pub mod framing;
mod servers;
mod text;
pub mod tools;
mod types;

pub use client::{DEFAULT_SHUTDOWN_TIMEOUT, LspClient, LspError, LspEvent, ServerSpec};
pub use servers::{ServerTemplate, which, which_in};
pub use tools::{ToolsError, server_for_language, tools_dir};
pub use text::{DocText, char_col_to_utf16, path_to_uri, uri_to_path, utf16_to_char_col};
pub use types::{
    CodeAction, Command, CompletionItem, CompletionKind, Diagnostic, FileEdit, Location, Position,
    RenameTarget, RequestId, ResourceOp, Severity, SignatureHelp, SignatureInfo, Symbol,
    SymbolKind, TextEdit, TextRange, WorkspaceEdit,
};
