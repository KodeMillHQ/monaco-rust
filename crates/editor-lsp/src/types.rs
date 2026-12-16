//! Plain editor-facing types. Nothing here depends on `lsp-types`.

use std::path::PathBuf;

/// An editor position: `(line, char column)`, both zero-based. The column
/// counts Unicode scalar values, not UTF-16 units.
pub type Position = (usize, usize);

/// A half-open range of editor positions (char columns).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextRange {
    /// Start position (inclusive).
    pub start: Position,
    /// End position (exclusive).
    pub end: Position,
}

/// Identifies a request; echoed back in the matching [`crate::LspEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

/// Diagnostic severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// An error.
    Error,
    /// A warning.
    Warning,
    /// Informational.
    Info,
    /// A hint.
    Hint,
}

/// A diagnostic published by the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Affected range, in char columns.
    pub range: TextRange,
    /// Severity (the server's omission is treated as `Error`).
    pub severity: Severity,
    /// Human readable message.
    pub message: String,
    /// Producer of the diagnostic, e.g. `rustc`.
    pub source: Option<String>,
    /// Diagnostic code (numeric codes are stringified).
    pub code: Option<String>,
}

/// Kind of a completion item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompletionKind {
    /// Plain text.
    Text,
    /// A method.
    Method,
    /// A function.
    Function,
    /// A constructor.
    Constructor,
    /// A field.
    Field,
    /// A variable.
    Variable,
    /// A class.
    Class,
    /// An interface or trait.
    Interface,
    /// A module.
    Module,
    /// A property.
    Property,
    /// A unit.
    Unit,
    /// A value.
    Value,
    /// An enum.
    Enum,
    /// A keyword.
    Keyword,
    /// A snippet.
    Snippet,
    /// A color.
    Color,
    /// A file.
    File,
    /// A reference.
    Reference,
    /// A folder.
    Folder,
    /// An enum member.
    EnumMember,
    /// A constant.
    Constant,
    /// A struct.
    Struct,
    /// An event.
    Event,
    /// An operator.
    Operator,
    /// A type parameter.
    TypeParameter,
    /// Unknown or not provided by the server.
    #[default]
    Other,
}

/// A completion proposal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionItem {
    /// Text shown in the list.
    pub label: String,
    /// Kind, for the icon.
    pub kind: CompletionKind,
    /// Short detail, e.g. a signature.
    pub detail: Option<String>,
    /// Documentation (markdown or plain text, flattened to a string).
    pub documentation: Option<String>,
    /// Text to insert when no `text_edit` is given (defaults to the label).
    pub insert_text: String,
    /// Text the client filters on (defaults to the label).
    pub filter_text: String,
    /// Text the client sorts on (defaults to the label).
    pub sort_text: String,
    /// Replacement edit; when present it takes precedence over `insert_text`.
    /// For insert/replace edits the *insert* range is used.
    pub text_edit: Option<(TextRange, String)>,
}

/// One signature of a signature-help popup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignatureInfo {
    /// The signature label.
    pub label: String,
    /// Documentation, flattened to a string.
    pub documentation: Option<String>,
    /// Parameter spans as `(start, end)` char offsets within `label`
    /// (end exclusive); `(0, 0)` if a string label could not be located.
    pub parameters: Vec<(usize, usize)>,
}

/// Signature help result.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignatureHelp {
    /// Candidate signatures (never empty).
    pub signatures: Vec<SignatureInfo>,
    /// Index of the active signature.
    pub active_signature: usize,
    /// Index of the active parameter within the active signature.
    pub active_parameter: usize,
}

/// A location in a file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// File path (converted from a `file://` URI).
    pub path: PathBuf,
    /// Range in char columns.
    pub range: TextRange,
}
