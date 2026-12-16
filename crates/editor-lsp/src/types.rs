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
    /// The text to insert is a snippet template (`insertTextFormat` 2).
    pub is_snippet: bool,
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

/// A text replacement: the char-column range to replace and its new text.
/// The same shape as [`CompletionItem::text_edit`].
///
/// Ranges of one list refer to the text *before* any edit of that list was
/// applied and do not overlap; apply them last-to-first (or adjust offsets).
pub type TextEdit = (TextRange, String);

/// All edits to one file inside a [`WorkspaceEdit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    /// File path (converted from a `file://` URI).
    pub path: PathBuf,
    /// The URI exactly as the server sent it (match it against open documents).
    pub uri: String,
    /// The document version the edits were computed for, when the server says
    /// so (only for `documentChanges`; `None` for a plain `changes` map).
    pub version: Option<i32>,
    /// The edits, in char columns.
    pub edits: Vec<TextEdit>,
}

/// A file-level operation contained in a [`WorkspaceEdit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceOp {
    /// Create a file.
    Create {
        /// File to create.
        path: PathBuf,
    },
    /// Rename or move a file.
    Rename {
        /// Current path.
        old_path: PathBuf,
        /// New path.
        new_path: PathBuf,
    },
    /// Delete a file.
    Delete {
        /// File to delete.
        path: PathBuf,
    },
}

/// A set of edits spanning several files, converted to char columns.
///
/// The client does not advertise resource-operation support, so
/// [`resource_ops`](WorkspaceEdit::resource_ops) is normally empty; it is still
/// filled when a server sends such operations anyway. The relative order of
/// resource operations and text edits is not preserved (apply the operations
/// first for creates/renames, last for deletes).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceEdit {
    /// Text edits, one entry per file (files in first-seen order).
    pub files: Vec<FileEdit>,
    /// File create/rename/delete operations.
    pub resource_ops: Vec<ResourceOp>,
}

/// The renameable symbol reported by `textDocument/prepareRename`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenameTarget {
    /// Range of the symbol; `None` when the server answered
    /// `defaultBehavior` (use the word under the cursor).
    pub range: Option<TextRange>,
    /// Suggested initial text for the rename prompt, if the server gave one.
    pub placeholder: Option<String>,
}

/// A command a code action wants the client to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// Human readable title.
    pub title: String,
    /// Identifier of the command handler on the server.
    pub command: String,
    /// The command's `arguments` array as JSON text (opaque to the editor).
    pub arguments_json: Option<String>,
}

/// One code action (quick fix, refactoring, source action).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAction {
    /// Title shown in the menu.
    pub title: String,
    /// Kind such as `quickfix` or `refactor.extract`, when given.
    pub kind: Option<String>,
    /// Whether the server marks this as the preferred action for its diagnostics.
    pub is_preferred: bool,
    /// Why the action is currently unavailable; show it greyed out.
    pub disabled: Option<String>,
    /// The edit to apply, if the server supplied one eagerly. When both
    /// `edit` and `command` are present, apply the edit first.
    pub edit: Option<WorkspaceEdit>,
    /// A command to execute (after the edit, if any).
    pub command: Option<Command>,
    /// `Some` when the server can still fill in the edit lazily: pass this
    /// action to [`LspClient::resolve_code_action`](crate::LspClient::resolve_code_action).
    /// Opaque; valid only until the next code-action request completes.
    pub resolve_token: Option<u64>,
}

/// Kind of a document symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SymbolKind {
    /// A file.
    File,
    /// A module.
    Module,
    /// A namespace.
    Namespace,
    /// A package.
    Package,
    /// A class.
    Class,
    /// A method.
    Method,
    /// A property.
    Property,
    /// A field.
    Field,
    /// A constructor.
    Constructor,
    /// An enum.
    Enum,
    /// An interface or trait.
    Interface,
    /// A function.
    Function,
    /// A variable.
    Variable,
    /// A constant.
    Constant,
    /// A string.
    String,
    /// A number.
    Number,
    /// A boolean.
    Boolean,
    /// An array.
    Array,
    /// An object.
    Object,
    /// A key.
    Key,
    /// A null value.
    Null,
    /// An enum member.
    EnumMember,
    /// A struct.
    Struct,
    /// An event.
    Event,
    /// An operator.
    Operator,
    /// A type parameter.
    TypeParameter,
    /// Unknown kind.
    #[default]
    Other,
}

/// One entry of a document outline, flattened.
///
/// Hierarchical servers (`DocumentSymbol[]`) yield symbols in pre-order with
/// `depth` and `container` describing the nesting; flat servers
/// (`SymbolInformation[]`) yield depth 0, `container` taken from the server's
/// `containerName`, `detail` empty and `selection_range == range`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// Symbol name.
    pub name: String,
    /// Kind, for the icon.
    pub kind: SymbolKind,
    /// Extra detail such as a signature.
    pub detail: Option<String>,
    /// Full range of the symbol (char columns).
    pub range: TextRange,
    /// Range of the name inside `range`; jump here.
    pub selection_range: TextRange,
    /// Name of the enclosing symbol, if any.
    pub container: Option<String>,
    /// Nesting depth, 0 for top level.
    pub depth: usize,
}
