//! Token classes and per-line spans.

/// Coarse class of a highlighted piece of text. Themes map these to colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Function,
    Type,
    Constant,
    Variable,
    Parameter,
    Property,
    Operator,
    Punctuation,
    Tag,
    Attribute,
    Namespace,
    Escape,
    Macro,
    /// Plain text. Never present in a [`Span`] list; gaps mean `Default`.
    Default,
}

impl TokenKind {
    /// Every kind, in declaration order (index = `kind as usize`).
    pub const ALL: [TokenKind; 18] = [
        TokenKind::Keyword,
        TokenKind::String,
        TokenKind::Comment,
        TokenKind::Number,
        TokenKind::Function,
        TokenKind::Type,
        TokenKind::Constant,
        TokenKind::Variable,
        TokenKind::Parameter,
        TokenKind::Property,
        TokenKind::Operator,
        TokenKind::Punctuation,
        TokenKind::Tag,
        TokenKind::Attribute,
        TokenKind::Namespace,
        TokenKind::Escape,
        TokenKind::Macro,
        TokenKind::Default,
    ];

    /// Map the name of a highlight-query capture (without the `@`) to a kind.
    ///
    /// Dotted names are matched by their most specific known prefix
    /// (`function.method` -> `Function`, `string.special.key` -> `Property`,
    /// `variable.parameter` -> `Parameter`). Unknown names give `Default`.
    pub fn from_capture(name: &str) -> TokenKind {
        use TokenKind::*;
        // Exact names first (most specific), then the family before the first dot.
        match name {
            "string.special.key" => return Property,
            "string.escape" | "escape" => return Escape,
            "function.macro" | "function.special" | "macro" => return Macro,
            "variable.parameter" | "parameter" => return Parameter,
            "variable.member" | "variable.other.member" | "field" => return Property,
            "variable.builtin" | "variable.language" => return Keyword,
            "constant.builtin" | "constant.macro" => return Constant,
            "type.builtin" => return Type,
            "tag.error" => return Tag,
            _ => {}
        }
        let family = name.split('.').next().unwrap_or(name);
        match family {
            "keyword" | "conditional" | "repeat" | "include" | "exception" | "import"
            | "charset" | "keyframes" | "media" | "supports" | "storageclass" => Keyword,
            "string" | "character" => String,
            "comment" => Comment,
            "number" | "float" => Number,
            "boolean" | "constant" => Constant,
            "function" | "method" => Function,
            "constructor" | "type" | "label" => Type,
            "variable" => Variable,
            "property" => Property,
            "operator" => Operator,
            "punctuation" | "delimiter" => Punctuation,
            "tag" => Tag,
            "attribute" => Attribute,
            "namespace" | "module" => Namespace,
            _ => Default,
        }
    }
}

/// A coloured run on one line: char columns relative to the line start, end
/// exclusive. Lists of spans are sorted and non-overlapping; gaps are plain text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start_col: usize,
    pub end_col: usize,
    pub kind: TokenKind,
}

impl Span {
    pub const fn new(start_col: usize, end_col: usize, kind: TokenKind) -> Self {
        Self { start_col, end_col, kind }
    }
}
